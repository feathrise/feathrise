//! 目标骨架与片段诊断由 SDK 计算，编辑器只保留当前文档的显示顺序和取景范围。

use crate::media::AssetPreviewModelBounds;
pub use feathrise_editor_glb_edit::retarget::{CORE_JOINTS, JointProfile, Plan, joint_key, joint_map, mapped_parent, matched_joints, sdk};
pub mod contact;

pub struct RigRetarget {
    pub mapping: sdk::Mapping,
    /// 与文档的可见片段顺序对齐，不能用有空洞的 GLB source_index 下标访问。
    pub clips: Vec<Result<(), String>>,
    pub bounds: AssetPreviewModelBounds,
}

impl RigRetarget {
    pub fn supports(&self, clip: usize) -> bool {
        self.clips.get(clip).is_some_and(Result::is_ok)
    }
}
