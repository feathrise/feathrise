# 由网格编辑会话加载的 GLB 附加字段保护。仅依赖 Python 标准库，可脱离 Blender 测试重排和拒收。
# 读入冻结的原始 JSON，在官方导入的节点上携带会话身份。每次导出都按新表重建，绝不累积上次编号。

from collections import Counter, defaultdict
from copy import deepcopy
import json
from pathlib import Path
import uuid


def load_fields():
    path = Path(__file__).with_name("glb_fields.json")
    if not path.is_file():
        # 编辑器把清单嵌入并写到独占会话目录，源码直跑和单测使用原件。
        path = Path(__file__).parents[2] / "feathrise_editor_core/src/glb_fields.json"
    registry = json.loads(path.read_text(encoding="utf-8"))
    if registry["revision"] != 1:
        raise ValueError("不支持的 GLB 附加字段清单版本")
    return registry["owners"]


FIELDS = load_fields()
TRACKS = "feathrise_material_tracks"


def private_fields(owner, obj):
    extras = obj.get("extensions" if owner in ("extensions", "nodeExtensions") else "extras")
    if not isinstance(extras, dict):
        return {}
    values = {}
    for key, value in extras.items():
        if not key.startswith(("feathrise", "FEATHRISE_")):
            continue
        rule = FIELDS.get(owner, {}).get(key)
        if not rule:
            raise ValueError(f"无法确认 {owner} 的私有字段 {key} 的引用")
        if "versions" in rule:
            version = value if key == "feathrise_scene_version" else (
                value.get("version") if isinstance(value, dict) else None)
            if type(version) is not int or version not in rule["versions"]:
                raise ValueError(f"{key} 的版本 {version} 不受支持")
        if rule["mode"] == "jsonString":
            try:
                if not isinstance(json.loads(value), dict):
                    raise ValueError()
            except (TypeError, ValueError) as error:
                raise ValueError(f"{key} 必须是 JSON 对象字符串") from error
        if rule["mode"] == "staging":
            raise ValueError(f"{key} 是临时绑骨数据，不能用于模型交接")
        values[key] = value
    return values


def merge(owner, values):
    if values:
        extras = owner.setdefault("extras", {})
        if not isinstance(extras, dict):
            raise ValueError("无法向非对象 extras 合并附加字段")
        extras.update(values)


def joints(document):
    return {i for skin in document.get("skins", ()) for i in skin["joints"]} | {
        i for i, node in enumerate(document.get("nodes", ()))
        if isinstance(node.get("extras"), dict) and node["extras"].get("feathrise_joint") is True
    }


def joint_names(document, members):
    names = defaultdict(list)
    for i in members:
        name = document["nodes"][i].get("name")
        if name:
            names[name].append(i)
    return names


def remap_rig(rig, node):
    rig["controllers"] = [node(i) for i in rig["controllers"]]
    for constraint in rig["constraints"]:
        for key in ("node", "target"):
            constraint[key] = node(constraint[key])
        kind = constraint["kind"]
        if kind.get("pole") is not None:
            kind["pole"] = node(kind["pole"])
    for collider in rig.get("colliders", ()):
        collider["start"] = node(collider["start"])
        if collider.get("end") is not None:
            collider["end"] = node(collider["end"])


def remap_tracks(tracks, node, placements):
    result = {}
    for key, value in tracks.items():
        if key in placements:
            node(placements[key])
        elif key.startswith("node:") and key[5:].isascii() and key[5:].isdigit():
            key = f"node:{node(int(key[5:]))}"
        else:
            raise ValueError(f"材质轨道缺少目标 {key}")
        if key in result:
            raise ValueError(f"材质轨道目标重复 {key}")
        result[key] = value
    return result


def check_scene(document, scene_id):
    # 文件窗口也可能直接打开主场景。即使根节点被改挂到其他父级，身份仍在也不能作为整场景写回。
    markers = [(i, obj["extras"]) for i, obj in enumerate(document.get("nodes", ()))
               if isinstance(obj.get("extras"), dict) and "feathrise_scene_id" in obj["extras"]]
    if not markers and scene_id is None:
        return None
    scenes, index = document.get("scenes", ()), document.get("scene", 0)
    if (len(markers) != 1 or not 0 <= index < len(scenes)
            or markers[0][0] not in scenes[index].get("nodes", ())):
        raise ValueError("主场景根标记缺失、重复或被移出场景根")
    extras = markers[0][1]
    current = extras["feathrise_scene_id"]
    if not isinstance(current, str) or not current or "feathrise_scene_version" not in extras or (
            scene_id is not None and current != scene_id):
        raise ValueError("主场景身份或版本不匹配")
    return current


class Metadata:
    def __init__(self, original, scene_id=None):
        self.marker = "fr_origin_" + uuid.uuid4().hex
        self.scene_id = check_scene(original, scene_id)
        self.scene_name = (original["scenes"][original.get("scene", 0)].get("name") if self.scene_id else None)
        self.scene_fields = {i: fields for i, scene in enumerate(original.get("scenes", ()))
                             if (fields := private_fields("scenes", scene))}
        self.placement_names = {}
        self.import_names = {}
        self.root = private_fields("root", original)
        self.asset = private_fields("asset", original.get("asset", {}))
        self.clips = {i: extras for i, clip in enumerate(original.get("animations", ()))
                      if (extras := private_fields("animations", clip))}
        self.nodes = {}
        self.placements = {}
        self.origins = set()
        self.binary = set(private_fields("extensions", original))
        self.materials = Counter()
        for key in set(original.get("extensionsUsed", ())) | set(original.get("extensionsRequired", ())):
            if key.startswith("FEATHRISE_") and key not in self.binary:
                raise ValueError(f"无法安全交接暂存、未知或缺少内容的扩展 {key}")
        mesh_fields = {}
        self.mesh_nodes = {}
        for index, mesh in enumerate(original.get("meshes", ())):
            fields = private_fields("meshes", mesh)
            if fields:
                mesh_fields[index] = fields
            for key in fields:
                if FIELDS["meshes"][key]["mode"] == "bufferRefs":
                    self.binary.add(key)
        for material in original.get("materials", ()):
            for graph in private_fields("materials", material).values():
                self.materials[json.dumps(graph, sort_keys=True)] += 1
        for i, obj in enumerate(original.get("nodes", ())):
            private_fields("nodeExtensions", obj)
            if obj.get("mesh") in mesh_fields:
                # 只有网格带拓扑或接缝、节点没有 extras 时也必须追踪所属对象。
                self.mesh_nodes[i] = mesh_fields[obj["mesh"]]
                self.origins.add(i)
            fields = private_fields("nodes", obj)
            if fields:
                self.nodes[i] = fields
                self.origins.add(i)
            identity = fields.get("feathrise_id")
            if identity is not None:
                if not isinstance(identity, str) or not identity or identity in self.placements:
                    raise ValueError(f"原摆放身份无效或重复：{identity}")
                self.placements[identity] = i
                self.placement_names[i] = obj.get("name")

        # 只给携带私有数据或被引用的节点加会话标识。普通 GLB 不引入属性，也不限制其增删。
        self.names = joint_names(original, joints(original)) if self.asset else {}

        def collect(index):
            if type(index) is not int or not 0 <= index < len(original.get("nodes", ())):
                raise ValueError(f"原节点引用无效：{index}")
            self.origins.add(index)
            return index
        self.rebind(original, collect)
        for fields in self.nodes.values():
            if "feathrise_detached_anchor" in fields:
                collect(fields["feathrise_detached_anchor"])
        # 带标记的关节降级为同名空物体、带服装标记的网格脱离蒙皮时，字段仍在也不能写回。
        self.skin_joints = {i for skin in original.get("skins", ()) for i in skin["joints"] if i in self.origins}
        self.bindings = {i for i in self.origins if "skin" in original["nodes"][i]}

    def tag_import(self, gltf):
        # 官方导入器把节点属性交给对象和骨骼。标识仅在本次会话使用，不依赖名称、层级或导出顺序。
        for i in self.origins:
            obj = gltf.data.nodes[i]
            if obj.extras is None:
                obj.extras = {}
            obj.extras[self.marker] = str(i)
        # 未改的骨架动作沿用原采样器，不经过 Blender 的动作属性导出。
        for i in self.clips:
            gltf.data.animations[i].extras[self.marker] = i

    def rebind(self, document, node):
        root, asset, clips = deepcopy((self.root, self.asset, self.clips))
        members = joints(document) if "feathriseBoneCollections" in root or asset else set()

        def joint(i):
            target = node(i)
            if target not in members:
                raise ValueError(f"节点 {i} 已失去骨骼身份")
            return target

        def material_node(i):
            target = node(i)
            if "mesh" not in document["nodes"][target]:
                raise ValueError(f"材质轨道的节点 {i} 缺少网格")
            return target

        for group in root.get("feathriseBoneCollections", {}).get("groups", ()):
            group["nodes"] = [joint(i) for i in group["nodes"]]
        if "feathriseRig" in root:
            remap_rig(root["feathriseRig"], node)
        if "feathriseHumanoidMappings" in asset:
            # 来源骨名及其索引键属于另一份文件。只重写本模型列，显式留空保持不变。
            names = joint_names(document, members)
            for profile in asset["feathriseHumanoidMappings"].values():
                for pair in profile.values():
                    if not isinstance(pair, list) or len(pair) != 2 or not all(isinstance(x, str) for x in pair):
                        raise ValueError("人形映射的骨骼名称对无效")
                    if not pair[1]:
                        continue
                    matches = self.names.get(pair[1], ())
                    if len(matches) != 1:
                        raise ValueError(f"人形映射目标骨骼缺失或重名：{pair[1]}")
                    index = joint(matches[0])
                    name = document["nodes"][index].get("name")
                    if names.get(name) != [index]:
                        raise ValueError(f"导出后的人形映射目标骨骼不唯一：{name}")
                    pair[1] = name
        drafts = {}
        for index, fields in self.nodes.items():
            for key in ("feathrise_scene_animation_draft", "feathrise_scene_animation_drafts"):
                if key in fields:
                    draft = deepcopy(fields[key])
                    for entry in draft if isinstance(draft, list) else [draft]:
                        if TRACKS in entry:
                            entry[TRACKS] = remap_tracks(entry[TRACKS], material_node, self.placements)
                    drafts.setdefault(index, {})[key] = draft
        for fields in clips.values():
            if TRACKS in fields:
                fields[TRACKS] = remap_tracks(fields[TRACKS], material_node, self.placements)
        return root, asset, clips, drafts

    def restore_placement(self, old, obj, fields):
        # 官方导入器会自动给重名对象追加 .001。以导入后的名称识别用户改名。
        name = obj.get("name")
        unchanged = name == self.import_names.get(old)
        if unchanged:
            name = self.placement_names[old]
        identity = fields["feathrise_id"]
        raw = fields.get("feathrise_placement")
        placement = json.loads(raw) if raw is not None else {}
        editor = placement.get("editor")
        legacy = isinstance(editor, dict) and "name" in editor
        explicit = placement.get("explicit_id_name") is True
        if legacy:
            label = editor.pop("name")
            if not isinstance(label, str):
                raise ValueError(f"摆放 {identity} 的旧名称无效")
            if unchanged and label and (not name or name == identity):
                name, explicit = label, label == identity
            if not editor:
                del placement["editor"]
        # 与 SDK 的旧占位符规则一致。仅名称恰好等于 ID 时需要区分是否由作者指定。
        use_id = name == identity and (explicit or not unchanged)
        if legacy or use_id != ("explicit_id_name" in placement):
            if use_id:
                placement["explicit_id_name"] = True
            else:
                placement.pop("explicit_id_name", None)
            fields = fields | {"feathrise_placement": json.dumps(placement, ensure_ascii=False, separators=(",", ":"))}
        if name is None:
            obj.pop("name", None)
        else:
            obj["name"] = name
        self.saved_placements[old] = (name, fields)
        return fields

    def restore(self, document):
        if self.binary:
            raise ValueError(f"{sorted(self.binary)[0]} 必须经原生作者网格事务核验，不能只复制 JSON")
        mapping = {}
        self.saved_placements = {}
        self.updated_recipes = {}
        for i, obj in enumerate(document.get("nodes", ())):
            extras = obj.get("extras")
            if not isinstance(extras, dict) or self.marker not in extras:
                continue
            token = extras.pop(self.marker)
            if not isinstance(token, str) or not token.isascii() or not token.isdigit():
                raise ValueError("节点身份无效")
            old = int(token)
            if token != str(old) or old not in self.origins or old in mapping:
                raise ValueError(f"导出节点身份未知或重复：{old}")
            mapping[old] = i
            fields = self.nodes.get(old, {})
            if old in self.placement_names:
                fields = self.restore_placement(old, obj, fields)
            for key, value in fields.items():
                mode = FIELDS["nodes"][key]["mode"]
                if mode == "identity" and key in extras and extras[key] != value:
                    raise ValueError(f"节点 {old} 的 {key} 已改变")
                # 几何配方只交给原多边面校验器按实际网格决定去留。保留用户在 Blender 中改过的碰撞开关。
                if key == "feathrise_collision" and extras.get(key) in (0, 1):
                    extras[key] = bool(extras[key])
                    continue
                extras[key] = deepcopy(value)
            if not extras:
                del obj["extras"]
        missing = self.origins - mapping.keys()
        if missing:
            raise ValueError(f"无法确认原节点 {min(missing)} 的身份或引用")
        for old, fields in self.nodes.items():
            if "feathrise_detached_anchor" in fields:
                document["nodes"][mapping[old]]["extras"]["feathrise_detached_anchor"] = mapping[fields["feathrise_detached_anchor"]]
        if self.scene_name is not None:
            # 场景显示名由 Feathrise 资料管理。不能用 Blender 的默认 Scene 覆盖。
            document["scenes"][document.get("scene", 0)]["name"] = self.scene_name
        root, asset, clips, drafts = self.rebind(document, mapping.__getitem__)
        for old, fields in drafts.items():
            merge(document["nodes"][mapping[old]], fields)
        merge(document, root)
        merge(document["asset"], asset)
        self.mapping = mapping
        self.exported_clips = {}
        for i, clip in enumerate(document.get("animations", ())):
            extras = clip.get("extras")
            if isinstance(extras, dict) and self.marker in extras:
                old = extras.pop(self.marker)
                if type(old) is not int or old not in clips or old in self.exported_clips:
                    raise ValueError("无法唯一验证动画片段身份")
                self.exported_clips[old] = i
                merge(clip, clips[old])
        if clips.keys() != self.exported_clips.keys():
            raise ValueError("导出缺少带附加字段的动画片段")
        return bool(self.origins or self.asset or self.root or clips)

    def verify(self, document, edited_materials=(), converted=(), *, intermediate=False):
        # 只核对最终候选。几何摘要和内置网格绑定由多边面流程重算，不能拿旧编号作比较。
        check_scene(document, self.scene_id)
        # Blender 的临时导出可能合并多个场景。场景归属和恢复顺序只能由原件合并保留。
        if not intermediate:
            for index, fields in self.scene_fields.items():
                if (index >= len(document.get("scenes", ()))
                        or private_fields("scenes", document["scenes"][index]) != fields):
                    raise ValueError(f"场景 {index} 的保留标记或摆放恢复顺序已改变")
        if self.scene_name is not None and document["scenes"][document.get("scene", 0)].get("name") != self.scene_name:
            raise ValueError("主场景名称未保留")
        if self.skin_joints:
            joints_now = {i for skin in document.get("skins", ()) for i in skin["joints"]}
            if any(self.mapping[i] not in joints_now for i in self.skin_joints):
                raise ValueError("被引用的关节已脱离蒙皮")
        for old in self.bindings:
            obj = document["nodes"][self.mapping[old]]
            if "mesh" not in obj or "skin" not in obj:
                raise ValueError(f"原节点 {old} 已失去网格或蒙皮绑定")
        for old in self.mesh_nodes:
            target = document["nodes"][self.mapping[old]].get("mesh")
            if type(target) is not int or not 0 <= target < len(document.get("meshes", ())):
                raise ValueError(f"原节点 {old} 缺少受保护的网格")
        root, asset, clips, drafts = self.rebind(document, self.mapping.__getitem__)
        for old, index in self.exported_clips.items():
            if private_fields("animations", document["animations"][index]) != clips[old]:
                raise ValueError(f"片段 {old} 的附加字段不完整")
        for owner, obj, expected in (("root", document, root), ("asset", document["asset"], asset)):
            if private_fields(owner, obj) != expected:
                raise ValueError(f"{owner} 附加字段不完整")
        seen = set()
        for obj in document.get("nodes", ()):
            identity = private_fields("nodes", obj).get("feathrise_id")
            if identity is not None:
                if identity in seen:
                    raise ValueError(f"导出后摆放身份重复：{identity}")
                seen.add(identity)
        for old, fields in self.nodes.items():
            obj = document["nodes"][self.mapping[old]]
            if old in self.saved_placements:
                name, fields = self.saved_placements[old]
                if obj.get("name") != name:
                    raise ValueError(f"摆放 {old} 的标准节点名未保留")
            extras = obj.get("extras", {})
            for key, value in (fields | drafts.get(old, {})).items():
                if key == "feathrise_detached_anchor":
                    value = self.mapping[value]
                if key in ("feathrise_builtin", "feathrise_builtin_mesh"):
                    if old in converted:
                        if ("feathrise_builtin" in extras or "feathrise_builtin_mesh" in extras
                                or extras.get("feathrise_builtin_source") != fields["feathrise_builtin"]):
                            raise ValueError(f"节点 {old} 的原始内置配方未保留")
                    elif ("mesh" not in obj or extras.get("feathrise_builtin_mesh") != obj["mesh"]
                          or extras.get("feathrise_builtin") != self.updated_recipes.get(old, fields["feathrise_builtin"])):
                        raise ValueError(f"节点 {old} 的内置配方丢失或与网格不匹配")
                elif key in ("feathrise_geometry_hash", "feathrise_collision"):
                    if key not in extras:
                        raise ValueError(f"节点 {old} 缺少 {key}")
                elif key not in extras or extras[key] != value:
                    raise ValueError(f"节点 {old} 的 {key} 未能保留")
        graphs = Counter(json.dumps(graph, sort_keys=True) for material in document.get("materials", ())
                         for graph in private_fields("materials", material).values())
        # 仅另存新文件允许以 Blender 实际改过的着色结果取代旧图，原图仍在源 GLB 中。
        graphs.update(json.dumps(graph, sort_keys=True) for graph in edited_materials)
        if self.materials - graphs:
            raise ValueError("无法保留 feathriseMaterialNodes 节点图，请恢复原材质或另存新文件")
