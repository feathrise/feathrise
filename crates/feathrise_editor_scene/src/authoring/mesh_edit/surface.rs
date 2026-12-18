//! 共用建模工作台的 UV 与材质入口。面号、图元、工程、文档及贴图选择都绑定同一次作者操作。

use super::{
    NodeAction, material_nodes::{Graph, NodePanel},
    MeshEditState, MeshElementKind, MeshSurfaceAction, UvAction, UvMode,
    jobs::{JobKind, Prepared}, mesh_geometry::WorldMesh, native_source::{NativeOrigin, NativeSource},
    selection::MeshSelection, types::EditTarget,
};
use crate::{
    authoring::EditorAuthoringSession,
    ui::{
        asset_preview::{AnimationEditorState, DocumentState, structure_edits},
        file_manager::{FileManagerState, PickedMeshTexture, TextureTarget},
    },
    viewport::components::ViewportHost,
};
use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_animation_model::data::{AnimationDocument, MeshSurfaceEdit};
use std::{path::PathBuf, sync::{Arc, Weak, atomic::{AtomicBool, AtomicU64, Ordering}}};

#[path = "surface_entry.rs"]
mod entry;
pub(super) use entry::SurfaceEntry;

/// 快捷色仅提供常用的 sRGB 初值。材质、画笔和颜色节点共同使用当前的实际 RGB。
pub(crate) const SWATCHES: [[u8; 3]; 8] = [
    [255, 255, 255], [245, 180, 134], [182, 66, 56], [239, 177, 71],
    [49, 148, 123], [68, 125, 199], [113, 75, 144], [39, 48, 64],
];

struct TexturePick {
    ticket: u64,
    source: Arc<NativeSource>,
    selected: MeshSelection,
    path: Option<String>,
}

#[derive(Default)]
pub(super) struct SurfacePanel {
    pub entry: Option<Box<SurfaceEntry>>,
    pub inspection: super::uv_preview::Inspection,
    pub view: super::uv_preview::UvViewport,
    pub canvas: super::uv_input::Canvas,
    pub file_cancel: Weak<AtomicBool>,
    pub nodes: NodePanel,
    pub paint: super::paint::PaintPanel,
    pub open: bool,
    palette: bool,
    material: usize,
    picker: Option<TexturePick>,
    // 场景静态模型切到同一工作台的完整源文档时，只允许同一文件、同一节点复用选区。
    pub entering: Option<(PathBuf, usize, Arc<WorldMesh>, MeshSelection, Option<super::ModifierAction>)>,
    pub pending_modifier: Option<super::ModifierAction>,
}

impl SurfacePanel {
    // 文件面板可在网格输入暂停时返回。先保存匹配的路径，恢复输入后再核对来源、选区并读取图片。
    pub(super) fn collect_texture(&mut self, picked: &PickedMeshTexture) {
        if let Some(picker) = self.picker.as_mut().filter(|picker| picker.ticket == picked.ticket) {
            picker.path = Some(picked.path.clone());
        }
    }
}

// 烘焙也在原结构写入任务内执行，提交前不在主线程生成任何贴图。
enum SurfaceChange {
    Direct(MeshSurfaceEdit),
    Bake(Arc<Graph>),
    Seams { marked: bool, edges: Option<MeshSelection> },
}

impl MeshEditState {
    pub(crate) fn uv_expanded(&self) -> bool {
        self.surface_active() && self.surface.canvas.expanded
    }

    pub(super) fn surface_mesh(&self) -> Option<&Arc<WorldMesh>> {
        if let Some(entry) = &self.surface.entry { return Some(&entry.mesh); }
        self.world_mesh.as_ref()
    }

    pub(super) fn surface_source(&self) -> Option<&Arc<NativeSource>> {
        if let Some(entry) = &self.surface.entry {
            return self.world_mesh.as_ref().filter(|mesh| Arc::ptr_eq(mesh, &entry.owner)).map(|_| &entry.source);
        }
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        target.source.as_ref().filter(|source| target.pending_commit.is_none()
            && source.node == target.node && source.origin.same_version(&target.origin))
    }

    pub(super) fn surface_document(&self) -> Option<&Arc<AnimationDocument>> {
        if let Some(scene) = self.surface.entry.as_ref().and_then(|entry| entry.scene.as_ref()) {
            return self.surface_source().map(|_| &scene.document);
        }
        let NativeOrigin::Asset { document, .. } = &self.surface_source()?.origin else { return None; };
        Some(document)
    }

    /// 保存、撤销和材质分配会短暂卸下图元，工具页在此期间仍属于当前网格。
    pub(crate) fn surface_active(&self) -> bool {
        self.surface.open && self.kind == MeshElementKind::Face && self.active()
    }

    pub(crate) fn surface_open(&self) -> bool {
        self.surface_active() && self.surface_document().is_some()
    }

    pub(crate) fn surface_path(&self) -> Option<&str> {
        match &self.surface_source()?.origin {
            NativeOrigin::Scene { source, .. } => Some(&source.path),
            NativeOrigin::Asset { binding, .. } => Some(&binding.path),
        }
    }

    pub(crate) fn surface_color(&self) -> [u8; 3] {
        self.surface.paint.color
    }

    pub(crate) fn set_surface_channel(&mut self, channel: usize, value: u8) {
        self.surface.paint.color[channel] = value;
    }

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
            if let Some(EditTarget::Scene(target)) = &self.target { return target.boundary.is_none(); }
            if matches!(&self.target, Some(EditTarget::Native(target)) if target.author.is_some()) { return true; }
            return self.surface_source().is_some_and(|source| match &source.origin {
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

    /// 完整根的材质、图元数量和内嵌资源可能变化，沿用文档结构事务及整根草稿重载。
    pub(super) fn surface_action(&mut self, action: MeshSurfaceAction, image: Option<Arc<[u8]>>,
        session: &EditorAuthoringSession, documents: Option<&DocumentState>, animation: Option<&mut AnimationEditorState>,
        files: Option<&mut FileManagerState>) -> Result<&'static str, String>
    {
        use MeshSurfaceAction::*;
        let source = self.surface_source().cloned().ok_or("当前网格尚未就绪")?;
        let count = self.surface_document().ok_or("材质所属文档已变化")?.material_count();
        if matches!(action, Toggle | Nodes(NodeAction::Toggle) | Paint(super::PaintAction::Toggle)) {
            self.surface.inspection.open = false;
            self.surface.canvas.expanded = false;
            self.surface.view.cancel_pick();
            self.cancel_uv_drag();
        }
        match action {
            Uv(UvAction::Expand) => {
                self.surface.canvas.expanded = !self.surface.canvas.expanded;
                self.surface.view.cancel_pick();
                self.cancel_uv_drag();
                return Ok(if self.uv_expanded() { "单击或框选，Shift 多选，中键平移，滚轮缩放" }
                    else { "已返回三维视口，保留 UV 选区" });
            }
            Uv(UvAction::Mode(mode)) => {
                self.surface.view.cancel_pick();
                self.surface.view.mode = mode;
                return Ok(match mode {
                    UvMode::Island => "选取整座 UV 岛，Shift 多选",
                    UvMode::Face => "选择多边面，可标记选区边界",
                    UvMode::Edge => "点选或框选 UV 边，再标记或清除接缝",
                    UvMode::Move => "在画布拖动选面 UV，松开确认，Esc 取消",
                });
            }
            Uv(UvAction::Fit) => {
                self.surface.view.fit();
                return Ok("已适配 UV 视图");
            }
            Uv(UvAction::Zoom(step)) => {
                self.surface.view.zoom(Vec2::splat(0.5), 1.25_f32.powi(step as i32));
                return Ok("已缩放 UV 视图");
            }
            Check(command) => return self.check_uv(command),
            Paint(command) => return self.paint_action(command, animation),
            Nodes(command) if command != NodeAction::Apply => {
                self.surface.picker = None;
                let slot = self.surface.material.min(count.saturating_sub(1));
                return self.node_action(command, source, slot, self.surface_color());
            }
            Toggle => {
                self.sculpt.active = None;
                self.surface.paint.close();
                self.surface.nodes.open = false;
                if self.kind != MeshElementKind::Face {
                    self.kind = MeshElementKind::Face;
                    self.selected = MeshSelection::default();
                    self.pivot = None;
                    self.surface.open = false;
                }
                self.surface.open = !self.surface.open;
                if !self.surface.open { self.surface.entry = None; }
                self.surface.picker = None;
                return Ok(if self.surface.open { "选面或按 A 全选，UV 和材质操作只应用到选面" } else { "已收起 UV 与材质" });
            }
            Palette => {
                self.surface.palette = !self.surface.palette;
                return Ok(if self.surface.palette { "拖动滑杆或输入 0–255 的 RGB 色值" } else { "已收起调色" });
            }
            Color(index) if index < SWATCHES.len() => {
                self.surface.paint.color = SWATCHES[index];
                if self.paint_open() { return Ok("已选择绘制颜色"); }
                if self.nodes_open() { return Ok("点「写入颜色」修改当前颜色节点，或点「＋颜色」新增节点"); }
                return Ok("已选择新材质的基础色");
            }
            StepMaterial(step) if count > 0 => {
                self.surface.material = self.surface.material.min(count - 1).wrapping_add_signed(step as isize);
                if self.surface.material == usize::MAX { self.surface.material = count - 1; }
                self.surface.material %= count;
                return Ok(if self.nodes_open() { "点「读取节点」载入所选材质的配方" } else { "点击「分配」应用到选面" });
            }
            StepMaterial(_) | Assign if count == 0 => return Err("请先创建材质".into()),
            _ => {}
        }
        if self.surface.view.picking() { return Err("请等待 UV 选区更新".into()); }
        let operation = if let Uv(UvAction::Mark(marked)) = action {
            let edges = (self.surface.view.mode == UvMode::Edge).then(|| self.surface.view.edges.clone());
            if edges.as_ref().unwrap_or(&self.selected).is_empty() {
                return Err(if edges.is_some() { "请先选择 UV 边" } else { "请先选择要处理边界的面" }.into());
            }
            SurfaceChange::Seams { marked, edges }
        } else if self.kind != MeshElementKind::Face || self.selected.is_empty() {
            return Err("请先选择要编辑的面".into());
        } else if action == Nodes(NodeAction::Apply) && self.nodes_open() {
            SurfaceChange::Bake(self.surface.nodes.graph.clone())
        } else { SurfaceChange::Direct(match action {
            Unwrap => MeshSurfaceEdit::Unwrap,
            Uv(UvAction::UnwrapSeams) => MeshSurfaceEdit::UnwrapSeams,
            Uv(UvAction::Pack) => MeshSurfaceEdit::Pack,
            Uv(UvAction::CommitMove) => MeshSurfaceEdit::Transform {
                offset: std::mem::take(&mut self.surface.view.offset), angle: 0., scale: 1.,
            },
            Translate(x, y) => MeshSurfaceEdit::Transform { offset: Vec2::new(x as f32, y as f32) * 0.05, angle: 0., scale: 1. },
            Rotate(step) => MeshSurfaceEdit::Transform { offset: Vec2::ZERO, angle: (step as f32 * 15.).to_radians(), scale: 1. },
            Scale(step) => MeshSurfaceEdit::Transform { offset: Vec2::ZERO, angle: 0., scale: 1.1_f32.powi(step as i32) },
            Assign => MeshSurfaceEdit::Assign(self.surface.material.min(count - 1)),
            NewMaterial => {
                let [r, g, b] = self.surface_color();
                MeshSurfaceEdit::Create { color: bevy::prelude::Color::srgb_u8(r, g, b).to_linear().to_f32_array(), image: None }
            }
            Texture if image.is_some() => MeshSurfaceEdit::Create { color: [1.; 4], image },
            Texture => {
                static NEXT: AtomicU64 = AtomicU64::new(1);
                let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
                if !files.is_some_and(|files| files.open_texture_picker(TextureTarget::Mesh(ticket), None)) {
                    return Err("图片选择窗口暂时不可用".into());
                }
                self.surface.picker = Some(TexturePick { ticket, source, selected: self.selected.clone(), path: None });
                return Ok("选择工程内的 PNG 或 JPEG，将创建带基础色贴图的材质并分配到选面");
            }
            _ => return Err("无效的材质或 UV 选项".into()),
        }) };
        let mesh = self.surface_mesh().cloned().ok_or("网格选区尚未就绪")?;
        let (node, expected_mesh) = (source.node, source.mesh);
        let selected = self.selected.clone();
        self.queue_surface_edit(&source, session, documents, animation, move |draft, cancel, assigned| {
            let mut chosen = Vec::new();
            let edit = match operation {
                SurfaceChange::Seams { marked, edges } => {
                    // 选面时只标区域外轮廓。显式选边时保留区域内部的切口。
                    let mut corners = Vec::new();
                    for edge in 0..mesh.edges().len() {
                        if cancel.load(Ordering::Relaxed) { return Err("已取消接缝编辑".into()); }
                        if edges.as_ref().map_or_else(
                            || mesh.edge_faces(edge).filter(|&f| selected.contains(f)).count() == 1,
                            |edges| edges.contains(edge)) {
                            corners.extend(mesh.edge_corners(edge));
                        }
                    }
                    if corners.is_empty() { return Err("选区没有边界，请切换到边模式选取接缝".into()); }
                    MeshSurfaceEdit::Seams { edges: corners, marked }
                }
                SurfaceChange::Direct(edit) => edit,
                SurfaceChange::Bake(graph) => graph.bake()?,
            };
            if !matches!(edit, MeshSurfaceEdit::Seams { .. }) {
                for face in selected.iter() {
                    if cancel.load(Ordering::Relaxed) { return Err("已取消表面编辑".into()); }
                    // 多边面按整体操作，图元写入器仍按三角号处理属性角。
                    let sources = mesh.face_sources(face).ok_or("选面已变化")?;
                    chosen.extend(sources.iter().map(|face| (face.primitive, face.triangle)));
                }
            }
            let mut mapped = std::collections::HashSet::new();
            let changed = draft.edit_mesh_surface_mapped(node, expected_mesh, &chosen, edit, cancel, Some(&mut mapped))?;
            if !mapped.is_empty() { let _ = assigned.set(mapped); }
            Ok(changed)
        })?;
        if matches!(action, NewMaterial | Texture | Nodes(NodeAction::Apply)) { self.surface.material = count; }
        self.surface.picker = None;
        Ok("正在更新所选面的 UV 与材质")
    }

    pub(super) fn start_picked_texture(&mut self) -> Result<(), String> {
        let Some(TexturePick { source, selected, path: Some(path), .. }) =
            self.surface.picker.take_if(|pick| pick.path.is_some()) else { return Ok(()); };
        if self.surface_source().is_none_or(|current| !Arc::ptr_eq(&source, current)) || !selected.same_snapshot(&self.selected) {
            return Err("模型或选区已变化，请重新选图".into());
        }
        if !self.surface_open() || self.moving() || self.selected.is_empty() { return Err("请先选面，再选择贴图".into()); }
        let root = match &self.surface_source().ok_or("贴图目标已失效")?.origin {
            NativeOrigin::Asset { binding, .. } => binding.asset_root.clone(),
            NativeOrigin::Scene { .. } => feathrise_editor_core::workspace_asset_root(),
        };
        self.jobs.submit_async_cancellable(JobKind::Texture, move |cancel| async move {
            let bytes = IoTaskPool::get().spawn(async move { read_image(root, path) }).await?;
            if cancel.load(Ordering::Acquire) { return Err("选图已取消".into()); }
            // 解码由计算池执行，防止损坏图片进入 GLB。正式视口仍由现有加载器从原始压缩字节构建。
            let format = image::guess_format(&bytes).map_err(|e| format!("无法识别贴图，{e}"))?;
            if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) { return Err("仅支持 PNG 和 JPEG".into()); }
            image::load_from_memory_with_format(&bytes, format).map_err(|e| format!("无法读取贴图，{e}"))?;
            Ok(Prepared::Texture(bytes.into()))
        });
        Ok(())
    }

    pub(super) fn begin_surface_entry(&mut self, origin: &NativeOrigin, node: usize) -> Option<Arc<WorldMesh>> {
        let (file, expected, previous, selected, modifier) = self.surface.entering.take()?;
        if !matches!(origin, NativeOrigin::Asset { viewport: ViewportHost::Scene, .. }) || origin.file_path() != file || node != expected {
            return None;
        }
        self.surface.open = modifier.is_none();
        self.surface.pending_modifier = modifier;
        self.kind = MeshElementKind::Face;
        self.selected = selected;
        Some(previous)
    }
}

fn read_image(root: PathBuf, relative: String) -> Result<Vec<u8>, String> {
    if !feathrise_editor_surface_model::types::is_surface_texture_path(std::path::Path::new(&relative)) {
        return Err("请选择工程内的 PNG 或 JPEG 文件".into());
    }
    let path = feathrise_editor_assets::files::safe_asset_path(&root, &relative)?;
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let file = path.canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(root) { return Err("贴图路径超出工程资产目录".into()); }
    std::fs::read(file).map_err(|e| format!("读取贴图失败，{e}"))
}

#[test]
fn texture_result_waits_for_input_and_rechecks_the_original_face_selection() {
    use crate::{authoring::source_glbs::read_editable_geometry, viewport::placement_move::interaction_tests::step};
    use feathrise_editor_animation_model::data::tests::skin_partition_fixture;
    use super::tests;

    for change_selection in [false, true] {
        let (mut app, root, node) = tests::app();
        app.add_message::<PickedMeshTexture>();
        let window = app.world_mut().spawn((Window::default(), bevy::window::PrimaryWindow)).id();
        tests::enter(&mut app, node);
        let document = Arc::new(AnimationDocument::from_glb_bytes(
            std::path::Path::new("fixture/model.glb"), skin_partition_fixture::original()).unwrap());
        let parts = document.inspect_structure(|glb| read_editable_geometry(glb, 0, &AtomicBool::new(false))).unwrap();
        let mut model = MeshEditState::default();
        model.set_model_target_for_test(document, root, 0, root, Mat4::IDENTITY);
        let Some(EditTarget::Native(target)) = model.target else { unreachable!() };
        let (source, mesh) = NativeSource::from_parts(target.origin, 0, Mat4::IDENTITY, parts).unwrap();
        let source = Arc::new(source);
        let mut state = app.world_mut().resource_mut::<MeshEditState>();
        let owner = state.world_mesh.clone().unwrap();
        state.kind = MeshElementKind::Face;
        state.selected = MeshSelection::single(0);
        state.surface.open = true;
        state.surface.entry = Some(Box::new(SurfaceEntry { source: source.clone(), mesh, owner, scene: None }));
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
