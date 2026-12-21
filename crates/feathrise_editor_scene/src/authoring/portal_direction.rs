//! 方向计算只借出当前文档的边界和传送图。预览实体的所有权始终留在作者会话。
use super::{EditorAuthoringSession, EditorPreviewAssets, refresh_owned_portal_preview};
use bevy::prelude::*;
use feathrise_editor_scene_model::portals::{PortalDirections, PortalGeometry};

pub(crate) fn sync_portal_directions_from_boundary(
    mut commands: Commands,
    preview_assets: Res<EditorPreviewAssets>,
    mut session: ResMut<EditorAuthoringSession>,
    mut worker: ResMut<PortalDirections>,
    numeric: Option<Res<super::boundary::BoundaryThicknessInputState>>,
) {
    if numeric.as_ref().is_some_and(|numeric| numeric.busy()) {
        return; // 等数值输入完成，不捕获或发布中间态。
    }
    let portal_revision = session.portal_revision;
    let boundary_revision = session.boundary_revision;
    let geometry = session.bypass_change_detection().draft.as_mut().map(|draft| PortalGeometry {
        scene: &draft.scene_id,
        portal_revision,
        boundary_revision,
        boundaries: draft.boundaries.as_ref(),
        portals: &mut draft.portals.portals,
    });
    let result = (worker.0)(geometry);
    if result.replaced {
        session.set_changed(); // 稳定帧和只读捕获不唤醒草稿消费者。
    }
    for record in result.refresh {
        refresh_owned_portal_preview(&mut commands, &preview_assets, &mut session, &record);
    }
}
