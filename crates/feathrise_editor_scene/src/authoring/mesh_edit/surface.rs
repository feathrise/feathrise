//! 共用建模工作台的 UV 与材质入口。面号、图元、工程、文档及贴图选择都绑定同一次作者操作。

use super::{
    NodeAction,
    MeshEditState, MeshSurfaceAction, UvAction,
    jobs::{JobKind, Prepared}, native_source::NativeOrigin,
    types::EditTarget,
};
use crate::{
    authoring::EditorAuthoringSession,
    ui::{
        asset_preview::{DocumentState, structure_edits},
        file_manager::{FileManagerState, PickedMeshTexture, TextureTarget},
    },
};
use bevy::tasks::IoTaskPool;
#[cfg(test)]
use super::{MeshElementKind, selection::MeshSelection};
#[cfg(test)]
use bevy::prelude::*;
use feathrise_editor_animation_model::data::AnimationDocument;
use std::{path::PathBuf, sync::{Arc, atomic::AtomicBool}};

#[path = "surface_entry.rs"]
mod entry;

pub(crate) use feathrise_editor_mesh_model::surface::SWATCHES;
use feathrise_editor_mesh_model::surface::SurfaceOperations;

use feathrise_editor_scene_model::mesh_session::surface::TexturePick;

impl MeshEditState {
    // 文件面板可在网格输入暂停时返回。先保存匹配的路径，恢复输入后再核对来源、选区并读取图片。
    pub(super) fn collect_texture(&mut self, picked: &PickedMeshTexture) {
        if let Some(picker) = self.surface.picker.as_mut().filter(|picker| picker.ticket == picked.ticket) {
            picker.path = Some(picked.path.clone());
        }
    }
}

impl MeshEditState {
    pub(crate) fn surface_available(&self, action: MeshSurfaceAction) -> bool {
        use MeshSurfaceAction::*;
        match action {
            Uv(UvAction::Expand) => return self.surface_open() && !self.nodes_open() && !self.paint_open(),
            Uv(_) => return self.uv_expanded() && self.surface_open(),
            Check(super::UvCheck::Toggle) => return self.surface_open(),
            Check(_) => return self.checking_uv(),
            Translate(..) | Rotate(_) | Scale(_) if self.checking_uv() => return false,
            Paint(super::PaintAction::Toggle) => return self.surface_open(),
            Paint(_) => return self.paint_open(),
            Nodes(NodeAction::Toggle) => return self.surface_open(),
            Nodes(_) => return self.nodes_open(),
            Unwrap | Translate(..) | Rotate(_) | Scale(_) | NewMaterial | Texture | Assign
                if self.nodes_open() || self.paint_open() => return false,
            _ => {}
        }
        if action == MeshSurfaceAction::Toggle {
            if let Some(EditTarget::Scene(target)) = &self.target { return target.boundary().is_none(); }
            return self.surface_source().is_some_and(|source| match &source.origin {
                NativeOrigin::Boundary(_) => false,
                NativeOrigin::Asset { .. } => true,
                NativeOrigin::Scene { object, .. } => matches!(&object.key,
                    crate::ui::scene_context_menu::SceneObjectKey::Placement { mesh: None, .. }) || object.allows(crate::ui::scene_context_menu::SceneMenuAction::EditSourceGlb),
            });
        }
        self.surface_open()
    }

    pub(crate) fn surface_selected(&self, action: MeshSurfaceAction) -> bool {
        match action {
            MeshSurfaceAction::Uv(UvAction::Mode(mode)) => self.surface.view.mode == mode,
            MeshSurfaceAction::Check(command) => self.uv_checked(command),
            MeshSurfaceAction::Paint(command) => self.surface.paint.selected(command),
            MeshSurfaceAction::Palette => self.surface.palette,
            MeshSurfaceAction::Nodes(command) => self.node_selected(command),
            MeshSurfaceAction::Toggle => self.surface_open(),
            MeshSurfaceAction::Color(index) => SWATCHES[index] == self.surface_color(),
            _ => false,
        }
    }

    pub(crate) fn surface_material_label(&self) -> Option<String> {
        let document = self.surface_document()?;
        let count = document.material_count();
        if count == 0 { return Some("尚无材质".into()); }
        let index = self.surface.material.min(count - 1);
        let name = document.material_name(index).unwrap_or_default();
        Some(format!("{} / {count}  {name}", index + 1))
    }

    pub(super) fn pick_texture(&mut self, files: Option<&mut FileManagerState>, pick: TexturePick) -> Result<(), String> {
        if !files.is_some_and(|files| files.open_texture_picker(TextureTarget::Mesh(pick.ticket), None)) {
            return Err("图片选择窗口暂时不可用".into());
        }
        self.surface.picker = Some(pick);
        Ok(())
    }

    pub(super) fn start_picked_texture(&mut self, ops: &'static SurfaceOperations, documents: Option<&DocumentState>) -> Result<(), String> {
        let Some(TexturePick { source, selected, path: Some(path), .. }) =
            self.surface.picker.take_if(|pick| pick.path.is_some()) else { return Ok(()); };
        if self.surface_source().is_none_or(|current| !Arc::ptr_eq(&source, current)) || !selected.same_snapshot(&self.selected) {
            return Err("模型或选区已变化，请重新选图".into());
        }
        if !self.surface_open() || self.moving() || self.selected.is_empty() { return Err("请先选面，再选择贴图".into()); }
        let root = documents.ok_or("贴图所属工程已关闭")?.asset_root().to_path_buf();
        let model = self.surface_path().ok_or("贴图目标已失效")?;
        if self.surface_document().is_none_or(|doc| doc.source_path() != root.join(model)) {
            return Err("模型所属工程已变化，请重新选图".into());
        }
        self.jobs.submit_async_cancellable(JobKind::Texture, move |cancel| async move {
            let io_cancel = cancel.clone();
            let bytes = IoTaskPool::get().spawn(async move { read_image(root, path, &io_cancel) }).await?;
            super::jobs::check_cancel(&cancel)?;
            // 解码由计算池执行，防止损坏图片进入 GLB。正式视口仍由现有加载器从原始压缩字节构建。
            (ops.validate)(&bytes, &cancel)?;
            Ok(Prepared::Texture(bytes.into()))
        });
        Ok(())
    }
}

fn read_image(root: PathBuf, relative: String, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    use std::io::Read;

    super::jobs::check_cancel(cancel)?;
    if !feathrise_editor_surface_model::types::is_surface_texture_path(std::path::Path::new(&relative)) {
        return Err("请选择工程内的 PNG 或 JPEG 文件".into());
    }
    let file = crate::ui::gltf_browser::content::open_asset(&root, &relative)?;
    let mut reader = feathrise_editor_assets::files::CancelRead { inner: file, cancelled: Some(cancel) };
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(|e| format!("读取贴图失败，{e}"))?;
    Ok(bytes)
}

#[test]
fn texture_result_waits_for_input_and_rechecks_the_original_face_selection() {
    use crate::viewport::placement_move::interaction_tests::step;
    use super::tests;

    for change_selection in [false, true] {
        let (mut app, _, node) = tests::app();
        app.add_message::<PickedMeshTexture>();
        let window = app.world_mut().spawn((Window::default(), bevy::window::PrimaryWindow)).id();
        tests::enter(&mut app, node);
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        let source = state.surface_source().unwrap().clone();
        state.set_elements(MeshElementKind::Face, MeshSelection::single(0));
        state.surface.open = true;
        state.surface.picker = Some(TexturePick { ticket: 4, source, selected: state.selected.clone(), path: None });
        let before = state.jobs.ticket();

        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        for ticket in [4, 5] {
            app.world_mut().write_message(PickedMeshTexture { ticket, path: format!("{ticket}.png") });
        }
        for _ in 0..3 {
            step(&mut app, node, Vec2::ZERO);
            app.world_mut().resource_mut::<Messages<PickedMeshTexture>>().update();
        }
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        assert_eq!(state.jobs.ticket(), before);
        assert_eq!(state.surface.picker.as_ref().unwrap().path.as_deref(), Some("4.png"));
        if change_selection { state.selected = MeshSelection::single(1); }
        app.world_mut().get_mut::<Window>(window).unwrap().focused = true;
        step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert!(state.surface.picker.is_none());
        assert_eq!(state.jobs.ticket() != before, !change_selection);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }
}
