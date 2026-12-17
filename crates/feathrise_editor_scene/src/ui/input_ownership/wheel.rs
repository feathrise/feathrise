//! 滚轮从内层编辑器到视口再到外层面板。各层独立读空消息，只有归属层更新位置。

use super::BackgroundInput;
use crate::{
    resources::{SceneBrowserDragState, SceneEditorState},
    ui::{asset_preview::*, project_browser::ProjectBrowserPopup, scene_motion},
    viewport::navigation::ViewportNavigationState,
};
use bevy::{ecs::system::SystemParam, prelude::*};

#[derive(SystemParam)]
pub(crate) struct TimelineInput<'w, 's> {
    panels: Query<'w, 's, &'static feathrise_editor_ui::animation_timeline::TimelineViewInput>,
    pub(crate) animation: Option<Res<'w, AnimationEditorState>>,
    pub(crate) scene: Option<Res<'w, scene_motion::Workbench>>,
}

impl TimelineInput<'_, '_> {
    // 时间轴面板先于场景与 GLB 的业务适配执行。视口和侧栏都读这一帧的悬停结果。
    pub(crate) fn over_panel(&self) -> bool {
        self.panels.iter().any(|panel| panel.wheel_owned)
    }

    pub(crate) fn owns_wheel(&self) -> bool {
        self.over_panel() || self.animation.as_ref().is_some_and(|state| state.owns_wheel())
    }
}

#[derive(SystemParam)]
pub(crate) struct PanelWheel<'w, 's> {
    timelines: TimelineInput<'w, 's>,
    documents: Option<Res<'w, DocumentState>>,
    minimap: Option<Res<'w, DocumentMinimapState>>,
    search: Option<Res<'w, AssetSearchState>>,
    replace: Option<Res<'w, AssetReplaceState>>,
    batch: Option<Res<'w, DocumentBatchSaveState>>,
    audio: Option<Res<'w, AudioPreviewState>>,
    background: BackgroundInput<'w>,
    popup: Option<Res<'w, ProjectBrowserPopup>>,
    drag: Option<Res<'w, SceneBrowserDragState>>,
    preview: Option<Res<'w, AssetPreviewNavigation>>,
    viewport: Option<Res<'w, ViewportNavigationState>>,
}

impl PanelWheel<'_, '_> {
    pub(crate) fn blocked(&self, editor: &SceneEditorState) -> bool {
        self.background.blocked(editor)
            || self.popup.as_ref().is_some_and(|popup| popup.owns_mouse())
            || self.drag.as_ref().is_some_and(|drag| drag.blocks_other_mouse())
            || self.timelines.owns_wheel()
            || self.documents.as_ref().is_some_and(|state| state.owns_wheel())
            || self.minimap.as_ref().is_some_and(|state| state.owns_wheel())
            || self.search.as_ref().is_some_and(|state| state.owns_wheel())
            || self.replace.as_ref().is_some_and(|state| state.owns_wheel())
            || self.batch.as_ref().is_some_and(|state| state.owns_wheel())
            || self.audio.as_ref().is_some_and(|state| state.owns_wheel())
            || self.preview.as_ref().is_some_and(|state| state.owns_wheel())
            || self.viewport.as_ref().is_some_and(|state| state.wheel_captured)
    }
}
