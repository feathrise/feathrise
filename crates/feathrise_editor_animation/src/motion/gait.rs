//! 原地步态。每周期左右各走一步。支撑脚沿角色前向匀速后移，摆动脚抬起、越过支撑脚再落下。
use super::{MotionKind, MotionSettings, PoseDraft, PoseProperty, Rig, kinematics};
use bevy::prelude::*;
use feathrise_editor_animation_model::motion::Gait;
use std::f32::consts::PI;

/// 每步支撑段八等分，覆盖触地、承重、经过与蹬地。奔跑另采腾空的起止和最高点。
pub(super) fn phases(kind: MotionKind, settings: MotionSettings) -> Vec<f32> {
    let flight = if kind == MotionKind::Run {
        settings.flight / settings.duration(kind)
    } else {
        0.
    };
    let stance = 0.5 - flight;
    let mut times = Vec::new();
    for offset in [0., 0.5] {
        for i in 0..8 {
            times.push(offset + stance * (i as f32 / 8.));
        }
        if flight > 0. {
            for i in 0..4 {
                times.push(offset + stance + flight * (i as f32 / 4.));
            }
        }
    }
    times
}

fn foot_path(phase: f32, stance: f32, gait: Gait) -> (f32, f32) {
    let extent = gait.step * stance;
    if phase <= stance {
        return (extent - 2. * gait.step * phase, 0.);
    }
    let t = (phase - stance) / (1. - stance);
    // 三次 Hermite 两端速度和支撑段相同，脚跟离地和落地时不突然反向。
    let travel = -extent + 2. * gait.step * (t * t * (3. - 2. * t) - (1. - stance) * t);
    // 跑步蹬离地面要有向上的初速度，否则后脚仍在向后伸，IK 会在腾空中把骨盆拉回地面。
    let arc = (PI * t).sin();
    let lift = if stance < 0.5 { arc } else { arc * arc };
    (travel, gait.lift * lift)
}

impl Rig {
    pub(super) fn step(
        &self,
        pose: &mut PoseDraft,
        turn: Quat,
        gait: Gait,
        phase: f32,
        flight: f32,
    ) -> Result<(), String> {
        let period = 120. / gait.cadence;
        let stance = 0.5 - flight / period;
        let t = phase % 0.5;
        let hips = self.rest.position(self.hips);
        let length = self.sides[0].reach.min(self.sides[1].reach);
        let mut rise = if flight == 0. {
            // 行走时单腿支撑抬高骨盆，双腿交替承重时降低。
            -length * (0.015 + 0.055 * (PI * t / stance).cos().powi(2))
        } else if t <= stance {
            -length * (0.08 + 0.07 * (PI * t / stance).sin().powi(2))
        } else {
            let air = (t - stance) * period;
            -length * 0.08 + 0.5 * 9.81 * air * (flight - air)
        };
        let transfer = self.left * (length * 0.028 * (phase * 2. * PI).sin());
        let mut goals = [Vec3::ZERO; 2];
        for (i, side) in self.sides.iter().enumerate() {
            let (distance, lift) = foot_path((phase + i as f32 * 0.5).fract(), stance, gait);
            let [upper, _, foot] = side.leg.nodes;
            let hip = hips + turn * (self.rest.position(upper) - hips) + transfer;
            let goal = self.rest.position(foot) + self.front * distance + Vec3::Y * lift;
            let delta = goal - hip;
            let height_sq = side.reach.powi(2) - delta.xz().length_squared();
            if height_sq <= 0. || !height_sq.is_finite() {
                return Err("步幅超过实际腿长可达范围，请减小步幅".into());
            }
            // 骨盆两侧采用同一高度，留出轻微屈膝余量，不伸长骨骼去追赶脚底。
            rise = rise.min(delta.y + height_sq.sqrt() * 0.995);
            goals[i] = goal;
        }
        let shift = transfer + Vec3::Y * rise;
        let mut root = self.rest.local[self.hips];
        let parent = self.rest.world[self.hips] * root.to_matrix().inverse();
        root.translation += parent.inverse().transform_vector3(shift);
        let basis = self.rest.rotation(self.hips)?;
        root.rotation = (root.rotation * basis.inverse() * turn * basis).normalize();
        pose.set(self.hips, root, PoseProperty::Translation);
        pose.set(self.hips, root, PoseProperty::Rotation);
        let change = Mat4::from_rotation_translation(turn, hips + shift - turn * hips);
        for (side, goal) in self.sides.iter().zip(goals) {
            let mut chain = side.leg;
            chain.parent = change * chain.parent;
            let [thigh, knee, foot] = chain.nodes;
            if goal.y >= chain.parent.transform_point3(chain.local[0].translation).y {
                return Err("抬脚目标高于髋关节，请降低抬脚高度或缩短步幅".into());
            }
            let ([a, b], outside) = kinematics::solve_with_pole(chain, goal, Some(self.front))?;
            if outside {
                return Err("脚掌目标超出两节腿骨可达范围".into());
            }
            let mut ankle = chain.local[2];
            let parent = chain.parent.to_scale_rotation_translation().1.normalize();
            ankle.rotation = ((parent * a.rotation * b.rotation).inverse()
                * self.rest.rotation(foot)?)
            .normalize();
            for (node, value) in [(thigh, a), (knee, b), (foot, ankle)] {
                pose.set(node, value, PoseProperty::Rotation);
            }
        }
        Ok(())
    }
}
