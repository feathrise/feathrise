# Feathrise 网格会话专用的 glTF 多边面适配。由网格编辑会话.py 加载，不安装全局插件。
# 用法：在官方导入与项目保存回调外使用 PolygonSession。依赖 Blender 内置 bpy、bmesh 和 NumPy。

import hashlib
import json
import runpy
import struct
import sys
import uuid
from collections import defaultdict
from contextlib import contextmanager
from pathlib import Path

import bmesh
import bpy
import numpy as np
from io_scene_gltf2.blender.com.data_path import get_sk_exported
from io_scene_gltf2.io.imp.gltf2_io_binary import BinaryData


KEY = "feathriseTopology"
SEAMS = "feathriseUvSeams"
RECIPE = "feathrise_builtin"
BINDING = "feathrise_builtin_mesh"
GEOMETRY = "feathrise_geometry_hash"
MATERIAL_NODES = "feathriseMaterialNodes"
RigClips = runpy.run_path(str(Path(__file__).with_name("骨架动作往返.py")))["RigClips"]


def warn(message):
    print(f"[Feathrise 多边面] {message}", file=sys.stderr, flush=True)
    if not bpy.app.background:
        manager = bpy.context.window_manager
        window = bpy.context.window or next(iter(manager.windows), None)
        if window:
            with bpy.context.temp_override(window=window):
                manager.popup_menu(lambda menu, _context: menu.layout.label(text=message), title="多边面", icon="ERROR")


def mesh_hash(parts):
    # 与 GlbStructure 的拓扑版本摘要共用顺序。不同导出器可能使用 u8、u16、u32 或省略索引。
    sha = hashlib.sha256(struct.pack("<I", len(parts)))
    for positions, indices in parts:
        sha.update(struct.pack("<I", len(positions)))
        sha.update(np.ascontiguousarray(positions, dtype="<f4"))
        sha.update(struct.pack("<I", len(indices)))
        sha.update(np.ascontiguousarray(indices, dtype="<u4"))
    return sha.hexdigest()


def scene_hash(document, binary):
    # SDK 的场景摘要按 serde_json::Value 的键序写入，浮点使用最短往返表示。
    # Python 在 1e-5 到 1e-6 之间切换指数记法的边界与 serde_json 不同。
    encoder = json.JSONEncoder(sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    sha = hashlib.sha256()
    for key in ("buffers", "bufferViews", "accessors", "meshes", "materials", "textures", "images"):
        for token in encoder.iterencode(document.get(key)):
            if "e-0" in token and '"' not in token:
                prefix = token[:1] if token[0] in "[," else ""
                mantissa, exponent = token[len(prefix):].split("e-0")
                if exponent == "5":
                    sign = "-" if mantissa.startswith("-") else ""
                    token = prefix + sign + "0.0000" + mantissa.lstrip("-").replace(".", "")
                else:
                    token = prefix + mantissa + "e-" + exponent
            sha.update(token.encode("utf-8"))
    sha.update(binary)
    return sha.hexdigest()


def read_binary(path, offset):
    with path.open("rb") as stream:
        stream.seek(offset)
        while header := stream.read(8):
            size, kind = struct.unpack("<I4s", header)
            if kind == b"BIN\0":
                data = stream.read(size)
                if len(data) != size:
                    raise ValueError("GLB 二进制数据不完整")
                return data
            stream.seek(size, 1)
    return b""


def triangles(document, binary, mesh):
    # 仅解码本次官方导出的内嵌 GLB，按真实访问器读取，拒绝不确定的压缩、稀疏及越界数据。
    def read(index, width):
        acc = document["accessors"][index]
        view = document["bufferViews"][acc["bufferView"]]
        if "sparse" in acc or view["buffer"] != 0 or "EXT_meshopt_compression" in view.get("extensions", {}):
            raise ValueError("多边面需要普通内嵌访问器")
        dtype = {5121: "u1", 5123: "<u2", 5125: "<u4", 5126: "<f4"}[acc["componentType"]]
        size = np.dtype(dtype).itemsize
        stride = view.get("byteStride", width * size)
        return np.ndarray((acc["count"], width), dtype, binary,
                          view.get("byteOffset", 0) + acc.get("byteOffset", 0), (stride, size))

    parts = []
    for prim in mesh["primitives"]:
        if prim.get("mode", 4) != 4:
            raise ValueError("含非三角形图元")
        points = read(prim["attributes"]["POSITION"], 3)
        indices = read(prim["indices"], 1).ravel() if "indices" in prim else np.arange(len(points))
        parts.append((points, indices))
    return parts


def ring(positions, indices, members):
    # 逐三角抵消反向共边。保留外边界的角偏移，UV 拆点不影响相同位置的连接。
    edges, corners, diagonal = set(), {}, None
    for face in members:
        if type(face) is not int or not 0 <= face < len(indices) // 3:
            raise ValueError("三角形引用越界")
        first = face * 3
        points = [tuple(positions[i]) for i in indices[first:first + 3]]
        for j, a in enumerate(points):
            b = points[(j + 1) % 3]
            if a == b or (a, b) in edges:
                raise ValueError("三角形退化或重叠")
            corners[a] = first + j
            if (b, a) in edges:
                edges.remove((b, a))
                diagonal = a
            else:
                edges.add((a, b))
    next_point = dict(edges)
    if len(next_point) != len(members) + 2 or len(edges) != len(next_point):
        raise ValueError("三角形未组成单个多边面")
    start = diagonal if len(members) == 2 else next(iter(corners))
    point, border = start, []
    while point in next_point:
        border.append(corners[point])
        point = next_point.pop(point)
    if next_point or point != start or len(corners) != len(border):
        raise ValueError("三角形边界不连续")
    return border


def recipe_faces(recipe, part):
    # 场景内置网格在 SDK 中按作者面连续写出 n-2 个三角。只从已通过场景摘要和绑定校验的配方读面数。
    shape = json.loads(recipe)
    if shape["kind"] == "editable_mesh":
        geometry = shape["geometry"]
        counts = [f["vertex_count"] for f in geometry["faces"][:geometry["face_count"]]]
    elif shape["kind"] in ("cuboid", "editable_cuboid"):
        counts = [4] * 6
    else:
        raise ValueError("未知内置网格")
    faces, offset = [], 0
    for count in counts:
        if not 3 <= count <= 16:
            raise ValueError("内置面边数超出范围")
        if count > 3:
            members = list(range(offset, offset + count - 2))
            faces.append({"primitive": 0, "triangles": members, "boundary": ring(*part, members)})
        offset += count - 2
    if offset * 3 != len(part[1]):
        raise ValueError("配方与实际三角面数量不符")
    return faces


def checked_groups(parts, faces, mesh):
    # 官方导入器对各图元分别按升序压实使用中的顶点。先反查每个真实面角，防止退化面
    # 被 Blender 清除后，后续三角编号错位导致误合并；不在验证阶段改动 Blender 网格。
    actual = np.empty(len(mesh.loops), dtype=np.int32)
    mesh.loops.foreach_get("vertex_index", actual)
    starts, count, vertices = [], 0, 0
    for _, indices in parts:
        unique, inverse = np.unique(indices, return_inverse=True)
        starts.append(count)
        count += len(indices) // 3
        if count > len(mesh.polygons):
            raise ValueError("导入三角面数量发生变化")
        if len(indices):
            begin = starts[-1] * 3
            if not np.array_equal(actual[begin:begin + len(indices)], inverse.ravel() + vertices):
                raise ValueError("导入面角顺序发生变化")
        vertices += len(unique)
    if count != len(mesh.polygons) or vertices != len(mesh.vertices):
        raise ValueError("导入网格含其它面")
    used, groups = set(), []
    for face in faces:
        primitive, members, boundary = face["primitive"], face["triangles"], face["boundary"]
        if type(primitive) is not int or not 0 <= primitive < len(parts) or not 4 <= len(boundary) <= 16:
            raise ValueError("编辑面属性无效")
        if len(members) + 2 != len(boundary):
            raise ValueError("编辑面与三角面数量不符")
        positions, indices = parts[primitive]
        check = ring(positions, indices, members)
        if any(type(i) is not int or i // 3 not in members for i in boundary):
            raise ValueError("编辑面角无效")
        border = [tuple(positions[indices[i]]) for i in boundary]
        expected = [tuple(positions[indices[i]]) for i in check]
        first = expected.index(border[0])
        if expected[first:] + expected[:first] != border:
            raise ValueError("编辑面与实际边界不符")
        offset = starts[primitive]
        group = [offset + t for t in members]
        if not used.isdisjoint(group):
            raise ValueError("重复的编辑面")
        used.update(group)
        groups.append((group, [offset * 3 + i for i in boundary]))
    return groups


def weld_neighbors(bm):
    # 仅焊接两个反向相邻三角共同使用的边角。不能按距离合并未连接的部件。
    edges = defaultdict(list)
    for face in bm.faces:
        for loop in face.loops:
            a, b = loop.vert, loop.link_loop_next.vert
            x, y = tuple(a.co), tuple(b.co)
            if x != y:
                edges[(x, y) if x < y else (y, x)].append((a, b, x < y))
    parents = {}

    def root(vertex):
        while vertex in parents:
            vertex = parents[vertex]
        return vertex

    for adjacent in edges.values():
        if len(adjacent) != 2 or adjacent[0][2] == adjacent[1][2]:
            continue
        a, b, _ = adjacent[0]
        d, c, _ = adjacent[1]
        for left, right in ((a, c), (b, d)):
            left, right = root(left), root(right)
            if left != right:
                parents[right] = left
    if parents:
        bmesh.ops.weld_verts(bm, targetmap={vertex: root(vertex) for vertex in parents})


def read_seams(data, parts, digest):
    if not isinstance(data, dict) or data.get("version") != 1 or data.get("hash") != digest:
        raise ValueError("UV 接缝版本或几何摘要不符")
    starts = np.cumsum([0] + [len(indices) for _, indices in parts])
    result = set()
    for p, offset in data["edges"]:
        if (type(p) is not int or type(offset) is not int or not 0 <= p < len(parts)
                or not 0 <= offset < len(parts[p][1])):
            raise ValueError("UV 接缝引用越界")
        result.add(int(starts[p]) + offset)
    return result


def restore_faces(mesh, parts, faces, allow_weld, seams):
    groups = checked_groups(parts, faces, mesh)
    if not groups and not allow_weld:
        for i in seams:
            mesh.edges[mesh.loops[i].edge_index].use_seam = True
        return
    bm = bmesh.new()
    try:
        bm.from_mesh(mesh)
        # BMesh 焊接会重排面，先记下面和角的来源。原 UV、颜色等面角层由 copy_from 一起转移。
        identity = bm.faces.layers.int.new("feathrise_origin")
        corner = bm.loops.layers.int.new("feathrise_origin")
        for index, face in enumerate(bm.faces):
            face[identity] = index
            for j, loop in enumerate(face.loops):
                loop[corner] = index * 3 + j
        if allow_weld:
            weld_neighbors(bm)
        table = {face[identity]: face for face in bm.faces}
        if len(table) != len(mesh.polygons):
            raise ValueError("重合表面不能安全焊接")
        # 焊接可能改变面序或留下共边的另一侧。按焊接前的角身份标记实际边。
        if seams:
            for face in bm.faces:
                for loop in face.loops:
                    if loop[corner] in seams:
                        loop.edge.seam = True
        remove = []
        custom = mesh.has_custom_normals
        for members, boundary in groups:
            original = [table[i] for i in members]
            loops = {loop[corner]: loop for face in original for loop in face.loops}
            chosen = [loops[i] for i in boundary]
            if len({loop.vert for loop in loops.values()}) != len(boundary):
                raise ValueError("面内拆点的属性无法安全合并")
            for layer in bm.loops.layers.uv.values():
                values = {loop.vert: tuple(loop[layer].uv) for loop in chosen}
                if any(values[loop.vert] != tuple(loop[layer].uv) for loop in loops.values()):
                    raise ValueError("内部边存在 UV 接缝")
            for layer in (*bm.loops.layers.color.values(), *bm.loops.layers.float_color.values()):
                values = {loop.vert: tuple(loop[layer]) for loop in chosen}
                if any(values[loop.vert] != tuple(loop[layer]) for loop in loops.values()):
                    raise ValueError("内部边存在颜色接缝")
            joined = bm.faces.new([loop.vert for loop in chosen], original[0])
            for loop, source in zip(joined.loops, chosen):
                loop.copy_from(source)
            remove.extend(original)
        if remove:
            bmesh.ops.delete(bm, geom=remove, context="FACES")
        normals = None
        if custom:
            normals = [tuple(mesh.corner_normals[loop[corner]].vector) for f in bm.faces for loop in f.loops]
        bm.faces.layers.int.remove(identity)
        bm.loops.layers.int.remove(corner)
        bm.to_mesh(mesh)
        if normals is not None:
            mesh.normals_split_custom_set(normals)
        mesh.update()
    finally:
        bm.free()


def state(mesh):
    # 只有实际求值网格与导入后相同，才能保留参数配方。对象变换不改变局部几何。
    sha = hashlib.sha256()
    for values, key, size, dtype in (
            (mesh.vertices, "co", 3, np.float32), (mesh.loops, "vertex_index", 1, np.int32),
            (mesh.polygons, "loop_start", 1, np.int32), (mesh.polygons, "use_smooth", 1, np.bool_),
            (mesh.corner_normals, "vector", 3, np.float32), (mesh.edges, "use_seam", 1, np.bool_)):
        data = np.empty(len(values) * size, dtype=dtype)
        values.foreach_get(key, data)
        sha.update(data)
    return sha.digest()


def surface(material):
    # 内置材质只含不透明基础色与粗糙度。新增纹理、透明度、发光或其它 PBR 通道后必须保留标准网格。
    if not set(material) <= {"name", "pbrMetallicRoughness", "doubleSided", "extras"}:
        return None
    pbr = material.get("pbrMetallicRoughness", {})
    if not set(pbr) <= {"baseColorFactor", "metallicFactor", "roughnessFactor"}:
        return None
    return (*pbr.get("baseColorFactor", (1, 1, 1, 1)), pbr.get("metallicFactor", 1),
            pbr.get("roughnessFactor", 1), material.get("doubleSided", False))


def shader_state(material):
    # 材质图可能经 Blender 重新布局。只比较节点、输入、连线和实际贴图，移动节点不改变材质。
    tree = material.node_tree
    if not tree:
        return None
    nodes = []
    for node in tree.nodes:
        image = getattr(node, "image", None)
        texture = None
        if image:
            if image.is_dirty or not image.packed_file:
                return None
            texture = image.session_uid, hashlib.sha256(image.packed_file.data).digest()
        inputs = []
        for socket in node.inputs:
            value = getattr(socket, "default_value", None)
            inputs.append(tuple(value) if hasattr(value, "__len__") else value)
        nodes.append((node.name, node.type, node.mute, inputs, texture))
    return nodes, [(link.from_node.name, link.from_socket.identifier, link.to_node.name,
                    link.to_socket.identifier) for link in tree.links]


def frame(mesh, skinned_object, settings, morphs, seams):
    # 此处拿到的是官方插件实际使用的求值后网格，包含修改器。导出器可按材质拆图元、按法线/UV 拆点。
    mesh.calc_loop_triangles()
    points = np.empty(len(mesh.vertices) * 3, dtype=np.float32)
    # 蒙皮求值后 vertices 可能已带静置形态位移，官方 POSITION 仍取第一个导出形态的相对基。
    vertices = mesh.vertices
    if morphs and mesh.shape_keys:
        keys = get_sk_exported(mesh.shape_keys.key_blocks)
        if keys:
            vertices = keys[0].relative_key.points
    vertices.foreach_get("co", points)
    points = points.reshape(-1, 3)
    if skinned_object is not None:
        matrix = np.array(skinned_object.matrix_world)
        points[:] = points @ matrix[:3, :3].T + matrix[:3, 3]
    if settings["gltf_yup"]:
        points[:, [1, 2]] = points[:, [2, 1]]
        points[:, 2] *= -1
    count = len(mesh.loop_triangles)
    verts = np.empty(count * 3, dtype=np.int32)
    polygons = np.empty(count, dtype=np.int32)
    slots = np.empty(count, dtype=np.int32)
    mesh.loop_triangles.foreach_get("vertices", verts)
    mesh.loop_triangles.foreach_get("polygon_index", polygons)
    mesh.loop_triangles.foreach_get("material_index", slots)
    marked = None
    if np.any(seams):
        # 仅真实的相邻面角构成编辑边。三角化对角线也会指向原面角，不能沿用该角的缝。
        loops = np.empty(count * 3, dtype=np.int32)
        edges = np.empty(len(mesh.loops), dtype=np.int32)
        starts = np.empty(len(mesh.polygons) + 1, dtype=np.int32)
        mesh.loop_triangles.foreach_get("loops", loops)
        mesh.loops.foreach_get("edge_index", edges)
        mesh.polygons.foreach_get("loop_start", starts[:-1])
        starts[-1] = len(edges)
        loops = loops.reshape(-1, 3)
        following = np.where(loops + 1 == starts[polygons + 1, None], starts[polygons, None], loops + 1)
        marked = seams[edges[loops]] & (np.roll(loops, -1, axis=1) == following)
    return points[verts].reshape(-1, 3, 3), polygons, slots, marked


def export_faces(snapshot, parts):
    # 用实际输出的面角坐标核对三角身份，不能假定顶点编号或编辑面序号保持不变。
    coords, polygons, slots, marked = snapshot
    _, counts = np.unique(slots, return_counts=True)
    if len(counts) != len(parts):
        raise ValueError("材质拆分后图元数量不一致")
    masks = np.split(np.argsort(slots, kind="stable"), counts.cumsum()[:-1])
    faces, seams, skipped = [], [], 0
    for p, ((points, indices), mask) in enumerate(zip(parts, masks)):
        source, ids = coords[mask], polygons[mask]
        flags = marked[mask] if marked is not None else None
        actual = points[indices].reshape(-1, 3, 3)
        if not np.array_equal(source, actual):
            # 三角顺序或循环起点变化时，按有向顶点环查回来源。重叠三角无法唯一认领时拒绝写入。
            def key(t):
                values = tuple(map(tuple, t))
                return min(values, values[1:] + values[:1], values[2:] + values[:2])
            mapping = {key(t): i for i, t in enumerate(source)}
            if len(mapping) != len(source) or len(source) != len(actual):
                raise ValueError("无法唯一匹配导出三角")
            try:
                order = [mapping.pop(key(t)) for t in actual]
            except KeyError as error:
                raise ValueError("求值网格与导出网格的三角顶点不匹配") from error
            ids = ids[order]
            if flags is not None:
                match = np.all(source[order] == actual[:, :1], axis=2)
                if np.any(match.sum(axis=1) != 1):
                    raise ValueError("无法唯一匹配导出接缝的起始角")
                rotation = match.argmax(axis=1)[:, None]
                flags = np.take_along_axis(flags[order], (rotation + np.arange(3)) % 3, axis=1)
        if flags is not None:
            seams.extend([p, int(i)] for i in np.flatnonzero(flags))
        groups = defaultdict(list)
        for triangle, face in enumerate(ids):
            groups[face].append(triangle)
        for members in groups.values():
            if len(members) == 1:
                continue
            if len(members) > 14:
                skipped += 1
                continue
            faces.append({"primitive": p, "triangles": members, "boundary": ring(points, indices, members)})
    if skipped:
        warn(f"{skipped} 个超过 16 边的面按实际三角形保存。")
    return faces, seams


class PolygonSession:
    def __init__(self, path, original, offset):
        self.marker = "feathrise_session_" + uuid.uuid4().hex
        self.imported = {}
        self.pending = {}
        self.recipes = {}
        self.nodes = {}
        self.states = {}
        self.clips = None
        self.material_recipes = {}
        self.exported = {}
        self.error = None
        self.used = False
        roots = [node.get("extras") or {} for node in original.get("nodes", ())
                 if "feathrise_scene_id" in (node.get("extras") or {})]
        if len(roots) != 1 or GEOMETRY not in roots[0]:
            return
        if roots[0][GEOMETRY] != scene_hash(original, read_binary(path, offset)):
            warn("原场景的内置配方已失效，仅采用实际输出的模型。")
            return
        for node in original.get("nodes", ()):
            extras = node.get("extras") or {}
            recipe, index = extras.get(RECIPE), node.get("mesh")
            if not recipe or index is None or extras.get(BINDING) != index:
                continue
            primitives = original["meshes"][index]["primitives"]
            if len(primitives) != 1 or "material" not in primitives[0]:
                continue
            self.recipes[index] = recipe
            self.nodes[extras["feathrise_id"]] = (index, surface(original["materials"][primitives[0]["material"]]))

    @contextmanager
    def active(self, operation):
        # 官方 glTF 提供的扩展入口只在当前同步调用期间生效。不会安装插件、保存偏好或替换运算器。
        import io_scene_gltf2
        key = f"glTF2{operation}UserExtension"
        if hasattr(io_scene_gltf2, key):
            raise RuntimeError("Blender glTF 会话扩展入口已占用。")
        self.error = None
        self.used = False
        self.exported.clear()
        setattr(io_scene_gltf2, key, lambda: self)
        try:
            yield
            if self.error is not None:
                raise RuntimeError(f"多边面导出失败，原 GLB 已保留。{self.error}") from self.error
        finally:
            delattr(io_scene_gltf2, key)
            self.imported.clear()
            self.pending.clear()

    def gather_import_mesh_before_hook(self, source, gltf):
        if not self.imported:
            self.imported = {id(mesh): i for i, mesh in enumerate(gltf.data.meshes)}
        if isinstance(source.extras, dict) and (KEY in source.extras or SEAMS in source.extras):
            # 禁止把旧映射留在 Blender 自定义属性中。每次实际出件后重新计算。
            self.pending[id(source)] = source.extras.pop(KEY, None), source.extras.pop(SEAMS, None)

    def gather_import_mesh_after_hook(self, source, mesh, gltf):
        self.used = True
        try:
            number = self.imported[id(source)]
            payload, marks = self.pending.get(id(source), (None, None))
            if number not in self.recipes and payload is None and marks is None:
                return
            parts = []
            allow_weld = True
            for prim in source.primitives:
                if prim.mode not in (None, 4):
                    raise ValueError("含非三角形图元")
                points = BinaryData.decode_accessor(gltf, prim.attributes["POSITION"])
                indices = (BinaryData.decode_accessor(gltf, prim.indices).ravel()
                           if prim.indices is not None else np.arange(len(points)))
                parts.append((points, indices))
                if prim.targets or any(k.startswith(("JOINTS_", "WEIGHTS_", "_")) for k in prim.attributes):
                    allow_weld = False
            digest = mesh_hash(parts)
            seams, faces = set(), []
            if marks is not None:
                try:
                    seams = read_seams(marks, parts, digest)
                except (KeyError, TypeError, ValueError) as error:
                    warn(f"{mesh.name} 忽略无效 UV 接缝。{error}")
            if isinstance(payload, dict) and payload.get("version") == 1 and payload.get("hash") == digest:
                faces = payload["faces"]
            elif payload is None and number in self.recipes:
                faces = recipe_faces(self.recipes[number], parts[0])
            elif payload is not None:
                warn(f"{mesh.name} 拓扑版本或几何摘要不符，保留实际三角形。")
            restore_faces(mesh, parts, faces, allow_weld and bool(faces), seams)
            if number in self.recipes and (faces or payload is None):
                self.states[number] = state(mesh)
        except Exception as error:
            warn(f"{mesh.name} 无法验证多边面，保留实际三角形。{error}")

    def gather_import_material_after_hook(self, source, vertex_color, material, gltf):
        # 官方导入把含 null 插口的 JSON 图退化成 Python 字符串。只保留原结构，拒绝解析字符串。
        graph = source.extras.get(MATERIAL_NODES) if isinstance(source.extras, dict) else None
        if isinstance(graph, dict):
            if MATERIAL_NODES in material:
                del material[MATERIAL_NODES]
            state = shader_state(material)
            if state:
                self.material_recipes[material.session_uid] = state, graph

    def gather_material_hook(self, output, material, settings):
        # 这里拿到的通常是依赖图的求值副本，副本的 session_uid 为零。
        material = material.original
        entry = self.material_recipes.get(material.session_uid)
        if entry and entry[0] == shader_state(material):
            output.extras = output.extras or {}
            output.extras[MATERIAL_NODES] = entry[1]

    def gather_import_scene_after_animation_hook(self, source, scene, gltf):
        if gltf.data.animations and gltf.data.skins:
            self.clips = RigClips(scene, gltf)

    def gather_gltf_hook(self, active, scenes, animations, settings):
        if self.clips:
            try:
                self.clips.restore(animations)
            except Exception as error:
                self.error = error

    def gather_mesh_hook(self, output, mesh, skinned, groups, modifiers, materials, settings):
        self.used = True
        try:
            if not isinstance(mesh, bpy.types.Mesh):
                return
            counts = np.empty(len(mesh.polygons), dtype=np.int32)
            mesh.polygons.foreach_get("loop_total", counts)
            morphs = any(part.targets for part in output.primitives)
            seams = np.empty(len(mesh.edges), dtype=np.bool_)
            mesh.edges.foreach_get("use_seam", seams)
            geometry = frame(mesh, skinned, settings, morphs, seams) if np.any(counts > 3) or np.any(seams) else None
            if geometry is not None or self.states:
                index = len(self.exported)
                output.extras = output.extras or {}
                output.extras[self.marker] = index
                self.exported[index] = (geometry, state(mesh) if self.states else None)
        except Exception as error:
            # 官方扩展框架会记录并吞掉钩子异常，必须在候选发布前另行检查。
            self.error = error

    def finish(self, path, document, offset):
        if document.get("meshes") and not self.used:
            raise RuntimeError("Blender 官方导出器未执行网格钩子，保留原文件。")
        binary = read_binary(path, offset)
        states = {}
        changed = False
        meshes = document.get("meshes", ())
        for index, mesh in enumerate(meshes):
            extras = mesh.get("extras") or {}
            for key in (KEY, SEAMS):
                if key in extras:
                    del extras[key]
                    changed = True
            if self.marker not in extras:
                continue
            changed = True
            snapshot, states[index] = self.exported[extras.pop(self.marker)]
            if snapshot is not None:
                try:
                    parts = triangles(document, binary, mesh)
                    faces, seams = export_faces(snapshot, parts)
                except Exception as error:
                    raise RuntimeError(f"无法核对网格 {index} 的多边面，原 GLB 已保留。{error}") from error
                header = {"version": 1, "hash": mesh_hash(parts)}
                if faces:
                    extras[KEY] = {**header, "faces": faces}
                if seams:
                    extras[SEAMS] = {**header, "edges": seams}
            if not extras:
                mesh.pop("extras", None)
        self.exported.clear()
        for node in document.get("nodes", ()):
            extras = node.get("extras") or {}
            if RECIPE not in extras and BINDING not in extras:
                continue
            changed = True
            # 只给相同对象、相同网格状态和材质重新绑定原配方，任何变化均保留最新标准图元。
            old = self.nodes.get(extras.get("feathrise_id"))
            mesh = node.get("mesh")
            recipe = extras.pop(RECIPE, None)
            extras.pop(BINDING, None)
            if (not old or old[0] not in self.states or mesh not in states
                    or recipe != self.recipes[old[0]] or states[mesh] != self.states[old[0]]):
                continue
            parts = meshes[mesh]["primitives"]
            if (len(parts) != 1 or "material" not in parts[0] or parts[0].get("targets")
                    or set(parts[0]["attributes"]) - {"POSITION", "NORMAL"}):
                continue
            material = surface(document["materials"][parts[0]["material"]])
            if material and old[1] and np.allclose(old[1], material, atol=1e-7, rtol=1e-6):
                extras[RECIPE], extras[BINDING] = recipe, mesh
        for node in document.get("nodes", ()):
            extras = node.get("extras") or {}
            if "feathrise_scene_id" in extras and GEOMETRY in extras:
                extras[GEOMETRY] = scene_hash(document, binary)
                changed = True
        return changed
