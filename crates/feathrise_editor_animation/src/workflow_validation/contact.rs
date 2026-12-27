//! 在独占夹具上复量已发布的两份曲线。只做正向采样，不调用接触校正或猜测新的支撑区间。
use super::{AnimationDocument, clip_world};
use crate::data::Clip;
pub use crate::kinematics::contact::fixture;
use bevy::prelude::*;
use feathrise_editor_animation_model::retarget::contact::ContactReport;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Case {
    Walk,
    Run,
    Sword,
    Limited,
    Unreachable,
}

impl Case {
    pub fn read(mode: &str) -> Option<Self> {
        Some(match mode {
            "contact-walk" => Self::Walk,
            "contact-run" => Self::Run,
            "contact-sword" => Self::Sword,
            "contact-limited" => Self::Limited,
            "contact-reach" => Self::Unreachable,
            _ => return None,
        })
    }

    pub fn sword(self) -> bool {
        !matches!(self, Self::Walk | Self::Run)
    }
    pub fn locate(self) -> bool {
        matches!(self, Self::Limited | Self::Unreachable)
    }
    pub fn grip_distance(self) -> f32 {
        if self == Self::Unreachable { 3. } else { 0.25 }
    }
}

/// 对照相机实际接收的线带和发布姿势。仅有蓝色顶点不够，跑出画布或落在近裁面后的骨架必须拒绝。
pub fn screen(world: &World, comparing: bool) -> Option<Value> {
    use feathrise_editor_animation_model::{gizmo::GizmoCamera, media::AssetPreviewState, preview::PreviewRuntime};
    let runtime = world.get_resource::<PreviewRuntime>()?;
    let pose = runtime.published_pose.as_deref()?;
    let camera = runtime.published_skeleton_view?.camera;
    let entity = world.get_resource::<AssetPreviewState>()?.camera?;
    if camera != GizmoCamera::from_projection(world.get(entity)?, world.get(entity)?, camera.size, camera.inverse_scale)? {
        return None;
    }
    let pixel = |point| {
        let p = camera.project(point)?;
        (p.abs().max_element() < 0.5).then_some((p + Vec2::splat(0.5)) * camera.size)
    };
    let blue = LinearRgba::from(Color::srgb(0.25, 0.65, 1.));
    let red = LinearRgba::from(Color::srgb(1., 0.08, 0.03));
    let mut counts = [0_usize; 2];
    let mut bounds = [Rect::EMPTY; 2];
    for (point, color) in crate::skeleton::vertices(world) {
        let side = usize::from(color != blue);
        counts[0] += usize::from(color == blue);
        counts[1] += usize::from(color == red);
        bounds[side] = bounds[side].union_point(pixel(point)?);
    }
    // 关节落到相机后方时原轮廓生成会跳过它，故还要独立检查头、两腕、两脚与掌心。
    let check = |world: &[Mat4], shift| {
        [3, 6, 9, 12, 15, 17, 18].into_iter().try_for_each(|node| {
            pixel(world.get(node)?.w_axis.truncate() + shift).map(|_| ())
        })
    };
    check(&pose.world, Vec3::ZERO)?;
    if comparing {
        let (source, shift) = pose.reference_layer(camera)?;
        check(&source.world, shift)?;
        if bounds[0].is_empty() || bounds[0].max.x >= bounds[1].min.x { return None; }
    }
    if bounds[1].is_empty() || (counts[0] > 0) != comparing { return None; }
    let rect = |r: Rect| [r.min.x, r.min.y, r.max.x, r.max.y];
    Some(json!({"canvas":camera.size.to_array(), "target":rect(bounds[1]),
        "source":comparing.then(|| rect(bounds[0])), "colors":counts}))
}

pub fn landmarks(pose: &[Mat4], root: Mat4) -> Option<[[f32; 3]; 5]> {
    let inverse = root.inverse();
    let point = |i: usize| {
        Some(
            inverse
                .transform_point3(pose.get(i)?.w_axis.truncate())
                .to_array(),
        )
    };
    Some([point(0)?, point(12)?, point(15)?, point(17)?, point(18)?])
}

/// 步态取两个确定处于支撑期的时刻。剑招只含 STEP，逐段核对实际剑位及换段前一刻。
pub fn distances(
    case: Case,
    source: &AnimationDocument,
    target: &AnimationDocument,
    clip: &Clip,
) -> Result<[f32; 2], String> {
    let mut peak = [0_f32; 2];
    let ratio = 0.94 / 0.84;
    if case.sword() {
        for time in [0., 0.375_f32.next_down(), 0.375, 1.] {
            let original = clip_world(source, &source.clips[0], time);
            let world = clip_world(target, clip, time);
            let offset = (original[17].w_axis - original[1].w_axis).truncate();
            let goal = world[0].w_axis.truncate() + Quat::from_rotation_y(-0.8) * offset * ratio;
            let other = world[17].transform_point3(Vec3::X * case.grip_distance());
            peak[0] = peak[0].max(world[17].w_axis.truncate().distance(goal));
            peak[1] = peak[1].max(world[18].w_axis.truncate().distance(other));
        }
    } else {
        for (side, foot) in [12, 15].into_iter().enumerate() {
            let point = |phase: f32| {
                let t = phase + side as f32 * 0.5;
                let world = clip_world(target, clip, t * clip.duration());
                // 只有原地动作需要加回已知的整段步幅，跑步的前进量已在根轨中。
                world[foot].w_axis.truncate()
                    + if case == Case::Walk {
                        Vec3::Z * ratio * t
                    } else {
                        Vec3::ZERO
                    }
            };
            peak[side] = point(0.10).distance(point(0.25));
        }
    }
    if !peak.iter().all(|v| v.is_finite()) {
        return Err("接触复量结果无效".into());
    }
    Ok(peak)
}

/// 报告保存全片采样峰值，实测保留独立的支撑点或握把距离。脚部两项的取样口径不同。
pub fn inspect(
    case: Case,
    source: &AnimationDocument,
    target: &AnimationDocument,
    before: &Clip,
    after: &Clip,
    report: &ContactReport,
) -> Result<Value, String> {
    let pair = if case.sword() {
        [
            report.primary.ok_or("未报告主握把")?,
            report.secondary.ok_or("未报告副握把")?,
        ]
    } else {
        report.slip.ok_or("未报告左右脚滑移")?
    };
    let before_m = distances(case, source, target, before)?;
    let after_m = distances(case, source, target, after)?;
    for (i, d) in pair.iter().enumerate() {
        if !d.before.is_finite() || !d.after.is_finite() {
            return Err("接触报告含无效数值".into());
        }
        if case.sword()
            && ((before_m[i] - d.before).abs() > 2e-5 || (after_m[i] - d.after).abs() > 2e-5)
        {
            return Err(format!("握把 {i} 的实际误差与面板报告不同"));
        }
        let constrained = matches!((case, i), (Case::Limited, 0) | (Case::Unreachable, 1));
        if !constrained
            && (d.after >= d.before
                || after_m[i] >= before_m[i]
                || after_m[i] >= if case.sword() { 0.001 } else { 0.005 })
        {
            return Err(format!(
                "第 {i} 侧未改善，报告 {d:?}，复量 {before_m:?} → {after_m:?}"
            ));
        }
    }
    // 定位操作从末帧回到首处。要求被标红的就是本用例要验的手，不能由另一处残差代替。
    let first = report.misses.first();
    let limited = first.is_some_and(|m| m.node == 17 && m.limited && m.residual > 0.01);
    let remote = first.is_some_and(|m| m.node == 18 && m.clamped && m.residual > 1.);
    if case == Case::Limited && !limited || case == Case::Unreachable && !remote {
        return Err("缺少主手触发限位或副手超出可达范围的证据".into());
    }
    let before_end = landmarks(
        &clip_world(target, before, before.duration()),
        Mat4::IDENTITY,
    )
    .ok_or("修正前缺少接触关节")?;
    Ok(
        json!({"summary":report.summary(), "before_end":before_end, "peak_m":pair.map(|p| [p.before,p.after]),
        "before_m":before_m, "after_m":after_m, "limited":limited, "remote":remote,
        "miss_count":report.misses.len(), "first":first.map(|m|
        json!({"time":m.time,"node":m.node,"part":m.part,"residual_m":m.residual,
        "limited":m.limited,"clamped":m.clamped}))}),
    )
}
