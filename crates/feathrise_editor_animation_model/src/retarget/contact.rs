//! 并排试播沿用动作工作槽。报告按原片段秒值定位，距离始终是目标模型空间的米数。
use crate::{
    data::{AnimationDocument, Clip},
    resources::AnimationDocumentVersion,
};
use bevy::prelude::*;
pub use feathrise_scene_content::sockets;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone)]
pub enum ContactRequest {
    Feet,
    Sword {
        path: PathBuf,
        grip_node: usize,
        document: Arc<AnimationDocument>,
        version: AnimationDocumentVersion,
    },
}

#[derive(Debug)]
pub struct Comparison {
    pub source_position: usize,
    pub baked_source: Option<Arc<Clip>>,
    pub aligned_from_source: Mat4,
    pub spacing: f32,
    pub corrected: Arc<Clip>,
    pub report: ContactReport,
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Deviation {
    pub before: f32,
    pub after: f32,
}

impl Deviation {
    pub fn observe(&mut self, before: f32, after: f32) {
        self.before = self.before.max(before);
        self.after = self.after.max(after);
    }
}

#[derive(Debug)]
pub struct Miss {
    pub time: f32,
    pub node: usize,
    pub part: &'static str,
    pub residual: f32,
    pub clamped: bool,
    pub limited: bool,
}

#[derive(Default, Debug)]
pub struct ContactReport {
    /// 两脚按同一来源支撑区间测相对首次落点的水平峰值。空值表示未测得可靠支撑。
    pub slip: Option<[Deviation; 2]>,
    pub primary: Option<Deviation>,
    pub secondary: Option<Deviation>,
    pub misses: Vec<Miss>,
}

impl ContactReport {
    pub fn summary(&self) -> String {
        let mut parts = vec!["蓝色为来源骨架，数值为修正前后峰值（厘米）".to_owned()];
        let mut pair = |label: &str, d: Deviation| {
            parts.push(format!(
                "{label} {:.2} → {:.2}",
                d.before * 100.,
                d.after * 100.
            ));
        };
        if let Some([left, right]) = self.slip {
            pair("左脚滑移", left);
            pair("右脚滑移", right);
        }
        if let Some(primary) = self.primary {
            pair("主握把", primary);
        }
        if let Some(secondary) = self.secondary {
            pair("副握把", secondary);
        }
        if self.slip.is_none() {
            parts.push("未检测到可靠的交替支撑".into());
        }
        if self.primary.is_some() && self.secondary.is_none() {
            parts.push("武器无副握把，保留副手动作".into());
        }
        if let Some(first) = self.misses.first() {
            parts.push(format!(
                "{} 处目标不可达，首处为 {}（节点 {}）{:.4} 秒，残差 {:.2} 厘米{}{}",
                self.misses.len(),
                first.part,
                first.node,
                first.time,
                first.residual * 100.,
                if first.clamped { "，超出骨长" } else { "" },
                if first.limited {
                    "，触发关节限制"
                } else {
                    ""
                }
            ));
        }
        parts.join(" · ")
    }
}
