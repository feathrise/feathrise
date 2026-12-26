//! 关节换坐标系时按常量基变换整个轨道。平移的导数不加静态偏移，四元数切线不能归一化。
use super::*;
use crate::data::{reader::read_accessor, writer::append_accessor};
use bevy::math::Mat3;

#[derive(Clone, Copy)]
pub(super) enum JointFrame {
    Parent(Transform),
    Rest { before: Transform, offset: Vec3, rotation: Quat },
}

impl JointFrame {
    pub(super) fn check_scale(self, scale: Vec3) -> Result<(), String> {
        if let Self::Rest { rotation, .. } = self {
            // 非等比缩放仅在可与滚转交换时允许；对每个缩放值和样条导数检查同一线性条件。
            let (s, r) = (Mat3::from_diagonal(scale), Mat3::from_quat(rotation));
            if !(r * s).abs_diff_eq(s * r, 1e-5) {
                return Err("当前非等比缩放会使关节调整产生剪切".into());
            }
        }
        Ok(())
    }

    fn changes(self, path: &str) -> Result<bool, String> {
        Ok(match (self, path) {
            (_, "weights") => false,
            (Self::Rest { offset, .. }, "translation") => offset != Vec3::ZERO,
            (Self::Rest { offset, rotation, .. }, "rotation" | "scale") =>
                offset != Vec3::ZERO || rotation != Quat::IDENTITY,
            (Self::Parent(_), "translation") => true,
            (Self::Parent(t), "scale" | "rotation") => {
                if !uniform(t.scale) { return Err("父空间包含非等比缩放，无法无损换算旋转或缩放动画".into()); }
                if path == "scale" { t.scale != Vec3::ONE } else { t.rotation != Quat::IDENTITY }
            }
            _ => return Err("关节含无法换算的动画属性".into()),
        })
    }

    fn convert(self, path: &str, values: &mut [f32], cubic: bool) -> Result<(), String> {
        // 新动作自带首尾静置键。只有曲线真的转动或缩放了偏移向量，才不能用常量平移补偿。
        if let Self::Rest { before, offset, .. } = self && offset != Vec3::ZERO && path != "translation" {
            let direction = offset.try_normalize().ok_or("静置平移超出有效精度")?;
            let local = before.rotation.inverse() * direction;
            let preserved = if path == "rotation" {
                // q * local = direction * q 对 q 线性，样条切线也要满足同一等式，不能只检查端点。
                let vector = |v: Vec3| Quat::from_xyzw(v.x, v.y, v.z, 0.);
                values.chunks_exact(4).all(|row| {
                    let q = Quat::from_slice(row);
                    (q * vector(local)).abs_diff_eq(vector(direction) * q, 1e-5)
                })
            } else {
                let unscaled = local / before.scale;
                values.chunks_exact(3).enumerate().all(|(i, row)| {
                    let expected = if cubic && i % 3 != 1 { Vec3::ZERO } else { local };
                    (Vec3::from_slice(row) * unscaled).abs_diff_eq(expected, 1e-5)
                })
            };
            if !preserved {
                return Err("该关节已有旋转或缩放动作，平移静置位置会改变运动轨迹，请先保留原位置".into());
            }
        }
        if path == "rotation" {
            let (left, right) = match self {
                Self::Rest { rotation, .. } => (Quat::IDENTITY, rotation),
                Self::Parent(t) => (t.rotation, Quat::IDENTITY),
            };
            for row in values.chunks_exact_mut(4) {
                let value = Quat::from_xyzw(row[0], row[1], row[2], row[3]);
                row.copy_from_slice(&(left * value * right).to_array());
            }
        } else {
            for (i, row) in values.chunks_exact_mut(3).enumerate() {
                let v = Vec3::from_slice(row);
                let result = match self {
                    Self::Rest { .. } if path == "scale" => { self.check_scale(v)?; continue; }
                    Self::Rest { offset, .. } => if cubic && i % 3 != 1 { v } else { v + offset },
                    Self::Parent(frame) if path == "scale" => frame.scale * v,
                    Self::Parent(frame) if cubic && i % 3 != 1 => frame.rotation * (frame.scale * v),
                    Self::Parent(frame) => frame.transform_point(v),
                };
                row.copy_from_slice(&result.to_array());
            }
        }
        if values.iter().any(|v| !v.is_finite()) { return Err("骨骼动画换算超出有限浮点范围".into()); }
        Ok(())
    }
}

fn uniform(scale: Vec3) -> bool {
    scale.abs_diff_eq(Vec3::splat(scale.x), 1e-6)
}

impl BindingEdit {
    pub(super) fn reframe(&mut self, glb: &mut GlbStructure, node: usize, basis: Mat4) -> Result<(), String> {
        if basis == Mat4::IDENTITY { return Ok(()); }
        let frame = decompose(basis)?;
        if uniform(frame.scale) { return self.reframe_uniform(glb, node, frame); }
        let next = decompose(basis * glb.node_transform(node)?.to_matrix())?;
        self.frames.insert(node, JointFrame::Parent(frame));
        glb.write_node_transform(node, next)
    }

    fn reframe_uniform(&mut self, glb: &mut GlbStructure, node: usize, frame: Transform) -> Result<(), String> {
        let rest = glb.node_transform(node)?;
        self.frames.insert(node, JointFrame::Parent(frame));
        glb.write_node_transform(node, Transform { translation: frame.transform_point(rest.translation),
            rotation: frame.rotation * rest.rotation, scale: frame.scale * rest.scale })
    }

    pub(super) fn compensate_tracks(&self, glb: &GlbStructure, draft: &mut Value, output: &mut AppendBuffer)
        -> Result<bool, String> {
        if self.frames.is_empty() && self.removed.is_none() { return Ok(false); }
        let buffers = glb.base_buffers()?;
        let mut changed = false;
        for (clip, animation) in list(&glb.json, "animations")?.iter().enumerate() {
            if let Some(removed) = self.removed
                && animation["extras"][feathrise_scene_content::SCENE_MOTION_MATERIAL_TRACKS_EXTRA]
                    .get(format!("node:{removed}")).is_some() {
                return Err("待删除关节仍被材质动画引用".into());
            }
            for (channel, track) in list(animation, "channels")?.iter().enumerate() {
                let target = &track["target"];
                if target.pointer("/extensions/KHR_animation_pointer").is_some() {
                    return Err("文件含动画指针扩展，无法安全改变骨骼层级".into());
                }
                let Some(node) = target.get("node").map(index_value).transpose()? else { continue; };
                if self.removed == Some(node) && glb.json["nodes"][node]["extras"]["feathrise_joint_bridge"] != true {
                    return Err("待删除关节仍有动作轨道，请先处理关键帧，或改用溶解保留动画".into());
                }
                let Some(&frame) = self.frames.get(&node) else { continue; };
                let path = target["path"].as_str().ok_or("关节动画缺少属性路径")?;
                if !frame.changes(path)? { continue; }
                let mut sampler = object_at(animation, "samplers", index_field(track, "sampler")?)?.clone();
                let accessor = index_field(&sampler, "output")?;
                let original = object_at(&glb.json, "accessors", accessor)?;
                if [track, target, &sampler, original].iter().any(|entry| entry.get("extensions").is_some()) {
                    return Err("关节轨道含扩展，无法安全换算动作".into());
                }
                let cubic = match sampler["interpolation"].as_str().unwrap_or("LINEAR") {
                    "CUBICSPLINE" => true,
                    "LINEAR" | "STEP" => false,
                    _ => return Err("关节轨道的插值方式无法安全换算".into()),
                };
                let dimensions = if path == "rotation" { 4 } else { 3 };
                let input = object_at(&glb.json, "accessors", index_field(&sampler, "input")?)?;
                if index_field(input, "count")?.checked_mul(if cubic { 3 } else { 1 }) != Some(index_field(original, "count")?) {
                    return Err("动作关键帧时间与输出数量不一致".into());
                }
                let mut values = read_accessor(&glb.json, &buffers, accessor, dimensions)?;
                frame.convert(path, &mut values, cubic)?;
                if let JointFrame::Rest { rotation, .. } = frame
                    && (path == "scale" || (path == "rotation" && rotation == Quat::IDENTITY)) { continue; }
                // 动画 sampler 与 accessor 都可能共享。只追加新输出，不改原输入时间和其他通道。
                let index = append_accessor(draft, &mut output.bytes, &values, dimensions, false)?;
                for key in ["name", "extras"] {
                    if let Some(value) = original.get(key) { draft["accessors"][index][key] = value.clone(); }
                }
                sampler["output"] = json!(index);
                let dest = &mut draft["animations"][clip];
                let index = list(dest, "samplers")?.len();
                push(dest, "samplers", sampler);
                dest["channels"][channel]["sampler"] = json!(index);
                changed = true;
            }
        }
        Ok(changed)
    }
}

impl GlbStructure {
    /// 改静置姿态的分支如果已有动作，不能只修正静置帧的逆绑定。
    pub(super) fn branch_has_motion(&self, node: usize) -> Result<bool, String> {
        let clips = list(&self.json, "animations")?;
        if clips.is_empty() { return Ok(false); }
        let branch = subtree_indices(&self.json, node)?;
        for clip in clips {
            for channel in list(clip, "channels")? {
                let target = &channel["target"];
                if target.pointer("/extensions/KHR_animation_pointer").is_some() {
                    return Err("动画指针扩展使骨架动作归属不明确，无法调整静置姿态".into());
                }
                if target.get("node").map(index_value).transpose()?.is_some_and(|node| branch.contains(&node)) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// 关节动画右乘局部轴差，子级和本槽逆绑定左乘同一差的逆。
    /// 子级自身也有动作时，静置姿态和每一帧的世界位置都保持不变。
    pub(super) fn compensate_rest(&mut self, node: usize, before: Transform, pose: Transform,
        edit: &mut BindingEdit) -> Result<(), String> {
        let raw = &self.json["nodes"][node];
        if ["mesh", "camera", "extensions"].iter().any(|key| raw.get(key).is_some()) {
            return Err("关节本身带有模型、相机或扩展，调整静置轴可能改变附件姿态".into());
        }
        if !before.scale.abs_diff_eq(pose.scale, 1e-6) {
            return Err("动画关节不能在调整静置轴时同时修改缩放".into());
        }
        let rotation = if pose.rotation == before.rotation { Quat::IDENTITY }
            else { (before.rotation.inverse() * pose.rotation).normalize() };
        if rotation != Quat::IDENTITY && self.node_extra(node, "feathriseJointLimit")?.is_some() {
            return Err("请先移除所选关节的局部旋转限制，再调整静置轴".into());
        }
        let frame = JointFrame::Rest { before, offset: pose.translation - before.translation, rotation };
        frame.check_scale(pose.scale)?;
        // 静置缩放没有变化且与滚转可交换，父空间差必为刚体变换。直接使用已知旋转，
        // 避免从浮点矩阵重取轴长，把 1.0000001 等舍入误差写回子骨的缩放动画。
        let inverse = Transform::from_rotation(rotation.inverse())
            .with_translation(invert(pose.to_matrix())?.transform_vector3(before.translation - pose.translation));
        self.write_node_transform(node, pose)?;
        edit.frames.insert(node, frame);
        edit.corrections.insert(node, inverse.to_matrix());
        for child in indices(&self.json["nodes"][node], "children")? { edit.reframe_uniform(self, child, inverse)?; }
        Ok(())
    }
}
