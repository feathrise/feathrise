//! 目标骨架与片段诊断由 SDK 计算，编辑器只保留当前文档的显示顺序和取景范围。

use crate::{data::{Channel, Clip}, media::AssetPreviewModelBounds};
pub use feathrise_scene_content::humanoid::{joint_key, joint_map, retarget as sdk};
pub use sdk::JointProfile;
pub mod contact;
mod plan;
pub(crate) use plan::snapshot;
pub use plan::{CORE_JOINTS, Plan, mapped_parent, matched_joints};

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

impl Clip {
    /// 删除最后一帧后的空轨回退到静置姿势，不参与覆盖检查或辅助骨烘焙。
    pub fn rotation_channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.iter().filter(|c| c.path == "rotation" && !c.keys.is_empty())
    }

    pub fn check_rotation_coverage(&self, mapping: &sdk::Mapping) -> Result<(), String> {
        let coverage = mapping.coverage(self.rotation_channels().map(|channel| channel.node))?;
        if !coverage.supports() {
            return Err("该动作片段没有可重定向的骨骼旋转".into());
        }
        Ok(())
    }
}
