//! 进入编辑前冻结场景或文档选择，进入后共用一份活动会话。
pub(crate) use feathrise_editor_scene_model::mesh_session::types::*;
use bevy::prelude::Entity;
use feathrise_scene_content::SceneId;
use std::sync::Arc;

/// 只保留用户明确选择的来源。场景需要实例身份，文件加载中可能尚未生成显示实体。
pub(super) enum EntrySource {
    // 实例未生成时先冻结作者选择。发现实体后立即升级到完整场景身份。
    Choice {
        scene: SceneId, revision: u64, structure: u64,
        key: crate::ui::scene_context_menu::SceneObjectKey,
        root: Option<Entity>,
        publication: Option<crate::ui::scene_source_glb::SourcePublication>,
        edits: crate::authoring::source_glbs::SourceGlbEdits,
    },
    Scene(super::native_source::SceneNativeEntry),
    File(FileSelection),
}

#[derive(Clone)]
pub(super) struct FileSelection {
    pub binding: crate::ui::asset_preview::gltf_tree::TreeItemBinding,
    pub node: usize,
    pub document: Option<Arc<feathrise_editor_animation_model::data::AnimationDocument>>,
}
