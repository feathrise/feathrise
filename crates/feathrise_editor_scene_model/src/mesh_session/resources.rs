//! 编辑模式唯一状态，UI 和快捷键均发布同一种请求。

use feathrise_editor_mesh_model::SubdivisionOptions;
use super::{jobs::{JobKind, MeshEditJobs}, mesh_geometry::WorldMesh, selection::MeshSelection, types::*};
use crate::viewport::ViewportHost;
use feathrise_editor_core::viewport::ViewportMode;
use feathrise_editor_animation_model::{data::MeshModifiers, gizmo::{handles::MoveHandle, transform::TransformHandles}};
use feathrise_editor_mesh_model::selection_geometry::SelectionGeometry;
use bevy::prelude::*;
use std::sync::Arc;

/// 只认领当前文件编辑目标；表面基准由画布后台准备并以同一身份回执。
pub struct NativeModelBase {
    pub document: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
    pub source: std::path::PathBuf,
    pub tab: u64,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
}

/// 验收持有真实工作网格，不能再从摆放配方反推已采用的几何。
#[cfg(any(feature = "test-support", feature = "validation"))]
#[derive(Clone)]
pub struct ValidationMesh(Arc<WorldMesh>);

#[cfg(any(feature = "test-support", feature = "validation"))]
impl ValidationMesh {
    pub fn counts(&self) -> [usize; 3] {
        [self.0.vertices.len(), self.0.edges().len(), self.0.faces().len()]
    }
    pub fn initial(record: &feathrise_scene_content::ScenePlacementRecord) -> Option<Self> {
        super::mesh_geometry::world_mesh(record).map(Arc::new).map(Self)
    }
    pub fn vertices(&self) -> &[Vec3] { &self.0.vertices }
    pub fn edges(&self) -> &[[usize; 2]] { self.0.edges() }
    pub fn triangle_indices(&self) -> Vec<[usize; 3]> {
        (0..self.0.faces().len()).flat_map(|i| self.0.face_triangles(i).unwrap()).copied().collect()
    }
    pub fn triangles(&self) -> usize {
        self.0.source_faces().len()
    }
}

#[cfg(any(feature = "test-support", feature = "validation"))]
impl PartialEq for ValidationMesh {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.vertices == other.0.vertices
            && self.0.edges() == other.0.edges() && self.0.faces() == other.0.faces()
            && (0..self.0.faces().len()).all(|i| self.0.face_triangles(i) == other.0.face_triangles(i))
    }
}

#[derive(Default)]
pub struct MeshEditState {
    pub request: Option<MeshEditAction>,
    pub kind: MeshElementKind,
    pub symmetry_x: bool,
    pub precision: feathrise_editor_mesh_model::precision::Precision,
    /// 编辑会话的目标类型独立于选区类型。关闭时完整沿用步进吸附。
    pub snap_target: Option<MeshElementKind>,
    pub proportional: Proportional,
    pub sculpt: SculptBrush,
    // 在途笔段完成前只合并为一个最新坐标，松手时仍要处理最终落点。
    pub sculpt_pending: Option<Vec2>,
    pub tool: ViewportMode,
    pub target: Option<EditTarget>,
    pub selected: MeshSelection,
    pub surface: super::surface::SurfacePanel,
    /// 冻结的主场景文档属于编辑会话，关闭材质面板不能丢失建模来源。
    pub scene_document: Option<Arc<crate::source_glbs::surface::SurfaceDraft>>,
    pub inspection: Option<super::modeling::Inspection>,
    pub world_mesh: Option<Arc<WorldMesh>>,
    /// 每次采样都重算。保留选区供重验和迁移，不给失效画面绘制旧坐标。
    pub overlay_blocked: bool,
    pub confirmed_overlay: Option<ConfirmedOverlay>,
    /// 新实例就绪前保留最后一份可核对的网格与选择。连续换根或撤销重做不会取走这份快照。
    pub reload_selection: Option<super::selection::SelectionTransfer>,
    pub jobs: MeshEditJobs,
    pub pivot: Option<super::selection_geometry::SelectionGeometry>,
    pub pending_selection: Option<super::selection_geometry::PendingSelection>,
    pub hover: Option<usize>,
    pub handle_hover: Option<MoveHandle>,
    pub movement: Option<ElementMove>,
    pub waiting_pick: Option<WaitingSourcePick>,
    pub box_selection: Option<BoxSelection>,
    pub release_capture: bool,
    pub wall_preview: Option<(Handle<Mesh>, Transform)>,
    // 验收只记录真实输入的接收和手势启动，不改变建模输入或来源票据。
    #[cfg(feature = "validation")]
    pub validation_move_key_serial: u64,
    #[cfg(feature = "validation")]
    pub validation_move_key_started: u64,
    #[cfg(feature = "validation")]
    pub validation_move_key_context: String,
    #[cfg(feature = "validation")]
    pub validation_motion_time: std::time::Duration,
    #[cfg(feature = "validation")]
    pub validation_pick_press_serial: u64,
    #[cfg(feature = "validation")]
    pub validation_pick_press_handled: u64,
    #[cfg(feature = "validation")]
    pub validation_pick_press_context: String,
}

impl MeshEditState {
    /// 工具栏只读已进入编辑的场景来源，避免为文件名复制草稿和实例票据。
    pub fn native_scene_path(&self) -> Option<&str> {
        if self.placement_surface_root().is_some() { return None; }
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        match &target.origin {
            super::native_source::NativeOrigin::Scene { source, .. } => Some(&source.path),
            super::native_source::NativeOrigin::Asset { binding, viewport: ViewportHost::Scene, .. } => Some(&binding.path),
            _ => None,
        }
    }

    /// 同一源文件可在场景和独立标签同时可见。只有当前标签、文件和节点都相符才展示网格选区。
    pub fn edits_file_node(&self, tab: u64, node: usize, path: &str) -> bool {
        let Some(EditTarget::Native(target)) = self.target.as_ref() else { return false; };
        target.node == node && matches!(&target.origin,
            super::native_source::NativeOrigin::Asset { binding, .. } if binding.tab == tab && binding.path == path)
    }

    /// 场景检查器只认领当前摆放或源节点，空气墙有独立的属性页。
    pub fn edits_placement(&self, scene: &feathrise_scene_content::SceneId, id: &str, node: Option<usize>) -> bool {
        match self.target.as_ref() {
            Some(EditTarget::Scene(target)) => target.boundary().is_none() && &target.scene_id == scene && target.record.id == id,
            Some(EditTarget::Native(target)) => matches!(&target.origin,
                super::native_source::NativeOrigin::Scene { object, .. } if &object.scene_id == scene &&
                    matches!(&object.key, crate::tree::SceneObjectKey::Placement { id: owner, mesh, .. }
                        if owner == id && mesh.as_ref().and_then(|mesh| mesh.node_index) == node)),
            None => false,
        }
    }

    pub fn native_mesh_parts(&self) -> Option<(usize, usize)> {
        let source = self.surface_source()?;
        Some((source.mesh, source.primitives.len()))
    }

    pub fn native_scene_base(&self) -> Option<super::native_source::SceneNativeEntry> {
        if self.placement_surface_root().is_some() { return None; }
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        super::native_source::SceneNativeEntry::from_target(target)
    }

    /// 松手可能早于选区、计算和显示回执。外部命令在整个确认期间等待，
    /// 只有已经进入历史事务时才由提交轮询接管，之前仍需推进原手势。
    pub fn confirming(&self) -> bool {
        self.committing()
            || self.movement.as_ref().is_some_and(|m| m.gesture.confirm_pending || m.gesture.confirmation.is_some())
            || self.pending_selection.as_ref().and_then(|p| p.transform).is_some_and(|t| t.confirmation.is_some())
    }

    /// 历史已经接管后，重建画布和选区不阻塞关闭、切换或保存。
    pub fn committing(&self) -> bool {
        self.jobs.waiting() == Some(JobKind::Commit) || matches!(&self.target,
            Some(EditTarget::Native(target)) if matches!(target.pending_commit.as_ref().map(|pending| &pending.receipt),
                Some(CommitReceipt::Scene { request: Some(_), .. } | CommitReceipt::PendingFile(_))))
    }

    /// 首次转换或重读时工作网格会短暂离线，保存与历史始终跟随原作者文档。
    pub fn command_scene(&self) -> Option<&feathrise_scene_content::SceneId> {
        match self.target.as_ref()? {
            EditTarget::Scene(target) => Some(&target.scene_id),
            EditTarget::Native(target) => match &target.origin {
                super::native_source::NativeOrigin::Scene { object, .. } => Some(&object.scene_id),
                _ => None,
            },
        }
    }

    pub fn committing_scene(&self) -> bool {
        self.confirming() && self.command_scene().is_some()
    }

    pub fn file_binding(&self) -> Option<&crate::tree::TreeItemBinding> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let super::native_source::NativeOrigin::Asset { binding, .. } = &target.origin else { return None; };
        Some(binding)
    }

    /// 文件文档还在计算第一笔候选时，工作区的保存游标可能仍显示为干净。
    pub fn committing_file(&self, root: &std::path::Path, path: &str) -> bool {
        self.confirming() && self.file_binding().is_some_and(|binding|
            binding.asset_root == root && binding.path == path)
    }

    pub fn active(&self) -> bool {
        self.target.is_some()
    }

    /// 画布随文档切换，已捕获的网格手势不能出现在另一份文档上。
    pub fn viewport_host(&self) -> Option<ViewportHost> {
        Some(match self.target.as_ref()? {
            EditTarget::Native(target) => match &target.origin {
                super::native_source::NativeOrigin::Asset { viewport, .. } => *viewport,
                super::native_source::NativeOrigin::Scene { .. } | super::native_source::NativeOrigin::Boundary(_) => ViewportHost::Scene,
            },
            _ => ViewportHost::Scene,
        })
    }

    pub fn box_region(&self) -> Option<(Vec2, Vec2)> {
        let selection = self.box_selection.as_ref()?;
        selection.start.zip(selection.current)
    }

    #[cfg(any(feature = "test-support", feature = "validation"))]
    pub fn input_ready(&self) -> bool {
        self.active() && self.world_mesh.is_some() && !self.moving()
            && !matches!(&self.target, Some(EditTarget::Native(target)) if target.pending_commit.is_some())
    }
    #[cfg(any(feature = "test-support", feature = "validation"))]
    pub fn mesh_counts(&self) -> Option<[usize; 3]> {
        Some(self.validation_mesh()?.counts())
    }
    #[cfg(any(feature = "test-support", feature = "validation"))]
    pub fn validation_mesh(&self) -> Option<ValidationMesh> {
        self.world_mesh.clone().map(ValidationMesh)
    }
    #[cfg(feature = "validation")]
    pub fn vertex_position(&self, index: usize) -> Option<Vec3> {
        self.world_mesh.as_ref()?.vertices.get(index).copied()
    }
    #[cfg(feature = "validation")]
    pub fn native_node(&self) -> Option<Entity> {
        match self.target.as_ref()? { EditTarget::Native(target) => Some(target.entity), _ => None }
    }

    pub fn placement_surface_root(&self) -> Option<Entity> {
        self.scene_document.as_ref()?.input.builtin()?;
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        Some(target.root)
    }

    pub fn projection_base(&self) -> Option<NativeModelBase> {
        if let Some(root) = self.placement_surface_root() {
            let scene = self.scene_document.as_ref()?;
            return Some(NativeModelBase { document: scene.document.clone(), source: scene.source.path.clone().into(),
                tab: 0, node: scene.node, entity: root, world: scene.source.world });
        }
        self.native_model_base()
    }

    pub fn native_model_base(&self) -> Option<NativeModelBase> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let super::native_source::NativeOrigin::Asset { binding, document, .. } = &target.origin else { return None; };
        Some(NativeModelBase { document: document.clone(), source: binding.asset_root.join(&binding.path), tab: binding.tab,
            node: target.node, entity: target.entity, world: target.world })
    }

    /// 临时表面只属于当前手势，不是已提交的 GLB 草稿。
    pub fn native_surface_candidate(&self) -> Option<super::native_source::NativeSurfaceCandidate> {
        self.surface_candidate_for(self.movement.as_ref()?)
    }

    pub fn surface_candidate_for(&self, movement: &ElementMove) -> Option<super::native_source::NativeSurfaceCandidate> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let document = match &target.origin {
            super::native_source::NativeOrigin::Asset { document, .. } => document,
            _ if self.placement_surface_root().is_some() => &self.scene_document.as_ref()?.document,
            _ => return None,
        };
        super::native_source::native_candidate(document.clone(), target, movement)
    }

    /// 场景候选只影响当前实例；确认后的画面由场景草稿版本驱动。
    pub fn native_scene_surface_candidate(&self) -> Option<super::native_source::SceneNativeSurfaceCandidate> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        super::native_source::scene_surface_candidate(target, self.movement.as_ref()?, self.scene_document.as_deref()?)
    }

    /// 按键接收、实际启动和当帧来源状态只供真实窗口验收区分等待与取消。
    #[cfg(feature = "validation")]
    pub fn validation_move_key(&self) -> (u64, u64, &str) {
        (self.validation_move_key_serial, self.validation_move_key_started, &self.validation_move_key_context)
    }

    /// 保留真实左键按下帧的来源门和拾取结果，供窗口验收定位丢失的点击。
    #[cfg(feature = "validation")]
    pub fn validation_pick_press(&self) -> (u64, u64, &str) {
        (self.validation_pick_press_serial, self.validation_pick_press_handled, &self.validation_pick_press_context)
    }

    #[cfg(feature = "validation")]
    pub fn validation_pick_pending(&self) -> bool {
        self.waiting_pick.as_ref()
            .or_else(|| self.movement.as_ref()?.waiting_source.as_ref()?.pick.as_deref())
            .is_some_and(|pick| pick.serial == self.validation_pick_press_serial)
    }

    /// moving 也包括等候后台任务的状态，实窗拖动必须等实际手势已记录起点。
    #[cfg(feature = "validation")]
    pub fn validation_move_anchored(&self) -> bool {
        self.movement.as_ref().is_some_and(|movement| movement.gesture.start_cursor.is_some())
    }

    /// 手势诊断只读取已保存的输入和任务状态，不启动工作或修改验收结果。
    #[cfg(feature = "validation")]
    pub fn validation_motion_status(&self) -> String {
        let candidate = self.native_scene_surface_candidate().map(|candidate| candidate.input.ticket)
            .or_else(|| self.native_surface_candidate().map(|candidate| candidate.ticket));
        let motion = self.movement.as_ref().map(|movement| {
            let (scene_edits, topology_edits) = match &movement.preview {
                MeshDraft { change: Some(super::types::NativeChange::Positions(edits)), .. } => (Some(edits.len()), None),
                MeshDraft { change: Some(super::types::NativeChange::Topology(edits)), .. } => (None, Some(edits.len())),
                _ => (None, None),
            };
            format!("起点 {:?}，末输入 {:?}，有效 {}，手势票据 {}，点改动 {:?}，拓扑改动 {:?}",
                movement.gesture.start_cursor, movement.gesture.last_input.map(|(point, control, _)| (point, control)),
                movement.gesture.valid, movement.surface_ticket, scene_edits, topology_edits)
        });
        format!("手势 {:?}，候选请求 {:?}，后台 [{}]", motion, candidate, self.jobs.validation_status())
    }
    pub fn editing_wall(&self) -> bool {
        self.target.as_ref().and_then(EditTarget::scene).is_some_and(|target| target.boundary().is_some())
    }

    #[cfg(feature = "validation")]
    pub fn local_positions(&self) -> Option<Vec<[f32; 3]>> {
        Some(self.surface_source()?.primitives.iter().flat_map(|(points, _)| points.iter().map(|v| v.to_array())).collect())
    }

    #[cfg(feature = "validation")]
    pub fn selected_only(&self, kind: MeshElementKind, index: usize) -> bool {
        self.kind == kind && self.selected.len() == 1 && self.selected.contains(index)
    }

    pub fn supports_tool(&self, mode: ViewportMode) -> bool {
        match mode {
            ViewportMode::Scale => self.kind != MeshElementKind::Vertex,
            ViewportMode::Edit => false,
            _ => true,
        }
    }

    pub fn transform_handles(&self) -> TransformHandles {
        TransformHandles {
            mode: self.tool,
            rotate: self.supports_tool(ViewportMode::Rotate)
                && self.can_rotate_selection(self.selected_count()),
            scale: self.supports_tool(ViewportMode::Scale),
        }
    }

    /// 按场景、稳定墙 ID 和修订匹配。只展示本次手势已经采用的完整候选。
    pub fn wall_surface(&self, scene: &feathrise_scene_content::SceneId, index: usize,
        id: &str, revision: u64) -> Option<&(Handle<Mesh>, Transform)> {
        let target = self.target.as_ref()?.scene()?;
        if &target.scene_id != scene || target.index != index || target.record.id != id
            || target.author_revision != revision || target.boundary().is_none() {
            return None;
        }
        self.movement.as_ref()?.visual_mesh.as_ref()?;
        self.wall_preview.as_ref()
    }

    pub fn owns_mouse(&self) -> bool {
        self.active() || self.release_capture
    }

    /// 【需求设计】后台重建基础网格不占鼠标；真实手势、其任务和最后的释放边沿仍独占公共门。
    pub fn guards_other_mouse(&self) -> bool {
        self.owns_mouse() && (self.release_capture || self.uv_dragging() || self.movement.is_some() || self.boxing()
            || self.jobs.waiting().is_some_and(|kind| kind != JobKind::Enter))
    }

    /// 重读只重建选区和工作网格，不再修改已确认的作者文档。
    pub fn reloading(&self) -> bool {
        self.jobs.waiting() == Some(JobKind::Enter)
    }

    pub fn moving(&self) -> bool {
        self.movement.is_some() || self.boxing() || self.jobs.waiting().is_some()
    }

    /// 工作网格重读、框选、吸色和节点面板草稿都不会写入原件。
    /// 只保护可能写回文档的操作，不因选区大小或后台调度改变归属。
    pub fn changing_document(&self) -> bool {
        self.confirming() || self.movement.is_some()
            || self.pending_selection.as_ref().is_some_and(|pending| pending.transform.is_some())
            || self.surface.paint.writing() || self.uv_writing()
            || self.jobs.waiting() == Some(JobKind::Texture)
    }

    /// 确认后应等历史回执，不能再要求作者松开已经释放的按键。
    pub fn gesture_in_progress(&self) -> bool {
        self.changing_document() && !self.confirming()
    }

    pub fn boxing(&self) -> bool {
        self.box_selection.is_some()
    }
    #[cfg(any(feature = "test-support", feature = "validation"))]
    pub fn releasing_mouse(&self) -> bool {
        self.release_capture
    }
    /// 工具栏、检查器、状态栏都读当前元素选集，避免某一处沿用对象数量。
    pub fn selection_caption(&self, locale: feathrise_editor_ui::localization::EditorLocale) -> String {
        let (kind, selection) = self.display_selection();
        let mut caption = locale.format("mesh.edit.selection", &[
            ("count", selection.len().to_string()), ("kind", locale.editor_label(kind.label()).into()),
        ]);
        if self.symmetry_x {
            caption.push_str(" · ");
            caption.push_str(locale.editor_label("X 对称"));
        }
        if let Some(kind) = self.snap_target {
            let snapped = self.movement.as_ref().is_some_and(|m| m.gesture.valid && m.preview.snap_hit.is_some());
            caption.push_str(" · ");
            caption.push_str(locale.editor_label(match (kind, snapped) {
                (MeshElementKind::Vertex, false) => "吸附顶点",
                (MeshElementKind::Edge, false) => "吸附边",
                (MeshElementKind::Face, false) => "吸附面",
                (MeshElementKind::Vertex, true) => "已吸附顶点",
                (MeshElementKind::Edge, true) => "已吸附边",
                (MeshElementKind::Face, true) => "已吸附面",
            }));
        }
        if let Some(tip) = self.sculpt.active {
            let name = locale.editor_label(tip.label());
            return format!("{name} · {:.0} px · {}%", self.sculpt.radius, self.sculpt.strength);
        }
        if self.proportional.enabled {
            let label = locale.editor_label(if self.proportional.linear { "线性衰减" } else { "平滑衰减" });
            caption.push_str(&format!(" · {label} {} m", self.proportional.radius));
        }
        caption
    }

    /// 视口与历史交接期间，旧工作网格仍用于选区迁移，不能再用它画线框和顶点。
    pub fn display_mesh(&self) -> Option<&Arc<WorldMesh>> {
        if self.overlay_blocked { return None; }
        self.movement.as_ref().and_then(|m| m.visual_mesh.as_ref())
            .or_else(|| self.confirmed_overlay.as_ref().map(|overlay| &overlay.mesh))
            .or(self.world_mesh.as_ref())
    }

    /// 手柄与线框用同一阶段的几何。绘制时只读已算好的支点，不重新遍历选区。
    pub fn display_origin(&self, mesh: &WorldMesh) -> Option<Vec3> {
        let center = if let Some(movement) = &self.movement { movement.display_origin() }
            else if let Some(overlay) = &self.confirmed_overlay { overlay.origin }
            else { self.cached_origin(mesh) };
        center.map(|p| self.transform_origin(p))
    }

    pub fn display_selection(&self) -> (MeshElementKind, &MeshSelection) {
        self.movement.as_ref().and_then(|m| m.result_selection.as_ref())
            .or_else(|| self.confirmed_overlay.as_ref()?.selection.as_ref())
            .map_or((self.kind, &self.selected), |(kind, selection)| (*kind, selection))
    }

    pub fn display_kind(&self) -> MeshElementKind {
        self.display_selection().0
    }

    pub fn selected_count(&self) -> usize {
        self.display_selection().1.len()
    }


    pub fn quad_preview(&self) -> Option<QuadPreview> {
        match self.movement.as_ref()?.gesture.topology? {
            TopologyOperation::JoinTriangles(preview) => Some(preview),
            _ => None,
        }
    }

    pub fn subdivision_options(&self) -> Option<SubdivisionOptions> {
        match self.movement.as_ref()?.gesture.topology? {
            TopologyOperation::Subdivide(options) => Some(options),
            _ => None,
        }
    }

    #[cfg(any(feature = "test-support", feature = "validation"))]
    pub fn subdivision_preview_for_validation(&self) -> Option<(SubdivisionOptions, ValidationMesh, bool)> {
        let options = self.subdivision_options()?;
        let movement = self.movement.as_ref()?;
        Some((options, ValidationMesh(movement.visual_mesh.clone()?), movement.gesture.valid))
    }

    /// 选区与模式需要成对切换，不能复用前一个选区的支点。
    pub fn set_elements(&mut self, kind: MeshElementKind, selected: MeshSelection) {
        self.set_selection_kind(kind);
        self.selected = selected;
        self.pivot = None;
    }
}

impl MeshEditState {
    pub fn cached_origin(&self, mesh: &WorldMesh) -> Option<Vec3> {
        self.pivot.as_ref().filter(|cached| cached.matches(mesh, self.kind, &self.selected))?.origin
    }

    pub fn can_rotate_selection(&self, count: usize) -> bool {
        self.kind != MeshElementKind::Vertex || count > 1 || self.precision.pivot != feathrise_editor_mesh_model::precision::Pivot::Selection
    }

    /// 选区缓存始终保留几何中心。改变变换支点不触发重选，不挪动顶点或模型。
    pub fn transform_origin(&self, center: Vec3) -> Vec3 {
        use feathrise_editor_mesh_model::precision::Pivot;
        match self.precision.pivot {
            Pivot::Selection => center,
            Pivot::World => Vec3::ZERO,
            Pivot::Custom => self.precision.coordinates,
            Pivot::Object => self.object_origin().unwrap_or(center),
        }
    }

    pub fn object_origin(&self) -> Option<Vec3> {
        let world = match self.target.as_ref()? {
            EditTarget::Native(target) => target.world,
            EditTarget::Scene(target) => target.source.as_ref()?.world,
        };
        Some(world.transform_point3(Vec3::ZERO))
    }

    pub fn precision_available(&self, action: feathrise_editor_mesh_model::precision::Action) -> bool {
        use feathrise_editor_mesh_model::precision::{Action as A, Mode, Pivot};
        if !self.active() || self.evaluated() || self.uv_expanded() { return false; }
        if action == A::Toggle { return true; }
        if !self.precision.open { return false; }
        let coordinates = self.precision.mode == Mode::Coordinates;
        let selected = !self.selected.is_empty();
        let can_relocate = || self.surface_document().is_some() && self.modifiers().is_none();
        match action {
            A::Apply => selected && (matches!(self.precision.mode, Mode::Translate | Mode::Coordinates)
                || self.can_rotate_selection(self.selected.len())),
            A::OriginSelection => selected && can_relocate(),
            A::OriginCoordinates => coordinates && can_relocate(),
            A::ReadSelection => coordinates && selected,
            A::ReadObject => coordinates && self.object_origin().is_some(),
            A::Pivot(Pivot::Object) => self.object_origin().is_some(),
            _ => true,
        }
    }

    pub fn cancel_selection(&mut self) {
        if self.jobs.waiting() == Some(JobKind::SelectionGeometry) {
            self.jobs.cancel();
        }
        self.pending_selection = None;
    }

    pub fn set_selection_kind(&mut self, kind: MeshElementKind) {
        self.kind = kind;
        if !self.supports_tool(self.tool) { self.tool = ViewportMode::Move; }
    }

    pub fn adopt_selection(&mut self, geometry: SelectionGeometry) {
        if geometry.uv_edges {
            self.surface.view.edges = geometry.elements;
            return;
        }
        if !self.waiting_pick.as_ref().is_some_and(|pick| pick.proposed.same_snapshot(&geometry.elements)) {
            self.set_selection_kind(geometry.kind);
            self.selected = geometry.elements.clone();
        }
        self.pivot = Some(geometry);
    }

    pub fn modifiers(&self) -> Option<MeshModifiers> {
        self.surface_source()?.editing.modifiers
    }

    pub fn stale_modifiers(&self) -> bool {
        self.surface_source().is_some_and(|s| s.editing.modifiers_stale)
    }

    pub fn evaluated(&self) -> bool {
        self.modifiers().is_some_and(|options| !options.show_base) || self.stale_modifiers()
    }

    pub fn modifier_available(&self, action: ModifierAction) -> bool {
        if self.stale_modifiers() { return action == ModifierAction::Apply; }
        if self.target.as_ref().is_none_or(|target| target.scene().is_some_and(|scene| scene.boundary().is_some())) {
            return false;
        }
        let current = self.modifiers();
        match action {
            ModifierAction::Subdivision(delta) if delta < 0 => current.is_some_and(|v| v.subdivisions > 0),
            ModifierAction::Solidify(delta) => delta > 0 || current.is_some_and(|v| v.solidify_mm > 0),
            ModifierAction::Bevel(delta) => delta > 0 || current.is_some_and(|v| v.bevel_mm > 0),
            ModifierAction::Array(delta) => delta > 0 || current.is_some_and(|v| v.array_count > 1),
            ModifierAction::Spacing(_) | ModifierAction::Axis => current.is_some_and(|v| v.array_count > 1),
            ModifierAction::Segments(delta) => current.is_some_and(|v| v.bevel_mm > 0 && (delta > 0 || v.bevel_segments > 1)),
            ModifierAction::Mirror | ModifierAction::Subdivision(_) => true,
            _ => current.is_some(),
        }
    }

}
