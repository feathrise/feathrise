//! 独立 GLB 复用地图树的网格构建和活动文件的后台草稿、历史与保存。

use super::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState, gltf_tree::TreeItemBinding};
use crate::{
    SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, source_glbs},
    resources::SceneEditorState,
    ui::{
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneMenuDispatch},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::prelude::*;
use feathrise_editor_animation_model::{assembly::AnimationSystems, data::GlbStructure};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, create_mesh.after(SceneMenuDispatch).in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, forward_feedback.after(AnimationSystems::Drive).in_set(SceneEditorSystemSet::Tasks));
}

fn forward_feedback(mut animation: ResMut<AnimationEditorState>, mut editor: ResMut<SceneEditorState>) {
    if animation.structure_feedback.is_some() {
        editor.status = animation.structure_feedback.take().unwrap();
    }
}

/// 网格和形态键都在后台复核源文件可写范围，再进入当前文件的统一作者事务。
pub(crate) fn queue(
    animation: &mut AnimationEditorState,
    binding: &TreeItemBinding,
    session: &EditorAuthoringSession,
    documents: &DocumentState,
    edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let source = binding.asset_root.join(&binding.path);
    if binding.asset_root.as_path() != documents.asset_root() || session.saving || documents.file_writes.blocks(&source)
        || session.draft.as_ref().is_some_and(|draft| draft.source_glb_edits.version(&binding.path).is_some())
    {
        return Err("请先完成当前源 GLB 的保存或文件操作".into());
    }
    let root = binding.asset_root.clone();
    let path = binding.path.clone();
    animation.queue_structure_edit(&source, move |document| {
        source_glbs::source_path(&root, &path)?;
        edit(document)
    })
}

fn create_mesh(
    menu: Option<Res<SceneContextMenuState>>,
    documents: Res<DocumentState>,
    workspaces: Res<VegetationPresetEditorState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    session: Res<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut animation: ResMut<AnimationEditorState>,
) {
    let Some((binding, action)) = menu.as_ref().and_then(|menu| menu.asset_ready.as_ref())
        .filter(|(_, action)| action.is_glb_shape()) else { return; };
    if !editor.open || editor.close_requested || editor.scene_transition_in_progress
        || !binding.matches(documents.asset_root(), &media, workspaces.active_tab, &preview)
    { return; }
    let shape = crate::ui::terrain_objects::tree_shape_target(*action == SceneMenuAction::NewGlbPlane);
    let result = shape.and_then(|shape| queue(&mut animation, binding, &session, &documents, move |document| {
        let parent = document.ensure_scene_zero()?;
        source_glbs::append_primitive(document, parent, shape, Vec3::ZERO)
    }));
    if let Err(error) = result {
        editor.status = error;
    }
}
