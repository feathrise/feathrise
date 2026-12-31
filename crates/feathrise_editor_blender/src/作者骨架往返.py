# Feathrise 建模会话的骨架来源与静置编辑。由作者网格往返.py 加载，依赖 Blender 内置 bpy、mathutils。
import re

import bpy
from mathutils import Matrix
from io_scene_gltf2.blender.com.data_path import get_channelbag_for_slot


# Blender Z 向上，GLB Y 向上。轴变换与官方导出器一致。旧骨骼只比较导入后的差量，
# 导入器为方便查看而重新定向的显示骨轴、自动补名和逆绑定修正均不作为用户修改。
_Y_UP = Matrix(((1, 0, 0, 0), (0, 0, 1, 0), (0, -1, 0, 0), (0, 0, 0, 1)))
_POSE = re.compile(r'^pose\.bones\["((?:[^"\\]|\\.)*)"\]')


def _columns(matrix):
    return [v for column in matrix.col for v in column]


def _rotation(bone):
    return {"QUATERNION": "rotation_quaternion", "AXIS_ANGLE": "rotation_axis_angle"}.get(
        bone.rotation_mode, "rotation_euler")


def _pose(bone):
    return {key: tuple(getattr(bone, key)) for key in ("location", _rotation(bone), "scale")}


def _state(bone, editor_fields, driven):
    # 仅略过当前片段确实在驱动的分量。手动摆姿势、改约束等仍须拒绝。
    pose = _pose(bone)
    for (key, index), value in driven.get(bone.name, {}).items():
        if key in pose and 0 <= index < len(pose[key]) and pose[key][index] == value:
            channel = list(pose[key])
            channel[index] = None
            pose[key] = tuple(channel)
    return (pose, bone.bone.use_deform, bone.bone.inherit_scale,
            editor_fields(bone), editor_fields(bone.bone),
            tuple((c.type, c.name, c.influence) for c in bone.constraints))


class AuthorSkeleton:
    def __init__(self, source, metadata, editor_fields):
        self.marker = metadata.marker
        self.editor_fields = editor_fields
        self.joints = {i for skin in source.get("skins", ()) for i in skin["joints"]}
        metadata.origins.update(self.joints)

    @staticmethod
    def export_pose():
        # 官方导出器会切动作并复位未打键的姿势分量，必须在差量检查及连续保存前还给作者。
        return [(bone, _pose(bone)) for rig in bpy.context.scene.objects if rig.type == "ARMATURE"
                and rig.animation_data for bone in rig.pose.bones]

    @staticmethod
    def restore_pose(snapshot):
        for bone, channels in snapshot:
            for key, value in channels.items():
                if tuple(getattr(bone, key)) != value:
                    setattr(bone, key, value)

    @staticmethod
    def driven(obj):
        # 对象和姿势骨使用同一套活动曲线判定，静音的整组和单条曲线都不算驱动。
        data = obj.animation_data
        result = {}
        if data and data.action and data.action_slot and data.action_blend_type == "REPLACE" and data.action_influence == 1:
            bag = get_channelbag_for_slot(data.action, data.action_slot)
            frame = bpy.context.scene.frame_current_final
            for curve in bag.fcurves if bag else ():
                match = _POSE.match(curve.data_path)
                if not curve.mute and not (curve.group and curve.group.mute):
                    name = bpy.utils.unescape_identifier(match[1]) if match else None
                    channel = curve.data_path[match.end():].removeprefix(".") if match else curve.data_path
                    result.setdefault(name, {})[channel, curve.array_index] = curve.evaluate(frame)
        return result

    def _origin(self, bone):
        if bone is None:
            return None
        key = bone.bone.get(self.marker)
        if key != bone.get(self.marker):
            raise ValueError(f"{bone.name} 的骨骼来源标记不一致，不能确认关节身份")
        return key

    def freeze(self):
        self.rigs, self.actions, self.current = {}, {}, {}
        for rig in bpy.context.scene.objects:
            if rig.type != 'ARMATURE':
                continue
            self.current[rig.session_uid] = rig
            skeleton = {}
            driven = self.driven(rig)
            for bone in rig.pose.bones:
                token = self._origin(bone)
                if token is None:
                    # 导入器有时把包裹节点作为辅助骨骼。它没有关节槽，不能作为新骨骼写回。
                    token = f"wrapper:{rig.session_uid}:{len(skeleton)}"
                    bone[self.marker] = bone.bone[self.marker] = token
                if token in skeleton:
                    raise ValueError(f"{bone.name} 的原骨骼身份重复")
                skeleton[token] = (bone.name, self._origin(bone.parent), bone.bone.matrix_local.copy(),
                                   bone.bone.length, _state(bone, self.editor_fields, driven))
            self.rigs[rig.session_uid] = (rig.data.session_uid, skeleton)
            anim = rig.animation_data
            if anim:
                actions = [s.action for t in anim.nla_tracks for s in t.strips] + [anim.action]
                for action in actions:
                    if action:
                        self.actions.setdefault(action.session_uid, set()).add(rig.session_uid)

    def parent_bone(self, obj):
        if obj.parent_bone and obj.parent and obj.parent.session_uid in self.rigs:
            token = self._origin(obj.parent.pose.bones.get(obj.parent_bone))
            if token in self.rigs[obj.parent.session_uid][1]:
                return token
        return obj.parent_bone

    def curve_path(self, action, path):
        # 改名会带着 Blender 曲线的 RNA 路径一起变。只消除唯一指向原骨骼的改名，
        # 轨道修改和多个骨架共用同一动作时仍由动作核验器检查原始路径。
        owners = self.actions.get(action.session_uid)
        match = _POSE.match(path)
        if match and owners and len(owners) == 1:
            uid = next(iter(owners))
            rig = self.current.get(uid)
            if rig:
                name = bpy.utils.unescape_identifier(match[1])
                token = self._origin(rig.pose.bones.get(name))
                if token in self.rigs[uid][1]:
                    return uid, token, path[match.end():]
        return path

    def changes(self):
        rows, touched = [], set()
        next_id = -1
        self.current = {}
        self.added = {}
        for rig in bpy.context.scene.objects:
            if rig.type != 'ARMATURE':
                continue
            self.current[rig.session_uid] = rig
            source = self.rigs.get(rig.session_uid)
            if not source or rig.data.session_uid != source[0]:
                raise ValueError("骨架数据已替换，无法确认原有关节")
            if rig.mode == 'EDIT':
                rig.update_from_editmode()
            original = source[1]
            driven = self.driven(rig)
            keys, seen = {}, set()
            for bone in rig.pose.bones:
                token = self._origin(bone)
                if token is None:
                    token = next_id
                    next_id -= 1
                    self.added.setdefault(rig.session_uid, {})[bone.name] = token
                elif token in seen or token not in original:
                    raise ValueError(f"{bone.name} 的来源重复或已改变，请撤销复制或恢复骨骼来源")
                keys[bone.name] = token
                seen.add(token)
            if original.keys() - seen and any(isinstance(k, int) for k in seen):
                raise ValueError("无法区分丢失来源和同时增删的骨骼，请分次交回后再编辑")
            # Blender 的姿势骨列表按父子顺序排列，新增父级先取得本次会话的临时负编号。
            base = _Y_UP @ rig.matrix_world
            for bone in rig.pose.bones:
                token = keys[bone.name]
                parent = keys[bone.parent.name] if bone.parent else None
                matrix = bone.bone.matrix_local
                if isinstance(token, int):
                    if parent is None or bone.constraints or bone.matrix_basis != Matrix.Identity(4):
                        raise ValueError("新增骨骼须有父关节，且不能同时带有未回传的姿势或约束")
                    if isinstance(parent, str) and not parent.isdigit():
                        raise ValueError("新骨骼必须连接到可识别的父关节")
                    rows.append([token, bone.name, int(parent), _columns(base @ matrix @ _Y_UP), False])
                    continue
                name, previous_parent, before, length, state = original[token]
                changed = matrix != before
                if _state(bone, self.editor_fields, driven) != state:
                    raise ValueError(f"{name} 的姿势、变形选项、编辑器属性或约束已改变，请在 Feathrise 中编辑")
                if not changed and abs(length - bone.bone.length) > 1e-6 and not bone.children:
                    raise ValueError(f"{name} 的末端显示长度没有对应的 GLB 关节，请移动子关节或添加子骨骼")
                if not changed and name == bone.name and previous_parent == parent:
                    continue
                if not token.isdigit() or int(token) not in self.joints or token in touched:
                    raise ValueError(f"{name} 的骨骼来源不唯一，不能编辑辅助骨骼")
                touched.add(token)
                new_parent = None
                if previous_parent != parent:
                    if parent is None or (isinstance(parent, str) and not parent.isdigit()):
                        raise ValueError(f"{name} 不能脱离原蒙皮或改挂到辅助骨骼")
                    new_parent = int(parent)
                delta = _columns(base @ matrix @ before.inverted() @ base.inverted()) if changed else None
                rows.append([int(token), bone.name if name != bone.name else None, new_parent, delta, False])
            for token in reversed(original):
                if token in seen:
                    continue
                if not token.isdigit() or int(token) not in self.joints or token in touched:
                    raise ValueError("无法确认被删除的原骨骼")
                touched.add(token)
                rows.append([int(token), None, None, None, True])
        return rows
