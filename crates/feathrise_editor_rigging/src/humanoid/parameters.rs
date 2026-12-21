//! 同一数值框负责显示、提交和回显，切换动作时仅重建当前可见的字段。
use super::*;
use feathrise_editor_animation_model::motion::MotionSettings;

pub(super) enum Parameters {
    Shape(HumanoidSpec),
    Motions(MotionSettings, MotionKind),
}

impl Parameters {
    pub(super) fn fields(&mut self) -> Vec<(&'static str, &'static str, f32, &mut f32)> {
        match self {
            Self::Shape(s) => vec![
                ("身高", "m", 0.01, &mut s.height),
                ("肩宽", "m", 0.01, &mut s.shoulders),
                ("腰围", "m", 0.01, &mut s.waist),
                ("头身比", "头", 0.1, &mut s.heads),
                ("臂长（含手）", "m", 0.01, &mut s.arm),
                ("腿长（内侧）", "m", 0.01, &mut s.leg),
            ],
            Self::Motions(s, MotionKind::Idle) => vec![
                ("呼吸幅度", "°", 0.1, &mut s.breath),
                ("身体摆动", "°", 0.1, &mut s.sway),
                ("待机周期", "秒", 0.1, &mut s.period),
            ],
            Self::Motions(s, kind) => {
                let running = *kind == MotionKind::Run;
                let g = if running { &mut s.run } else { &mut s.walk };
                let mut fields = vec![
                    ("步幅", "m", 0.01, &mut g.step),
                    ("步频", "步/分", 1., &mut g.cadence),
                    ("抬脚高度", "m", 0.005, &mut g.lift),
                    ("摆臂幅度", "°", 1., &mut g.swing),
                ];
                if running {
                    fields.push(("前倾角", "°", 1., &mut s.lean));
                    fields.push(("每步腾空", "秒", 0.005, &mut s.flight));
                }
                fields
            }
        }
    }

    pub(super) fn set(&mut self, index: usize, v: f32) -> bool {
        if !v.is_finite() || v < 0. {
            return false;
        }
        if let Self::Shape(s) = self {
            if v == 0. {
                return false;
            }
            if index == 0 {
                *s = s.with_height(v);
                return true;
            }
        }
        *self.fields()[index].3 = v;
        true
    }

    pub(super) fn status(&self) -> Result<String, String> {
        match self {
            Self::Shape(s) => {
                s.validate()?;
                Ok(match s.pose {
                    HumanoidPose::T => "T 姿势 · 双臂平举".into(),
                    HumanoidPose::A => "A 姿势 · 双臂下斜 38°".into(),
                })
            }
            Self::Motions(s, kind) => {
                s.validate(*kind)?;
                Ok(format!(
                    "{} · 原地循环 {:.3} 秒",
                    kind.name(),
                    s.duration(*kind)
                ))
            }
        }
    }
}
