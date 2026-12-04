//! 独占验收窗口的整帧计时。风区和模型 LOD 对照共用窗口检查、预热和统计。

use bevy::{
    prelude::*,
    window::{PresentMode, PrimaryWindow},
    winit::{UpdateMode, WinitSettings},
};
use serde_json::{Value, json};

pub(super) struct FrameSamples {
    warmup: usize,
    warmup_remaining: usize,
    frames: usize,
    milliseconds: Vec<f64>,
}

impl FrameSamples {
    pub(super) fn new(warmup: usize, frames: usize) -> Self {
        assert!(frames > 0, "整帧计时至少需要一个样本");
        Self {
            warmup,
            warmup_remaining: warmup,
            frames,
            milliseconds: Vec::with_capacity(frames),
        }
    }

    pub(super) fn reset(&mut self) {
        self.warmup_remaining = self.warmup;
        self.milliseconds.clear();
    }

    pub(super) fn observe(&mut self, world: &mut World) -> Result<Option<Value>, String> {
        let window = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world)
            .map_err(|_| "整帧计时缺少独占真实窗口")?;
        if window.present_mode != PresentMode::AutoNoVsync {
            return Err("整帧计时要求夹具窗口关闭垂直同步".into());
        }
        let pacing = world.resource::<WinitSettings>();
        let active_mode = if window.focused { pacing.focused_mode } else { pacing.unfocused_mode };
        // 自动编译会切换到限速调度。恢复连续模式后重新预热，丢弃被切断的样本段。
        if !matches!(active_mode, UpdateMode::Continuous) {
            self.reset();
            return Ok(None);
        }
        if self.warmup_remaining > 0 {
            self.warmup_remaining -= 1;
            return Ok(None);
        }

        let milliseconds = world.resource::<Time<Real>>().delta_secs_f64() * 1000.0;
        if !milliseconds.is_finite() || milliseconds <= 0.0 {
            return Err("性能对照缺少有效帧时间".into());
        }
        self.milliseconds.push(milliseconds);
        if self.milliseconds.len() < self.frames {
            return Ok(None);
        }

        self.milliseconds.sort_unstable_by(f64::total_cmp);
        let median = (self.milliseconds[(self.frames - 1) / 2] + self.milliseconds[self.frames / 2]) * 0.5;
        // 百分位用最近秩，保留偶发长帧的独立最大值。
        let percentile = |rank: usize| self.milliseconds[(self.frames * rank).div_ceil(100) - 1];
        let result = json!({
            "frames": self.frames, "median_ms": median, "p95_ms": percentile(95), "p99_ms": percentile(99),
            "max_ms": self.milliseconds[self.frames - 1], "median_fps": 1000.0 / median, "continuous_no_vsync": true,
        });
        self.reset();
        Ok(Some(result))
    }
}
