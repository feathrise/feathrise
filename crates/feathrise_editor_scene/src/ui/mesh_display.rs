//! 网格编辑只读当前画布状态和手势回执。配方、独立文件和场景实例由投影所有者核对身份。

use super::{
    asset_preview::{AssetPreviewState, surface_projection::SurfaceProjection},
    mesh_projection::Gesture,
    scene_source_glb::SceneProjection,
};
use crate::authoring::mesh_edit::{MeshEditState, NativeSurfaceCandidate, SceneNativeEntry};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::{data::AnimationDocument, resources::MeshGeometryTarget};
use std::sync::Arc;

#[derive(SystemParam)]
pub(crate) struct MeshDisplay<'w> {
    preview: Option<Res<'w, AssetPreviewState>>,
    file: Option<Res<'w, SurfaceProjection>>,
    scene: Option<Res<'w, SceneProjection>>,
}

/// 生产系统借用 SystemParam，实窗验收借用只读 World，共用同一回执查询。
pub(crate) struct MeshDisplayRef<'a> {
    file: Option<&'a SurfaceProjection>,
    scene: Option<&'a SceneProjection>,
}

impl MeshDisplay<'_> {
    pub(crate) fn preview(&self) -> Option<&AssetPreviewState> {
        self.preview.as_deref()
    }

    /// 输入采样后，投影系统仍可能在本帧采用时拒收。只撤销同一来源的画面。
    pub(crate) fn rejects_overlay(&self, state: &MeshEditState) -> bool {
        if let Some((failed, _)) = self.scene.as_deref().and_then(SceneProjection::failure)
            && state.native_scene_base().is_some_and(|current| failed.same_entry(&current)) {
            return true;
        }
        self.preview().is_some_and(|preview| preview.modeling_surface_failure.is_some()
            && state.projection_base().is_some_and(|base| preview.modeling_base_mesh_error(
                &base.document, base.node, base.entity, base.world).is_some()))
    }

    pub(crate) fn read(&self) -> MeshDisplayRef<'_> {
        MeshDisplayRef { file: self.file.as_deref(), scene: self.scene.as_deref() }
    }

    pub(crate) fn scene_status(&self, entry: &SceneNativeEntry) -> Projection {
        let Some(view) = self.scene.as_deref() else { return Projection::Canvas; };
        if let Some(error) = view.error(entry) { return Projection::Failed(error.to_owned()); }
        if view.ready(entry) { return Projection::Ready; }
        if view.waiting_for_assets(entry) { Projection::Assets } else { Projection::Canvas }
    }
}

impl<'a> MeshDisplayRef<'a> {
    #[cfg(feature = "validation")]
    pub(crate) fn from_world(world: &'a World) -> Self {
        Self { file: world.get_resource(), scene: world.get_resource() }
    }

    #[cfg(feature = "validation")]
    pub(crate) fn surface_gesture_cleared(&self) -> bool {
        self.file.is_some_and(|view| !view.showing_gesture())
    }

    pub(crate) fn surface(&self, candidate: &NativeSurfaceCandidate, owner: Option<&MeshGeometryTarget>) -> Gesture {
        self.file.map_or(Gesture::Pending, |view| view.gesture(candidate, owner))
    }

    pub(crate) fn scene(&self, entry: &SceneNativeEntry, ticket: u64) -> Gesture {
        self.scene.map_or(Gesture::Pending, |view| view.gesture(entry, ticket))
    }
}

/// 只有同一版本短暂等待资产时才接收点选与变换起点。等待新文档或失败时不复用旧画面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Projection {
    Ready,
    Assets,
    Canvas,
    Failed(String),
}

impl Projection {
    pub(crate) fn surface(preview: Option<&AssetPreviewState>, document: &Arc<AnimationDocument>,
        node: usize, entity: Entity, world: Mat4, canvas: bool, editing: bool) -> Self {
        let surface = preview.and_then(|p| p.modeling_surface_result(document, node, entity, world));
        match surface {
            Some(Err(error)) if editing => Self::Failed(error.to_owned()),
            _ if !canvas => Self::Canvas,
            None if editing => Self::Assets,
            _ => Self::Ready,
        }
    }
}
