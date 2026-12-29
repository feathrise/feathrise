//! GLB 骨架映射只保留文档与 SDK 的适配，显示范围由预览会话持有。

pub use feathrise_scene_content::humanoid::{joint_key, joint_map, retarget as sdk};
pub use sdk::JointProfile;
mod plan;
pub(crate) use plan::snapshot;
pub use plan::{CORE_JOINTS, Plan, mapped_parent, matched_joints};
