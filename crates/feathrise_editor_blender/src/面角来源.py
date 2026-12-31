# Blender 作者网格的点、边、面和面角来源。由作者网格往返.py 加载，依赖 bpy 与 NumPy。
# 来源只写在会话网格的隐藏属性里。以原始面角为基底，让 Blender 对细分点同步插值。
import numpy as np


def attribute(mesh, key, domain, array):
    vector = array.ndim == 2
    attr = mesh.attributes.new(key, "FLOAT_VECTOR" if vector else "INT", domain)
    if attr.name != key:
        raise ValueError(f"{mesh.name} 会话标记冲突")
    attr.data.foreach_set("vector" if vector else "value", np.ascontiguousarray(array).ravel())


def values(mesh, key, domain, vector=False):
    attr = mesh.attributes.get(key)
    if not attr or attr.domain != domain or attr.data_type != ("FLOAT_VECTOR" if vector else "INT"):
        raise ValueError(f"{mesh.name} 的{domain}来源丢失，不能重建网格")
    array = np.empty(len(attr.data) * (3 if vector else 1), dtype=np.float32 if vector else np.int32)
    attr.data.foreach_get("vector" if vector else "value", array)
    return array.reshape(-1, 3) if vector else array


def identity(mesh, key, domain, count):
    attribute(mesh, key, domain, np.arange(1, count + 1, dtype=np.int32))


def mark_corners(mesh, prefix):
    # 焊接与恢复多边面会改变 Blender 的面序。先留下未经重排的三角角号。
    identity(mesh, prefix + "src", "CORNER", len(mesh.loops))


def uv_array(layer):
    data = np.empty(2 * len(layer.data), dtype=np.float32)
    layer.data.foreach_get("uv", data)
    return data.reshape(-1, 2)


def custom_normals(mesh, column):
    # 存储值相对面角空间编码。只移点也会改变求值方向，不能据此覆盖原 GLB 法线。
    attr = mesh.attributes.get("custom_normal")
    if attr is None and not mesh.has_custom_normals:
        return None
    if attr is None or attr.domain != "CORNER" or attr.data_type != "INT16_2D":
        raise ValueError("自定义法线格式无法核验，请在 Feathrise 中编辑")
    return column(attr.data, "value", 2, np.int16).reshape(-1, 2)


def inherited_attributes(mesh, column, vertices):
    # 颜色和形态偏移由原生建模事务插值。逐角核实 Blender 看到的结果，不把额外的调色或雕刻吞掉。
    data = {}
    for attr in mesh.color_attributes:
        rgba = column(attr.data, "color", 4, np.float32).reshape(-1, 4)
        data[("顶点颜色", attr.name, attr.data_type, attr.domain)] = rgba[vertices] if attr.domain == "POINT" else rgba
    if mesh.shape_keys:
        reference = column(mesh.vertices, "co", 3, np.float32).reshape(-1, 3)
        for key in mesh.shape_keys.key_blocks:
            values = column(key.data, "co", 3, np.float32).reshape(-1, 3)
            data[("形态键", key.name, key.value, key.relative_key.name)] = (values - reference)[vertices]
    return data


def split_quad(mesh, face):
    # 单边插点后四边面可能有三个点共线。只改对角线，保留四个角及绕序，避免发布零面积三角。
    ids = list(face.loop_indices)
    for _ in range(2):
        a, b, c, d = [mesh.vertices[mesh.loops[i].vertex_index].co for i in ids]
        if (b-a).cross(c-a).dot(face.normal) > 0 and (c-a).cross(d-a).dot(face.normal) > 0:
            return [ids[i] for i in (0, 1, 2, 0, 2, 3)]
        ids = ids[1:] + ids[:1]
    raise ValueError(f"面 {face.index} 不能在保留边界的同时避免退化三角")


class SurfaceMap:
    def __init__(self, mesh, prefix, parts, faces, raw_uv, column, points):
        self.prefix = prefix
        self.parts = parts
        self.uv = raw_uv
        self.old_uv = [(layer.name, uv_array(layer)) for layer in mesh.uv_layers]
        self.original_faces = [[] for _ in parts]
        self.start = np.cumsum([0] + [len(indices) for _, indices in parts])
        corners = values(mesh, prefix + "src", "CORNER") - 1
        if (min(corners, default=-1) < 0 or max(corners) >= self.start[-1]
                or len(np.unique(corners)) != len(corners)):
            raise ValueError("无法验证原始面角身份")
        self.tri_loops = np.full(self.start[-1], -1, dtype=np.int32)
        self.tri_loops[corners] = np.arange(len(corners))
        for face in faces:
            p = face["primitive"]
            members, border = face["triangles"], face["boundary"]
            self.original_faces[p].append((members, border))
            coords, indices = parts[p]
            # 对角线被合并后，内侧角沿用该面同一边界点的面角。只在已经核验的面内查找。
            target = {tuple(coords[indices[i]]): self.tri_loops[self.start[p] + i] for i in border}
            for tri in members:
                for i in range(tri * 3, tri * 3 + 3):
                    self.tri_loops[self.start[p] + i] = target[tuple(coords[indices[i]])]
        if np.any(self.tri_loops < 0):
            raise ValueError("编辑面未覆盖全部原始三角")
        ids = column(mesh.loops, "vertex_index", 1, np.int32)
        self.attributes = inherited_attributes(mesh, column, ids)
        self.custom = custom_normals(mesh, column)
        self.normals = column(mesh.corner_normals, "vector", 3, np.float32).reshape(-1, 3)
        self.mapping = []
        for p, (coords, indices) in enumerate(parts):
            rows, first, inverse = np.unique(indices, return_index=True, return_inverse=True)
            vertices = ids[self.tri_loops[self.start[p]:self.start[p+1]]]
            if not (np.array_equal(vertices[first][inverse.ravel()], vertices)
                    and np.array_equal(points[vertices[first]], coords[rows])):
                raise ValueError("导入点和原始面角不能对应")
            self.mapping.append((rows, vertices[first]))
        self.rows = np.concatenate([indices for _, indices in parts])[corners]
        self.origins = np.searchsorted(self.start[1:], corners, side="right")
        self.starts = column(mesh.polygons, "loop_start", 1, np.int32)
        self.counts = np.diff(np.append(self.starts, len(mesh.loops)))
        self.materials = column(mesh.polygons, "material_index", 1, np.int32)
        self.smooth = column(mesh.polygons, "use_smooth", 1, np.bool_)
        self.sharp = column(mesh.edges, "use_edge_sharp", 1, np.bool_)
        self.identity = {"POINT": len(points), "EDGE": len(mesh.edges), "FACE": len(mesh.polygons),
                         "CORNER": len(mesh.loops)}
        for domain, count in self.identity.items():
            identity(mesh, prefix + domain, domain, count)
        # 一个来源面内每个角分配不同的基向量。细分后可读出每个新角继承各原始角的比例。
        # 另附原面的两个编号分量，避免边界连接后把另一面相同的局部角号误认为本面的角。
        self.layers = (int(self.counts.max()) + 4) // 3
        local = np.arange(len(corners)) - np.repeat(self.starts, self.counts)
        fid = np.repeat(np.arange(1, len(self.starts) + 1), self.counts)
        for i in range(self.layers):
            vec = (local[:, None] == np.arange(i*3, i*3+3)).astype(np.float32)
            if i == self.layers - 1:
                vec[:, 1], vec[:, 2] = fid >> 16, fid & 65535
            attribute(mesh, prefix + str(i), "CORNER", vec)

    def check_identity(self, mesh, topology):
        for domain, count in self.identity.items():
            ids = values(mesh, self.prefix + domain, domain)
            if not topology and not np.array_equal(ids, np.arange(1, count + 1)):
                raise ValueError(f"{mesh.name} 的{domain}身份改变，无法沿用原顶点编号")
            if np.any((ids < 0) | (ids > count)):
                raise ValueError(f"{mesh.name} 的{domain}身份越界")

    def check_uv(self, mesh):
        if len(mesh.uv_layers) < len(self.old_uv) or any(
                mesh.uv_layers[i].name != name for i, (name, _) in enumerate(self.old_uv)):
            raise ValueError("原 UV 层缺少或顺序改变，不能确认贴图关联")

    def edits(self, mesh, changed, column):
        # 仅把明确改变的面角送往标准通道；同一多边面的两半可有各自的原法线。
        channels = {}
        if changed & {"自定义法线", "平滑或锐边"}:
            now = column(mesh.corner_normals, "vector", 3, np.float32).reshape(-1, 3)
            raw = custom_normals(mesh, column)
            dirty = np.zeros(len(now), dtype=bool)
            if "自定义法线" in changed:
                dirty[:] = True if raw is None or self.custom is None else np.any(raw != self.custom, axis=1)
            if "平滑或锐边" in changed:
                dirty |= np.any(now != self.normals, axis=1)
            directions = now[:, [0, 2, 1]]
            directions[:, 2] *= -1
            if not np.all(np.isfinite(directions)) or np.any(np.linalg.norm(directions, axis=1) == 0):
                raise ValueError("检测到无效面角法线，不能回传")
            channels["NORMAL"] = dirty, directions
        if "顶点颜色" in changed:
            ids = column(mesh.loops, "vertex_index", 1, np.int32)
            old = [k for k in self.attributes if k[0] == "顶点颜色"]
            current = inherited_attributes(mesh, column, ids)
            layers = [k for k in current if k[0] == "顶点颜色"]
            if layers[:len(old)] != old:
                raise ValueError("原顶点色层已删除、更名或换序，无法确定颜色通道")
            for i, key in enumerate(layers):
                rgba = current[key]
                if not np.all((0 <= rgba) & (rgba <= 1)):
                    raise ValueError("顶点色超出标准颜色范围，不能无损回传")
                dirty = np.any(rgba != self.attributes[key], axis=1) if key in self.attributes else np.ones(len(ids), bool)
                if np.any(dirty):
                    channels[f"COLOR_{i}"] = dirty, rgba
        return channels

    def rebuild(self, mesh, points, topology, column):
        self.check_uv(mesh)
        if not mesh.polygons:
            raise ValueError("无法移除作者网格的全部表面")
        uv = [uv_array(layer) for layer in mesh.uv_layers]
        vertices = column(mesh.loops, "vertex_index", 1, np.int32)
        edges = column(mesh.loops, "edge_index", 1, np.int32)
        seams = column(mesh.edges, "use_seam", 1, np.bool_)
        starts = column(mesh.polygons, "loop_start", 1, np.int32)
        ends = np.append(starts[1:], len(edges))
        following = np.arange(len(edges)) + 1
        following[ends - 1] = starts
        if topology:
            if len(np.unique(vertices)) != len(points) or len(np.unique(edges)) != len(mesh.edges):
                raise ValueError("GLB 三角面无法保留本次操作产生的孤立点或边")
            geometry = self.new_faces(mesh, column, inherited_attributes(mesh, column, vertices))
        else:
            # 仅修改 UV 或接缝时保持原三角化，避免把 Blender 的另一种对角线选择写回原件。
            geometry = []
            for p, (coords, indices) in enumerate(self.parts):
                loops = self.tri_loops[self.start[p]:self.start[p+1]]
                geometry.append((loops, self.original_faces[p], None))
        result = []
        for p, (loops, faces, sources) in enumerate(geometry):
            if not len(loops):
                raise ValueError(f"图元 {p} 的全部三角被删除，需先确认相关材质与动画的归属")
            # 只有真实边界能标缝。三角化产生的对角线即使起点相同，也不能继承该起点的接缝。
            loops = np.asarray(loops, dtype=np.int32)
            next_loop = np.roll(loops.reshape(-1, 3), -1, axis=1).ravel()
            marked = np.flatnonzero((following[loops] == next_loop) & seams[edges[loops]])
            result.append(self.part(p, points, vertices, loops, faces, sources, uv, marked, topology))
        return {"parts": result}

    def new_faces(self, mesh, column, actual):
        if self.attributes.keys() != actual.keys():
            raise ValueError("颜色层或形态键来源改变，无法迁移属性")
        mesh.calc_loop_triangles()
        triangles = [[] for _ in self.parts]
        faces = [[] for _ in self.parts]
        sources = [{} for _ in self.parts]
        parent_ids = values(mesh, self.prefix + "FACE", "FACE") - 1
        weights = np.column_stack([values(mesh, self.prefix + str(i), "CORNER", True)
                                   for i in range(self.layers)])
        marks = values(mesh, self.prefix + "EDGE", "EDGE")
        sharp = column(mesh.edges, "use_edge_sharp", 1, np.bool_)
        inherited = marks != 0
        if np.any(sharp[~inherited]) or not np.array_equal(sharp[inherited], self.sharp[marks[inherited]-1]):
            raise ValueError("拓扑编辑同时改变了锐边，无法确认法线来源")
        by_face = [[] for _ in mesh.polygons]
        degenerate = set()
        for tri in mesh.loop_triangles:
            by_face[tri.polygon_index].extend(tri.loops)
            if tri.area == 0:
                degenerate.add(tri.polygon_index)
        for face, loops, parent in zip(mesh.polygons, by_face, parent_ids):
            if parent < 0:
                raise ValueError(f"面 {face.index} 缺少来源，无法推断属性")
            if face.material_index != self.materials[parent] or face.use_smooth != self.smooth[parent]:
                raise ValueError("新面材质或平滑状态与来源不一致")
            if len(loops) != (face.loop_total - 2) * 3 or face.loop_total > 16:
                raise ValueError(f"面 {face.index} 无法完整存入编辑面格式")
            if face.index in degenerate:
                if face.loop_total != 4:
                    raise ValueError(f"面 {face.index} 包含退化三角，请调整后重试")
                loops = split_quad(mesh, face)
            start, count = self.starts[parent], self.counts[parent]
            p = int(self.origins[start])
            for corner in face.loop_indices:
                vec = weights[corner]
                blend = vec[:count]
                # 只允许同一来源面内的插值。新建无来源的角和跨面的不确定混合不能靠坐标猜测。
                provenance = ((parent+1) >> 16, (parent+1) & 65535)
                if (not np.allclose(vec[-2:], provenance, rtol=0, atol=0.01)
                        or not np.isfinite(vec).all() or np.any(vec[count:-2] != 0)
                        or blend.min() < 0 or abs(float(blend.sum())-1) > 0.00001):
                    raise ValueError(f"面 {face.index} 的新角来源不完整，无法迁移属性")
                total = sum(map(float, blend))
                for key, data in self.attributes.items():
                    expected = blend @ data[start:start+count] / total
                    if not np.allclose(expected, actual[key][corner], atol=1e-6, rtol=1e-6):
                        raise ValueError(f"面 {face.index} 的{key[0]} {key[1]} 与来源插值不符")
                sources[p][corner] = tuple(sorted((int(self.rows[start+j]), float(w)/total)
                                                  for j, w in enumerate(blend) if w))
            offset = len(triangles[p])
            if face.loop_total > 3:
                corners = {index: offset+j for j, index in enumerate(loops)}
                faces[p].append((list(range(offset//3, (offset+len(loops))//3)),
                                 [corners[i] for i in face.loop_indices]))
            triangles[p].extend(loops)
        return list(zip(triangles, faces, sources))

    def part(self, p, points, vertices, loops, faces, sources, uv, marked, topology):
        # 同一点的两侧可以有不同 UV。只拆需要分离的行，不把重合但权重不同的原始行合并。
        original_uv = self.uv[p]
        count = len(self.parts[p][0])
        if len(uv) < len(original_uv):
            raise ValueError(f"图元 {p} 缺少原始 UV 层")
        order, index = {}, []
        for offset, loop in enumerate(loops):
            # 四边面的两半可能为对角线端点各写一行。即使在 Blender 对应相同角也须分别继承。
            src = sources[loop] if topology else ((int(self.parts[p][1][offset]), 1.0),)
            vertex = int(vertices[loop])
            tex = []
            for i, values_now in enumerate(uv):
                u, v = values_now[loop]
                if len(src) == 1 and i < len(original_uv):
                    # 官方导入翻转 V 可能有舍入。即使删了邻面，未编辑的角仍直接保留原 f32。
                    old_u, old_v = original_uv[i][src[0][0]]
                    expected = (old_u, np.float32(1.0-float(old_v))) if topology else self.old_uv[i][1][loop]
                    if u == expected[0] and v == expected[1]:
                        tex.append((float(old_u), float(old_v)))
                        continue
                tex.append((float(u), 1.0-float(v)))
            key = (src, vertex, tuple(tex))
            index.append(order.setdefault(key, len(order)))
        # 保持老行的相对顺序；多出来的 UV 拆行需拥有独立的顶点号。
        sorted_rows = sorted(order, key=lambda k: k[0][0][0] if len(k[0]) == 1 else count)
        if not topology and len({src[0][0] for src, _, _ in sorted_rows}) != count:
            raise ValueError("原始图元含未使用的顶点，不能丢弃其属性")
        remap = [None] * len(order)
        for i, key in enumerate(sorted_rows):
            remap[order[key]] = i
        ids = [vertex for _, vertex, _ in sorted_rows]
        return {"primitive": p, "positions": points[ids].tolist(), "blender_ids": ids,
                "sources": [source for source, _, _ in sorted_rows],
                "uv": [[tex[i] for _, _, tex in sorted_rows] for i in range(len(uv))],
                "indices": [remap[i] for i in index], "faces": faces, "seams": marked.tolist()}
