//! 将场景树冻结的 GLB 和源节点交给当前窗口的模型动画编辑器。

use super::super::{
    AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, DocumentState, workspace,
};
use crate::{
    authoring::EditorAuthoringSession,
    resources::{SceneEditorLayoutState, SceneEditorState},
    ui::{
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectTarget},
        sidebars::SceneEditorSidebarState,
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::prelude::*;
use std::borrow::Cow;
use feathrise_editor_animation_model::{
    media::AssetPreviewModelTarget,
    request::{DirectoryAnimationAction, SourceAnimationNode, checked_clip_path},
    resources::AnimationEditorState,
};

pub(super) fn open(
    menu: Res<SceneContextMenuState>,
    mut tree_opens: MessageReader<crate::ui::scene_motion::OpenSceneAnimation>,
    session: Res<EditorAuthoringSession>,
    documents: Res<DocumentState>,
    preview: Res<AssetPreviewState>,
    navigation: Res<AssetPreviewNavigation>,
    mut editor: ResMut<SceneEditorState>,
    mut media: ResMut<AssetPreviewWorkspace>,
    mut workspaces: ResMut<VegetationPresetEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut animation: ResMut<AnimationEditorState>,
    mut layout: Option<ResMut<SceneEditorLayoutState>>,
) {
    let clicked = tree_opens.read().map(|event| &event.0).find(|target| {
        target.current(&editor, &session)
            && (matches!(target.key, SceneObjectKey::MainFileAnimation(_))
                || (matches!(target.key, SceneObjectKey::SourceGlbAnimation { .. })
                    && target.allows(SceneMenuAction::EditSourceGlbAnimation)))
    });
    let request = menu.ready.as_ref().filter(|request| {
        request.action.is_source_animation()
            && request.target.current(&editor, &session)
            && request.target.allows(request.action)
    });
    if session.saving || editor.close_requested || documents.asset_root().as_os_str().is_empty() {
        return;
    }
    let (path, action) = if let Some((file, _)) = menu.asset_ready.as_ref()
        .filter(|(_, action)| *action == SceneMenuAction::NewSourceGlbAnimation)
    {
        if !file.matches(documents.asset_root(), &media, workspaces.active_tab, &preview) { return; }
        // 独立文件根和场景里的引用根都交给同一动画草稿事务。
        (Cow::Borrowed(file.path.as_str()), DirectoryAnimationAction::Create { node: None })
    } else {
        let Some((target, menu_action)) = clicked.map(|target| (target, SceneMenuAction::EditSourceGlbAnimation))
            .or_else(|| request.map(|request| (&request.target, request.action))) else { return; };
        let Some(animation) = scene_animation_target(target, menu_action, &session) else { return; };
        animation
    };
    if session.draft.as_ref().is_some_and(|draft| draft.source_glb_edits.version(&path).is_some()) {
        editor.status = "请先保存源 GLB 的结构改动，再编辑动画".into();
        return;
    }
    let source = match checked_clip_path(documents.asset_root(), &path) {
        Ok(path) => path,
        Err(reason) => {
            editor.status = reason;
            return;
        }
    };
    if documents.file_writes.blocks(&source) {
        editor.status = "源 GLB 正在执行文件操作".into();
        return;
    }
    if let Err(error) = workspace::expand(&mut media, &mut workspaces, &path, &preview, &navigation)
    {
        editor.status = error;
        return;
    }
    // 在原窗口激活源模型标签并保留返回的场景。动画采样需要完整节点树，即便上次查看的是单 primitive。
    let tab = media.expanded.as_mut().expect("已激活源模型标签");
    tab.target = AssetPreviewModelTarget::Scene0;
    animation.queue_directory_animation(documents.asset_root().to_owned(), source, tab.id, action);
    editor.selected_asset = Some(path.into_owned());
    editor.status = "正在打开共享源 GLB 动画".into();
    sidebar.reveal_asset_properties();
    if let Some(layout) = layout.as_mut() {
        layout.inspector_visible = true;
    }
}

fn scene_animation_target<'a>(
    target: &'a SceneObjectTarget, menu_action: SceneMenuAction, session: &'a EditorAuthoringSession,
) -> Option<(Cow<'a, str>, DirectoryAnimationAction)> {
    if let SceneObjectKey::MainFileAnimation(source) = target.key {
        let draft = session.draft.as_ref()?;
        // 普通片段从源 GLB 的时间轴浏览。主场景的可写片段沿用其作者保存事务。
        return Some((Cow::Owned(draft.placements_path()), DirectoryAnimationAction::Preview(source)));
    }
    let path = target.source_animation_path(session)?;
    let (mesh, clip) = match &target.key {
        SceneObjectKey::Placement { mesh, .. } => (mesh.as_ref().map(|mesh| (mesh.node_index, &mesh.node_path, mesh.mesh_index)), None),
        SceneObjectKey::SourceGlbData { file, .. } => (file.source_mesh().map(|mesh| (mesh.node_index, &mesh.node_path, mesh.mesh_index)), None),
        SceneObjectKey::SourceGlbAnimation { clip, .. } => (None, Some((*clip, target.name.clone()))),
        _ => return None,
    };
    let node = if let Some((index, path, mesh_index)) = mesh {
        Some(SourceAnimationNode { index: index?, path: path.clone(), mesh_index })
    } else { None };
    let action = if menu_action == SceneMenuAction::NewSourceGlbAnimation {
        DirectoryAnimationAction::Create { node }
    } else { DirectoryAnimationAction::Edit { clip, node } };
    Some((Cow::Borrowed(path), action))
}
