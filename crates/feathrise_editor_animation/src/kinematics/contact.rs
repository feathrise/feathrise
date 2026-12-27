//! 只在原动作烘焙槽运行。一次冻结映射、来源和武器，按同一秒值比较所有接触点。
#[cfg(any(test, feature = "validation"))]
pub mod fixture;
mod ground;
mod hands;
#[cfg(test)]
pub(crate) mod tests;

use super::frame;
use crate::{
    data::{AnimationDocument, Clip, check_bake_cancel},
    editing,
    retarget::{Plan, RestFrame},
    root_motion::PreparedMotion,
    types::{PoseDraft, PoseProperty},
};
use bevy::prelude::*;
use feathrise_editor_animation_model::retarget::{
    contact::{Comparison, ContactReport, ContactRequest, Deviation, Miss, sockets},
    sdk::{
        Mapping, MotionAxes, Skeleton,
        contact::{ContactResult, Grip, Limb},
        rotation_of,
    },
};
use feathrise_editor_animation_model::rig::{self, RigState};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicBool},
};

/// 两份文档中的编号绝不混用。每次尝试持有独立的接触状态，不把报告或姿势写回静态映射。
pub(crate) struct Input<'a> {
    pub source: &'a AnimationDocument,
    pub target: &'a AnimationDocument,
    pub position: usize,
    pub plan: &'a Plan,
    pub mapping: &'a Mapping,
    pub request: &'a ContactRequest,
    pub cancel: &'a AtomicBool,
}

type Roles<'a> = HashMap<&'a str, usize>;

/// 加入足部、手部及挂点的完整父链。两套骨架编号独立，无关物体不能改变次级积分时钟。
fn timed_nodes(
    doc: &AnimationDocument,
    roles: &Roles,
    hand_tips: [Option<usize>; 2],
    solve_rig: bool,
) -> Result<HashSet<usize>, String> {
    let mut required = if solve_rig {
        // 只有碰撞端点或其父级移动的帧，也会改变剑穗轨迹。
        rig::dependencies_with_colliders(&doc.nodes, &doc.rig().constraints, &doc.rig().colliders, None)?
    } else {
        HashSet::new()
    };
    let feet = [roles["LeftFoot"], roles["RightFoot"]];
    for tip in feet.into_iter().chain(hand_tips.into_iter().flatten()) {
        let mut node = Some(tip);
        while let Some(i) = node {
            if !required.insert(i) {
                break;
            }
            node = doc.nodes[i].parent;
        }
    }
    Ok(required)
}

impl Input<'_> {
    pub(crate) fn compare(
        &self,
        motion: &mut PreparedMotion,
        baked_source: Option<Arc<Clip>>,
    ) -> Result<Comparison, String> {
        check_bake_cancel(self.cancel)?;
        let axes = self.mapping.motion_axes()?;
        let [source_roles, target_roles] = self.plan.resolve()?;
        let source = baked_source
            .as_deref()
            .unwrap_or(&self.source.clips[self.position]);
        let duration = motion.samples.last().ok_or("缺少重定向采样")?.time;
        if !duration.is_finite() || duration <= 0. {
            return Err("接触校正需要有时长的动作".into());
        }
        let hands = match self.request {
            ContactRequest::Feet => None,
            ContactRequest::Sword {
                document,
                grip_node,
                ..
            } => Some(hands::Hands::bind(
                self.mapping,
                [&source_roles, &target_roles],
                document,
                *grip_node,
            )?),
        };
        let same_file = std::ptr::eq(self.source, self.target);
        // 同源已烘焙的片段不再求解。普通片段从原始局部姿势开始接触校正，
        // 修正前和来源对照继续沿用根运动已经求出的同一份结果。
        let constraints = &self.target.rig().constraints;
        let driven =
            if same_file && self.source.rig_is_baked(self.position) || constraints.is_empty() {
                Vec::new()
            } else {
                rig::channels_with_colliders(&self.target.nodes, constraints, &self.target.rig().colliders)?
            };
        let tips = |source| hands.as_ref().map_or([None; 2], |hands| hands.tips(source));
        let from = timed_nodes(self.source, &source_roles, tips(true), false)?;
        let to = timed_nodes(self.target, &target_roles, tips(false), !driven.is_empty())?;
        // P11 已保留大角度细分和根链跳变。四肢还需要各自的原键、STEP 前一刻及落脚边界。
        let mut times: Vec<_> = motion.samples.iter().map(|s| s.time).collect();
        for channel in source
            .channels
            .iter()
            .filter(|c| from.contains(&c.node))
            .chain(
                motion
                    .moving
                    .channels
                    .iter()
                    .filter(|c| to.contains(&c.node)),
            )
        {
            check_bake_cancel(self.cancel)?;
            if PoseProperty::from_path(&channel.path).is_none() {
                continue;
            }
            for key in &channel.keys {
                check_bake_cancel(self.cancel)?;
                if key.time > 0. && key.time <= duration {
                    times.push(key.time);
                    if channel.interpolation == "STEP" {
                        times.push(key.time.next_down());
                    }
                }
            }
        }
        times.sort_unstable_by(f32::total_cmp);
        times.dedup();
        let mut ground = ground::Ground::prepare(
            self,
            source,
            motion,
            [&source_roles, &target_roles],
            &mut times,
        )?;
        if hands.is_none() && ground.is_none() {
            return Err(super::gait::UNRELIABLE.into());
        }
        let mut report = ContactReport::default();
        let mut samples = Vec::new();
        let mut before = Vec::new();
        let mut baseline = RigState::default();
        let mut corrected = RigState::default();
        let mut previous = 0.;
        samples
            .try_reserve_exact(times.len())
            .map_err(|_| "接触采样内存不足")?;
        for time in times {
            check_bake_cancel(self.cancel)?;
            let mut pose = frame(self.target, &motion.moving, time);
            let mut draft = PoseDraft::default();
            let mut goals = [Vec3::ZERO; 2];
            let mut offset = Vec3::ZERO;
            let mut apply = |pose: &mut RestFrame| -> Result<(), String> {
                // world 保留主骨阶段的基准，接触按当前 local 依次读取修正后的髋和主掌。
                let mut work = Work {
                    time,
                    pose,
                    target: self.target,
                    draft: &mut draft,
                    report: &mut report,
                };
                if let Some(ground) = &ground {
                    goals = ground.apply(&mut work)?;
                }
                if let Some(hands) = &hands {
                    offset = hands.apply(&frame(self.source, source, time), axes, &mut work)?;
                }
                Ok(())
            };
            if driven.is_empty() {
                apply(&mut pose)?;
            } else {
                let dt = time - previous;
                previous = time;
                // 两版的弹簧各自积分，不能把未修正版本的历史带到副手校正之后。
                if same_file {
                    pose.local = crate::preview::sampled_local(
                        &self.target.nodes,
                        &self.source.clips[self.position].channels,
                        time,
                    );
                } else {
                    let mut raw = pose.local.clone();
                    rig::solve(self.target, constraints, &mut raw, &mut baseline, dt)?;
                    pose.world = crate::preview::world_matrices(&self.target.nodes, &raw);
                    let mut keys = PoseDraft::default();
                    for &(node, property) in &driven {
                        keys.set(node, raw[node], property);
                    }
                    before.push((time, keys));
                }
                rig::solve_with_clock(
                    self.target,
                    constraints,
                    &mut pose.local,
                    &mut corrected,
                    rig::offline_clock(dt)?,
                    Some(&mut |primary| {
                        let mut pose = RestFrame {
                            local: primary.to_vec(),
                            world: crate::preview::world_matrices(&self.target.nodes, primary),
                        };
                        apply(&mut pose)?;
                        primary.copy_from_slice(&pose.local);
                        Ok(())
                    }),
                )?;
                for &(node, property) in &driven {
                    draft.set(node, pose.local[node], property);
                }
            }
            // world 保存修正前的最终世界姿势，local 是修正后已完成次级求解的局部姿势。
            let mut measured = Measured {
                time,
                before: &pose.world,
                after: &pose.local,
                report: &mut report,
            };
            if let Some(ground) = &mut ground {
                ground.observe(&mut measured, goals)?;
            }
            if let Some(hands) = &hands {
                hands.observe(&mut measured, axes, offset)?;
            }
            samples.push((time, draft));
        }
        if let Some(ground) = ground {
            report.slip = Some(ground.measure(self.cancel)?);
        }
        let corrected = self.bake(
            &motion.moving,
            &format!("{}-接触校正", source.name),
            &samples,
        )?;
        if !before.is_empty() {
            motion.moving = self.bake(&motion.moving, &motion.moving.name, &before)?;
        }
        let origin = frame(self.source, source, 0.).position(axes.source.hips);
        // 仅校正朝向和起点，保留身高差。相机侧向分栏只参与绘制。
        let shift = (motion.anchor - axes.facing * origin).with_y(0.);
        // 静置半径固定分栏间距。转身、收剑或换版本时不按当前手脚跨度移动蓝色参照。
        let radius = |skeleton: &Skeleton, hip: usize, roles: &Roles| {
            let at = |i: usize| skeleton.world()[i].w_axis.truncate();
            roles.values().map(|&i| at(hip).distance(at(i))).fold(0., f32::max)
        };
        Ok(Comparison {
            spacing: radius(&self.mapping.source, axes.source.hips, &source_roles)
                + radius(&self.mapping.target, axes.target.hips, &target_roles),
            source_position: self.position,
            baked_source,
            aligned_from_source: Mat4::from_rotation_translation(axes.facing, shift),
            corrected,
            report,
        })
    }

    /// 复用原有插帧的关节限制、四元数半球和通道编号，只替换被本次解算驱动的属性。
    fn bake(
        &self,
        original: &Clip,
        name: &str,
        samples: &[(f32, PoseDraft)],
    ) -> Result<Arc<Clip>, String> {
        let mut corrected = self.target.new_imported_clip(name);
        corrected.events.clone_from(&original.events);
        let driven = &samples.first().ok_or("缺少接触采样")?.1;
        for channel in &original.channels {
            check_bake_cancel(self.cancel)?;
            if PoseProperty::from_path(&channel.path).is_some_and(|p| {
                driven
                    .get(channel.node)
                    .is_some_and(|bone| bone.contains(p))
            }) {
                continue;
            }
            corrected.push_existing_channel(channel.clone())?;
        }
        let tracks = editing::new_pose_tracks(
            self.target,
            &corrected,
            samples,
            &Default::default(),
            editing::PoseInput::Solved,
            self.cancel,
        )?;
        corrected.channels.extend(tracks);
        Ok(Arc::new(corrected))
    }
}

struct Measured<'a> {
    time: f32,
    before: &'a [Mat4],
    after: &'a [Transform],
    report: &'a mut ContactReport,
}

impl Measured<'_> {
    fn residual(&mut self, tip: usize, residual: f32) {
        // 不可达原因来自 IK，残差必须以该版最终末端为准。仅回看本帧最多四个末端。
        if let Some(miss) = self
            .report
            .misses
            .iter_mut()
            .rev()
            .take_while(|m| m.time == self.time)
            .find(|m| m.node == tip)
        {
            miss.residual = residual;
        }
    }
}

struct Work<'a> {
    time: f32,
    pose: &'a mut RestFrame,
    target: &'a AnimationDocument,
    draft: &'a mut PoseDraft,
    report: &'a mut ContactReport,
}

impl Work<'_> {
    fn solve(
        &mut self,
        limb: &Limb,
        goal: Transform,
        contact: Option<&'static str>,
    ) -> Result<ContactResult, String> {
        let result = limb.solve(&mut self.pose.local, goal, |node, q| {
            self.target.constrain_rotation(node, q)
        })?;
        for &node in limb.driven() {
            self.draft
                .set(node, self.pose.local[node], PoseProperty::Rotation);
        }
        if let Some(part) = contact
            && (result.clamped || result.limited)
        {
            self.report.misses.push(Miss {
                time: self.time,
                node: limb.tip,
                part,
                residual: result.residual,
                clamped: result.clamped,
                limited: result.limited,
            });
        }
        Ok(result)
    }
}
