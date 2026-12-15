# 仅由 Feathrise 的 Blender 网格会话加载。依赖 Blender 内置 glTF 扩展和 NumPy。
# 导出器会把非整帧截短，按动作名称重排。仅在同一骨架、动作和曲线均未编辑时复用原采样。
import copy
import hashlib

import bpy
import numpy as np
from io_scene_gltf2.blender.com.data_path import get_channelbag_for_slot
from io_scene_gltf2.io.com import gltf2_io
from io_scene_gltf2.io.exp.binary_data import BinaryData as ExportData
from io_scene_gltf2.io.imp.gltf2_io_binary import BinaryData


def rig_state(scene):
    rigs = [o for o in scene.objects if o.type == "ARMATURE"]
    if len(rigs) != 1:
        return None
    rig = rigs[0]
    if (not rig.animation_data or rig.animation_data.drivers or rig.constraints
            or any(b.constraints for b in rig.pose.bones)):
        return None
    bones = tuple((b.name, b.parent and b.parent.name, b.rotation_mode,
                   tuple(tuple(row) for row in b.bone.matrix_local)) for b in rig.pose.bones)
    return rig, (rig.session_uid, rig.data.session_uid, scene.render.fps, scene.render.fps_base, bones)


def action_state(rig, name):
    track = rig.animation_data.nla_tracks.get(name)
    if not track or len(track.strips) != 1 or not track.mute:
        return None
    strip = track.strips[0]
    action = strip.action
    if (not action or len(action.slots) != 1 or len(action.layers) != 1
            or len(action.layers[0].strips) != 1 or strip.modifiers or strip.fcurves):
        return None
    bag = get_channelbag_for_slot(action, strip.action_slot)
    if not bag:
        return None
    sha = hashlib.sha256()
    for curve in bag.fcurves:
        # 曲线改成贝塞尔、有修改器或烘焙采样时一律采用 Blender 的实际求值结果。
        if (curve.modifiers or curve.sampled_points or curve.mute or (curve.group and curve.group.mute)
                or any(p.interpolation not in ("LINEAR", "CONSTANT") for p in curve.keyframe_points)):
            return None
        sha.update(repr((curve.data_path, curve.array_index, curve.extrapolation,
                         tuple(p.interpolation for p in curve.keyframe_points))).encode())
        points = np.empty(len(curve.keyframe_points) * 2, dtype=np.float32)
        curve.keyframe_points.foreach_get("co", points)
        sha.update(points)
    timing = (strip.frame_start, strip.frame_end, strip.action_frame_start, strip.action_frame_end,
              strip.scale, strip.repeat, strip.use_reverse, strip.mute)
    return action.session_uid, action.name, tuple(action.frame_range), timing, sha.digest()


def original_clip(gltf, source):
    # 通过官方 glTF 访问器读写。仅缓存动作采样，不持有整份 GLB。
    clip = gltf2_io.Animation.from_dict(source.to_dict())
    for sampler in clip.samplers:
        for field in ("input", "output"):
            index = getattr(sampler, field)
            accessor = copy.copy(gltf.data.accessors[index])
            if accessor.component_type != 5126 or accessor.extensions:
                return None
            accessor.buffer_view = ExportData(BinaryData.decode_accessor(gltf, index).tobytes())
            accessor.byte_offset = None
            accessor.sparse = None
            setattr(sampler, field, accessor)
    return clip


def joint_map(original, candidates):
    # 同名只产生候选。每个关节都须唯一，对应的父子层级与局部 TRS 必须通过核对。
    nodes = {joint.name: joint for joint in candidates}
    if len(nodes) != len(original) or len(nodes) != len(candidates):
        return None
    mapping = {}
    for index, old in original.items():
        new = nodes.get(old.name)
        if new is None or old.matrix is not None or new.matrix is not None:
            return None
        if {original[c].name for c in old.children or [] if c in original} != {
                c.name for c in new.children or [] if c.name in nodes}:
            return None
        for key, default in (("translation", [0] * 3), ("scale", [1] * 3), ("rotation", [0, 0, 0, 1])):
            x, y = np.array(getattr(old, key) or default), np.array(getattr(new, key) or default)
            if key == "rotation" and np.dot(x, y) < 0:
                x = -x
            # 同一骨架已经按 Blender 静置矩阵逐值核过，局部 TRS 再允许浮点分解尾差。
            if not np.allclose(x, y, rtol=0, atol=0.000005):
                return None
        mapping[index] = new
    return mapping


class RigClips:
    def __init__(self, scene, gltf):
        self.clips = {}
        state = rig_state(scene)
        data = gltf.data
        if not state or len(data.skins) != 1:
            return
        rig, self.rig = state
        self.joints = {i: data.nodes[i] for i in data.skins[0].joints}
        if len(set(n.name for n in self.joints.values())) != len(self.joints):
            return
        for source in data.animations:
            if (not source.name or source.name != source.track_name or source.extensions
                    or not all(c.target.node in self.joints and c.target.path in ("translation", "rotation", "scale")
                               for c in source.channels)):
                continue
            signature = action_state(rig, source.track_name)
            if signature:
                clip = original_clip(gltf, source)
                if clip:
                    self.clips[source.name] = signature, clip

    def restore(self, animations):
        if not self.clips:
            return
        names = [a.name for a in animations]
        if len(names) != len(set(names)):
            return
        # 同一组唯一名称可恢复片段顺序。即使改过曲线或骨架，也不让按序选片跳到别的动作。
        if self.clips.keys() == set(names):
            order = {name: i for i, name in enumerate(self.clips)}
            animations.sort(key=lambda a: order[a.name])
        state = rig_state(bpy.context.scene)
        if not state or state[1] != self.rig:
            return
        for index, candidate in enumerate(animations):
            entry = self.clips.get(candidate.name)
            if not entry or entry[0] != action_state(state[0], candidate.name):
                continue
            joints = {id(c.target.node): c.target.node for c in candidate.channels if c.target.node}
            mapping = joint_map(self.joints, list(joints.values()))
            if not mapping:
                continue
            # 仅复用已核实的原曲线。绑定到本次导出对象，由官方导出器分配新的节点和二进制索引。
            clip = copy.deepcopy(entry[1])
            for channel in clip.channels:
                channel.target.node = mapping[channel.target.node]
            animations[index] = clip
