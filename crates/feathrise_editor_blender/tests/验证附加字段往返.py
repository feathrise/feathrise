"""核对 GLB 字段清单和 Blender 会话的恢复、重排与拒收逻辑。
使用 Python 3.10+ 标准库，执行 python 验证附加字段往返.py。真实网格另由 Cargo 的 Blender 测试验证。
"""
from copy import deepcopy
import json
from pathlib import Path
import runpy
from types import SimpleNamespace
import unittest

bridge = runpy.run_path(str(Path(__file__).resolve().parents[1] / "src/附加字段往返.py"))
Metadata = bridge["Metadata"]
TRACKS = "feathrise_material_tracks"
GRAPH = {"version": 1, "base": 0, "maps": [None, None, None], "nodes": [{"kind": "Color"}]}


def retained():
    return {"asset": {"version": "2.0"}, "scene": 0,
            "scenes": [{"nodes": [0], "extras": {"feathrise_detached_order": {
                "slots": {"removed": 0}, "created_extras": True}}},
                       {"nodes": [2], "extras": {"feathrise_detached_nodes": True}}],
            "nodes": [{}, {"extras": {"feathrise_id": "payload", "feathrise_detached_anchor": 0}},
                      {}, {"extras": {"feathrise_id": "removed"}}]}


def example():
    # 组合字段级夹具，特意保留空值、空列表、两个名称相同的片段、跨文件名称和两种轨道地址。
    return {
        "asset": {"version": "2.0", "extras": {"feathriseHumanoidMappings": {
            "source": {"Hips": ["Src", "Hip"], "Head": ["Other", ""]}}}},
        "extras": {
            "feathrise_object_folders": ["城", "门"], "feathrise_object_folder_parents": {"门": "城"},
            "feathriseBoneCollections": {"groups": [{"nodes": [1], "visible": False, "locked": True}], "solo": 0},
            "feathriseRig": {"controllers": [3], "constraints": [
                {"node": 1, "target": 3, "kind": {"type": "twoBoneIk", "pole": 4}}],
                "colliders": [{"start": 1, "end": 4}, {"start": 1}]}
        },
        "scene": 0, "scenes": [{"nodes": [0, 1, 2, 3, 4]}], "skins": [{"joints": [1]}],
        "nodes": [
            {"extras": {"feathrise_scene_id": "scene", "feathrise_scene_version": 2,
                        "feathrise_geometry_hash": "old", "feathrise_scene_animation": True,
                        "feathrise_scene_animation_draft": {"name": "old"},
                        "feathrise_scene_animation_drafts": [{"id": "a", TRACKS: {"box": {}}}, {"id": "b"}]}},
            {"name": "Hip", "extras": {"feathrise_joint": True, "feathriseJoint": "Hips",
                                      "feathriseJointLimit": {"min": -20, "max": 40, "axis": "Y"}}},
            {"mesh": 0, "skin": 0, "extras": {"feathrise_id": "box", "feathrise_placement": '{"editor":{"name":"门"}}',
                                   "feathrise_builtin": '{"kind":"cuboid"}', "feathrise_builtin_mesh": 0,
                                   "feathrise_collision": True, "feathrise_motion_collider": {"center": [0, 0, 0]},
                                   "feathriseGarment": {"hide": ["Body"]}, "feathrise_mesh_properties": {"future": 42}}},
            {"extras": {"feathrise_folder": True, "feathrise_joint_bridge": True, "feathrise_rect_light": {},
                        "feathrise_builtin_source": '{"kind":"editable_mesh"}'}},
            {"extras": {"feathrise_empty_placement_slot": True, "feathrise_wind_zone": {"strength": 0}}},
        ],
        "animations": [
            {"name": "同名", "extras": {"feathriseEvents": [{"name": "step", "start": 0.3}], "feathriseRigBaked": True,
                                        TRACKS: {"node:2": {"roughness": []}}}},
            {"name": "同名", "extras": {"feathrise_clip_id": "intro", "feathrise_scene_animation": True,
                                        "feathrise_duration": 2.5, "feathrise_autoplay": False, "feathrise_playback": "once",
                                        "feathrise_motion_triggers": [], "feathrise_source_extras": ["user", None],
                                        TRACKS: {"box": {"color": []}}}},
        ],
        "meshes": [{"extras": {"feathriseTopology": {"version": 1}, "feathriseUvSeams": {"version": 1}}}],
        "materials": [{"extras": {"feathriseMaterialNodes": deepcopy(GRAPH)}}]
    }


def reordered(fields):
    # 模拟官方导入属性，只让会话标记和其他作者的字段通过。原始附加数据都由正式流程恢复。
    objects = [SimpleNamespace(extras=None) for _ in range(5)]
    actions = [SimpleNamespace(extras={}) for _ in range(2)]
    fields.tag_import(SimpleNamespace(data=SimpleNamespace(nodes=objects, animations=actions)))
    nodes = [{"extras": obj.extras} for obj in reversed(objects)]
    nodes[3]["name"] = "Renamed"
    nodes[2], nodes[4] = nodes[4], nodes[2]
    nodes[4].update(mesh=1, skin=0)
    nodes[4]["extras"]["feathrise_collision"] = False
    return {"asset": {"version": "2.0"}, "extras": {"custom": 17}, "scenes": [{"nodes": [4, 3, 2, 1, 0]}],
            "skins": [{"joints": [3]}],
            "nodes": nodes, "meshes": [{}, {}], "materials": example()["materials"],
            "animations": [{"extras": clip.extras} for clip in reversed(actions)]}


class Roundtrip(unittest.TestCase):
    def test_every_registered_field_has_a_case(self):
        data = example()
        covered = {"root": set(data["extras"]), "asset": set(data["asset"]["extras"]),
                   "extensions": {"FEATHRISE_skin_partitions"}, "nodeExtensions": {"FEATHRISE_rigging_stage"}}
        for kind in ("nodes", "animations", "meshes", "materials"):
            covered[kind] = {k for owner in data[kind] for k in owner["extras"]}
        for kind in ("nodes", "scenes"):
            covered.setdefault(kind, set()).update(k for owner in retained()[kind] for k in owner.get("extras", {}))
        covered["meshes"].add("feathriseModifiers")
        self.assertEqual(covered, {k: set(v) for k, v in bridge["FIELDS"].items()})

    def test_retained_scene_metadata_and_anchors_require_exact_identities(self):
        original = retained()
        fields = Metadata(original)
        out = deepcopy(original)
        out["nodes"] = [{"extras": {fields.marker: str(i)}} if i in fields.origins else {} for i in (1, 0, 2, 3)]
        out["scenes"][0]["nodes"] = [1]
        fields.restore(out)
        self.assertEqual(out["nodes"][0]["extras"]["feathrise_detached_anchor"], 1)
        fields.verify(out)
        broken = deepcopy(out)
        broken["nodes"][0]["extras"]["feathrise_detached_anchor"] = 0
        with self.assertRaisesRegex(ValueError, "feathrise_detached_anchor"):
            fields.verify(broken)
        for index in (0, 1):
            broken = deepcopy(out)
            broken["scenes"][index].pop("extras")
            with self.assertRaisesRegex(ValueError, "保留标记"):
                fields.verify(broken)

    def test_repeated_saves_rebind_references_without_drift(self):
        source = example()
        fields = Metadata(source)
        for _ in range(2):
            out = reordered(fields)
            self.assertTrue(fields.restore(out))
            nodes = out["nodes"]
            nodes[4]["extras"]["feathrise_builtin_mesh"] = 1
            nodes[2]["extras"]["feathrise_geometry_hash"] = "new"
            fields.verify(json.loads(json.dumps(out)))
            self.assertNotIn(fields.marker, json.dumps(out))
            self.assertEqual(out["extras"]["custom"], 17)
            self.assertEqual(out["extras"]["feathrise_object_folder_parents"], {"门": "城"})
            self.assertEqual(out["extras"]["feathriseBoneCollections"]["groups"][0]["nodes"], [3])
            rig = out["extras"]["feathriseRig"]
            self.assertEqual(rig["controllers"], [1])
            self.assertEqual(rig["constraints"], [{"node": 3, "target": 1, "kind": {"type": "twoBoneIk", "pole": 0}}])
            self.assertEqual(rig["colliders"], [{"start": 3, "end": 0}, {"start": 3}])
            self.assertEqual(out["asset"]["extras"]["feathriseHumanoidMappings"]["source"],
                             {"Hips": ["Src", "Renamed"], "Head": ["Other", ""]})
            self.assertFalse(nodes[4]["extras"]["feathrise_collision"])
            self.assertEqual(nodes[2]["extras"]["feathrise_scene_animation_drafts"][1]["id"], "b")
            self.assertEqual(out["animations"][0]["extras"], source["animations"][1]["extras"])
            self.assertEqual(set(out["animations"][1]["extras"][TRACKS]), {"node:4"})
        self.assertEqual(source, example())

    def test_placement_names_follow_the_author_instead_of_import_suffixes_or_old_metadata(self):
        source = example()
        node = source["nodes"][2]
        node["name"] = "box"
        node["extras"]["feathrise_placement"] = '{"editor":{"name":"门","vendor":51}}'
        fields = Metadata(source)
        fields.import_names[2] = "box.001"
        for exported, expected in (("box.001", "门"), ("box", "box"), ("新门", "新门"), ("box.001", "门")):
            out = reordered(fields)
            current = out["nodes"][4]
            current["name"] = exported
            fields.restore(out)
            current["extras"]["feathrise_builtin_mesh"] = 1
            out["nodes"][2]["extras"]["feathrise_geometry_hash"] = "new"
            fields.verify(out)
            self.assertEqual(current["name"], expected)
            placement = json.loads(current["extras"]["feathrise_placement"])
            self.assertEqual(placement["editor"], {"vendor": 51})
            self.assertEqual(placement.get("explicit_id_name", False), expected == "box")
            current["name"] = "意外改名"
            with self.assertRaisesRegex(ValueError, "标准节点名"):
                fields.verify(out)

    def test_missing_or_duplicated_identities(self):
        for change in ("missing", "copy", "changed", "clip", "renamed", "no_mesh"):
            with self.subTest(change), self.assertRaises(ValueError):
                fields = Metadata(example())
                out = reordered(fields)
                if change == "missing":
                    out["nodes"][1]["extras"].clear()
                elif change == "copy":
                    out["nodes"].append(deepcopy(out["nodes"][1]))
                elif change == "changed":
                    out["nodes"][4]["extras"]["feathrise_id"] = "another"
                elif change == "clip":
                    out["animations"][0] = deepcopy(out["animations"][1])
                elif change == "renamed":
                    out["nodes"].append({"name": "Renamed", "extras": {"feathrise_joint": True}})
                else:
                    del out["nodes"][4]["mesh"]
                fields.restore(out)

    def test_final_candidate_must_still_match(self):
        for change in ("root", "collection", "graph", "event", "node", "joint", "skin"):
            with self.subTest(change), self.assertRaises(ValueError):
                fields = Metadata(example())
                out = reordered(fields)
                fields.restore(out)
                out["nodes"][4]["extras"]["feathrise_builtin_mesh"] = 1
                if change == "root":
                    out["scenes"][0]["nodes"].remove(2)
                elif change == "joint":
                    out["skins"].clear()
                elif change == "skin":
                    del out["nodes"][4]["skin"]
                elif change == "collection":
                    out["extras"]["feathriseBoneCollections"]["groups"][0]["nodes"] = [0]
                elif change == "graph":
                    out["materials"].clear()
                elif change == "event":
                    del out["animations"][1]["extras"]["feathriseEvents"]
                else:
                    del out["nodes"][3]["extras"]["feathriseJoint"]
                fields.verify(out)

    def test_builtin_needs_verified_conversion_and_original_parameters(self):
        fields = Metadata(example())
        out = reordered(fields)
        fields.restore(out)
        props = out["nodes"][4]["extras"]
        recipe = props.pop("feathrise_builtin")
        del props["feathrise_builtin_mesh"]
        for allowed in ((), {2}):
            with self.assertRaisesRegex(ValueError, "配方"):
                fields.verify(out, converted=allowed)
        props["feathrise_builtin_source"] = recipe
        fields.verify(out, converted={2})
        with self.assertRaisesRegex(ValueError, "配方"):
            fields.verify(out)
        props["feathrise_builtin_source"] = "{}"
        with self.assertRaisesRegex(ValueError, "配方"):
            fields.verify(out, converted={2})

    def test_mesh_fields_protect_nodes_without_extras(self):
        fields = Metadata({"nodes": [{"mesh": 0}], "meshes": example()["meshes"]})
        self.assertEqual(fields.origins, {0})
        out = {"asset": {}, "nodes": [{"extras": {fields.marker: "0"}}]}
        fields.restore(out)
        with self.assertRaisesRegex(ValueError, "缺少受保护的网格"):
            fields.verify(out)

    def test_binary_requires_native_author_transaction_and_unknown_versions_fail(self):
        for version in (1, 2):
            fields = Metadata({"meshes": [{"extras": {"feathriseModifiers": {"version": version}}}]})
            with self.assertRaisesRegex(ValueError, "feathriseModifiers"):
                fields.restore({"asset": {}})
        fields = Metadata({"extensions": {"FEATHRISE_skin_partitions": {"version": 1}}})
        with self.assertRaisesRegex(ValueError, "FEATHRISE_skin_partitions"):
            fields.restore({"asset": {}})
        for doc in ({"nodes": [{"extensions": {"FEATHRISE_rigging_stage": {}}}]},
                    {"extras": {"feathriseUnknown": 0}},
                    {"nodes": [{"extras": {"feathrise_placement": "{} broken"}}]},
                    {"meshes": [{"extras": {"feathriseTopology": {"version": 2}}}]},
                    {"materials": [{"extras": {"feathriseMaterialNodes": {"version": True}}}]}):
            with self.subTest(doc), self.assertRaises(ValueError):
                Metadata(doc)


if __name__ == "__main__":
    if not unittest.main(argv=[__file__], exit=False).result.wasSuccessful():
        raise AssertionError("附加字段往返验收失败")
