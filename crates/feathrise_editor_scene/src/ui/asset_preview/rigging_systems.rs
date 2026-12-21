//! 绑定插件交接到工作台的动作。只处理文件窗、媒体标签、目录和场景状态。
use bevy::prelude::*;
use feathrise_editor_scene_model::rigging::{RigWorkspaceAction, RigPublished};
use super::{
    super::{AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, OpenAssetPreview, PickProjectAnimationClip,
        animation::{AnimationEditorState, PreviewRigAnimation}, workspace},
    context::Context,
    resources::*,
    types::*,
};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    resources::{EditorAssetCatalog, EditorTextInputGuard, SceneEditorLayoutState, SceneEditorState},
    ui::{file_manager::{FileManagerState, OpenAnimationPicker, ProjectMotionTarget},
        project_browser::ProjectBrowserState,
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, SceneEditorSidebarState}},
};


fn motion_target(context: &Context) -> Option<ProjectMotionTarget> {
    let candidate = context.candidate()?;
    Some(ProjectMotionTarget { asset_root: candidate.root.to_path_buf(), path: candidate.path.to_owned(),
        generation: candidate.generation, tab: context.active_tab_id()? })
}

pub(super) fn pick_project_animation(
    mut picks: MessageReader<PickProjectAnimationClip>,
    mut contexts: ParamSet<(Context, (
        ResMut<SceneEditorSidebarState>,
        Option<ResMut<SceneEditorLayoutState>>,
        ResMut<SceneEditorState>,
        ResMut<AssetPreviewWorkspace>,
        ResMut<PresetWorkspaceState>,
    ))>,
    state: Res<RiggingState>,
    text: Res<EditorTextInputGuard>,
    navigation: Res<AssetPreviewNavigation>,
    preview: Res<AssetPreviewState>,
    mut animation: ResMut<AnimationEditorState>,
    mut rig_preview: MessageWriter<PreviewRigAnimation>,
    files: Option<Res<crate::ui::file_manager::browser::BrowserSessions>>,
    mut manager: Option<ResMut<FileManagerState>>,
) {
    let Some(pick) = picks.read().last() else { return; };
    let context = contexts.p0();
    let file_window = files.as_ref().is_some_and(|files| files.accepts_clip(&pick.asset_path, pick.clip_index));
    if !context.can_pick_project_animation(file_window) || state.owns_mouse() || text.block_shortcuts {
        return;
    }
    if let Some(target) = &pick.target {
        // 选择窗只向打开时的模型提交。目标失效不能转入普通文件的后备打开流程。
        if !file_window || motion_target(&context).as_ref() != Some(target) {
            return;
        }
    }
    let root = context.asset_root().to_path_buf();
    if root.as_os_str().is_empty() {
        return;
    }
    let source = super::super::animation::checked_clip_path(&root, &pick.asset_path);
    let role = context.active_tab_id().zip(context.candidate())
        .filter(|(_, candidate)| candidate.entry == Entry::Skinned)
        .map(|(tab, candidate)| PreviewRigAnimation {
            model_path: candidate.path.to_owned(),
            animation_path: pick.asset_path.clone(),
            clip_index: pick.clip_index,
            host_path: candidate.path.to_owned(),
            host_generation: candidate.generation,
            host_tab: tab,
            asset_root: root.clone(),
            // 目录索引可能刚采用同路径的新文件，不能沿用旧的只读动画文档。
            recheck_source: true,
        });
    if pick.target.is_some() && role.is_none() { return; }
    let (mut sidebar, layout, mut editor, mut media, mut workspaces) = contexts.p1();
    let source = match source {
        Ok(source) => source,
        Err(error) => {
            editor.status = error;
            return;
        }
    };
    let properties_path = if let Some(role) = role {
        let path = role.host_path.clone();
        animation.cancel_directory_pick();
        // 选择动作不改变当前角色标签，原接收系统继续验证角色与工程身份。
        rig_preview.write(role);
        path
    } else {
        if let Err(error) = workspace::expand(&mut media, &mut workspaces, &pick.asset_path, &preview, &navigation) {
            editor.status = error;
            return;
        }
        let tab = media.expanded.as_ref().expect("原 GLB 打开已激活媒体标签").id;
        animation.queue_directory_pick(root, source, tab, pick.clip_index);
        pick.asset_path.clone()
    };
    editor.selected_asset = Some(properties_path);
    sidebar.reveal_asset_properties();
    if let Some(mut layout) = layout {
        layout.inspector_visible = true;
    }
    if let (Some(target), Some(manager)) = (&pick.target, manager.as_mut()) {
        manager.finish_animation_picker(target);
    }
}

pub(super) fn apply(
    mut actions: MessageReader<RigWorkspaceAction>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    layout: Option<ResMut<SceneEditorLayoutState>>,
    mut editor: ResMut<SceneEditorState>,
    mut media: ResMut<AssetPreviewWorkspace>,
    mut workspace: ResMut<PresetWorkspaceState>,
    mut open: MessageWriter<OpenAssetPreview>,
    navigation: Res<AssetPreviewNavigation>,
    catalog: Option<Res<EditorAssetCatalog>>,
    browser: Option<Res<ProjectBrowserState>>,
    manager: Option<Res<FileManagerState>>,
    mut pickers: Option<ResMut<Messages<OpenAnimationPicker>>>,
    preview: Res<AssetPreviewState>,
) {
    let Some(action) = actions.read().last() else { return; };
    match action {
        RigWorkspaceAction::Motion { root, path, generation, active_tab } => {
            let (Some(manager), Some(pickers)) = (manager.as_ref(), pickers.as_mut()) else { return; };
            let folder = catalog.as_ref().filter(|_| browser.as_ref().is_some_and(|browser| browser.assets_visible()))
                .map_or("", |catalog| catalog.current_folder.as_str());
            let directory = crate::ui::external_files::platform_path(&root.join(folder));
            // 小预览沿原标签流程打开同一模型后再冻结身份，文件窗的候选点击不更换模型。
            let tab = if let Some(tab) = *active_tab {
                tab
            } else {
                if let Err(error) = workspace::expand(&mut media, &mut workspace, path, &preview, &navigation) {
                    editor.status = error;
                    return;
                }
                editor.selected_asset = Some(path.clone());
                sidebar.reveal_asset_properties();
                if let Some(mut layout) = layout { layout.inspector_visible = true; }
                media.expanded.as_ref().expect("已打开当前模型标签").id
            };
            pickers.write(OpenAnimationPicker {
                context: manager.service_context(),
                directory,
                target: ProjectMotionTarget { asset_root: root.clone(), path: path.clone(), generation: *generation, tab },
            });
        }
        RigWorkspaceAction::Launch { path, mounted, picking_reference, central } => {
            let (mounted, picking_reference, central) = (*mounted, *picking_reference, *central);
            if !central {
                // 原侧栏可以启动工作流；同一模型移入中央标签后有更大的关节编辑画布。
                open.write(OpenAssetPreview {
                    path: path.clone(),
                });
            }
            // 绑骨另存新文件，清除进入源模型工具时的通用写回提示。
            if mounted { editor.status.clear(); }
            if picking_reference && !mounted {
                editor.selected_asset = Some(path.clone());
                sidebar.reveal_asset_properties();
            }
            if picking_reference {
                sidebar.navigator = EditorNavigatorTab::Assets;
            }
            if central {
                sidebar.rigging_available = true;
                sidebar.right = EditorRightSidebarTab::Rigging;
            }
            if let Some(mut layout) = layout {
                // 绑骨的两个侧栏恢复到原工作布局，预览继续使用同一个画布。
                if let Some((content, _)) = layout.focus_restore.take() {
                    layout.content_visible = content;
                }
                layout.inspector_visible = true;
                layout.content_visible |= picking_reference;
            }
        }
    }
}

pub(super) fn retire_animation_picker(
    context: Context,
    mut manager: Option<ResMut<FileManagerState>>,
) {
    let Some(manager) = manager.as_mut() else { return; };
    if !manager.windows.iter().any(|window| window.is_animation_picker()) { return; }
    let target = motion_target(&context);
    manager.close_stale_animation_picker(|current| super::super::documents::cinematic::is_path(&current.path)
        || super::super::documents::animation_controller::is_path(&current.path) || target.as_ref() == Some(current));
}

/// 生成结果使用独立标签。新标签继承校正时的取景，已打开过的结果保留自己的视角。
fn open_generated_model(
    media: &mut AssetPreviewWorkspace,
    workspace: &mut PresetWorkspaceState,
    path: &str,
    preview: &AssetPreviewState,
    navigation: &AssetPreviewNavigation,
) -> Result<(), String> {
    let previous = media.next_tab;
    workspace::expand(media, workspace, path, preview, navigation)?;
    if media.next_tab != previous && let Some(entry) = &mut media.expanded {
        entry.remember(navigation);
    }
    Ok(())
}


pub(super) fn published(
    mut receipts: MessageReader<RigPublished>,
    mut media: ResMut<AssetPreviewWorkspace>,
    mut workspace: ResMut<PresetWorkspaceState>,
    mut editor: ResMut<SceneEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    preview: Res<AssetPreviewState>,
    navigation: Res<AssetPreviewNavigation>,
    mut catalog: Option<ResMut<EditorAssetCatalog>>,
) {
    let Some(RigPublished {path, follow}) = receipts.read().last() else { return; };
    let parent = path
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    if let Some(catalog) = &mut catalog
        && catalog.current_folder == parent
        && catalog.pending_reveal_revision().is_none()
    {
        // 原目录刷新不改选中资产；作者已经换目录或发起定位时，保留其最新浏览意图。
        catalog.requested_revision = catalog.requested_revision.wrapping_add(1);
    }
    // 只有独立模型标签跟随生成文件，场景保留摆放引用。
    if *follow {
        if let Err(error) = open_generated_model(&mut media, &mut workspace, path, &preview, &navigation) {
            editor.status = format!("{path} · {error}");
            return;
        }
        editor.selected_asset = Some(path.clone());
        sidebar.reveal_asset_properties();
    }
}

#[test]
fn generated_model_preserves_the_original_tab_and_view() {
    let mut media = AssetPreviewWorkspace::default();
    let mut workspace = PresetWorkspaceState::default();
    let mut preview = AssetPreviewState::default();
    let mut navigation = AssetPreviewNavigation::default();
    preview.selected_path = Some("source.glb".into());
    workspace::expand(&mut media, &mut workspace, "source.glb", &preview, &navigation).unwrap();
    let original = media.expanded.as_ref().unwrap().id;
    media.central_active = true;
    media.restore_view = false;
    navigation.view.extent = 5.0;
    navigation.framed = true;
    open_generated_model(&mut media, &mut workspace, "result.glb", &preview, &navigation).unwrap();
    let generated = media.expanded.as_ref().unwrap();
    assert_eq!(generated.path, "result.glb");
    assert_ne!(generated.id, original);
    assert_eq!(generated.view, navigation.view);
    assert!(generated.framed && media.restore_view);
    assert_eq!(media.parked.len(), 1);
    let source = &media.parked[0];
    assert_eq!(source.id, original);
    assert_eq!(source.path, "source.glb");
    assert_eq!(source.view, navigation.view);
    assert_eq!(source.return_tab, generated.return_tab);
}
