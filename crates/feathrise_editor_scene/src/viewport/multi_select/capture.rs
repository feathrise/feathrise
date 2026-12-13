//! 文档画布上的对象手势。按下、拖动和松手后的分帧捕获使用同一相机及来源。

use super::resources::{SelectedMember, SelectionGesture, SelectionScan, SelectionSource};
use crate::{
    authoring::{EditorAuthoringSession, placement_pose::{is_automatic_volume, placement_record_world_position}},
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::{
        asset_preview::{AnimationEditorState, DisplayedModel},
        scene_objects::{SceneObjectState, effective_metadata},
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    },
    viewport::{
        components::ViewportHost, context::{ViewportPointer, ViewportPointerFrame},
        modes::ViewportModeState, placement_move::MoveInputContext,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};

#[derive(SystemParam)]
pub(crate) struct SelectionDocument<'w, 's> {
    pub(super) pointer: ViewportPointer<'w, 's>,
    viewport: Option<Res<'w, SceneEditorViewportState>>,
    model: Option<DisplayedModel<'w>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    nodes: Query<'w, 's, (&'static GlobalTransform, &'static InheritedVisibility)>,
}

impl SelectionDocument<'_, '_> {
    pub(super) fn frame(&self, editor: &SceneEditorState, session: &EditorAuthoringSession,
        modes: &ViewportModeState, context: &MoveInputContext) -> Option<(SelectionSource, ViewportPointerFrame)> {
        let host = self.pointer.document_host()?;
        if session.saving || !context.selection_available(editor, host) || !super::box_filter(host, modes.filter)
            || self.animation.as_deref().is_some_and(|animation| animation.owns_mouse())
            || self.sidebar.as_ref().is_some_and(|sidebar| matches!(sidebar.right,
                EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging))
        { return None; }
        let frame = self.pointer.document_input(host)?;
        let source = match host {
            ViewportHost::Scene => {
                let scene_id = &session.draft.as_ref()?.scene_id;
                if self.viewport.as_ref()?.framed_scene_id.as_ref()? != scene_id { return None; }
                SelectionSource::Scene {
                    scene_id: scene_id.clone(),
                    author_revision: session.revision,
                    structure_revision: session.placement_structure_revision,
                    terrain_revision: session.terrain_revision,
                    derived_pose_revision: session.placement_derived_pose_revision,
                }
            }
            ViewportHost::Asset => SelectionSource::Model(self.model.as_ref()?.source()?),
        };
        Some((source, frame))
    }

    /// 只适配候选身份和世界原点。框内判断、每帧预算和完整发布时机对两个来源一致。
    pub(super) fn capture(&self, scan: &mut SelectionScan, session: &EditorAuthoringSession,
        objects: Option<&SceneObjectState>) -> Result<bool, String> {
        let gesture = &scan.gesture;
        let min = gesture.start.min(gesture.current);
        let max = gesture.start.max(gesture.current);
        let model = self.model.as_ref().filter(|_| gesture.source.host() == ViewportHost::Asset);
        let draft = session.draft.as_ref();
        let range = if let Some(model) = model {
            model.rows().ok_or("模型目录已变化，请重新框选")?
        } else {
            0..draft.ok_or("场景已关闭")?.placements.placements.len()
        };
        let start = scan.cursor.max(range.start);
        let end = (start + super::CAPTURE_BUDGET).min(range.end);
        for index in start..end {
            let (position, placement) = if let Some(model) = model {
                let Some(position) = model.row_position(index, &self.nodes) else { continue; };
                if gesture.additive && model.selected_rows().binary_search(&index).is_ok() {
                    scan.rows.push(index);
                    continue;
                }
                (position, None)
            } else {
                let draft = draft.expect("场景范围已核对");
                let record = &draft.placements.placements[index];
                if record.building_preset_id.is_some() || is_automatic_volume(record)
                    || !effective_metadata(objects, session, record).selectable() { continue; }
                // 贴地对象和独立三维地形保存的是局部记录，始终投影手柄使用的真实世界原点。
                let Ok(position) = placement_record_world_position(draft, record) else { continue; };
                (position, Some(record))
            };
            if !gesture.camera.project(position).is_some_and(|p| p.cmpge(min).all() && p.cmple(max).all()) {
                continue;
            }
            if let Some(record) = placement {
                if scan.members.len() == super::MAX_SELECTED {
                    return Err(format!("框选超过{}个普通资产，请缩小范围；原选择已保留", super::MAX_SELECTED));
                }
                scan.members.push(SelectedMember { id: record.id.clone(), index, position });
            } else {
                scan.rows.push(index);
            }
        }
        scan.cursor = end;
        Ok(end == range.end)
    }
}

impl SelectionGesture {
    pub(super) fn matches(&self, source: &SelectionSource, frame: &ViewportPointerFrame, modes: &ViewportModeState) -> bool {
        &self.source == source && self.filter == modes.filter
            && self.camera_entity == frame.camera_entity && self.camera == frame.camera
    }
}
