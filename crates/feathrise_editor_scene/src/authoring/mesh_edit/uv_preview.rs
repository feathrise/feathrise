//! 小窗和展开画布共用活动网格的 UV 预览，场景只提供当前会话。
pub(crate) use feathrise_editor_scene_model::mesh_session::uv_preview::MeshUvPreview;
use feathrise_editor_scene_model::mesh_session::{input::MeshSessionOps, uv_preview::Canvas};
use super::MeshEditState;
use bevy::prelude::*;

pub(super) fn sync(ops: Res<MeshSessionOps>, mut state: ResMut<MeshEditState>, canvas: Canvas) {
    (ops.sync_uv)(state.reborrow().map_unchanged(|state| &mut state.core), canvas);
}

/// 输入回归从真实布局取三个面内点，避免把展开算法或固定屏幕位置写进夹具。
#[cfg(test)]
pub(super) fn face_centers(state: &MeshEditState) -> [Vec2; 3] {
    let mesh = state.surface_mesh().unwrap();
    let layout = feathrise_editor_mesh::test_support::load(state.surface_source().unwrap().node, mesh, state.surface_document().unwrap(),
        &std::sync::atomic::AtomicBool::new(false)).unwrap();
    [0, 1, 2].map(|face| {
        let triangle = &mesh.face_sources(face).unwrap()[0];
        let [a, b, c] = layout.triangle(triangle, layout.fitted).unwrap();
        ((a + b + c) / 3.).as_vec2()
    })
}
