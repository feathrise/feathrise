//! 材质工具上下文在 UV 小窗与三维视口之间共享，绑定到当前活动工作网格。
use super::{material_nodes::NodePanel, MeshEditState, MeshElementKind, mesh_geometry::WorldMesh,
    native_source::{NativeOrigin, NativeSource}, selection::MeshSelection, types::EditTarget};
use feathrise_editor_animation_model::data::AnimationDocument;
use std::sync::Arc;

pub struct TexturePick {
    pub ticket: u64,
    pub source: Arc<NativeSource>,
    pub selected: MeshSelection,
    pub path: Option<String>,
}

#[derive(Default)]
pub struct SurfacePanel {
    pub inspection: super::uv_preview::Inspection,
    pub view: super::uv_preview::UvViewport,
    pub canvas: super::uv_input::Canvas,
    pub nodes: NodePanel,
    pub paint: super::paint::PaintPanel,
    pub open: bool,
    pub palette: bool,
    pub material: usize,
    pub picker: Option<TexturePick>,

}

impl MeshEditState {
    pub fn uv_expanded(&self) -> bool {
        self.surface_active() && self.surface.canvas.expanded
    }

    pub fn surface_mesh(&self) -> Option<&Arc<WorldMesh>> {
        self.world_mesh.as_ref()
    }

    pub fn surface_source(&self) -> Option<&Arc<NativeSource>> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        target.source.as_ref().filter(|source| target.pending_commit.is_none()
            && source.node == target.node && source.origin.same_version(&target.origin))
    }

    pub fn surface_document(&self) -> Option<&Arc<AnimationDocument>> {
        if let Some(scene) = self.scene_document.as_ref() {
            return self.surface_source().map(|_| &scene.document);
        }
        let NativeOrigin::Asset { document, .. } = &self.surface_source()?.origin else { return None; };
        Some(document)
    }

    /// 保存、撤销和材质分配会短暂卸下图元，工具页在此期间仍属于当前网格。
    pub fn surface_active(&self) -> bool {
        self.surface.open && self.kind == MeshElementKind::Face && self.active()
    }

    pub fn surface_open(&self) -> bool {
        self.surface_active() && self.surface_document().is_some()
    }

    pub fn surface_path(&self) -> Option<&str> {
        match &self.surface_source()?.origin {
            NativeOrigin::Boundary(_) => None,
            NativeOrigin::Scene { source, .. } => Some(&source.path),
            NativeOrigin::Asset { binding, .. } => Some(&binding.path),
        }
    }

    pub fn surface_color(&self) -> [u8; 3] {
        self.surface.paint.color
    }

    pub fn set_surface_channel(&mut self, channel: usize, value: u8) {
        self.surface.paint.color[channel] = value;
    }

}
