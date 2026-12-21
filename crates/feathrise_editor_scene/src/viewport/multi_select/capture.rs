//! 文档画布上的对象手势。按下、拖动和松手后的分帧捕获使用同一相机及来源。

use super::resources::{SelectionScan, SelectionSource};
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
        use feathrise_editor_scene_model::selection::multi::SelectionPoint;
        let additive = scan.gesture.additive;
        if scan.gesture.source.host() == ViewportHost::Asset {
            let model = self.model.as_ref().ok_or("模型已关闭")?;
            return scan.advance(model.rows().ok_or("模型目录已变化，请重新框选")?, |index| {
                let position = model.row_position(index, &self.nodes)?;
                Some(if additive && model.selected_rows().binary_search(&index).is_ok() {
                    SelectionPoint::Retain
                } else { SelectionPoint::Row(position) })
            });
        }
        let draft = session.draft.as_ref().ok_or("场景已关闭")?;
        scan.advance(0..draft.placements.placements.len(), |index| {
            let record = &draft.placements.placements[index];
            if record.building_preset_id.is_some() || is_automatic_volume(record)
                || !effective_metadata(objects, session, record).selectable() { return None; }
            Some(SelectionPoint::Placement(&record.id, placement_record_world_position(draft, record).ok()?))
        })
    }
}
