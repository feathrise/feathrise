//! 视口与 UV 预览同步使用同一份视图状态。
mod checks;
mod view;
pub use view::UvViewport;
use super::{mesh_geometry::WorldMesh, native_source::NativeSource};
use bevy::{ecs::system::SystemParam, prelude::*, tasks::Task, window::PrimaryWindow};
use feathrise_editor_mesh_model::{MeshOperations, surface::uv::{Frame, Layout, Report, Request}};
use std::sync::{Arc, Weak, atomic::AtomicBool};

#[derive(Component)]
pub struct MeshUvPreview;

#[derive(Default)]
pub struct Inspection {
    pub open: bool,
    pub published: Option<Published>,
}

pub struct Published {
    pub source: Weak<NativeSource>,
    pub mesh: Weak<WorldMesh>,
    pub result: Result<Arc<Report>, String>,
}

impl super::MeshEditState {
    pub fn checking_uv(&self) -> bool {
        self.surface.inspection.open
            && self.surface_open()
            && !self.nodes_open()
            && !self.paint_open()
    }

    pub fn uv_result(&self) -> Option<&Result<Arc<Report>, String>> {
        let published = self.surface.inspection.published.as_ref()?;
        (published.source.as_ptr() == Arc::as_ptr(self.surface_source()?)
            && published.mesh.as_ptr() == Arc::as_ptr(self.surface_mesh()?))
        .then_some(&published.result)
    }
}

/// 仅在画布更新系统持有缓存和后台任务，不把整套编辑器文档传给 UV 预览。
#[derive(SystemParam)]
pub struct Canvas<'w, 's> {
    pub operations: Res<'w, MeshOperations>,
    pub images: Option<ResMut<'w, Assets<Image>>>,
    pub views: Query<'w, 's, (&'static mut ImageNode, &'static ComputedNode, &'static InheritedVisibility), With<MeshUvPreview>>,
    pub window: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    pub cache: Local<'s, Cache>,
}

#[derive(Default)]
pub struct Cache {
    pub source: Weak<NativeSource>,
    pub mesh: Weak<WorldMesh>,
    pub request: Option<Request>,
    pub waiting_pick: Option<Request>,
    pub layout: Option<Arc<Layout>>,
    pub pending: Option<Task<Result<Frame, String>>>,
    pub cancel: Arc<AtomicBool>,
    pub image: Handle<Image>,
}
