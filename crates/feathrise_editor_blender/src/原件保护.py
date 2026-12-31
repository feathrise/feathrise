"""Blender 4.5/5.1 会话内部模块。由多边面往返载入，先识别真实编辑，再在原 GLB 上合并。"""

from collections import Counter, defaultdict
from copy import deepcopy
import json
import shutil
import tempfile

import bpy
import numpy as np


def transform(obj, fields, driven):
    # 拖动播放头会改变求值姿态。只忽略实际值与当前动作逐分量完全吻合的驱动通道。
    active = {"QUATERNION": "rotation_quaternion", "AXIS_ANGLE": "rotation_axis_angle"}.get(
        obj.rotation_mode, "rotation_euler")
    values = {path: list(getattr(obj, path)) for path in ("location", active, "scale")}
    data = obj.animation_data
    if data:
        fields["活动动作"] = (data.action and data.action.session_uid, data.action_slot_handle,
                          data.action_influence, data.action_blend_type, data.use_nla, len(data.drivers))
        for (path, i), value in driven(obj).get(None, {}).items():
            channel = values.get(path)
            if channel and 0 <= i < len(channel) and channel[i] == value:
                channel[i] = None
    fields["translation"] = values["location"]
    fields["rotation"] = obj.rotation_mode, values[active]
    fields["scale"] = values["scale"]
    fields["父级逆矩阵或增量变换"] = (tuple(map(tuple, obj.matrix_parent_inverse)), tuple(obj.delta_location),
                             tuple(obj.delta_rotation_quaternion), tuple(obj.delta_rotation_euler), tuple(obj.delta_scale))


TRS = {"translation", "rotation", "scale"}
NODE_FIELDS = TRS | {"名称", "feathrise_collision"}


# 启动器用本机 Bevy 的精确 f32 通道表补全。直接用源码跑脚本时仍能识别两个端点。
SRGB = {0.0: 0, 1.0: 255}


def pbr_fields(material, shader_state):
    fields = {"name": material.name, "doubleSided": not material.use_backface_culling}
    fields["其他着色"] = (shader_state(material, exclude_pbr=True), material.surface_render_method)
    if material.node_tree:
        nodes = [n for n in material.node_tree.nodes if n.type == "BSDF_PRINCIPLED"]
        if len(nodes) == 1:
            inputs = nodes[0].inputs
            fields.update(baseColorFactor=tuple(inputs["Base Color"].default_value),
                          roughnessFactor=inputs["Roughness"].default_value, metallicFactor=inputs["Metallic"].default_value)
    return fields


class Original:
    skeleton = weights = None  # 与原生作者网格共用对象、曲线、材质和权重检查。

    def __init__(self, path, offset, document, metadata, author, state, shader_state, skinned):
        self.path, self.offset, self.document = path, offset, document
        self.guard, self.animation = author["guard"], author["animation_guard"]
        self.driven = author["AuthorSkeleton"].driven
        self.state, self.shader_state, self.marker = state, shader_state, metadata.marker
        self.backup = None
        self.materials = {}
        # 骨架文件由骨架动作和作者网格事务处理。普通场景还需要跟踪无 extras 的空槽和场景外节点。
        # 编辑器写出的独立静态模型也可能有共享网格、未使用材质和作者属性。
        # 空文档和内置种子仍走建模流程，允许首次创建对象。
        managed = (metadata.origins or metadata.root or metadata.asset or metadata.materials
                   or document.get("asset", {}).get("generator") == "Feathrise")
        self.static_model = bool(managed and not (metadata.scene_id or document.get("animations") or document.get("skins"))
                                 and any("mesh" in n for n in document.get("nodes", ())))
        # 官方导入会把不同场景和脱离层级的对象放入一个 Blender 场景。即使另存，也只能在
        # 原图上重放明确的修改。这里仅选择保护路径，完整的图与动画引用由 SDK 核对。
        scenes, nodes = document.get("scenes", ()), document.get("nodes", ())
        # 有 skins 表却没有蒙皮网格时，原生蒙皮事务不会接管，仍须由普通回写保留骨架。
        self.keep_graph = bool(metadata.scene_fields or (document.get("skins") and not skinned)) or (
            bool(nodes) and (len(scenes) != 1 or len(scenes[0].get("nodes", ()))
                             + sum(len(n.get("children", ())) for n in nodes) != len(nodes)))
        self.protected = self.static_model or not skinned and bool(
            self.keep_graph or metadata.scene_id or document.get("animations"))
        self.direct_export = False
        self.managed_skin = bool(skinned and (managed or self.keep_graph))
        self.origins = author["MeshOrigins"](self.marker) if self.protected else None
        if self.protected:
            metadata.origins.update(range(len(document.get("nodes", ()))))

    def freeze_source(self):
        # 同一 Blender 窗口可连续保存、撤销到初始状态。只在第一次真正替换原件前保留临时副本。
        if self.backup is None:
            stream = tempfile.TemporaryFile()
            with self.path.open("rb") as source:
                shutil.copyfileobj(source, stream)
            stream.flush()
            self.backup = stream

    def restore(self, candidate):
        if self.backup:
            self.backup.seek(0)
            with candidate.open("wb") as output:
                shutil.copyfileobj(self.backup, output)
        else:
            shutil.copyfile(self.path, candidate)

    def snapshot(self):
        objects = {}
        for obj in bpy.context.scene.objects:
            fields = self.guard(obj, self)
            fields["名称"] = obj.name
            fields["身份"] = obj.get(self.marker)
            fields["集合"] = tuple(sorted(c.session_uid for c in obj.users_collection))
            transform(obj, fields, self.driven)
            if obj.type == "MESH":
                fields["表面"] = self.state(obj.data)
            elif obj.type == "LIGHT":
                light = obj.data
                fields["灯光"] = (light.name, light.type, tuple(light.color), light.energy, light.cutoff_distance,
                                getattr(light, "spot_size", None), getattr(light, "spot_blend", None))
            elif obj.type == "CAMERA":
                camera = obj.data
                fields["相机"] = (camera.name, camera.type, camera.lens, camera.ortho_scale,
                                camera.clip_start, camera.clip_end, camera.sensor_width, camera.sensor_height)
            elif obj.type == "ARMATURE":
                fields["骨架"] = tuple((b.name, b.parent and b.parent.name, tuple(map(tuple, b.matrix_local)),
                                    b.length, b.use_deform, tuple(map(tuple, obj.pose.bones[b.name].matrix_basis)))
                                   for b in obj.data.bones)
            objects[obj.session_uid] = fields
        render = bpy.context.scene.render
        return objects, (self.animation(None), render.fps, render.fps_base)

    def freeze(self):
        self.objects, self.actions = self.snapshot()
        self.pbr = {m.session_uid: pbr_fields(m, self.shader_state) for m in bpy.data.materials if m.session_uid in self.materials}

    def changes(self, save_as=False):
        # 比较保存前的 Blender 数据。导出器会切帧、烘焙曲线及重剖面，出件差异本身不能证明作者动过它。
        self.direct_export = save_as and not self.keep_graph and (self.static_model or self.managed_skin)
        objects, actions = self.snapshot()
        if objects == self.objects and actions == self.actions:
            return {}
        # 独立静态模型显式换名另存可生成新模型，原件的节点图与作者数据仍受原地保护。
        if not self.protected or self.direct_export:
            return None
        if objects.keys() != self.objects.keys():
            raise ValueError("场景对象数量或身份已改变，无法确认原场景的挂载关系，请在 Feathrise 中增删对象")
        if actions != self.actions:
            raise ValueError("动作曲线已编辑，无法无损保留原始关键帧和插值，请在 Feathrise 中编辑动画")
        edits = {}
        self.material_edits = {}
        self.changed_slots = defaultdict(set)
        for uid, now in objects.items():
            old = self.objects[uid]
            changed = {k for k in old.keys() | now.keys() if old.get(k) != now.get(k)}
            if not changed:
                continue
            if old["身份"] is None or "身份" in changed:
                raise ValueError(f"{old['名称']} 的节点身份不明确，无法安全回传")
            # 镜像有多种等价的分解。导出器会把单轴负缩放改写成三轴负缩放和半圈旋转，
            # 也会把双轴负缩放改写成纯旋转。不能把新缩放和旧旋转拼到同一节点。
            if changed & {"rotation", "scale"}:
                source = self.document["nodes"][int(old["身份"])]
                if any(v is not None and v < 0 for row in (source, old, now) for v in row.get("scale", ())):
                    changed.update(("rotation", "scale"))
            if "编辑器属性" in changed:
                before, after = old["编辑器属性"], now["编辑器属性"]
                key = "feathrise_collision"
                if (before.keys() == after.keys() and key in before and after[key] in (0, 1)
                        and before | {key: after[key]} == after):
                    changed.remove("编辑器属性")
                    changed.add(key)
            forbidden = changed - NODE_FIELDS - {"表面", "拓扑", "UV 坐标", "UV 接缝", "顶点颜色",
                                                  "面材质槽", "平滑或锐边", "自定义法线", "材质"}
            if forbidden:
                raise ValueError(f"{old['名称']} 的{sorted(forbidden)[0]}已改变，不能无损合并，请撤销或在 Feathrise 中编辑")
            if "材质" in changed:
                if len(old["材质"]) != len(now["材质"]):
                    raise ValueError("材质槽数量改变，无法核对原槽")
                for a, b in zip(old["材质"], now["材质"], strict=True):
                    if a == b:
                        continue
                    if not a or not b or a[0] != b[0] or a[0] not in self.pbr:
                        raise ValueError("材质槽的来源或顺序不明确，请在 Feathrise 中替换材质")
                    before = self.pbr[a[0]]
                    after = pbr_fields(bpy.data.materials[b[1]], self.shader_state)
                    fields = {k: v for k, v in after.items() if v != before.get(k)}
                    if (not fields or "其他着色" in fields or before.keys() != after.keys()
                            or a[2:5] != b[2:5] or before["其他着色"][0] is None):
                        raise ValueError(f"{b[1]} 含无法完整回传的着色修改，请撤销或在 Feathrise 中编辑")
                    slot = self.materials[a[0]]
                    self.changed_slots[int(old["身份"])].add(slot)
                    if self.material_edits.setdefault(slot, fields) != fields:
                        raise ValueError("同一来源材质出现不同编辑结果，无法安全合并")
            edits[int(old["身份"])] = changed
        return edits

    def merge(self, candidate, data, offset, edits, session, read_binary, scene_hash, mesh_hash):
        # 原节点编号、所有场景根、children、未挂载节点与动作访问器一律沿用源文件。
        # 即使 Blender 把孤立节点全部导入了当前集合，也没有权力凭此将它们加入默认场景。
        result = deepcopy(self.document)
        metadata = session.metadata
        has_mesh = any(fields - NODE_FIELDS for fields in edits.values())
        if has_mesh:
            geometry = MeshPatch(result, data, self.marker, self.material_edits, self.changed_slots)
        exported = read_binary(candidate, offset) if has_mesh else None
        self.restore(candidate)
        original = read_binary(candidate, self.offset) if has_mesh else None
        surfaces = {int(o[self.marker]): o for o in bpy.context.scene.objects
                    if o.type == "MESH" and self.marker in o}
        animated = {channel["target"].get("node") for clip in result.get("animations", ())
                    for channel in clip["channels"]}
        # 两个对象可以指向同一份 Blender 网格。只对同一来源、同一实际网格、同一材质绑定
        # 和同一批修改生成一次结果。其他实例（包括未挂载的节点）继续引用自己的原版本。
        groups = {i: (result["nodes"][i]["mesh"], surfaces[i].data.session_uid,
                      data["nodes"][metadata.mapping[i]]["mesh"], frozenset(self.changed_slots[i]),
                      frozenset(changed - NODE_FIELDS))
                  for i, changed in edits.items() if changed - NODE_FIELDS}
        owners = Counter(groups.values())
        merged = {}
        for i, changed in edits.items():
            target = result["nodes"][i]
            source = data["nodes"][metadata.mapping[i]]
            if "名称" in changed:
                target["name"] = source["name"]
                if i in metadata.placement_names and "feathrise_placement" in source["extras"]:
                    target["extras"]["feathrise_placement"] = source["extras"]["feathrise_placement"]
            if "feathrise_collision" in changed:
                target["extras"]["feathrise_collision"] = source["extras"]["feathrise_collision"]
            if TRS & changed:
                if i in animated or "matrix" in source or "matrix" in target:
                    raise ValueError(f"节点 {i} 受动画或矩阵影响，无法确认静态变换，请在 Feathrise 中编辑")
                for key in ("translation", "rotation", "scale"):
                    if key in changed:
                        if key in source:
                            target[key] = source[key]
                        else:
                            target.pop(key, None)
            mesh_edits = changed - NODE_FIELDS
            if mesh_edits:
                geometry.editing = self.changed_slots[i]
                obj = surfaces[i]
                group = groups[i]
                geometry.all_owners = owners[group] == geometry.mesh_refs[target["mesh"]]
                if group in merged:
                    target["mesh"] = merged[group]
                elif "拓扑" in changed:
                    origin = self.origins.surfaces.get(obj.data.session_uid)
                    if origin is None:
                        raise ValueError(f"{obj.name} 缺少原始面角来源")
                    origin.check_uv(obj.data)
                    geometry.topology(target, source)
                elif mesh_edits == {"材质"}:
                    geometry.shade(target)
                else:
                    origin, updated, channels = self.origins.rebuild(obj.data, mesh_edits)
                    geometry.surface(target, obj, origin, updated, channels, mesh_hash, original,
                                     mesh_edits, self.materials)
                merged[group] = target["mesh"]
                if i in session.converted:
                    fields = target["extras"]
                    fields["feathrise_builtin_source"] = fields.pop("feathrise_builtin")
                    del fields["feathrise_builtin_mesh"]
                elif "feathrise_builtin" in target.get("extras", {}):
                    if mesh_edits != {"材质"}:
                        raise ValueError(f"节点 {i} 的内置配方不能与已改网格同时生效")
                    old = self.document["meshes"][self.document["nodes"][i]["mesh"]]["primitives"][0]
                    geometry.update_recipe(target, self.document["materials"][old["material"]], metadata, i)
        if has_mesh and geometry.material_edits.keys() != geometry.materials.keys():
            raise ValueError("有已修改的材质未能写入网格，不能覆盖原文件")
        patch = geometry.extract(exported) if has_mesh else None
        binary = None
        if has_mesh:
            if geometry.replacements or patch:
                binary = bytearray(original)
                for start, payload in geometry.replacements.items():
                    if start < 0 or start + len(payload) > len(original):
                        raise ValueError("原网格通道越界，无法替换")
                    binary[start:start+len(payload)] = payload
                binary.extend(patch)
                result["buffers"][0]["byteLength"] = len(binary)
            for node in result["nodes"]:
                fields = node.get("extras", {})
                if "feathrise_scene_id" in fields and "feathrise_geometry_hash" in fields:
                    fields["feathrise_geometry_hash"] = scene_hash(result, binary or original)
        # 最终回读必须按原编号验证，不能拿 Blender 出件的编号检查。
        metadata.mapping = {i: i for i in metadata.origins}
        metadata.exported_clips = {i: i for i in metadata.clips}
        metadata.saved_placements = {i: saved for i, saved in metadata.saved_placements.items()
                                     if "名称" in edits.get(i, ())}
        return result, self.offset, binary


class MeshPatch:
    """使用原场景编号局部合并。共享网格和材质按需分离，保持无关引用不变。"""

    def __init__(self, result, exported, marker, material_edits, changed_slots):
        self.result, self.exported, self.marker = result, exported, marker
        self.material_edits = material_edits
        self.accessors, self.materials = {}, {}
        self.patch = bytearray()
        self.exported_materials = {}
        self.mesh_refs = Counter(n.get("mesh") for n in result.get("nodes", ()))
        self.simple = not any(result.get(k) for k in ("extensionsUsed", "extensionsRequired", "extensions"))
        # 共享材质的全部引用均参与同一编辑才可原位更新。未挂载节点、闲置网格和扩展仍受保护。
        self.replaceable = set(material_edits) if self.simple else set()
        if self.replaceable:
            owners = defaultdict(list)
            for i, node in enumerate(result["nodes"]):
                if "mesh" in node:
                    owners[node["mesh"]].append(i)
            for index, mesh in enumerate(result["meshes"]):
                for part in mesh["primitives"]:
                    slot = part.get("material")
                    if not owners[index] or any(slot not in changed_slots.get(i, ()) for i in owners[index]):
                        self.replaceable.discard(slot)
        self.all_owners = False
        self.private = None
        self.replacements = {}
        self.editing = set()
        for material in exported.get("materials", ()):
            old = material.get("extras", {}).get(marker)
            if old in material_edits and self.exported_materials.setdefault(old, material) != material:
                raise ValueError("同一来源材质导出为不同结果，不能安全合并")

    def private_accessors(self):
        # 只允许在候选副本中替换独占、紧密且不重叠的普通视图。计入孤立网格、
        # 形态、动画与图像，任意共享或特殊布局都继续采用追加，完全不清理历史数据。
        doc = self.result
        accs, views = doc.get("accessors", ()), doc.get("bufferViews", ())
        if not self.simple or any("sparse" in a or "extensions" in a for a in accs):
            return set()
        used = Counter()
        for mesh in doc.get("meshes", ()):
            for part in mesh["primitives"]:
                used.update(part["attributes"].values())
                used.update([part.get("indices")])
                for target in part.get("targets", ()):
                    used.update(target.values())
        for clip in doc.get("animations", ()):
            for sampler in clip["samplers"]:
                used.update((sampler["input"], sampler["output"]))
        refs = Counter(a.get("bufferView") for a in accs)
        refs.update(image.get("bufferView") for image in doc.get("images", ()))
        end = 0
        for view in sorted(views, key=lambda v: v.get("byteOffset", 0)):
            start = view.get("byteOffset", 0)
            if start < end or view["buffer"] != 0 or "extensions" in view:
                return set()
            end = start + view["byteLength"]
        return {i for i, acc in enumerate(accs) if used[i] == 1 and refs[acc.get("bufferView")] == 1
                and not acc.get("byteOffset") and "bufferView" in acc}

    def write(self, values, shape, base, reuse):
        # 与启动时的源字节始终分离。只有布局相同且身份唯一时才复用偏移和编号。
        if reuse and base is not None and base in self.private:
            acc = self.result["accessors"][base]
            view = self.result["bufferViews"][acc["bufferView"]]
            if (shape == acc["type"] and acc["count"] == len(values) and acc["componentType"] == 5126
                    and "byteStride" not in view and values.nbytes == view["byteLength"]):
                start = view.get("byteOffset", 0)
                self.replacements[start] = values.tobytes()
                for key, bound in (("min", values.min), ("max", values.max)):
                    if key in acc:
                        acc[key] = bound(axis=0).tolist()
                return base
        return self.append(values, shape, base)

    def append(self, values, shape, base=None):
        # 只追加新访问器。原网格可能被其他节点共享，原视图和动画字节不能就地改写。
        start = (self.result["buffers"][0]["byteLength"] + 3) & ~3
        views, accs = self.result["bufferViews"], self.result["accessors"]
        acc = deepcopy(accs[base]) if base is not None else {}
        if "sparse" in acc or "extensions" in acc:
            raise ValueError("无法安全拆分稀疏或扩展网格通道")
        acc.pop("byteOffset", None)
        if shape:
            acc.update(componentType=5125 if shape == "SCALAR" else 5126, type=shape)
            acc.pop("normalized", None)
            for key, bound in (("min", values.min), ("max", values.max)):
                if shape == "VEC3" or key in acc:
                    acc[key] = np.atleast_1d(bound(axis=0)).tolist()
        acc.update(bufferView=len(views), count=len(values))
        views.append({"buffer": 0, "byteOffset": start + len(self.patch), "byteLength": values.nbytes})
        self.patch.extend(values.tobytes())
        self.patch.extend(bytes(-len(self.patch) % 4))
        accs.append(acc)
        return len(accs) - 1

    def split_rows(self, index, rows, binary):
        acc = self.result["accessors"][index]
        view = self.result["bufferViews"][acc["bufferView"]]
        if view["buffer"] != 0 or "extensions" in view:
            raise ValueError("无法安全拆分外部或压缩属性")
        stride = {5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4}[acc["componentType"]]
        width = stride * {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}[acc["type"]]
        data = np.ndarray((acc["count"], width), np.uint8, binary, view.get("byteOffset", 0) + acc.get("byteOffset", 0),
                          (view.get("byteStride", width), 1))
        return self.append(data[rows], None, index)

    def surface(self, node, obj, origin, updated, channels, mesh_hash, binary, edits, material_ids):
        mesh = deepcopy(self.result["meshes"][node["mesh"]])
        if "extensions" in mesh or "weights" in mesh:
            raise ValueError("形态或扩展网格需要原生表面事务")
        # 形状变化、拆槽、共享或内置转普通网格时保留原记录；普通网格反复移点不必每次克隆。
        unique = (self.simple and self.all_owners
                  and "feathrise_builtin" not in node.get("extras", {}) and "面材质槽" not in edits)
        if unique and self.private is None:
            self.private = self.private_accessors()
        faces, seams, parts, output = [], [], [], []
        for part, data in zip(mesh["primitives"], updated, strict=True):
            if set(part) - {"attributes", "indices", "mode", "material", "extras"}:
                raise ValueError("形态或扩展图元需要原生表面事务")
            p = data["primitive"]
            previous, old_indices = origin.parts[p]
            loops = origin.tri_loops[origin.start[p]:origin.start[p+1]]
            indices = np.asarray(data["indices"], dtype="<u4")
            attrs = part["attributes"]
            # 按原三角角号应用显式法线、色层。只增色层时以作者数据直接写 COLOR_0，
            # 防止导出器因材质没有接线而插入白色通道、改变对角线或重新量化法线。
            overlays = {}
            for key, (dirty, values) in channels.items():
                mask = dirty[loops]
                if not np.any(mask):
                    continue
                value = values[loops]
                if not np.all(mask) and key in attrs:
                    old = self.attribute(attrs[key], binary)
                    if old.shape[1] == 3 and key.startswith("COLOR_"):
                        old = np.column_stack((old, np.ones(len(old), np.float32)))
                    value[~mask] = old[old_indices[~mask]]
                elif not np.all(mask) and key.startswith("COLOR_"):
                    value[~mask] = 1
                overlays[key] = value

            # 只按实际换槽的三角分组。组间不合并原图元，避免丢失各自的属性、编辑面、接缝。
            slots = {part.get("material"): np.arange(len(indices))}
            if "面材质槽" in edits:
                triangles = np.searchsorted(origin.starts, loops[::3], side="right") - 1
                slots = {}
                for tri, face in enumerate(triangles):
                    slot = obj.data.polygons[int(face)].material_index
                    material = part.get("material")
                    if slot != origin.materials[face]:
                        target = obj.material_slots[slot].material
                        if not target or target.session_uid not in material_ids:
                            raise ValueError("无法确认面所用材质的来源")
                        material = material_ids[target.session_uid]
                    slots.setdefault(material, []).extend(range(3*tri, 3*tri+3))
                if len(slots) > 1 and part.get("extras"):
                    raise ValueError("含附加字段的图元无法安全拆分材质槽")
            for material, selected in slots.items():
                corners = np.asarray(selected)
                dest = deepcopy(part)
                if material is not None:
                    dest["material"] = self.material(material)
                output.append(dest)
                # 同一原行仅在 UV、法线或颜色确实分叉时拆开。保留原行排序和未改通道的原始字节。
                ids = indices[corners]
                if overlays or len(slots) > 1:
                    keys = [ids[:, None]] + [v[corners].view("<u4") for v in overlays.values()]
                    _, first, inv = np.unique(np.column_stack(keys), axis=0, return_index=True, return_inverse=True)
                    pick = corners[first]
                    take = indices[pick]
                    remap = inv.ravel().astype("<u4")
                else:
                    take = np.arange(len(data["positions"]))
                    remap = indices
                rows = np.asarray([src[0][0] for src in data["sources"]])[take]
                same = np.array_equal(rows, np.arange(len(previous)))
                out = dest["attributes"]
                reuse = unique and same
                if not same:
                    for key, index in attrs.items():
                        if key != "POSITION" and not key.startswith("TEXCOORD_") and key not in overlays:
                            out[key] = self.split_rows(index, rows, binary)
                for key, values in overlays.items():
                    out[key] = self.write(values[pick], "VEC3" if key == "NORMAL" else "VEC4", attrs.get(key), reuse)
                points = np.asarray(data["positions"], dtype="<f4")[take]
                points = np.where(points == previous[rows], previous[rows], points)
                if not same or not np.array_equal(points, previous):
                    out["POSITION"] = self.write(points, "VEC3", attrs["POSITION"], reuse)
                if not np.array_equal(remap, old_indices):
                    dest["indices"] = self.append(remap, "SCALAR", part.get("indices"))
                for layer, uv in enumerate(data["uv"]):
                    values = np.asarray(uv, dtype="<f4")[take]
                    if not same or layer >= len(origin.uv[p]) or not np.array_equal(values, origin.uv[p][layer]):
                        key = f"TEXCOORD_{layer}"
                        out[key] = self.write(values, "VEC2", attrs.get(key), reuse)
                new = len(parts)
                if len(slots) == 1:
                    faces.extend({"primitive": new, "triangles": ts, "boundary": border} for ts, border in data["faces"])
                    seams.extend([new, edge] for edge in data["seams"])
                else:
                    offsets = {int(old): i for i, old in enumerate(corners)}
                    for ts, border in data["faces"]:
                        if ts[0]*3 in offsets:
                            faces.append({"primitive": new, "triangles": [offsets[t*3]//3 for t in ts],
                                          "boundary": [offsets[i] for i in border]})
                    seams.extend([new, offsets[i]] for i in data["seams"] if i in offsets)
                parts.append((points, remap))
        mesh["primitives"] = output
        header = {"version": 1, "hash": mesh_hash(parts)}
        extras = mesh.setdefault("extras", {})
        for key, field, values in (("feathriseTopology", "faces", faces), ("feathriseUvSeams", "edges", seams)):
            # 分图元重建会改变跨材质的面顺序。原三角角号仍有效时只换摘要，保持作者面号与缝线顺序。
            if key in extras and "面材质槽" not in edits and (field == "faces" or "UV 接缝" not in edits):
                extras[key]["hash"] = header["hash"]
            elif values:
                extras[key] = {**header, field: values}
            else:
                extras.pop(key, None)
        if not extras:
            mesh.pop("extras")
        if unique:
            self.result["meshes"][node["mesh"]] = mesh
        else:
            self.bind(node, mesh)

    def attribute(self, index, binary):
        acc = self.result["accessors"][index]
        view = self.result["bufferViews"][acc["bufferView"]]
        if "sparse" in acc or "extensions" in acc or "extensions" in view or view["buffer"] != 0:
            raise ValueError("不能直接编辑压缩、稀疏或扩展属性")
        dtype = np.dtype({5121: "u1", 5123: "<u2", 5126: "<f4"}[acc["componentType"]])
        width = {"VEC3": 3, "VEC4": 4}[acc["type"]]
        data = np.ndarray((acc["count"], width), dtype, binary, view.get("byteOffset", 0) + acc.get("byteOffset", 0),
                          (view.get("byteStride", width*dtype.itemsize), dtype.itemsize))
        if dtype.kind == "f":
            return data
        if not acc.get("normalized"):
            raise ValueError("整数色层未归一化")
        return data.astype(np.float32) / np.float32(np.iinfo(dtype).max)

    def accessor(self, number):
        if number not in self.accessors:
            acc = deepcopy(self.exported["accessors"][number])
            if "sparse" in acc or "extensions" in acc:
                raise ValueError("无法安全迁移稀疏或扩展网格通道")
            self.accessors[number] = len(self.result["accessors"])
            self.result["accessors"].append(acc)
        return self.accessors[number]

    def extract(self, binary):
        buffers = self.result["buffers"]
        if len(buffers) != 1 or "uri" in buffers[0]:
            raise ValueError("本次网格编辑需要内嵌的 GLB 二进制块")
        start = (buffers[0]["byteLength"] + 3) & ~3
        patch = self.patch
        copied = {}
        for index in self.accessors.values():
            acc = self.result["accessors"][index]
            source = acc["bufferView"]
            if source not in copied:
                view = deepcopy(self.exported["bufferViews"][source])
                pos, size = view.get("byteOffset", 0), view["byteLength"]
                if view["buffer"] != 0 or "extensions" in view or pos < 0 or pos + size > len(binary):
                    raise ValueError("网格包含无法核验的外部数据、压缩数据或越界数据")
                view["byteOffset"] = start + len(patch)
                patch.extend(binary[pos:pos + size])
                patch.extend(bytes(-size % 4))
                copied[source] = len(self.result["bufferViews"])
                self.result["bufferViews"].append(view)
            acc["bufferView"] = copied[source]
        return patch

    def material(self, old):
        if old not in self.editing:
            return old
        if old in self.materials:
            return self.materials[old]
        material = self.exported_materials.get(old)
        if not material:
            raise ValueError("改过的材质没有对应的导出结果")
        original = self.result["materials"][old]
        simple = {"name", "pbrMetallicRoughness", "doubleSided", "extras"}
        pbr = material.get("pbrMetallicRoughness", {})
        # 着色器已经核对连线、输入和贴图内容，只合并本次明确编辑的标量。
        # 沿用原贴图和采样器编号，不能因带基础色贴图就拒绝相互独立的粗糙度编辑。
        if set(material) - simple or set(original) - simple or original.get("extras"):
            raise ValueError("无法完整迁移复杂材质，请在 Feathrise 中编辑")
        output = deepcopy(original)
        for key, expected in self.material_edits[old].items():
            if key in ("name", "doubleSided"):
                actual = material.get(key, False)
                output[key] = actual
            else:
                actual = pbr.get(key, [1.0] * 4 if key == "baseColorFactor" else 1.0)
                output.setdefault("pbrMetallicRoughness", {})[key] = actual
            if not np.array_equal(actual, expected):
                raise ValueError(f"导出器未完整保留材质的 {key}，不能覆盖原文件")
        if output == original:
            raise ValueError("导出器没有保留材质改动，不能覆盖原文件")
        materials = self.result["materials"]
        if old in self.replaceable:
            materials[old] = output
            index = old
        else:
            index = len(materials)
            materials.append(output)
        self.materials[old] = index
        return index

    def shade(self, node):
        # 修改影响部分实例时，只分离受影响的材质或网格。
        index = node["mesh"]
        old = self.result["meshes"][index]
        mesh = deepcopy(old)
        unique = self.all_owners and self.simple
        for part in mesh["primitives"]:
            if "material" in part:
                part["material"] = self.material(part["material"])
        if mesh != old:
            if unique:
                self.result["meshes"][index] = mesh
            else:
                self.bind(node, mesh)

    def bind(self, node, mesh):
        node["mesh"] = len(self.result["meshes"])
        self.result["meshes"].append(mesh)

    def update_recipe(self, node, before, metadata, number):
        fields = node["extras"]
        recipe = json.loads(fields["feathrise_builtin"])
        part = self.result["meshes"][node["mesh"]]["primitives"][0]
        mat = self.result["materials"][part["material"]]
        pbr = mat.get("pbrMetallicRoughness", {})
        prev = before.get("pbrMetallicRoughness", {})
        if (mat.get("doubleSided", False) != before.get("doubleSided", False)
                or pbr.get("metallicFactor", 1) != prev.get("metallicFactor", 1)):
            raise ValueError("内置网格不能保留此次金属度或双面修改，请在 Feathrise 中编辑")
        # 新配方只读标准字段。旧配方仍须同步两项，不能把任意浮点值四舍五入成编辑器参数。
        legacy = "color_srgb" in recipe
        if legacy != ("roughness_milli" in recipe):
            raise ValueError("内置配方的材质字段不完整")
        color = pbr.get("baseColorFactor", [1.0]*4)
        previous = prev.get("baseColorFactor", [1.0]*4)
        for i, component in enumerate(color[:3]):
            if component != previous[i]:
                if component not in SRGB:
                    raise ValueError("基础色无法精确还原为内置网格的 sRGB 色值，请在 Feathrise 中编辑")
                if legacy:
                    recipe["color_srgb"][i] = SRGB[component]
        rough = pbr.get("roughnessFactor", 1)
        milli = round(rough * 1000)
        if not 0 <= milli <= 1000 or float(np.float32(milli / 1000)) != float(np.float32(rough)):
            raise ValueError("内置网格的粗糙度需要精确到千分值，请调整后重试")
        if legacy:
            recipe["roughness_milli"] = milli
            if recipe != json.loads(fields["feathrise_builtin"]):
                fields["feathrise_builtin"] = json.dumps(recipe, separators=(",", ":"), ensure_ascii=False)
                metadata.updated_recipes[number] = fields["feathrise_builtin"]
        fields["feathrise_builtin_mesh"] = node["mesh"]

    def topology(self, node, exported):
        old = self.result["meshes"][node["mesh"]]
        raw = self.exported["meshes"][exported["mesh"]]
        primitive = old["primitives"]
        allowed = {p.get("material") for p in primitive}
        if ("extensions" in old or "weights" in old or any(
                set(p) - {"indices", "attributes", "material", "mode"} or p.get("mode", 4) != 4
                for p in primitive + raw["primitives"])):
            raise ValueError("网格包含形态、扩展或其它无法证明完整的图元数据")
        mesh = deepcopy(old)
        mesh["primitives"] = deepcopy(raw["primitives"])
        for key in ("feathriseTopology", "feathriseUvSeams"):
            if key in raw.get("extras", {}):
                mesh.setdefault("extras", {})[key] = raw["extras"][key]
            elif "extras" in mesh:
                mesh["extras"].pop(key, None)
        for p in mesh["primitives"]:
            source = None
            if "material" in p:
                source = self.exported["materials"][p["material"]].get("extras", {}).get(self.marker)
                if source is None:
                    raise ValueError("导出材质的来源丢失")
                p["material"] = self.material(source)
            if source not in allowed:
                raise ValueError("无法确认导出材质对应原来的哪个材质槽")
            if "indices" in p:
                p["indices"] = self.accessor(p["indices"])
            previous = [part for part in primitive if part.get("material") == source]
            if any(set(part["attributes"]) - set(p["attributes"]) for part in previous):
                raise ValueError("导出的新图元缺少原始网格通道，请核对 UV、颜色及法线")
            p["attributes"] = {key: self.accessor(a) for key, a in p["attributes"].items()}
        self.bind(node, mesh)
