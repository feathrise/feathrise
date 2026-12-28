//! 原预览宿主向独立动画插件发布工程身份和输入门，原场景资源继续拥有生命周期。

use super::{AssetPreviewState, AssetPreviewWorkspace, DocumentState};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    SceneEditorSystemSet,
    resources::*,
    ui::{
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::{
    assembly::{AnimationOperations, AnimationSystems},
    host::{AnimationHost, AnimationProjectIdentity},
};
use feathrise_editor_project_browser_model::file_operations::path_key;
use std::path::{Path, PathBuf};

pub(crate) mod project_close;
mod cleanup;
mod mounted;
pub(crate) use feathrise_editor_animation_model::mounted::AnimatedPlacement;
mod source_scene;
pub(crate) use source_scene::OpenSourceMesh;
pub(crate) use feathrise_editor_animation_model::resources::AnimationEditorState;
pub(super) use feathrise_editor_animation_model::{
    preview::PreviewRuntime as AnimationPreviewRuntime,
    request::{PreviewRigAnimation, checked_clip_path},
    resources::BindingState as WeightBinding,
};

#[cfg(feature = "validation")]
pub(crate) use feathrise_editor_animation::{
    active_project_clip, project_clip_properties, properties_panel_visible,
    rig_animation_diagnostic, rig_animation_identity, rig_animation_probe, timeline_dock_probe,
};

#[cfg(any(test, feature = "validation"))]
pub(crate) use feathrise_editor_animation::workflow_validation;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod publication_tests;
#[cfg(test)]
mod timeline_scene_shortcut_tests;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod workflow_validation_tests;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AnimationInputHost;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::ui) struct SceneAnimationOpen;

#[derive(SystemParam)]
struct HostInputs<'w, 's> {
    editor: Res<'w, SceneEditorState>,
    sidebar: Res<'w, SceneEditorSidebarState>,
    workspace: Res<'w, PresetWorkspaceState>,
    documents: Res<'w, DocumentState>,
    authoring: Option<Res<'w, crate::authoring::EditorAuthoringSession>>,
    tree: Option<Res<'w, super::gltf_tree::TreeState>>,
    glb_root: Query<'w, 's, (&'static super::gltf_tree::Slot, &'static bevy::ui::RelativeCursorPosition,
        &'static InheritedVisibility), With<crate::ui::gltf_browser::SceneTreeRootRow>>,
    workbench: Option<Res<'w, crate::workbench::WorkbenchModel>>,
    shared_commands: Option<Res<'w, Messages<super::documents::RequestDocumentCommand>>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    animation: Option<ResMut<'w, AnimationEditorState>>,
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    browser: Option<Res<'w, SceneBrowserState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    external: Option<Res<'w, crate::authoring::TerrainExternalChangeState>>,
    scene_drag: Option<Res<'w, SceneBrowserDragState>>,
    shading: crate::viewport::shading::Pointer<'w, 's>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    pointer: crate::viewport::context::ViewportPointer<'w, 's>,
}

/// 取得租约时立即同步，归还后也由宿主同步。路径不变时保持动画资源的变更标记。
pub(crate) fn sync_blender_writes(animation: &mut Mut<AnimationEditorState>, writes: &crate::ui::file_manager::FileWriteReservations) {
    if !animation.write_reserved_sources.iter().map(PathBuf::as_path).eq(writes.blender_paths()) {
        animation.write_reserved_sources = writes.blender_paths().map(Path::to_owned).collect();
        animation.write_source_key = path_key;
        animation.changed(); // 旧按钮按下、临时数值绑定不得在占用或解锁后重放。
    }
}

// 不能使用上一帧的悬停状态。页签、文件根和画布都在当前帧的输入派发前判定。
fn publish_drop_hover(source: HostInputs, mut host: ResMut<AnimationHost>) {
    use crate::viewport::components::ViewportHost;
    host.glb_drop_hover = source.media.as_deref().filter(|media| media.active(source.workspace.active_tab))
        .and_then(|media| media.expanded.as_ref()).filter(|tab| {
            source.preview.as_ref().is_some_and(|p| p.selected_tab == Some(tab.id)
                && p.selected_path.as_deref() == Some(tab.path.as_str()) && p.external_preview.is_none())
                && (source.pointer.document_input(ViewportHost::Asset).is_some_and(|frame| frame.hovered)
                    || source.tree.as_ref().is_some_and(|tree| tree.last_central_glb == Some(tab.id)
                        && tree.selected.as_ref().is_some_and(|s| s.path == tab.path)
                        && source.glb_root.iter().any(|(slot, cursor, visible)| visible.get() && cursor.cursor_over()
                            && slot.identity() == Some((tree.revision, usize::MAX)))))
        }).map(|tab| tab.id);
}

fn publish_host(source: HostInputs, mut host: ResMut<AnimationHost>) {
    // 各原阶段就地借用宿主权威状态。只在路径改变时更新副本，预览、草稿和任务仍共用原资源。
    let root = source.documents.asset_root();
    if host.asset_root != root {
        host.asset_root = root.to_owned();
    }
    match project_context(root, source.workbench.as_deref()) {
        Some(context) if host.project_identity.as_ref().is_none_or(|identity|
            identity.asset_root != root || identity.context != context) => {
            host.project_identity = Some(AnimationProjectIdentity { asset_root: root.to_owned(), context });
        }
        None => host.project_identity = None,
        _ => {}
    }
    if host.selected_asset != source.editor.selected_asset {
        host.selected_asset
            .clone_from(&source.editor.selected_asset);
    }
    host.file_reserved_sources.clear();
    if !source.documents.file_writes.is_empty() {
        if let Some(path) = source.preview.as_ref().and_then(|preview| preview.selected_path.as_ref())
            .map(|path| root.join(path)).filter(|path| source.documents.file_writes.blocks(path)) {
            host.file_reserved_sources.push(path);
        }
        if let Some(animation) = &source.animation {
            for path in animation.source().into_iter()
                .chain(animation.active.as_deref())
                .chain(animation.work.as_ref().map(|work| work.path.as_path()).or_else(|| animation.saving_source()))
                .chain(animation.directory_pick.as_ref().map(|pick| pick.source.as_path()))
                .chain(animation.transfer_work.as_ref().and_then(|t| t.live_source.as_ref()).map(|file| file.path.as_path()))
                .chain(animation.composition_output.as_deref())
            {
                if source.documents.file_writes.blocks(path) && !host.reserves_file(path) {
                    host.file_reserved_sources.push(path.to_owned());
                }
            }
        }
    }
    if let Some(animation) = source.animation {
        let mut animation: Mut<AnimationEditorState> = animation.into();
        sync_blender_writes(&mut animation, &source.documents.file_writes);
        // 只探测组合事务实际使用的文件，和建模入口共用场景源草稿与保存冲突检查。
        let mut blocked = Vec::new();
        let preview = source.preview.as_ref().and_then(|p| p.selected_path.as_ref()).map(|p| root.join(p));
        for path in preview.as_deref().into_iter()
            .chain(animation.active.as_deref())
            .chain(animation.work.as_ref().map(|w| w.path.as_path()).or_else(|| animation.saving_source()))
            .chain(animation.composition_output.as_deref())
            .chain(animation.ready_import.as_ref().and_then(|p| p.transfer.live_source.as_ref()).map(|f| f.path.as_path()))
            .chain(animation.transfer_work.as_ref().and_then(|t| t.live_source.as_ref()).map(|f| f.path.as_path()))
        {
            let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) else { continue; };
            let loaded = animation.saving_source().filter(|&source| source == path)
                .and_then(|source| animation.sessions.get(source)).map(|session| session.document.source_path());
            if super::structure_edits::check_glb_write(path, &relative.replace('\\', "/"), loaded,
                source.authoring.as_deref(), &source.documents).is_err() && !blocked.iter().any(|p: &PathBuf| p == path)
            {
                blocked.push(path.to_owned());
            }
        }
        if animation.transfer_blocked != blocked { animation.transfer_blocked = blocked; }
    }
    host.tab = source.workspace.active_tab;
    use crate::viewport::components::ViewportHost;
    host.scene_view = source.media.as_ref().and_then(|media| media.scene_animation.as_ref())
        .filter(|_| host.tab == feathrise_editor_core::PresetWorkspaceTab::Scene)
        .and_then(|_| source.pointer.document_input(ViewportHost::Scene))
        .map(|frame| feathrise_editor_animation_model::host::SceneAnimationView {
            entity: frame.camera_entity, camera: *frame.camera, cursor: frame.cursor, hovered: frame.hovered,
        });
    host.shared_document_commands = source.shared_commands.is_some();
    host.open = source.editor.open;
    host.closing = source.editor.close_requested;
    host.switching_scene = source.editor.pending_scene_transition.is_some()
        || source.editor.new_scene_dialog_open
        || source.editor.scene_switch_confirmation.is_some();
    host.modal_open = source.settings.as_ref().is_some_and(|s| s.open)
        || source.browser.as_ref().is_some_and(|s| s.dialog.is_some())
        || source
            .deletion
            .as_ref()
            .is_some_and(|s| s.confirmation.is_some())
        || source.external.as_ref().is_some_and(|s| s.modal_open())
        || source.editor.unsaved_changes_confirmation_open()
        || !host.file_reserved_sources.is_empty();
    host.sidebar_assets_visible = source.sidebar.right == EditorRightSidebarTab::Assets
        && source
            .layout
            .as_ref()
            .is_none_or(|layout| layout.inspector_shown());
    host.weights_own_viewport = source.sidebar.right == EditorRightSidebarTab::Weights;
    host.layout_dragging = source
        .layout
        .as_ref()
        .is_some_and(|state| state.drag.is_some() || state.owns_mouse_this_frame);
    host.scene_dragging = source
        .scene_drag
        .as_ref()
        .is_some_and(|state| state.blocks_other_mouse() || state.press.is_some());
    host.shading_hovered = if host.scene_view.is_some() { source.shading.cursor_over_host(ViewportHost::Scene) }
        else { source.shading.cursor_over() };
}

/// 有工作台时只接受其已绑定的工程根；无工作台的独立编辑器沿用已绑定路径。
fn project_context(root: &Path, workbench: Option<&crate::workbench::WorkbenchModel>) -> Option<Option<u64>> {
    if root.as_os_str().is_empty() { return None; }
    match workbench {
        Some(model) if model.asset_root.as_deref() == Some(root) => Some(Some(model.context)),
        Some(_) => None,
        None => Some(None),
    }
}

fn reload_published_glb(
    mut animation: ResMut<AnimationEditorState>,
    documents: Res<DocumentState>,
    workbench: Option<Res<crate::workbench::WorkbenchModel>>,
    assets: Option<Res<AssetServer>>,
) {
    let Some(publication) = animation.glb_publication.take() else { return; };
    let root = documents.asset_root();
    let origin = publication.origin;
    if origin.project.asset_root != root
        || project_context(root, workbench.as_deref()) != Some(origin.project.context)
        || feathrise_editor_assets::files::safe_asset_path(root, &origin.relative).is_err()
    {
        return;
    }
    if let Some(assets) = assets {
        // 正式实例共用路径句柄；刷新请求不等同于它们已完成重建。
        // 以文件路径传入，避免文件名中的 # 被解析为子资产标签。
        assets.reload(std::path::PathBuf::from(origin.relative));
    }
}

pub(super) fn install(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_animation::AnimationEditorPlugin>() {
        app.add_plugins(feathrise_editor_animation::AnimationEditorPlugin);
    }

    install_input_boundary(app);
    app.init_resource::<feathrise_editor_animation_model::resources::CleanupReferences>()
        .add_message::<PreviewRigAnimation>()
        .add_message::<OpenSourceMesh>()
        .add_message::<crate::ui::scene_motion::OpenSceneAnimation>()
        .add_systems(Update, mounted::maintain.after(super::workspace::actions)
            .before(AnimationInputHost).in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, source_scene::open
            .in_set(SceneAnimationOpen)
            .after(crate::ui::scene_context_menu::SceneMenuDispatch)
            .after(super::workspace::actions)
            // 场景菜单在输入占用发布之后提交，异步动画驱动从本帧 Tasks 接续。
            .in_set(SceneEditorSystemSet::Input))
        .configure_sets(
            Update,
            AnimationSystems::Drive.before(feathrise_editor_scene_model::preview::PreviewStage::Poll),
        )
        .configure_sets(
            Update,
            AnimationSystems::Preview
                .after(feathrise_editor_scene_model::preview::PreviewStage::Poll)
                .before(feathrise_editor_scene_model::preview::PreviewStage::View),
        )
        .add_systems(
            Update,
            publish_drop_hover.before(feathrise_editor_animation_model::host::GlbDragInput)
                .before(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            receive_rig_animation
                .after(super::workspace::actions)
                .after(super::ProjectAnimationPickSet)
                .after(super::morph_author::input)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            // 只接在任务阶段的宿主发布之后，同名的输入与表现系统不参与此顺序。
            (publish_host, cleanup::check).chain()
                .after(feathrise_editor_scene_model::preview::PreviewStage::Invalidate)
                .after(crate::authoring::poll_draft_save)
                .before(AnimationSystems::Drive)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            reload_published_glb
                .after(AnimationSystems::Drive)
                .before(feathrise_editor_scene_model::preview::PreviewStage::Poll)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            publish_host
                .after(super::subasset_presentation::sync_asset_preview_subassets)
                .before(AnimationSystems::Presentation)
                .in_set(SceneEditorSystemSet::Presentation),
        );
}

// 独立动画与场景建模同屏时，必须先发布时间轴按键和鼠标所有权。
fn install_input_boundary(app: &mut App) {
    app.init_resource::<AnimationHost>()
        .configure_sets(
            Update,
            AnimationSystems::Input
                .after(super::workspace::actions)
                .after(super::interaction::handle_asset_preview_actions)
                .before(super::navigation::control_asset_preview)
                .before(crate::authoring::mesh_edit::MeshEditInput)
                .before(crate::authoring::placement_batch::handle_placement_batch)
                .before(crate::ui::actions::handle_editor_shortcuts)
                .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard),
        )
        .add_systems(
            Update,
            publish_host.after(super::interaction::handle_asset_preview_actions)
                .after(crate::ui::file_manager::FileManagerInput)
                // 首次打开或重新获得输入资格时，时间轴必须读取本帧的宿主状态。
                .before(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Prepare)
                .before(AnimationSystems::Input)
                .in_set(AnimationInputHost)
                .in_set(SceneEditorSystemSet::Input),
        );
}

pub(super) fn receive_rig_animation(
    mut requests: MessageReader<PreviewRigAnimation>,
    mut editor: ResMut<SceneEditorState>,
    host: Res<AnimationHost>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    documents: Res<DocumentState>,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    workspace: Res<PresetWorkspaceState>,
    mut animation: ResMut<AnimationEditorState>,
    operations: Res<AnimationOperations>,
    files: Option<Res<crate::ui::file_manager::browser::BrowserSessions>>,
) {
    let Some(request) = requests.read().last() else {
        return;
    };
    let root = documents.asset_root();
    // 文件窗已核验前景、行修订和本帧片段确认；该手势仍占总鼠标门，不能挡住它自己的业务接收。
    let file_pick = files.as_ref().is_some_and(|files| files.accepts_clip(&request.animation_path, request.clip_index));
    if host.geometry_owns_viewport
        || !editor.open
        || editor.close_requested
        || editor.pending_scene_transition.is_some()
        || editor.new_scene_dialog_open
        || editor.unsaved_changes_confirmation_open()
        || (guard.blocked() && !file_pick)
        || root.as_os_str().is_empty()
        || !request.matches(&preview, &media, workspace.active_tab, root)
    {
        return;
    }
    let source = match checked_clip_path(root, &request.animation_path).and_then(|source| {
        checked_clip_path(root, &request.model_path)?;
        Ok(source)
    }) {
        Ok(source) => source,
        Err(error) => {
            editor.status = error;
            return;
        }
    };
    (operations.select)(&mut animation, request.clone(), source);
}
