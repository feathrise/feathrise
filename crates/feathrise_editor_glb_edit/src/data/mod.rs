//! 动画作者文档的纯数据边界；读取、曲线计算和保真保存只供后台任务调用。

mod clips;
mod bone_collections;
pub use bone_collections::{BONE_LOCKED, BoneCollection, BoneCollectionEdit};
mod clip_timing;
mod composition;
mod creation;
mod events;
pub use feathrise_scene_content::animation_events::{AnimationEventMarker, validate_events};
pub use feathrise_scene_content::wearables::{Garment, KEY as GARMENT_KEY};
pub use feathrise_scene_content::stride;
mod external;
pub use feathrise_editor_animation_data::data::key_edit;
mod joint_limit;
pub use joint_limit::JointLimit;
pub use feathrise_editor_animation_data::data::{normalized_rotation, sample_channel, sampled_local, world_matrices_under};
mod rigging;
pub use rigging::{BodyCollider, MixLayer, RigConstraint, RigDefinition, RigEdit, RigKind, check_bake_cancel};
mod material_slots;
mod material_animation;
mod morph;
mod reader;
mod scene_recipe_guard;
mod skeleton_mirror;
pub use skeleton_mirror::{SkeletonMirror, opposite_name, skeleton_mirror};
mod structure;
pub use structure::{GlbCleanupItem, GlbCleanupPreview};
pub use structure::{
    GlbDependencies, GlbDependency, GlbDependencyIssue, GlbResourceId, GlbResourceUse, visit_material_textures,
    visit_texture_images,
};
pub use structure::{EditFace, MeshEditingData};
pub use structure::{MeshModifierEdit, MeshModifiers};
mod types;
mod writer;

pub use clips::new_scene_clip_id;
pub use clip_timing::ClipDurationChange;
pub use external::{CapturedGlb, GlbExternalSnapshot, file_matches_bytes};
pub use feathrise_editor_glb_save::GlbWrite;
pub use composition::{ContentItem, ContentKind, ContentSpan, DirectClipMapping};
pub use material_slots::{MaterialChange, MaterialSlot, TextureSlot};
pub use structure::{HumanoidPose, HumanoidSpec, MeshSurfaceEdit};
pub use structure::{ContentRename, JointEdit, is_manual_joint};
pub use types::{
    AnimationDocument, Channel, Clip, ClipSnapshot, Keyframe, Node, PreviewJoint,
};
pub use reader::preview_joint_topology;
pub use scene_recipe_guard::{verify_scene_document_mesh_edit_base, verify_scene_mesh_edit, verify_scene_mesh_node_edit};
pub use structure::{BevelCorner, ExtrusionSide, GlbNodeInfo, GlbParent, GlbStructure, GlbSkinRemap, GlbWeightUpdate, MeshGeometry, PrimitivePositionEdit, PrimitivePositionTransform, PrimitiveTopologyEdit, PrimitiveVertexSource, VertexSource};
pub use structure::{GlbAuthorSkinParts, GlbAuthoringNode, GlbAuthoringView, GlbSkinPart, GlbSkinPartSource, GlbSkinPartition, GlbSkinParts, GlbWideWeights};

#[cfg(any(test, feature = "runtime_test_support"))]
pub mod tests;
