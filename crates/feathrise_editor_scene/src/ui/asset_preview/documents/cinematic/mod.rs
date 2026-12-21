//! 场景工作台只提供停靠挂点、当前视口和已保存的场景动画目录。
//! 演出轨道、输入、异步编辑与试播由作者插件组统一装配。
mod layout;
mod objects;
#[cfg(feature = "validation")]
pub(crate) mod validation;

use super::DocumentState;
use bevy::prelude::*;
use crate::{
    SceneEditorSystemSet,
    authoring::EditorAuthoringSession,
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::{gltf_browser::EditorGltfBrowserState, sidebars::SceneEditorSidebarState},
    viewport::{self, SCENE_EDITOR_BRUSH_RENDER_LAYER, instances},
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_documents_model::session::{
    DocumentStage, cinematic::{CinematicStage, SavedMotion, SceneCinematic, SceneInputs, StoryboardCamera, matches_scene},
};
use feathrise_scene_content::SceneId;

pub(crate) use feathrise_editor_documents_model::session::cinematic::{FORM_NOTICE, in_scene, is_path};
pub use feathrise_editor_documents_model::session::cinematic::{CinematicPreview, CinematicPreviewFrame};
pub(crate) use layout::{dock, properties_page};

pub(crate) fn active_in_scene(docs: &DocumentState, editor: &SceneEditorState, tab: PresetWorkspaceTab) -> bool {
    matches_scene(docs, current_scene(editor), tab)
}

fn current_scene(editor: &SceneEditorState) -> Option<&SceneId> {
    editor.selected_scene_id.as_ref().filter(|_| editor.open && !editor.close_requested
        && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none())
}

/// 场景树、资产栏与工程文件共用打开入口，留在原场景工作区并复用文档加载槽。
pub(crate) fn open_file(
    path: String,
    docs: &mut DocumentState,
    workspace: &mut PresetWorkspaceState,
    editor: &SceneEditorState,
    sidebar: Option<&mut SceneEditorSidebarState>,
) -> Result<(), String> {
    let scene = current_scene(editor).ok_or("请先进入要编辑演出的场景")?.clone();
    let previous = docs.cinematic.take();
    if let Err(error) = docs.reserve_slot(&path) {
        docs.cinematic = previous;
        return Err(error);
    }
    if docs.active.as_deref() == Some(&path) && docs.current().is_none() && !docs.is_loading(&path) {
        docs.request_load(path.clone()); // 再次打开可重试上次读取失败的资产。
    }
    docs.cinematic = Some(SceneCinematic { scene, path });
    if workspace.active_tab != PresetWorkspaceTab::Scene {
        workspace.active_tab = PresetWorkspaceTab::Scene;
        workspace.touch_ui();
    }
    if let Some(sidebar) = sidebar { sidebar.reveal_cinematic_properties(); }
    Ok(())
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<SceneInputs>()
        .init_resource::<CinematicPreview>()
        .insert_resource(StoryboardCamera {
            brush_layer: SCENE_EDITOR_BRUSH_RENDER_LAYER,
            spawn: instances::spawn_offscreen_camera,
        })
        .add_systems(Update, scene_inputs.in_set(DocumentStage::Entry).in_set(SceneEditorSystemSet::Input))
        // 本帧刚打开或换代的场景与离屏相机必须在试播前刷新，不能沿用输入时的旧视口。
        .add_systems(Update, scene_inputs.after(viewport::sync_editor_viewport_camera)
            .in_set(SceneEditorSystemSet::Cursor))
        .add_systems(Update, objects::apply.after(CinematicStage::Preview)
            .in_set(SceneEditorSystemSet::Presentation));
}

fn scene_inputs(
    docs: Res<DocumentState>,
    session: Option<Res<EditorAuthoringSession>>,
    browser: Option<Res<EditorGltfBrowserState>>,
    viewport: Option<Res<SceneEditorViewportState>>,
    mut inputs: ResMut<SceneInputs>,
) {
    if docs.cinematic.is_none() {
        if inputs.motion.is_some() || inputs.camera.is_some() || inputs.selected_placement_id.is_some() {
            *inputs = default();
        }
        return;
    }
    let selected = browser.as_deref().and_then(|state| state.selected_placement_id.as_ref());
    if inputs.selected_placement_id.as_ref() != selected {
        inputs.selected_placement_id = selected.cloned();
    }
    inputs.camera = viewport.map(|viewport| viewport.camera);
    inputs.revision = session.as_deref().map_or(0, |session| session.revision);
    let Some((session, draft)) = session.as_deref().and_then(|s| Some((s, s.draft.as_ref()?))) else {
        inputs.motion = None;
        return;
    };
    if inputs.motion.as_ref().is_none_or(|motion| {
        !std::sync::Arc::ptr_eq(&motion.source, &draft.motion.source)
            || motion.save_sequence != session.successful_save_sequence || motion.scene != draft.scene_id
    }) {
        inputs.motion = Some(SavedMotion {
            scene: draft.scene_id.clone(),
            source: draft.motion.source.clone(),
            save_sequence: session.successful_save_sequence,
            clips: draft.motion.cinematic_clips(),
        });
    }
}
