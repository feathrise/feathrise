//! 已核对的动作重定向结果与运行时采样输入。

pub use feathrise_scene_content::humanoid::{joint_key, joint_map};
mod plan;
pub use plan::{CORE_JOINTS, Plan, mapped_parent, matched_joints};

/// 人形部位 → [动作骨名, 模型骨名]。只保存名称，在每次采用时重新核对关节与层级。
pub type JointProfile = std::collections::BTreeMap<String, [String; 2]>;

use bevy::prelude::*;
use crate::{data::Node, media::AssetPreviewModelBounds};

#[derive(Clone, Copy)]
pub struct JointCorrection {
    pub rest: Transform,
    pub before: Quat,
    pub after: Quat,
}

pub struct RigRetarget {
    pub corrections: Vec<Option<JointCorrection>>,
    pub clips: Vec<bool>,
    pub bounds: AssetPreviewModelBounds,
    /// 目标文件的静置层级与索引对应由绑定任务冻结；源、目标节点顺序可以不同。
    pub target: Option<RetargetTarget>,
}

pub struct RetargetTarget {
    pub nodes: Vec<Node>,
    pub rest: Vec<Transform>,
    pub source_to_target: Vec<Option<usize>>,
    /// 骨链长度不同时，缺少对应关节的源父链旋转按顺序折入最近的已映射子骨。
    pub bridges: Vec<Vec<usize>>,
    pub contributing: Vec<bool>,
    pub omitted: std::collections::HashSet<usize>,
}

impl RigRetarget {
    pub fn before(&self, index: usize, pose: &[Transform]) -> Quat {
        let before = self.corrections[index].unwrap().before;
        let Some(target) = &self.target else { return before };
        target.bridges[index].iter().fold(before, |q, &i| q * pose[i].rotation)
    }

    pub fn supports(&self, clip: usize) -> bool {
        self.clips.get(clip).copied().unwrap_or(false)
    }

    pub fn sample(&self, source: &[Transform]) -> Vec<(usize, Transform)> {
        self.corrections
            .iter()
            .zip(source)
            .enumerate()
            .filter_map(|(index, (joint, local))| {
                let joint = joint.as_ref()?;
                let transform = Transform {
                    rotation: (self.before(index, source) * local.rotation * joint.after).normalize(),
                    ..joint.rest // 外部动作只提供转动，位移和缩放保留目标的静止值。
                };
                Some((index, transform))
            })
            .collect()
    }
}
