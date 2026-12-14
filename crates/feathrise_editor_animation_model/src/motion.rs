//! GLB 人形循环动作的作者参数。仅在生成时使用；保存结果是可编辑的普通关键帧。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    Idle,
    Walk,
    Run,
}

impl MotionKind {
    pub const ALL: [Self; 3] = [Self::Idle, Self::Walk, Self::Run];

    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Walk => "Walk",
            Self::Run => "Run",
        }
    }
}

/// 步幅为连续两次异侧脚落地之间的行进距离（米），步频为每分钟的总步数。
#[derive(Clone, Copy, Debug)]
pub struct Gait {
    pub step: f32,
    pub cadence: f32,
    pub lift: f32,
    pub swing: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct MotionSettings {
    pub breath: f32,
    pub sway: f32,
    pub period: f32,
    pub walk: Gait,
    pub run: Gait,
    pub lean: f32,
    /// 每一步中双脚同时离地的秒数。
    pub flight: f32,
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self {
            breath: 1.6,
            sway: 1.,
            period: 2.4,
            walk: Gait {
                step: 0.60,
                cadence: 120.,
                lift: 0.105,
                swing: 24.,
            },
            run: Gait {
                step: 0.95,
                cadence: 180.,
                lift: 0.24,
                swing: 40.,
            },
            lean: 12.,
            flight: 0.085,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MotionRequest {
    pub settings: MotionSettings,
    /// None 为整组创建；失败时不保留半组动作。
    pub only: Option<MotionKind>,
}

impl MotionSettings {
    pub fn duration(self, kind: MotionKind) -> f32 {
        match kind {
            MotionKind::Idle => self.period,
            MotionKind::Walk => 120. / self.walk.cadence,
            MotionKind::Run => 120. / self.run.cadence,
        }
    }

    pub fn validate(self, kind: MotionKind) -> Result<(), String> {
        let seconds = self.duration(kind);
        if !seconds.is_finite() || seconds <= 0. {
            return Err("待机周期和步频须为大于零的有限数值".into());
        }
        let amplitude = |x: f32| x.is_finite() && x >= 0.;
        if kind == MotionKind::Idle {
            if !amplitude(self.breath) || !amplitude(self.sway) {
                return Err("呼吸和摆动幅度须为非负的有限数值".into());
            }
            return Ok(());
        }
        let g = if kind == MotionKind::Run {
            self.run
        } else {
            self.walk
        };
        if ![g.step, g.lift, g.swing].into_iter().all(amplitude) {
            return Err("步幅、抬脚高度和摆臂幅度须为非负的有限数值".into());
        }
        if kind == MotionKind::Run && self.flight > 0. && g.lift == 0. {
            return Err("奔跑包含腾空时，抬脚高度须大于零".into());
        }
        if kind == MotionKind::Run
            && (!amplitude(self.lean) || !amplitude(self.flight) || self.flight >= seconds / 2.)
        {
            return Err(format!(
                "前倾角和腾空时间须非负，腾空时间须小于单步时长 {:.3} 秒",
                seconds / 2.
            ));
        }
        Ok(())
    }
}
