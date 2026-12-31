//! 原摆放面板是唯一的 LOD 控件。显示、提交共用同一个多选作用域，拒绝已失效的按压或输入。
use super::batch::{Batch, Edit};
use crate::{
    authoring::{EditorAuthoringSession, courtyards::CourtyardAuthoringState, placement_batch::PlacementBatchState},
    resources::SceneEditorState,
    ui::{file_manager::FileWriteReservations, gltf_browser::EditorGltfBrowserState, scene_objects::SceneObjectState,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}},
    viewport::{LayerCandidateState, LayerTarget, multi_select::{PlacementSelectionSet, SelectedMember}},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use std::sync::Arc;

#[derive(SystemParam)]
pub(crate) struct Sources<'w, 's> {
    selection: Option<Res<'w, PlacementSelectionSet>>,
    objects: Option<Res<'w, SceneObjectState>>,
    layers: Option<Res<'w, LayerCandidateState>>,
    tabs: Option<Res<'w, PresetWorkspaceState>>,
    sidebars: Option<Res<'w, SceneEditorSidebarState>>,
    layout: Option<Res<'w, crate::resources::SceneEditorLayoutState>>,
    window: Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
    scale: Option<Res<'w, UiScale>>,
    files: Option<Res<'w, FileWriteReservations>>,
    operation: Option<Res<'w, PlacementBatchState>>,
}

impl Sources<'_, '_> {
    pub(super) fn multiple(&self) -> bool {
        self.selection.as_ref().is_some_and(|s| s.members.len() > 1)
    }

    fn scope(&self, editor: &SceneEditorState, browser: &EditorGltfBrowserState,
        session: &EditorAuthoringSession) -> Option<&PlacementSelectionSet> {
        let selection = self.selection.as_deref()?;
        if !self.multiple() || !editor.open || editor.scene_transition_in_progress
            || !selection.ready_for(session) || selection.scene_id != editor.selected_scene_id
            || self.tabs.as_ref().is_some_and(|tabs| tabs.active_tab != PresetWorkspaceTab::Scene)
            || self.sidebars.as_ref().is_some_and(|bar| bar.right != EditorRightSidebarTab::Scene)
            // 收起或窄窗临时隐藏右栏并不切换页签。旧输入与按钮在原选区重开后也必须失效。
            || self.layout.as_deref().is_some_and(|layout| {
                // 输入早于本帧布局回显，缩窗与回车同帧时还需按工作台的真实分栏规则复核一次。
                !layout.inspector_shown() || self.window.single().is_ok_and(|window| {
                    let width = window.width() / self.scale.as_ref().map_or(1., |scale| scale.0.max(0.1));
                    feathrise_editor_workbench::layout::pane_layout(layout, width).inspector.is_none()
                })
            })
            || self.layers.as_ref().and_then(|s| s.selected.as_ref()).is_some_and(|v| !matches!(v, LayerTarget::Placement(_)))
            || browser.selected_group.is_some() || browser.selected_file_item()
        { return None; }
        let draft = session.draft.as_ref()?;
        if browser.selected_author_category(&draft.scene_id).is_some()
            || crate::ui::scene_motion::selected_clip_name(browser, draft).is_some() { return None; }
        Some(selection)
    }

    fn allowed(&self, session: &EditorAuthoringSession, courtyard: &CourtyardAuthoringState) -> bool {
        !self.operation.as_ref().is_some_and(|op| op.busy())
            && !self.files.as_ref().is_some_and(|f| session.placement_file_locked(f))
            && !courtyard.save_pending() && !courtyard.visual_sync_pending()
    }

    pub(super) fn commit(&self, panel: &Panel, edit: Edit, commands: &mut Commands,
        editor: &mut SceneEditorState, browser: &EditorGltfBrowserState, session: &mut EditorAuthoringSession,
        courtyard: Option<&mut CourtyardAuthoringState>) {
        let result = (|| {
            let stale = "多选对象或编辑权限已变化，请重新选择";
            let batch = panel.batch.as_ref().ok_or(stale)?;
            let selection = self.scope(editor, browser, session).ok_or(stale)?;
            let courtyard = courtyard.filter(|c| self.allowed(session, c)).ok_or(stale)?;
            batch.apply(edit, commands, session, selection, self.objects.as_deref(), courtyard, editor)
        })();
        editor.status = match result {
            Ok(0) => "所选摆放的该项设置未变化".into(),
            Ok(n) => format!("已更新 {n} 个摆放的 LOD 设置"),
            Err(reason) => reason,
        };
    }
}

#[derive(Default)]
pub(crate) struct Panel {
    pub(super) batch: Option<Batch>,
    pub(in crate::ui) notice: Option<&'static str>,
    pub(in crate::ui) revision: u64,
    // 同类检查被拒绝也保留对应发布版本，避免稳定帧反复扫描混合选集。
    mixed: Option<(Arc<Vec<SelectedMember>>, u64, u64)>,
    pub(super) editing: Option<(Entity, feathrise_editor_ui::NumericInputCommitSource)>,
}

impl Panel {
    pub(in crate::ui) fn binding(&self) -> Option<&Batch> { self.batch.as_ref() }

    pub(super) fn bound(&self) -> bool { self.batch.is_some() || self.notice.is_some() }

    pub(super) fn refresh(&mut self, sources: &Sources, editor: &SceneEditorState, browser: &EditorGltfBrowserState,
        session: &EditorAuthoringSession, courtyard: Option<&CourtyardAuthoringState>, available: bool) -> bool {
        let old = self.bound();
        let scope = sources.scope(editor, browser, session);
        let mut batch = None;
        let mut notice = None;
        if let Some(selection) = scope {
            let objects = sources.objects.as_deref();
            if !available || courtyard.is_none_or(|c| !sources.allowed(session, c)) {
                notice = Some("多选属性暂不可用");
            } else if self.batch.as_ref().is_some_and(|b| b.current(session, selection, objects)) {
                return false;
            } else if self.mixed.as_ref().is_some_and(|(members, rev, author)| {
                *rev == selection.revision && *author == session.revision && Arc::ptr_eq(members, &selection.members)
            }) {
                return false;
            } else {
                match Batch::capture(session, selection, objects) {
                    Ok(next) => batch = Some(next),
                    Err(message) => notice = Some(message),
                }
            }
        }
        if self.batch.is_none() && batch.is_none() && self.notice == notice && self.mixed.is_none() {
            return false;
        }
        self.mixed = scope.filter(|_| notice == Some(super::batch::MIXED_KIND))
            .map(|s| (s.members.clone(), s.revision, session.revision));
        self.batch = batch;
        self.notice = notice;
        self.editing = None;
        self.revision = self.revision.wrapping_add(1);
        old || self.bound()
    }
}
