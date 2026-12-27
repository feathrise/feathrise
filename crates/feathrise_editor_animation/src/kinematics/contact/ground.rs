//! 同一组来源支撑段驱动锁脚和误差对照。区间可跨接缝，模型已携带的前进距离只扣除一次。
use super::*;
use crate::data::stride::cycle_closed;
use crate::kinematics::{
    FootGoal,
    gait::{self, Plant, foot_target},
};

struct Trace {
    time: f32,
    /// 每只脚分别记录修正前、后的地面坐标。
    feet: [[Vec2; 2]; 2],
}

pub(super) struct Ground {
    hips: usize,
    legs: [Limb; 2],
    plants: [Vec<Plant>; 2],
    duration: f32,
    travel: Vec3,
    drift: Vec3,
    lift: f32,
    trace: Vec<Trace>,
}

fn legs(names: &Roles) -> [[usize; 3]; 2] {
    [
        [names["LeftUpLeg"], names["LeftLeg"], names["LeftFoot"]],
        [names["RightUpLeg"], names["RightLeg"], names["RightFoot"]],
    ]
}

impl Ground {
    pub(super) fn prepare(
        input: &Input,
        source: &Clip,
        motion: &PreparedMotion,
        roles: [&Roles; 2],
        times: &mut Vec<f32>,
    ) -> Result<Option<Self>, String> {
        let mapping = input.mapping;
        let axes = mapping.motion_axes()?;
        let end = motion.samples.last().ok_or("缺少根运动终点")?;
        let duration = end.time;
        // 原地步态允许与 SDK 脚踝相同的闭环误差。保留原髋轨和误差证据，
        // 但不能把毫米级残差从每个脚位中扣掉，再当作整段真实行程。
        let offset = end.translation.with_y(0.);
        let drift = if cycle_closed(offset, axes.target.rest_leg_length) {
            Vec3::ZERO
        } else {
            offset
        };
        let source_drift = axes.facing.inverse() * drift / axes.scale_ratio;
        let from = legs(roles[0]);
        let rest = from.map(|leg| leg.map(|i| mapping.source.world()[i].w_axis.truncate()));
        // stride 只接收等相位的原地脚位。保留髋高、侧摆与朝向，不能将稀疏根键当成等距帧。
        let Some(gait) = gait::analyze(duration, rest, times, input.cancel, |time| {
            let pose = frame(input.source, source, time);
            from.map(|leg| pose.position(leg[2]) - source_drift * (time / duration))
        })?
        else {
            return Ok(None);
        };
        // 实际行程保留侧移和方向。仅原地步态使用双脚实测的全片距离及适配后的前向。
        let travel = if drift != Vec3::ZERO {
            drift
        } else {
            axes.facing
                * gait.front
                * (gait.cycle_distance.ok_or(gait::UNRELIABLE)? * axes.scale_ratio)
        };
        if !travel.is_finite() {
            return Err("重定向步幅无效".into());
        }
        let [left, right] = legs(roles[1]);
        let legs = [
            Limb::bind(&mapping.target, left, None)?,
            Limb::bind(&mapping.target, right, None)?,
        ];
        let mut plants = [Vec::new(), Vec::new()];
        let mut lift = f32::INFINITY;
        for (side, intervals) in gait.contacts.iter().enumerate() {
            let node = legs[side].tip;
            let sample = |phase: f32| {
                let phase = phase.fract();
                let pose = frame(input.target, &motion.moving, phase * duration);
                let mut foot = Transform::from_matrix(pose.world[node]);
                foot.translation -= drift * phase;
                foot
            };
            for &interval in intervals {
                check_bake_cancel(input.cancel)?;
                let plant = Plant::new(interval, travel, sample);
                // 根运动以目标静置髋为首帧。按实际承重高度恢复屈膝，保留整个周期的上下起伏。
                lift = lift.min(mapping.target.world()[node].w_axis.y - plant.center.translation.y);
                plants[side].push(plant);
                times.extend([interval.start * duration, interval.end.fract() * duration]);
            }
        }
        times.sort_unstable_by(f32::total_cmp);
        times.dedup();
        if !lift.is_finite() {
            return Err("支撑高度无效".into());
        }
        for (side, leg) in legs.iter().enumerate() {
            // 共用髋高取两脚较低值，其余高度差只补到该脚，保留两侧不同的鞋底厚度。
            for plant in &mut plants[side] {
                plant.set_height(mapping.target.world()[leg.tip].w_axis.y - lift);
            }
        }
        Ok(Some(Self {
            hips: axes.target.hips,
            legs,
            plants,
            duration,
            travel,
            drift,
            lift,
            trace: Vec::with_capacity(times.len()),
        }))
    }

    pub(super) fn apply(&self, work: &mut Work) -> Result<[Vec3; 2], String> {
        let parent = work.target.nodes[self.hips]
            .parent
            .map_or(Mat4::IDENTITY, |i| work.pose.world[i]);
        let lift = Vec3::Y * self.lift;
        let local_shift = parent.inverse().transform_vector3(lift);
        if !local_shift.is_finite() {
            return Err("髋部父空间不可逆".into());
        }
        let hips = &mut work.pose.local[self.hips];
        hips.translation += local_shift;
        work.draft.set(self.hips, *hips, PoseProperty::Translation);
        let phase = work.time / self.duration;
        let mut goals = [Vec3::ZERO; 2];
        for (side, leg) in self.legs.iter().enumerate() {
            let mut foot = Transform::from_matrix(work.pose.world[leg.tip]);
            foot.translation -= self.drift * phase;
            let (mut goal, label) =
                match foot_target(&self.plants[side], phase.fract(), self.travel, foot) {
                    FootGoal::Contact(t) => (t, Some(["左脚", "右脚"][side])),
                    FootGoal::Swing(t) => (t, None),
                };
            goal.translation += self.drift * phase + lift;
            work.solve(leg, goal, label)?;
            goals[side] = goal.translation;
        }
        Ok(goals)
    }

    pub(super) fn observe(
        &mut self,
        sample: &mut Measured,
        goals: [Vec3; 2],
    ) -> Result<(), String> {
        let phase = sample.time / self.duration;
        let mut feet = [[Vec2::ZERO; 2]; 2];
        for (side, leg) in self.legs.iter().enumerate() {
            let before = sample.before[leg.tip].w_axis.truncate();
            let after = leg.mount(sample.after)?.w_axis.truncate();
            sample.residual(leg.tip, after.distance(goals[side]));
            feet[side] = [before, after].map(|p| (p + (self.travel - self.drift) * phase).xz());
        }
        self.trace.push(Trace {
            time: sample.time,
            feet,
        });
        Ok(())
    }

    pub(super) fn measure(&self, cancel: &AtomicBool) -> Result<[Deviation; 2], String> {
        let mut peaks = [Deviation::default(); 2];
        for (side, plants) in self.plants.iter().enumerate() {
            for plant in plants {
                let mut anchor = None;
                // 区间从真正落地帧开始。先统计周期尾部，再把下一圈的前半段平移一整段行程。
                for cycle in 0..=usize::from(plant.interval.end > 1.) {
                    let start = if cycle == 0 {
                        plant.interval.start * self.duration
                    } else {
                        0.
                    };
                    let end = (plant.interval.end - cycle as f32).min(1.) * self.duration;
                    let first = self.trace.partition_point(|p| p.time < start);
                    let last = self.trace.partition_point(|p| p.time <= end);
                    for sample in &self.trace[first..last] {
                        check_bake_cancel(cancel)?;
                        let feet = sample.feet[side].map(|p| p + self.travel.xz() * cycle as f32);
                        let initial = anchor.get_or_insert(feet);
                        peaks[side]
                            .observe(feet[0].distance(initial[0]), feet[1].distance(initial[1]));
                    }
                }
            }
        }
        Ok(peaks)
    }
}
