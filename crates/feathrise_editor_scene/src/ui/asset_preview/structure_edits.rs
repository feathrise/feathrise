//! 独立 GLB 复用地图树的网格构建和活动文件的后台草稿、历史与保存。

use super::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState, gltf_tree::TreeItemBinding};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, source_glbs},
    resources::SceneEditorState,
    ui::{
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneMenuDispatch},
    },
};
use bevy::prelude::*;
use feathrise_editor_animation_model::{assembly::AnimationSystems, data::GlbStructure};
use std::sync::Arc;

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, edit_file.after(SceneMenuDispatch).in_set(SceneEditorSystemSet::Input))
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
    queue_checked(animation, binding, session, documents, None, move |document| {
        edit(document)?;
        Ok(true)
    })
}

/// 属性栏和视口手柄写入相同的局部变换，后台从源矩阵复核，拒绝丢失剪切或覆盖过期姿态。
pub(crate) fn set_node_pose(structure: &mut GlbStructure, index: usize, before: Transform, after: Transform) -> Result<bool, String> {
    let source = structure.node_transform(index)?;
    let same = source.to_matrix().to_cols_array().into_iter()
        .zip(before.to_matrix().to_cols_array())
        .all(|(a, b)| (a - b).abs() <= 1.0e-5 * a.abs().max(1.0));
    if !same { return Err("GLB 节点的源姿态已变化".into()); }
    if after == before { return Ok(false); }
    structure.set_node_transform(index, after)?;
    Ok(true)
}

/// 异步候选只允许写入同一份完整草稿；无变化时不创建撤销记录。
pub(crate) fn queue_from_if_changed(
    animation: &mut AnimationEditorState,
    binding: &TreeItemBinding,
    session: &EditorAuthoringSession,
    documents: &DocumentState,
    expected: &Arc<feathrise_editor_animation_model::data::AnimationDocument>,
    edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
) -> Result<(), String> {
    queue_checked(animation, binding, session, documents, Some(expected), edit)
}

/// 历史交接及关闭保护测试使用同一份真实候选，延迟只加在正式提交的来源复核处。
#[cfg(test)]
pub(super) fn translated_candidate(document: &feathrise_editor_animation_model::data::AnimationDocument)
    -> Arc<feathrise_editor_animation_model::data::AnimationDocument> {
    transformed_candidate(document, Vec3::ONE, Vec3::Y)
}

#[cfg(test)]
pub(super) fn transformed_candidate(document: &feathrise_editor_animation_model::data::AnimationDocument,
    scale: Vec3, offset: Vec3) -> Arc<feathrise_editor_animation_model::data::AnimationDocument> {
    use feathrise_editor_animation_model::data::{PrimitivePositionEdit, PrimitivePositionTransform};
    Arc::new(document.edit_mesh_structure_if_changed(0, |structure| {
        let mesh = structure.node(0)?.mesh.ok_or("夹具节点缺少网格")?;
        let (old, indices) = structure.primitive_geometry(0, 0)?;
        let moved = old.iter().map(|point| scale * *point + offset).collect::<Vec<_>>();
        // 缩放影响法线、切线和形态目标，按正式手势携带线性变换与所选顶点。
        let affected = (0..old.len() as u32).collect::<Vec<_>>();
        structure.replace_mesh_positions_transformed(0, mesh, &[PrimitivePositionEdit { primitive: 0,
            expected_positions: &old, expected_indices: &indices, positions: &moved }], &[PrimitivePositionTransform {
            primitive: 0, local_linear: Mat3::from_diagonal(scale), affected: &affected, mirrored: &[], weighted: &[],
        }])
    }).unwrap().expect("变换应生成几何候选"))
}

/// 场景作者配方与普通 GLB 网格共用文件工作区的冲突门和异步历史。
pub(crate) fn queue_prepared_mesh(
    animation: &mut AnimationEditorState,
    binding: &TreeItemBinding,
    session: &EditorAuthoringSession,
    documents: &DocumentState,
    expected: &Arc<feathrise_editor_animation_model::data::AnimationDocument>,
    node: usize,
    kind: feathrise_editor_animation_model::resources::MeshCommitKind,
    target: feathrise_editor_animation_model::resources::MeshGeometryTarget,
    project: &feathrise_editor_animation_model::host::AnimationProjectIdentity,
    after: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
) -> Result<(), String> {
    let source = checked_source(binding, session, documents)?;
    let root = binding.asset_root.clone();
    let path = binding.path.clone();
    animation.queue_prepared_mesh_edit(&source, expected, node, kind, target, project, after, move || {
        source_glbs::source_path(&root, &path).map(drop)
    })
}

pub(crate) fn checked_source(binding: &TreeItemBinding, session: &EditorAuthoringSession, documents: &DocumentState)
    -> Result<std::path::PathBuf, String>
{
    let source = binding.asset_root.join(&binding.path);
    if let Some(reason) = documents.file_writes.write_blocker(&source) { return Err(reason.into()); }
    if binding.asset_root.as_path() != documents.asset_root() || session.saving
        || session.draft.as_ref().is_some_and(|draft| draft.source_glb_edits.version(&binding.path).is_some())
    {
        return Err("请先完成当前源 GLB 的保存或文件操作".into());
    }
    Ok(source)
}

fn queue_checked(
    animation: &mut AnimationEditorState,
    binding: &TreeItemBinding,
    session: &EditorAuthoringSession,
    documents: &DocumentState,
    expected: Option<&Arc<feathrise_editor_animation_model::data::AnimationDocument>>,
    edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
) -> Result<(), String> {
    let source = checked_source(binding, session, documents)?;
    let root = binding.asset_root.clone();
    let path = binding.path.clone();
    let edit = move |document: &mut GlbStructure| {
        source_glbs::source_path(&root, &path)?;
        edit(document)
    };
    match expected {
        Some(expected) => animation.queue_structure_edit_if_changed(&source, expected, edit),
        None => animation.queue_structure_edit(&source, move |document| edit(document).map(drop)),
    }
}

fn edit_file(
    menu: Option<Res<SceneContextMenuState>>,
    documents: Res<DocumentState>,
    workspaces: Res<PresetWorkspaceState>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    session: Res<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut animation: ResMut<AnimationEditorState>,
) {
    let Some((binding, action)) = menu.as_ref().and_then(|menu| menu.asset_ready.as_ref())
        .filter(|(_, action)| action.is_glb_shape() || *action == SceneMenuAction::CleanUnusedMaterials) else { return; };
    if !editor.open || editor.close_requested || editor.scene_transition_in_progress
        || !binding.matches(documents.asset_root(), &media, workspaces.active_tab, &preview)
    { return; }
    let result = if *action == SceneMenuAction::CleanUnusedMaterials {
        // 清理针对当前完整草稿。没有可清理的材质时不改选区、不产生撤销记录。
        animation.document_snapshot().ok_or_else(|| "请等待 GLB 草稿加载完成".to_string())
            .and_then(|before| queue_from_if_changed(&mut animation, binding, &session, &documents, &before,
                |document| Ok(document.clean_unused_materials()? > 0)))
    } else {
        let shape = crate::ui::terrain_objects::tree_shape_target(*action == SceneMenuAction::NewGlbPlane);
        shape.and_then(|shape| queue(&mut animation, binding, &session, &documents, move |document| {
            let parent = document.ensure_scene_zero()?;
            source_glbs::append_primitive(document, parent, shape, Vec3::ZERO)
        }))
    };
    if let Err(error) = result {
        editor.status = error;
    }
}
