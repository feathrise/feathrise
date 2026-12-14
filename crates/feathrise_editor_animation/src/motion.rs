//! 在原生动画后台任务中，将人形的真实静置骨架烘焙为可手改的循环姿势。
mod gait;
#[cfg(test)]
mod tests;

use super::{
    composition,
    data::AnimationDocument,
    editing, kinematics,
    resources::Edit,
    retarget::{RestFrame, lateral, named_bones},
    types::{PoseChain, PoseDraft, PoseProperty},
};
use bevy::prelude::*;
use feathrise_editor_animation_model::motion::{MotionKind, MotionRequest, MotionSettings};
use std::f32::consts::TAU;

struct Side {
    arm: PoseChain,
    leg: PoseChain,
    reach: f32,
    sign: f32,
}

struct Rig {
    rest: RestFrame,
    hips: usize,
    torso: usize,
    head: usize,
    left: Vec3,
    front: Vec3,
    sides: [Side; 2],
}

impl Rig {
    fn read(doc: &AnimationDocument) -> Result<Self, String> {
        if !doc.can_create_clip() || doc.skin_preview_topology().is_empty() {
            return Err("请先打开可写的已绑骨人形 GLB".into());
        }
        let (skin, _) = doc.scene_skin();
        let names = named_bones(&doc.nodes, |i| skin[i])?;
        let rest = RestFrame::new(&doc.nodes);
        let left = lateral(&rest, &names).ok_or("无法从双肩确定人形朝向")?;
        let hips = names["Hips"];
        let torso = names["Spine"];
        let head = names["Head"];
        // 躯干允许包含静置辅助关节；手脚由公共两节 IK 直接驱动，不能猜测跨层关节。
        let below = |mut node: usize, parent: usize| -> Result<(), String> {
            while let Some(i) = doc.nodes[node].parent {
                if i == parent {
                    return Ok(());
                }
                node = i;
            }
            Err("躯干与四肢不属于同一人形骨架".to_owned())
        };
        below(torso, hips)?;
        below(head, torso)?;
        let side = |prefix: &str, sign| -> Result<Side, String> {
            let limb = |parts: [&str; 3]| -> Result<PoseChain, String> {
                let nodes = parts.map(|part| names[format!("{prefix}{part}").as_str()]);
                let chain =
                    kinematics::chain(doc, nodes[2], &rest.local, &rest.world, Mat4::IDENTITY)?;
                if nodes != chain.nodes {
                    return Err(format!(
                        "请检查 {prefix} 的 {}、{}、{} 父子关系",
                        parts[0], parts[1], parts[2]
                    ));
                }
                for i in nodes {
                    rest.rotation(i)?;
                }
                Ok(chain)
            };
            let arm = limb(["Arm", "ForeArm", "Hand"])?;
            let leg = limb(["UpLeg", "Leg", "Foot"])?;
            below(arm.nodes[0], torso)?;
            below(leg.nodes[0], hips)?;
            let [a, b, c] = leg.nodes.map(|n| rest.position(n));
            Ok(Side {
                arm,
                leg,
                sign,
                reach: a.distance(b) + b.distance(c),
            })
        };
        let sides = [side("Left", 1.)?, side("Right", -1.)?];
        Ok(Self {
            rest,
            hips,
            torso,
            head,
            left,
            front: left.cross(Vec3::Y),
            sides,
        })
    }

    /// 变化量在角色世界坐标中定义。消去父级变化和静置轴后再写局部旋转，兼容 T/A 姿势和旋转过的根。
    fn rotate(
        &self,
        pose: &mut PoseDraft,
        node: usize,
        parent_delta: Quat,
        delta: Quat,
    ) -> Result<(), String> {
        let rest = self.rest.rotation(node)?;
        let mut local = self.rest.local[node];
        local.rotation =
            (local.rotation * rest.inverse() * parent_delta.inverse() * delta * rest).normalize();
        pose.set(node, local, PoseProperty::Rotation);
        Ok(())
    }

    fn pose(
        &self,
        settings: MotionSettings,
        kind: MotionKind,
        phase: f32,
    ) -> Result<PoseDraft, String> {
        let mut pose = PoseDraft::default();
        let (wave, beat) = (phase * TAU).sin_cos();
        let moving = kind != MotionKind::Idle;
        let running = kind == MotionKind::Run;
        let gait = if running { settings.run } else { settings.walk };
        let pitch = |angle: f32| Quat::from_axis_angle(self.left, angle.to_radians());
        let yaw = if moving { -0.10 * beat } else { 0. };
        let hips = Quat::from_rotation_y(yaw);
        let lean = if running {
            settings.lean
        } else if moving {
            4.
        } else {
            settings.breath * wave
        };
        let sway = if moving {
            1.8 * wave
        } else {
            settings.sway * beat
        };
        let torso = Quat::from_rotation_y(-yaw)
            * Quat::from_axis_angle(self.front, sway.to_radians())
            * pitch(lean);
        self.rotate(&mut pose, self.torso, hips, torso)?;
        self.rotate(&mut pose, self.head, torso, pitch(0.18 * lean))?;
        if moving {
            self.step(
                &mut pose,
                hips,
                gait,
                phase,
                if running { settings.flight } else { 0. },
            )?;
        }

        // 同侧脚前伸时手臂后摆。先将实际上臂放低，再以肘部为轴屈臂，不改上臂或前臂长度。
        for side in &self.sides {
            let [a, b, c] = side.arm.nodes;
            let [shoulder, elbow, wrist] = [a, b, c].map(|i| self.rest.position(i));
            let swing = if moving {
                side.sign * beat * gait.swing
            } else {
                wave * settings.breath * 0.5
            };
            let flex = if running {
                75.
            } else if moving {
                22. - 8. * beat * side.sign
            } else {
                10.
            };
            let down = (Vec3::NEG_Y + self.left * (side.sign * 0.14)).normalize();
            let angle = swing + if running { 13. } else { 4. };
            let upper = kinematics::align((elbow - shoulder).normalize(), pitch(angle) * down);
            let lower = kinematics::align(
                upper * (wrist - elbow).normalize(),
                pitch(angle - flex) * down,
            ) * upper;
            self.rotate(&mut pose, a, torso, upper)?;
            self.rotate(&mut pose, b, upper, lower)?;
        }
        Ok(pose)
    }
}

/// 供正常作者命令与自建夹具共用。完整生成并校验后才交给原文件的一次追加事务。
pub fn generate(doc: &AnimationDocument, request: MotionRequest) -> Result<Edit, String> {
    let rig = Rig::read(doc)?;
    let mut clips = Vec::new();
    for kind in MotionKind::ALL {
        if request.only.is_some_and(|single| single != kind) {
            continue;
        }
        let settings = request.settings;
        settings.validate(kind)?;
        let seconds = settings.duration(kind);
        let mut samples = Vec::new();
        for phase in gait::phases(kind, settings) {
            let time = seconds * phase;
            let draft = rig
                .pose(settings, kind, phase)
                .map_err(|e| format!("{} 在 {time:.3} 秒无法生成，{e}", kind.name()))?;
            samples.push((time, draft));
        }
        // 直接复制起始姿势，末帧不再次计算三角函数，保证首尾完全一致。
        samples.push((seconds, samples[0].1.clone()));
        if samples.windows(2).any(|s| s[0].0 >= s[1].0) {
            return Err("周期或腾空时间超出关键帧的时间精度".into());
        }
        let mut clip = doc.new_imported_clip(kind.name());
        clip.channels = editing::new_pose_tracks(doc, &clip, &samples, &Default::default())?;
        clips.push(clip);
    }
    Ok(composition::append_clips(doc, clips, true))
}
