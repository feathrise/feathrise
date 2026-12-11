# Blender 后台绑骨的全宽关节交接。由原保存插件触发官方 glTF 导出器，Rust 核验并写正式蒙皮。
# 旁文件仅供本次独占任务读取。FRW1 存作者顶点的 U32/F32 权重行，FMP1 存官方图元顶点到作者顶点的映射。

import hashlib
import math
import struct
import sys
import uuid
from array import array
from contextlib import contextmanager
from functools import wraps
from pathlib import Path
from types import ModuleType

import bpy
import numpy as np

EXTENSION = "FEATHRISE_rigging_stage"
MAX_SLOT = 0xffff
WORD = struct.Struct("<I")
WEIGHT_BATCH = 4096


def group_slots(mesh, slots):
    return [slots.get(group.name) for group in mesh.vertex_groups]


def export_influences(vertex, groups, count):
    # Blender 4.5/5.1 primitive_extract.py 跳过微权重和非关节组，同权重保持原组顺序。
    pairs = []
    for entry in vertex.groups:
        slot = groups[entry.group] if entry.group < len(groups) else None
        if slot is not None and entry.weight > 0.0001:
            if not math.isfinite(entry.weight):
                raise ValueError("Blender 导出权重包含非有限值")
            pairs.append((slot, entry.weight))
    pairs.sort(key=lambda pair: pair[1], reverse=True)
    return pairs[:count]


def has_wide_influence(mesh, slots, count):
    groups = group_slots(mesh, slots)
    if not any(slot is not None and slot > MAX_SLOT for slot in groups):
        return False
    # 官方默认只导出网格面。仅未被面引用的作者顶点有高槽时，标准导出无需换路。
    visited = bytearray(len(mesh.data.vertices))
    for corner in mesh.data.loops:
        vertex = corner.vertex_index
        if visited[vertex]:
            continue
        visited[vertex] = 1
        if any(slot > MAX_SLOT for slot, _ in export_influences(mesh.data.vertices[vertex], groups, count)):
            return True
    return False


def read_markers(attributes, markers, vertices):
    raw = []
    for name in markers:
        accessor = attributes[name]
        if (accessor.type != "SCALAR" or accessor.component_type != 5126 or accessor.sparse is not None
                or accessor.normalized or accessor.byte_offset not in (None, 0)):
            raise ValueError("官方导出器改变了临时顶点标记的布局")
        data = accessor.buffer_view.data
        if len(data) != accessor.count * 4:
            raise ValueError("临时顶点标记长度无效")
        raw.append(struct.iter_unpack("<f", data))
    ids = array("I")
    for (low,), (high,) in zip(*raw, strict=True):
        if any(not math.isfinite(value) or int(value) != value or not 0 <= value <= MAX_SLOT
               for value in (low, high)):
            raise ValueError("临时顶点身份标记必须是精确的 U16 分量")
        vertex = int(low) | (int(high) << 16)
        if vertex >= vertices:
            raise ValueError("临时映射引用不存在的作者顶点")
        ids.append(vertex)
    return ids


def words(values):
    result = values if isinstance(values, array) else array("I", values)
    if result.itemsize != WORD.size:
        raise ValueError("当前平台的无符号数组不是 U32")
    if sys.byteorder != "little":
        result.byteswap()
    return memoryview(result).cast("B")


def write_payload(path, blocks):
    digest = hashlib.sha256()
    with path.open("xb") as stream:
        for block in blocks:
            digest.update(block)
            stream.write(block)
    return digest.hexdigest()


def mapping_blocks(ordinals, variants):
    yield struct.pack("<4sII", b"FMP1", len(ordinals), len(variants))
    yield words(ordinals)
    for _, row in variants.values():
        yield WORD.pack(len(row))
        yield words(row)


def weight_blocks(mesh, slots, count):
    vertices = mesh.data.vertices
    yield struct.pack("<4sIII", b"FRW1", len(vertices), len(slots), 4)
    groups = group_slots(mesh, slots)
    block = np.zeros(min(WEIGHT_BATCH, len(vertices)), dtype=[("joints", "<u4", 4), ("weights", "<f4", 4)])
    for start in range(0, len(vertices), WEIGHT_BATCH):
        batch = block[:min(WEIGHT_BATCH, len(vertices) - start)]
        batch.fill(0)
        for row, vertex in zip(batch, vertices[start:start + len(batch)], strict=True):
            for lane, (slot, weight) in enumerate(export_influences(vertex, groups, count)):
                row["joints"][lane] = slot
                row["weights"][lane] = weight
        # 官方 primitive_attributes.py 在裁剪之后以 f32 归一化。未进入图元映射的空行保留作者索引。
        weights = batch["weights"]
        totals = weights.sum(axis=1, keepdims=True)
        np.divide(weights, totals, out=weights, where=totals != 0)
        yield memoryview(batch).cast("B")


def checked_hook(hook):
    @wraps(hook)
    def run(self, *args):
        if self.error is None:
            try:
                hook(self, *args)
            except Exception as error:
                # 官方扩展调用会记录异常后继续。保存回执仍需拒绝任何一段失败的交接。
                self.error = error
                raise
    return run


class WideSkin:
    def __init__(self, rig, directory):
        self.rig = rig.as_pointer()
        self.directory = directory
        token = uuid.uuid4().hex
        self.markers = (f"_feathrise_{token}_lo", f"_feathrise_{token}_hi")
        self.transport = tuple(name.upper() for name in self.markers)
        self.created = []
        self.settings = None
        self.export_attributes = False
        self.tree_seen = False
        self.influences = 4
        self.current = None
        self.error = None
        self.meshes = {}
        self.mapping = {}
        self.staged = set()
        self.palettes = {}

    @checked_hook
    def vtree_after_filter_hook(self, tree, settings):
        # 和官方 skins.py 使用同一个过滤后关节顺序，避免用 Blender 作者列表猜 glTF 槽号。
        from io_scene_gltf2.blender.exp.tree import VExportNode

        armature = next((node for node in tree.nodes.values() if node.blender_type == VExportNode.ARMATURE
                         and node.blender_object is not None and node.blender_object.as_pointer() == self.rig), None)
        if armature is None:
            return
        if not settings["gltf_skins"]:
            raise ValueError("官方导出树缺少绑骨的蒙皮")
        self.tree_seen = True
        # 自动绑骨只生成四个影响。仍沿用当前官方导出的裁剪设置。
        if not settings["gltf_all_vertex_influences"]:
            self.influences = min(4, settings["gltf_vertex_influences_nb"])
        nodes = tree.get_all_bones(armature.uuid)
        if len(nodes) <= MAX_SLOT + 1:
            return
        slots = {tree.nodes[bone].blender_bone.name: slot for slot, bone in enumerate(nodes)
                 if tree.nodes[bone].leaf_reference is None}
        data = {}
        for node in tree.nodes.values():
            mesh = node.blender_object
            if (mesh is not None and mesh.type == "MESH" and node.armature == armature.uuid
                    and not node.force_as_empty and has_wide_influence(mesh, slots, self.influences)):
                key = mesh.as_pointer()
                if key not in self.meshes:
                    self.meshes[key] = (len(self.meshes), mesh)
                    data[mesh.data.as_pointer()] = mesh.data
        if not data:
            return
        if self.settings is None:
            self.settings = settings
            self.export_attributes = settings["gltf_attributes"]
            settings["gltf_attributes"] = True
        # save_post 已写完 Blend，此处才在官方网格提取前填入两个精确的 U16 分量。
        for mesh in data.values():
            if self.markers[0] in mesh.attributes:
                continue  # 另一导出对象已在同一共享作者网格写入标记。
            for shift, name in zip((0, 16), self.markers, strict=True):
                attr = mesh.attributes.new(name, "FLOAT", "POINT")
                self.created.append((mesh, attr.name))
                if attr.name != name:
                    raise ValueError("临时顶点标记与原属性重名")
                values = array("f", ((vertex >> shift) & MAX_SLOT for vertex in range(len(mesh.vertices))))
                attr.data.foreach_set("value", values)
        bpy.context.view_layer.update()

    def gather_node_mesh_hook(self, hook, obj, settings):
        self.current = obj.as_pointer() if obj is not None else None

    def gather_attribute_keep(self, keep, settings):
        if self.meshes and (keep.attr_name in self.markers or not self.export_attributes):
            keep.keep = self.current in self.meshes and keep.attr_name in self.markers

    def gather_attribute_change(self, attribute, payload, is_color, settings):
        if attribute == "POSITION" and self.current in self.meshes:
            # 官方已提取蒙皮的几何和坐标，此时只跳过将宽 JOINTS 转为窄类型的阶段。
            settings["gltf_skins"] = False

    @checked_hook
    def gather_mesh_hook(self, mesh, geometry, obj, vertex_groups, modifiers, materials, settings):
        key = obj.as_pointer() if obj is not None else None
        if key not in self.meshes:
            return
        suppressed = not settings["gltf_skins"]
        settings["gltf_skins"] = True
        self.current = None
        if not suppressed or key in self.mapping or not mesh.primitives:
            raise ValueError("官方导出器没有按预期交接宽关节图元")
        ordinal, author = self.meshes[key]
        variants = {}
        ordinals = []
        for primitive in mesh.primitives:
            attributes = primitive.attributes
            identity = tuple(id(attributes[name]) for name in self.transport)
            if identity not in variants:
                ids = read_markers(attributes, self.transport, len(author.data.vertices))
                variants[identity] = (len(variants), ids)
            index, ids = variants[identity]
            if len(ids) != attributes["POSITION"].count:
                raise ValueError("临时标记与官方位置流数量不一致")
            ordinals.append(index)
        for primitive in mesh.primitives:
            for name in self.transport:
                del primitive.attributes[name]
        self.mapping[key] = write_payload(self.directory / f"mesh-{ordinal}.fmap", mapping_blocks(ordinals, variants))

    @checked_hook
    def gather_node_hook(self, node, obj, settings):
        from io_scene_gltf2.io.com.gltf2_io_extensions import Extension

        key = obj.as_pointer() if obj is not None else None
        if key not in self.meshes:
            return
        ordinal, mesh = self.meshes[key]
        if key not in self.mapping or key in self.staged or node.mesh is None or node.skin is None:
            raise ValueError("宽权重交接没有得到官方蒙皮与网格")
        if id(node.skin) not in self.palettes:
            slots = {joint.name: slot for slot, joint in enumerate(node.skin.joints)}
            if len(slots) != len(node.skin.joints):
                raise ValueError("官方导出的关节名称重复")
            self.palettes[id(node.skin)] = slots
        slots = self.palettes[id(node.skin)]
        if not has_wide_influence(mesh, slots, self.influences):
            raise ValueError("官方蒙皮和导出树的高关节槽不一致")
        digest = write_payload(self.directory / f"mesh-{ordinal}.fwr", weight_blocks(mesh, slots, self.influences))
        # 扩展引用真实 Skin，官方会保留原逆绑定表。暂存节点不伪装成标准蒙皮。
        reference = {"meshOrdinal": ordinal, "vertexCount": len(mesh.data.vertices), "skin": node.skin,
                     "mappingSha256": self.mapping[key], "weightSha256": digest}
        if node.extensions is None:
            node.extensions = {}
        node.extensions[EXTENSION] = Extension(EXTENSION, reference, required=False)
        node.skin = None
        self.staged.add(key)

    def cleanup(self):
        if self.settings is not None:
            self.settings["gltf_skins"] = True
            self.settings["gltf_attributes"] = self.export_attributes
        for mesh, name in self.created:
            if (attr := mesh.attributes.get(name)) is not None:
                mesh.attributes.remove(attr)

    def verified(self):
        if self.error is not None:
            raise RuntimeError(f"Blender 全宽权重暂存失败：{self.error}") from self.error
        if not self.tree_seen or self.staged != set(self.meshes):
            raise RuntimeError("未收到官方导出器的完整全宽权重交接")
        return bool(self.staged)


@contextmanager
def export_hook(rig, directory):
    import addon_utils

    bridge = WideSkin(rig, directory)
    module = ModuleType("feathrise_rigging_stage")
    module.__file__ = __file__
    module.__time__ = Path(__file__).stat().st_mtime
    module.bl_info = {"name": "Feathrise Rigging Stage", "version": (1, 0, 0),
                      "blender": (4, 5, 0), "category": "Import-Export"}
    module.register = lambda: None
    module.unregister = lambda: None
    module.glTF2ExportUserExtension = lambda: bridge
    sys.modules[module.__name__] = module
    try:
        if addon_utils.enable(module.__name__, default_set=True) is not module:
            raise RuntimeError("无法注册本次隔离绑骨的 glTF 扩展")
        yield bridge
    finally:
        try:
            addon_utils.disable(module.__name__, default_set=True)
        finally:
            sys.modules.pop(module.__name__, None)
            bridge.cleanup()
