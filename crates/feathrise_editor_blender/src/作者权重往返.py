# 把分片或普通蒙皮的作者权重还原为可画权重的关节组，回传原图元行的实际差异。
# 供作者网格往返.py 在导入、冻结、保存时调用。依赖 Blender 内置 bpy、NumPy 和官方 glTF 导入器。
import copy
import math
from collections import Counter

import bpy
import numpy as np
from io_scene_gltf2.io.imp.gltf2_io_binary import BinaryData


def wide_rows(gltf, entry):
    # GlbWideWeights 每行先排全组 u32 槽号，再排全组 f32 权重。不能把超过四份的影响当成四份。
    rows = {}
    for part in entry["weights"]:
        width = 4 * part["sets"]
        view = BinaryData.get_buffer_view(gltf, part["view"])
        dtype = np.dtype([("slots", "<u4", width), ("weights", "<f4", width)])
        data = np.frombuffer(view, dtype=dtype)
        p = part["primitive"]
        if len(data) != part["count"] or p in rows:
            raise ValueError("分片作者权重行数或图元身份无效")
        rows[p] = data["slots"], data["weights"]
    return rows


def standard_rows(gltf, mesh):
    rows = {}
    for p, part in enumerate(mesh.primitives):
        keys = part.attributes
        sets = sum(k.startswith("JOINTS_") for k in keys)
        if not sets or sets != sum(k.startswith("WEIGHTS_") for k in keys):
            raise ValueError("蒙皮网格缺少对应的关节或权重属性")
        rows[p] = tuple(np.concatenate([BinaryData.decode_accessor(gltf, keys[f"{key}_{i}"])
                                        for i in range(sets)], axis=1) for key in ("JOINTS", "WEIGHTS"))
    return rows


def bone_nodes(rig, marker):
    # 名称仅用于将 Blender 顶点组连接到当前骨骼。跨保存身份来自原节点，不会因改名而换槽。
    return {bone.name: int(token) for bone in rig.pose.bones
            if isinstance(token := bone.get(marker), str) and token.isascii() and token.isdigit()}


def normalized(weights):
    return abs(math.fsum(weights) - 1.0) <= 1e-4


def read_weights(obj, rig, marker, joints, added=None):
    nodes = bone_nodes(rig, marker)
    if added:
        # 负号仅标识本次候选中的新关节，Rust 在实际创建后核对其是否属于本蒙皮。
        nodes.update(added)
        joints.update(added.values())
    groups = [nodes.get(g.name) for g in obj.vertex_groups]
    result = []
    for vertex in obj.data.vertices:
        row = {}
        for entry in vertex.groups:
            if entry.weight == 0:
                continue
            joint = groups[entry.group]
            if joint not in joints:
                raise ValueError(f"{obj.name} 的顶点 {vertex.index} 使用了无法对应到原蒙皮的组 "
                                 f"{obj.vertex_groups[entry.group].name}，请先确认骨架与权重归属")
            if not 0 < entry.weight <= 1 or joint in row:
                raise ValueError(f"{obj.name} 的顶点 {vertex.index} 关节重复或权重无效")
            row[joint] = entry.weight
        result.append(row)
    return result


def inherited_weights(rows, sources):
    # 与原生分片迁移一致，按原角来源用 f64 累加再落到 f32。与 Blender 实际画出的值逐项比较，
    # 不用容差过滤小影响。原来同一行拆出的新顶点现在可以分别调权。
    if len(sources) == 1 and sources[0][1] == 1:
        return rows[sources[0][0]]
    mixed = {}
    for row, factor in sources:
        for joint, weight in rows[row].items():
            mixed[joint] = mixed.get(joint, 0.0) + weight * factor
    return {joint: float(np.float32(w)) for joint, w in mixed.items() if w > 0}


def populate(obj, rig, joints, mappings, rows, names):
    if mappings is None or len(mappings) != len(rows):
        raise ValueError(f"{obj.name} 缺少可核验的蒙皮顶点来源")
    # 同坐标不等于同一顶点。映射回同一个 Blender 点的作者行必须有完全相同的影响。
    expected = [None] * len(obj.data.vertices)
    for p, (sources, indices) in enumerate(mappings):
        slots, values = rows[p]
        for source, index in zip(sources, indices, strict=True):
            row = {}
            for slot, weight in zip(slots[source], values[source], strict=True):
                if weight == 0:
                    continue
                if not 0 < weight <= 1 or slot >= len(joints) or joints[slot] in row:
                    raise ValueError(f"{obj.name} 图元 {p} 顶点 {source} 的原始关节槽或权重无效")
                row[joints[slot]] = float(weight)
            if expected[index] is not None and expected[index] != row:
                raise ValueError(f"{obj.name} 有不同蒙皮权重的顶点被合并")
            expected[index] = row
    if None in expected or obj.vertex_groups:
        raise ValueError(f"{obj.name} 导入后顶点或权重来源不唯一")
    # 超过单个 glTF 关节槽容量时，只创建实际使用的组。其余骨骼仍可用同名组加入影响。
    used = {j for row in expected for j in row} if len(joints) > 65536 else None
    groups = {j: obj.vertex_groups.new(name=names[j]) for j in joints if used is None or j in used}
    for v, row in enumerate(expected):
        for joint, weight in row.items():
            groups[joint].add([v], weight, 'REPLACE')
    modifier = obj.modifiers.new(name="Armature", type="ARMATURE")
    modifier.object = rig
    return expected


class AuthorWeights:
    def __init__(self, source, metadata):
        self.marker = metadata.marker
        self.bindings = {}
        self.meshes = set()
        self.baselines = {}
        self.protected = False
        self.rows = {}
        self.groups = source.get("extensions", {}).get("FEATHRISE_skin_partitions", {}).get("nodes", ())
        parts = {e["node"]: e for e in self.groups}
        self.hidden = {piece["node"] for e in self.groups for piece in e["parts"][1:]}
        for node, definition in enumerate(source["nodes"]):
            if node in self.hidden or "mesh" not in definition or "skin" not in definition:
                continue
            entry = parts.get(node)
            binding = entry or definition
            joints = source["skins"][binding["skin"]]["joints"]
            self.bindings[node] = joints, entry

    def owns(self, node):
        return node in self.bindings

    def skinned_mesh(self, number):
        return number in self.meshes

    def import_view(self, gltf):
        # 不让导入器预先把权重烘进坐标，也不让它按临时绘制片重建局部关节组。
        # 保留 skins 与骨架，待官方导入器生成真实骨名和原行对应表后统一绑定。
        data = gltf.data
        if any(len(joints) > 65536 for joints, _ in self.bindings.values()):
            # 超过单片槽宽时改用 Blender 自带骨骼显示。官方自定义外形要为每根骨骼重复计算整架尺寸。
            gltf.import_settings["disable_bone_shape"] = True
        users = Counter(o.mesh for o in data.nodes if o.mesh is not None)
        for node, (_, entry) in self.bindings.items():
            obj = data.nodes[node]
            obj.skin = None
            mesh = data.meshes[obj.mesh]
            if users[obj.mesh] > 1:
                # 不同节点可以共用原网格，但在 Blender 中不能让一组蒙皮覆盖另一组权重。
                users[obj.mesh] -= 1
                obj.mesh = len(data.meshes)
                data.meshes.append(copy.deepcopy(mesh))
            self.meshes.add(obj.mesh)
            self.rows[node] = wide_rows(gltf, entry) if entry else standard_rows(gltf, mesh)
            # Blender 4.5/5.1 的官方导出会过滤 <= 0.0001 的正权重，默认仅输出一组四项。
            self.protected |= len(self.bindings[node][0]) > 65536 or any(
                w.shape[1] > 4 or np.any((w > 0) & (w <= 0.0001)) for _, w in self.rows[node].values())

    def needs_native(self):
        if self.protected:
            return True
        # 既查原件也查保存时实际影响。普通文件只要没有超出官方导出的表示范围，仍支持原来的动作和材质编辑。
        for obj in bpy.context.scene.objects:
            if obj.type != "MESH":
                continue
            skinned = self.owns(int(obj.get(self.marker, -1)))
            if not skinned and not obj.vertex_groups:
                continue
            for vertex in obj.data.vertices:
                weights = [g.weight for g in vertex.groups if g.weight != 0]
                # 官方导出会自动归一化。空行或总和异常也须按原行检查，不能静默改写。
                if (skinned and not normalized(weights)) or len(weights) > 4 or any(w <= 0.0001 for w in weights):
                    return True
        return False

    def freeze(self, maps):
        skeletons = {}
        for rig in bpy.context.scene.objects:
            if rig.type != "ARMATURE":
                continue
            for name, joint in bone_nodes(rig, self.marker).items():
                if joint in skeletons:
                    raise ValueError(f"关节 {joint} 在导入后重复")
                skeletons[joint] = rig, name
        for obj in bpy.context.scene.objects:
            if obj.type != "MESH" or self.marker not in obj:
                continue
            node = int(obj[self.marker])
            if node not in self.bindings:
                continue
            joints, _ = self.bindings[node]
            if not joints or any(j not in skeletons for j in joints):
                raise ValueError(f"{obj.name} 的原始骨骼未能完整导入")
            rig = skeletons[joints[0]][0]
            if any(skeletons[j][0] != rig for j in joints):
                raise ValueError(f"{obj.name} 的原始关节对应了多个骨架")
            expected = populate(obj, rig, joints, maps.get(obj.data.session_uid), self.rows.pop(node),
                                {j: skeletons[j][1] for j in joints})
            if read_weights(obj, rig, self.marker, set(joints)) != expected:
                raise ValueError(f"{obj.name} 的原始权重读回不一致")
            self.baselines[node] = rig.session_uid, expected
        if self.rows:
            raise ValueError("部分蒙皮节点未能完成作者权重绑定")
        bpy.context.view_layer.update()

    def before_export(self, settings):
        # 插件仍然导出完整场景的临时候选。官方 u16 只能表达 0..65535，实际权重交给原生分片写入器。
        if self.bindings and any(o.type == "ARMATURE" and len(o.pose.bones) > 65536
                                 for o in bpy.context.scene.objects):
            settings["gltf_skins"] = False

    def changes(self, obj, node, mapping, surface, added):
        if not self.owns(node):
            return []
        rig_uid, before = self.baselines[node]
        mods = [m for m in obj.modifiers if m.type == "ARMATURE"]
        rig = mods[0].object if len(mods) == 1 else None
        if (not rig or rig.session_uid != rig_uid or not mods[0].use_vertex_groups
                or mods[0].use_bone_envelopes or mods[0].vertex_group or mods[0].use_deform_preserve_volume):
            raise ValueError(f"{obj.name} 的骨架绑定或变形方式已改变，请在 Feathrise 中调整")
        actual = read_weights(obj, rig, self.marker, set(self.bindings[node][0]), added.get(rig_uid))
        surfaces = {part["primitive"]: part for part in surface["parts"]} if surface else {}
        if not surfaces and len(before) != len(actual):
            raise ValueError(f"{obj.name} 的权重缺少新顶点映射")
        edits = []
        for p, (rows, ids) in enumerate(mapping):
            if p in surfaces:
                part = surfaces[p]
                old = {int(row): before[i] for row, i in zip(rows, ids, strict=True)}
                output = ((r, i, inherited_weights(old, sources)) for r, (i, sources) in
                          enumerate(zip(part["blender_ids"], part["sources"], strict=True)))
            else:
                output = ((int(row), i, before[i]) for row, i in zip(rows, ids, strict=True))
            for row, i, inherited in output:
                weights = actual[i]
                if weights == inherited:
                    continue
                if not normalized(weights.values()):
                    raise ValueError(f"{obj.name} 图元 {p} 顶点 {row} 的权重未归一化，请先归一化再保存")
                edits.append([p, row, sorted(weights.items())])
        return edits
