# 用途：验证 Blender 绑骨的体素边界、快照重试、关节拟合和全宽权重交接。
# 用法：python -B 自动绑骨测试.py
# 依赖：Python 标准库。提供 NumPy 时也核对和官方相同的 f32 归一化；真实网格由后台 Blender 验收。

import contextlib
import io
import runpy
import struct
import sys
import types
import unittest
from pathlib import Path
from unittest import mock


def load_worker():
    mathutils = types.SimpleNamespace(Matrix=None, Quaternion=None, Vector=None)
    modules = {"bpy": types.SimpleNamespace(), "numpy": types.SimpleNamespace(), "mathutils": mathutils}
    with mock.patch.dict(sys.modules, modules):
        worker = runpy.run_path(str(Path(__file__).with_name("自动绑骨.py")))
    return worker["bind_model"].__globals__


class BlenderRiggingTests(unittest.TestCase):
    def setUp(self):
        self.worker = load_worker()
        self.model = Path("frozen-model.glb")
        self.reference = Path("frozen-reference.glb")
        self.markers = {"hips": [0, 0, 0]}
        self.args = (self.model, self.reference, self.markers)

    def test_openvdb_boundary_uses_rounded_voxel_determinant(self):
        voxel_size = self.worker["proxy_voxel_size"]
        # 两种 f32 体素的行列式分别位于 OpenVDB 3e-15 条件两侧。
        with self.assertRaises(self.worker["VoxelScaleError"]):
            voxel_size(240 * 2 ** -17)
        self.assertEqual(voxel_size(240 * 2 ** -16), 2 ** -16)
        self.assertEqual(voxel_size(240.0), 1.0)
        with self.assertRaises(ValueError):
            voxel_size(1e100)

    def test_ordinary_binding_uses_original_scale_once(self):
        expected = (object(), [], 10)
        with mock.patch.dict(self.worker, bind_attempt=mock.Mock(return_value=expected)):
            self.assertIs(self.worker["bind_model"](*self.args), expected)
            self.worker["bind_attempt"].assert_called_once_with(*self.args)

    def test_voxel_failure_retries_once_with_original_snapshots(self):
        rig = object()
        failure = self.worker["VoxelScaleError"]("OpenVDB 体素精度")
        with mock.patch.dict(self.worker, bind_attempt=mock.Mock(side_effect=[failure, (rig, [], 10)])):
            with contextlib.redirect_stdout(io.StringIO()):
                actual_rig, warnings, vertices = self.worker["bind_model"](*self.args)
            self.assertEqual(self.worker["bind_attempt"].call_args_list, [
                mock.call(*self.args), mock.call(*self.args, normalized=True),
            ])
        self.assertIs(actual_rig, rig)
        self.assertEqual(vertices, 10)
        self.assertEqual(len(warnings), 1)
        self.assertIn("恢复原模型尺寸", warnings[0])

    def test_non_numeric_failure_does_not_retry(self):
        for error in (RuntimeError("拓扑错误"), MemoryError("内存不足")):
            with self.subTest(error=error):
                with mock.patch.dict(self.worker, bind_attempt=mock.Mock(side_effect=error)):
                    with self.assertRaises(type(error)):
                        self.worker["bind_model"](*self.args)
                    self.worker["bind_attempt"].assert_called_once_with(*self.args)

    def test_failed_parent_operation_does_not_use_proxy(self):
        rig = types.SimpleNamespace(data=types.SimpleNamespace(bones=[]))
        for parent_set, message in (
            (mock.Mock(side_effect=RuntimeError("父级关系无效")), "父级关系无效"),
            (mock.Mock(return_value={"CANCELLED"}), "Blender 未完成骨架父级设置"),
        ):
            with self.subTest(message=message):
                bpy = mock.Mock()
                bpy.ops.object.parent_set = parent_set
                with mock.patch.dict(self.worker, bpy=bpy, select_objects=mock.Mock(),
                                     fully_weighted=mock.Mock(), weights_from_proxy=mock.Mock()):
                    with self.assertRaisesRegex(RuntimeError, message):
                        self.worker["generate_weights"]([object()], rig, 0.0005)
                    self.worker["fully_weighted"].assert_not_called()
                    self.worker["weights_from_proxy"].assert_not_called()

    def test_completed_parent_operation_uses_proxy_for_incomplete_heat_weights(self):
        bpy = mock.Mock()
        bpy.ops.object.parent_set.return_value = {"FINISHED"}
        meshes = [object()]
        rig = types.SimpleNamespace(data=types.SimpleNamespace(bones=[]))
        with mock.patch.dict(self.worker, bpy=bpy, select_objects=mock.Mock(),
                             fully_weighted=mock.Mock(side_effect=[False, True]),
                             weights_from_proxy=mock.Mock()):
            warnings = self.worker["generate_weights"](meshes, rig, 1.0)
            self.worker["weights_from_proxy"].assert_called_once_with(meshes, rig, 1.0)
            self.assertEqual(len(warnings), 1)

    def test_dirty_scene_is_rejected_before_reloading(self):
        bpy = mock.Mock()
        bpy.ops.wm.read_factory_settings.return_value = {"FINISHED"}
        bpy.data.objects = [object()]
        with mock.patch.dict(self.worker, bpy=bpy, load_model=mock.Mock()):
            with self.assertRaises(RuntimeError):
                self.worker["load_geometry"](self.model)
            bpy.ops.wm.read_factory_settings.assert_called_once_with(use_empty=True)
            self.worker["load_model"].assert_not_called()

    def test_reference_import_reports_actual_blender_recursion(self):
        document = {"animations": [{}], "skins": [{}]}
        recursion = (
            RecursionError("maximum recursion depth exceeded"),
            RuntimeError(
                "Error: Python: Traceback (most recent call last):\n"
                '  File "C:\\Blender\\io_scene_gltf2\\blender\\imp\\vnode.py", in add_nodes_to_scene\n'
                "RecursionError: maximum recursion depth exceeded"
            ),
        )
        for error in recursion:
            with self.subTest(error=error):
                with mock.patch.dict(self.worker, glb_document=mock.Mock(return_value=document),
                                     import_glb=mock.Mock(side_effect=error)):
                    with self.assertRaisesRegex(RuntimeError, "节点递归深度限制") as result:
                        self.worker["load_reference"](self.reference)
                    self.assertIs(result.exception.__cause__, error)

        other = RuntimeError("Blender 导入没有可用场景或发生其他错误")
        with mock.patch.dict(self.worker, glb_document=mock.Mock(return_value=document),
                             import_glb=mock.Mock(side_effect=other)):
            with self.assertRaises(RuntimeError) as result:
                self.worker["load_reference"](self.reference)
            self.assertIs(result.exception, other)

    def test_reference_accepts_plain_and_legacy_hips_without_renaming(self):
        document = {"animations": [{}], "skins": [{}]}
        for name in ("Hips", "mixamorig:Hips"):
            rig = mock.Mock(type="ARMATURE")
            rig.data.bones = {name: object()}
            rig.pose.bones = []
            with self.subTest(name=name), mock.patch.dict(
                self.worker, bpy=mock.Mock(), glb_document=mock.Mock(return_value=document),
                import_glb=mock.Mock(return_value={rig}),
            ):
                self.assertIs(self.worker["load_reference"](self.reference), rig)
                self.assertEqual(list(rig.data.bones), [name])

    def test_wrist_walk_follows_each_direct_child_at_any_depth(self):
        def bone(name):
            return types.SimpleNamespace(name=name, children=[])

        wrist = bone("mixamorig:LeftHand")
        other_finger = bone("mixamorig:LeftHandThumb1")
        wrist.children.append(other_finger)
        previous = wrist
        chain = []
        for index in range(4097):
            child = bone(f"mixamorig:Finger{index}")
            chain.append(child.name)
            previous.children.append(child)
            previous = child

        walked = [bone.name for bone in self.worker["bone_descendants"](wrist)]
        self.assertCountEqual(walked, [other_finger.name, *chain])

    def test_deep_auxiliary_bones_follow_original_parent_offsets(self):
        class QuarterTurn:
            def __matmul__(self, value):
                return value * 1j

        # 在逆序容器中先访问最深的叶子，迫使一次遍历完整父链。
        hips = types.SimpleNamespace(name="mixamorig:Hips", parent=None)
        bones = [types.SimpleNamespace(name="mixamorig:Base", parent=None)]
        for index in range(4097):
            bones.append(types.SimpleNamespace(name=f"mixamorig:J{index}", parent=bones[-1]))
        ordered = {bone.name.removeprefix("mixamorig:"): bone for bone in reversed(bones)}
        ordered["Hips"] = hips
        source = {bone.name.removeprefix("mixamorig:"): index * (1 + 2j)
                  for index, bone in enumerate([hips, *bones])}
        fit_heads = self.worker["fit_auxiliary_heads"]
        for seed in ({"Hips": 10 + 5j}, {"Hips": 10 + 5j, "J21": 40 - 9j}):
            with self.subTest(seed=seed):
                fitted = seed.copy()
                fit_heads(ordered, source, fitted, QuarterTurn(), 0.5)
                previous = source["Hips"]
                expected = fitted["Hips"]
                for bone in bones:
                    name = bone.name.removeprefix("mixamorig:")
                    expected = seed.get(name, expected + (source[name] - previous) * 0.5j)
                    self.assertEqual(fitted[name], expected)
                    previous = source[name]


class BlenderWideWeightsTests(unittest.TestCase):
    def setUp(self):
        try:
            import numpy
        except ImportError:
            numpy = None
        self.numpy = numpy
        modules = {"bpy": types.SimpleNamespace(), "numpy": numpy or types.SimpleNamespace()}
        with mock.patch.dict(sys.modules, modules):
            self.adapter = runpy.run_path(str(Path(__file__).with_name("blender_wide_skin.py")))

    @staticmethod
    def vertex(*pairs):
        return types.SimpleNamespace(groups=[types.SimpleNamespace(group=group, weight=weight)
                                             for group, weight in pairs])

    @staticmethod
    def mesh(vertices, used, groups):
        return types.SimpleNamespace(
            vertex_groups=[types.SimpleNamespace(index=index, name=name) for index, name in enumerate(groups)],
            data=types.SimpleNamespace(vertices=vertices,
                                       loops=[types.SimpleNamespace(vertex_index=index) for index in used]),
        )

    def test_export_weights_filter_tiny_weights_and_keep_equal_weight_order(self):
        filter_weights = self.adapter["export_influences"]
        vertex = self.vertex((2, 0.2), (1, 0.2), (4, 0.00011), (0, 0.99), (3, 0.0001),
                             (5, 0.00009), (6, 0.2))
        groups = [None, 3, 9, 65536, 65537, 65538, 2]
        self.assertEqual(filter_weights(vertex, groups, 4), [(9, 0.2), (3, 0.2), (2, 0.2), (65537, 0.00011)])
        self.assertEqual(filter_weights(vertex, groups, 2), [(9, 0.2), (3, 0.2)])

    def test_wide_route_requires_a_retained_weight_on_an_exported_face(self):
        route = self.adapter["has_wide_influence"]
        slots = {"a": 0, "b": 1, "c": 2, "d": 3, "wide": 65536}
        vertices = [
            self.vertex((0, 0.9), (1, 0.8), (2, 0.7), (3, 0.6), (4, 0.5)),
            self.vertex((0, 0.9), (4, 0.0001)),
            self.vertex((4, 1.0)),
        ]
        mesh = self.mesh(vertices, [0, 1], slots)
        self.assertFalse(route(mesh, slots, 4))
        vertices[0].groups[-1].weight = 0.71
        self.assertFalse(route(mesh, slots, 2))
        self.assertTrue(route(mesh, slots, 4))
        vertices[0].groups[-1].weight = 0.5
        mesh.data.loops.append(types.SimpleNamespace(vertex_index=2))
        self.assertTrue(route(mesh, slots, 4))

    def test_weight_sidecar_matches_f32_normalization_and_keeps_unused_empty_index(self):
        if self.numpy is None:
            self.skipTest("需要 NumPy 核对 Blender 的 float32 权重布局")
        slots = {"root": 2, "high": 65536}
        mesh = self.mesh([self.vertex((0, 0.23), (1, 0.6), (2, 0.8)), self.vertex()],
                         [0], ("root", "high", "非关节组"))
        payload = b"".join(self.adapter["weight_blocks"](mesh, slots, 4))
        self.assertEqual(struct.unpack_from("<4sIII", payload), (b"FRW1", 2, 2, 4))
        forecast = self.numpy.array([0.6, 0.23, 0.0, 0.0], dtype=self.numpy.float32)
        forecast /= forecast.sum()
        self.assertEqual(payload[16:32], struct.pack("<4I", 65536, 2, 0, 0))
        self.assertEqual(payload[32:48], forecast.astype("<f4").tobytes())
        self.assertEqual(payload[48:], bytes(32))


if __name__ == "__main__":
    unittest.main()
