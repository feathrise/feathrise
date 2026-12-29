//! 时间轴的选区、曲线与骨架使用同一套数据和算法，文件解析和写回不参与采样。

mod clip_timing;
mod curves;
mod joint_pose;
pub mod key_edit;
pub mod material_animation;
mod pose;
mod types;

pub use clip_timing::check_bake_cancel;
pub use feathrise_editor_core::{animation_timeline::KeySelection, viewport::ViewportMode as PoseTool};
pub use feathrise_scene_content::animation_events::{AnimationEventMarker, validate_events};
pub use joint_pose::{normalized_rotation, rest_parents, sample_channel, sampled_local, world_matrices_under};
pub use pose::{BonePose, PoseDraft, PoseProperty};
pub use types::{Channel, Clip, Keyframe, Node, PreviewJoint};
