# 用于含 Feathrise 修改器或蒙皮分片的建模会话，由多边面往返.py 加载。
# 依赖 Blender 自带的 bpy、NumPy 与官方 glTF 导入器。持久数据始终由编辑器原生事务生成。
import hashlib
import json
import os
from pathlib import Path
import shutil
import runpy

import bpy
import numpy as np
from io_scene_gltf2.io.com import gltf2_io

surface = runpy.run_path(str(Path(__file__).with_name("面角来源.py")))
AuthorWeights = runpy.run_path(str(Path(__file__).with_name("作者权重往返.py")))["AuthorWeights"]
AuthorSkeleton = runpy.run_path(str(Path(__file__).with_name("作者骨架往返.py")))["AuthorSkeleton"]


def exchange(edits, candidate=None, digest=None):
    # 会话目录固定，临时文件只承载一笔改动。就绪信号从启动器已有的交接管道读取，进程退出即 EOF。
    if os.environ.get("FEATHRISE_BLENDER_AUTHOR_MESH") != "1":
        raise ValueError("带修改器或分片的模型需要从 Feathrise 打开并保持编辑器运行")
    directory = Path(__file__).parent
    request = directory / "author.request"
    temp = directory / ".author.tmp"
    reply = directory / "author.reply"
    result = directory / ".author.payload"
    checking = edits is None and candidate is not None
    try:
        if checking:
            # 核对最终文件而非导出前的场景树。同卷尽量不复制 BIN，跨卷另存时复制至会话独占目录。
            try:
                os.link(candidate, temp)
            except OSError:
                with candidate.open("rb") as source, temp.open("xb") as target:
                    shutil.copyfileobj(source, target)
        else:
            with temp.open("x", encoding="utf-8") as stream:
                json.dump(edits, stream, allow_nan=False, ensure_ascii=False, separators=(",", ":"))
        temp.rename(request)
        signal = os.read(0, 1)
        if signal == b"D":
            raise ValueError("Feathrise 无法写入交接回执，请检查磁盘空间和目录写入权限后重试")
        if signal not in (b"Y", b"N"):
            raise ValueError("Feathrise 作者网格交接已断开，请保留工作副本并重新打开")
        detail = reply.read_text(encoding="utf-8")
        if signal != b"Y":
            raise ValueError(f"作者网格校验未通过：{detail}")
        if candidate is None:
            return detail
        # 另存目标与临时会话可能不同盘。替换之前核对实际待发布文件，包括 BIN。
        if not checking or result.is_file():
            shutil.copyfile(result, candidate)
        if digest(candidate) != detail:
            raise ValueError("作者网格候选与原生回执不一致")
    finally:
        for path in (temp, reply, result):
            path.unlink(missing_ok=True)


def column(values, key, size, dtype):
    data = np.empty(len(values) * size, dtype=dtype)
    values.foreach_get(key, data)
    return data


def positions(mesh):
    data = column(mesh.vertices, "co", 3, np.float32).reshape(-1, 3)
    # 编辑器的出厂空场景使用米。与官方导入器反向交换 Y/Z，原值还会逐点由 Rust 核对。
    data[:, [1, 2]] = data[:, [2, 1]]
    data[:, 2] *= -1
    return data


def mesh_guard(mesh):
    # 位置以外的属性没有对应的点移动语义。拓扑、UV、材质槽和权重不能被当作坐标改动吞掉。
    sha = hashlib.sha256()
    for values, name, width, dtype in (
            (mesh.edges, "vertices", 2, np.int32), (mesh.loops, "vertex_index", 1, np.int32),
            (mesh.polygons, "loop_start", 1, np.int32)):
        sha.update(column(values, name, width, dtype))
    result = {
        "网格来源或名称": (mesh.session_uid, mesh.name),
        "拓扑": (len(mesh.vertices), sha.digest()),
        "UV 接缝": hashlib.sha256(column(mesh.edges, "use_seam", 1, np.bool_)).digest(),
        "面材质槽": hashlib.sha256(column(mesh.polygons, "material_index", 1, np.int32)).digest(),
        "平滑或锐边": (hashlib.sha256(column(mesh.edges, "use_edge_sharp", 1, np.bool_)).digest(),
                   hashlib.sha256(column(mesh.polygons, "use_smooth", 1, np.bool_)).digest()),
    }
    raw = surface["custom_normals"](mesh, column)
    result["自定义法线"] = None if raw is None else hashlib.sha256(raw).digest()
    sha = hashlib.sha256()
    for layer in mesh.uv_layers:
        sha.update(layer.name.encode())
        sha.update(column(layer.data, "uv", 2, np.float32))
    result["UV 坐标"] = sha.digest()
    sha = hashlib.sha256()
    for attr in mesh.color_attributes:
        sha.update(repr((attr.name, attr.domain, attr.data_type)).encode())
        sha.update(column(attr.data, "color", 4, np.float32))
    result["顶点颜色"] = sha.digest()
    sha = hashlib.sha256()
    if mesh.shape_keys:
        for key in mesh.shape_keys.key_blocks:
            sha.update(repr((key.name, key.value)).encode())
            sha.update(column(key.data, "co", 3, np.float32))
    result["形态键"] = sha.digest()
    return result


def animation_guard(skeleton):
    sha = hashlib.sha256()
    for action in bpy.data.actions:
        sha.update(repr((action.session_uid, action.name)).encode())
        for layer in action.layers:
            for strip in layer.strips:
                for bag in strip.channelbags:
                    for curve in bag.fcurves:
                        path = skeleton.curve_path(action, curve.data_path) if skeleton else curve.data_path
                        sha.update(repr((path, curve.array_index, curve.mute, curve.extrapolation,
                                         bool(curve.group and curve.group.mute), bag.slot_handle,
                                         tuple((m.type, m.mute, m.influence) for m in curve.modifiers),
                                         tuple(k.interpolation for k in curve.keyframe_points))).encode())
                        if curve.sampled_points:
                            sha.update(column(curve.sampled_points, "co", 2, np.float32))
                        for field in ("co", "handle_left", "handle_right"):
                            sha.update(column(curve.keyframe_points, field, 2, np.float32))
    return sha.digest()


def editor_fields(obj):
    # Blender 的 IDPropertyGroup 在保存时可能重新分配，冻结具体值，不能比较其内存地址。
    def prop(value):
        if hasattr(value, "to_dict"):
            return value.to_dict()
        if hasattr(value, "to_list"):
            return value.to_list()
        return value
    return {key: prop(v) for key, v in obj.items() if key.startswith(("feathrise", "FEATHRISE_"))}


def guard(obj, session):
    base = {
        "对象层级": (obj.type, obj.parent and obj.parent.session_uid, obj.parent_type,
                   session.skeleton.parent_bone(obj) if session.skeleton else obj.parent_bone),
        "编辑器属性": editor_fields(obj),
        "Blender 修改器": tuple((m.name, m.type, m.show_viewport, m.show_render) for m in obj.modifiers),
        "约束": tuple((c.name, c.type, c.influence) for c in obj.constraints),
    }
    if obj.animation_data:
        base["动画轨道"] = tuple((t.name, t.mute, tuple(
            (s.name, s.action and s.action.session_uid, s.frame_start, s.frame_end, s.scale, s.repeat, s.mute)
            for s in t.strips)) for t in obj.animation_data.nla_tracks)
    if obj.type == "MESH":
        materials = tuple((m.session_uid, m.name, tuple(m.diffuse_color), m.roughness, m.metallic,
                           m.use_backface_culling, session.shader_state(m))
                          if m else None for m in (s.material for s in obj.material_slots))
        weights = None
        if obj.vertex_groups and not (session.weights and session.weights.owns(int(obj.get(session.marker, -1)))):
            weights = hashlib.sha256()
            for vertex in obj.data.vertices:
                weights.update(repr([(g.group, g.weight) for g in vertex.groups]).encode())
            weights = (tuple(g.name for g in obj.vertex_groups), weights.digest())
        base.update(mesh_guard(obj.data))
        base["材质"] = materials
        base["顶点组或权重"] = weights
    return base


class MeshOrigins:
    """普通场景和作者网格共用原始面角到 Blender 点、边、面的可逆映射。"""

    def __init__(self, marker):
        self.surfaces = {}
        self.prefix = "." + marker + "_"

    def mark(self, mesh):
        surface["mark_corners"](mesh, self.prefix)

    def capture(self, mesh, parts, faces, raw_uv):
        self.surfaces[mesh.session_uid] = surface["SurfaceMap"](
            mesh, self.prefix, parts, faces, raw_uv, column, positions(mesh))

    def rebuild(self, mesh, changed):
        origin = self.surfaces.get(mesh.session_uid)
        if origin is None:
            raise ValueError(f"{mesh.name} 缺少原始面角来源")
        origin.check_identity(mesh, False)
        parts = origin.rebuild(mesh, positions(mesh), False, column)["parts"]
        return origin, parts, origin.edits(mesh, changed, column)


class AuthorMesh:
    def __init__(self, source, metadata, shader_state):
        self.marker = metadata.marker
        self.shader_state = shader_state
        self.origins = MeshOrigins(self.marker)
        self.weights = AuthorWeights(source, metadata)
        self.skeleton = AuthorSkeleton(source, metadata, editor_fields)
        self.groups, self.hidden = self.weights.groups, self.weights.hidden
        self.mesh_nodes = {i for i, obj in enumerate(source["nodes"]) if "mesh" in obj and i not in self.hidden}
        metadata.origins.update(self.mesh_nodes)

    def import_view(self, gltf):
        # 仅改本次导入器的内存视图。分片折成原作者网格，保持静置位置，不把全宽权重截断成 u16。
        data = gltf.data
        for entry in self.groups:
            root = data.nodes[entry["node"]]
            root.mesh, root.skin = entry["mesh"], None
            root.children = [n for n in root.children or () if n not in self.hidden] or None
        for index in self.hidden:
            data.nodes[index].mesh = data.nodes[index].skin = None
        for clip in data.animations or ():
            clip.channels = [c for c in clip.channels if c.target.node not in self.hidden]
        for mesh in data.meshes or ():
            settings = (mesh.extras or {}).pop("feathriseModifiers", None)
            if not settings or settings["showBase"]:
                continue
            # 只展示可修改的控制网格，不能把求值结果再次作为基础执行镜像、阵列或细分。
            base = settings["base"]
            for output, part in zip(mesh.primitives, base["primitives"], strict=True):
                source = gltf2_io.MeshPrimitive.from_dict(part)
                for field in ("attributes", "mode", "indices", "targets"):
                    setattr(output, field, getattr(source, field))
            for key in ("feathriseTopology", "feathriseUvSeams"):
                mesh.extras.pop(key, None)
            mesh.extras.update(base.get("extras", {}))

        self.weights.import_view(gltf)

    def freeze(self):
        self.weights.freeze({uid: origin.mapping for uid, origin in self.origins.surfaces.items()})
        self.skeleton.freeze()
        self.objects = {}
        self.animation = animation_guard(self.skeleton)
        for obj in bpy.context.scene.objects:
            node = obj.get(self.marker)
            mesh = obj.type == "MESH"
            self.objects[obj.session_uid] = (
                node, obj.name, tuple(map(tuple, obj.matrix_local)), guard(obj, self),
                positions(obj.data) if mesh else None)

    def changes(self, document):
        objects = bpy.context.scene.objects
        if set(self.objects) != {obj.session_uid for obj in objects}:
            raise ValueError("对象已增删或替换，无法确认全部来源，请先在 Feathrise 操作")
        skeleton = self.skeleton.changes()
        if animation_guard(self.skeleton) != self.animation:
            raise ValueError("检测到动作曲线编辑，请在 Feathrise 中修改此文件的动画")
        exported = {}
        for raw in document.get("nodes", ()):
            token = raw.get("extras", {}).get(self.marker)
            if token is not None:
                if token in exported:
                    raise ValueError("作者网格导出身份重复")
                exported[token] = raw
        edits, seen = [], set()
        for obj in objects:
            token, name, local, original, before = self.objects[obj.session_uid]
            if obj.get(self.marker) != token:
                raise ValueError(f"{name} 的来源身份已改变，无法回传作者网格")
            current = guard(obj, self)
            changed = {key for key in original.keys() | current.keys() if original.get(key) != current.get(key)}
            topology = "拓扑" in changed
            # 每个对象独立确定需要的事务。未改的兄弟网格、骨架和材质继续沿用源字节。
            if obj.type == "MESH" and token is not None:
                changed -= {"UV 接缝", "UV 坐标", "拓扑"}
                if topology:
                    changed -= {"面材质槽", "平滑或锐边", "自定义法线", "顶点颜色", "形态键"}
            if changed:
                raise ValueError(f"{name} 的{sorted(changed)[0]}已改变，无法完整写回，请撤销冲突操作或在 Feathrise 中编辑")
            moved = tuple(map(tuple, obj.matrix_local)) != local
            renamed = name != obj.name
            if obj.type != "MESH" or token is None:
                if renamed or moved or (before is not None and not np.array_equal(before, positions(obj.data))):
                    raise ValueError(f"{name} 不属于可确认的作者网格，不能保存本次修改")
                continue
            node = int(token)
            raw = exported.get(token)
            if node not in self.mesh_nodes or node in seen or not raw or "mesh" not in raw:
                raise ValueError(f"{name} 的作者网格身份不完整或重复")
            seen.add(node)
            trs = None
            if moved:
                if (self.weights.owns(node) or "skin" in raw or "matrix" in raw or obj.animation_data or obj.constraints
                        or obj.parent_type != 'OBJECT'):
                    raise ValueError(f"{name} 的变换受骨架或动画影响，请在 Feathrise 中修改")
                trs = [raw.get("translation", [0, 0, 0]), raw.get("rotation", [0, 0, 0, 1]),
                       raw.get("scale", [1, 1, 1])]
            mesh = obj.data
            origin = self.origins.surfaces.get(mesh.session_uid)
            if origin is None:
                raise ValueError(f"{name} 的原始网格已被替换")
            origin.check_identity(mesh, topology)
            after = positions(mesh)
            moves, data = [], None
            if topology or any(original[k] != current[k] for k in ("UV 接缝", "UV 坐标")):
                data = origin.rebuild(mesh, after, topology, column)
            elif not np.array_equal(before, after):
                if mesh.shape_keys or any(m.type != "ARMATURE" for m in obj.modifiers):
                    raise ValueError(f"{name} 缺少唯一的静置顶点映射，请在 Feathrise 中编辑")
                for primitive, (rows, ids) in enumerate(origin.mapping):
                    dirty = np.flatnonzero(np.any(before[ids] != after[ids], axis=1))
                    if len(dirty):
                        moves.append([primitive, [[int(rows[i]), before[ids[i]].tolist(), after[ids[i]].tolist()]
                                                  for i in dirty]])
            weights = self.weights.changes(obj, node, origin.mapping, data, self.skeleton.added)
            if data:
                for part in data["parts"]:
                    del part["blender_ids"]
            if renamed or moved or moves or data or weights:
                edits.append(dict(node=node, name=obj.name if renamed else None, trs=trs,
                                  points=moves, surface=data, weights=weights))
        if seen != self.mesh_nodes:
            raise ValueError("无法找到所有作者网格，不能覆盖原文件")
        return {"nodes": edits, "skeleton": skeleton}
