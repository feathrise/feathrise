//! 编辑模式唯一状态，UI 和快捷键均发布同一种请求。

use super::{jobs::{JobKind, MeshEditJobs}, mesh_geometry::WorldMesh, selection::MeshSelection, topology_ops::SubdivisionOptions, types::*};
use crate::viewport::{components::ViewportHost, modes::ViewportMode, placement_move::{MoveHandle, TransformHandles}};
use bevy::prelude::*;
use std::sync::Arc;

/// 只认领当前文件编辑目标；表面基准由画布后台准备并以同一身份回执。
pub(crate) struct NativeModelBase {
    pub document: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
    pub source: std::path::PathBuf,
    pub tab: u64,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
}

/// 验收持有真实工作网格，不能再从摆放配方反推已采用的几何。
#[cfg(any(test, feature = "validation"))]
#[derive(Clone)]
pub(crate) struct ValidationMesh(Arc<WorldMesh>);

#[cfg(any(test, feature = "validation"))]
impl ValidationMesh {
    pub(crate) fn counts(&self) -> [usize; 3] {
        [self.0.vertices.len(), self.0.edges().len(), self.0.faces().len()]
    }
    pub(crate) fn initial(record: &feathrise_scene_content::ScenePlacementRecord) -> Option<Self> {
        super::mesh_geometry::world_mesh(record).map(Arc::new).map(Self)
    }
    pub(crate) fn vertices(&self) -> &[Vec3] { &self.0.vertices }
    pub(crate) fn edges(&self) -> &[[usize; 2]] { self.0.edges() }
    pub(crate) fn triangle_indices(&self) -> Vec<[usize; 3]> {
        (0..self.0.faces().len()).flat_map(|i| self.0.face_triangles(i).unwrap()).copied().collect()
    }
    pub(crate) fn triangles(&self) -> usize {
        self.0.source_faces().len()
    }
}

#[cfg(any(test, feature = "validation"))]
impl PartialEq for ValidationMesh {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.vertices == other.0.vertices
            && self.0.edges() == other.0.edges() && self.0.faces() == other.0.faces()
            && (0..self.0.faces().len()).all(|i| self.0.face_triangles(i) == other.0.face_triangles(i))
    }
}

#[derive(Resource, Default)]
pub(crate) struct MeshEditState {
    pub(crate) request: Option<MeshEditAction>,
    pub(super) scene_entry: Option<(super::native_source::SceneNativeEntry, ViewportMode)>,
    pub(crate) kind: MeshElementKind,
    pub(crate) symmetry_x: bool,
    pub(crate) proportional: Proportional,
    pub(crate) sculpt: SculptBrush,
    // 在途笔段完成前只合并为一个最新坐标，松手时仍要处理最终落点。
    pub(super) sculpt_pending: Option<Vec2>,
    pub(crate) tool: ViewportMode,
    pub(super) target: Option<EditTarget>,
    pub(super) selected: MeshSelection,
    pub(super) surface: super::surface::SurfacePanel,
    /// 冻结的主场景文档属于编辑会话，关闭材质面板不能丢失建模来源。
    /// 仅记录活动摆放的实例地址。文档和候选生命周期与文件工作台共用。
    pub(super) placement_root: Option<Entity>,
    pub(super) scene_document: Option<Arc<crate::authoring::source_glbs::surface::SurfaceDraft>>,
    pub(super) inspection: Option<super::modeling::Inspection>,
    pub(super) world_mesh: Option<Arc<WorldMesh>>,
    pub(super) jobs: MeshEditJobs,
    pub(super) pivot: Option<(MeshElementKind, MeshSelection, Option<Vec3>)>,
    pub(super) hover: Option<usize>,
    pub(super) handle_hover: Option<MoveHandle>,
    pub(super) movement: Option<ElementMove>,
    pub(super) waiting_pick: Option<WaitingSourcePick>,
    pub(super) box_selection: Option<BoxSelection>,
    pub(super) release_capture: bool,
    pub(super) wall_preview: Option<(Handle<Mesh>, Transform)>,
    // 验收只记录真实输入的接收和手势启动，不改变建模输入或来源票据。
    #[cfg(feature = "validation")]
    pub(super) validation_move_key_serial: u64,
    #[cfg(feature = "validation")]
    pub(super) validation_move_key_started: u64,
    #[cfg(feature = "validation")]
    pub(super) validation_move_key_context: String,
    #[cfg(feature = "validation")]
    pub(crate) validation_motion_time: std::time::Duration,
    #[cfg(feature = "validation")]
    pub(super) validation_pick_press_serial: u64,
    #[cfg(feature = "validation")]
    pub(super) validation_pick_press_handled: u64,
    #[cfg(feature = "validation")]
    pub(super) validation_pick_press_context: String,
}

impl MeshEditState {
    /// 候选调度测试使用同一真实目标状态，而不伪造已显示凭据。
    #[cfg(test)]
    pub(crate) fn set_model_target_for_test(&mut self,
        document: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
        root: Entity, node: usize, entity: Entity, world: Mat4) {
        let path = document.source_path();
        let binding = crate::ui::asset_preview::gltf_tree::TreeItemBinding {
            asset_root: path.parent().unwrap().to_path_buf(), path: path.file_name().unwrap().to_string_lossy().into_owned(),
            tab: 1, revision: 1, generation: 1,
        };
        self.target = Some(EditTarget::Native(NativeTarget {
            origin: super::native_source::NativeOrigin::Asset { binding, document, viewport: ViewportHost::Asset },
            root, node, entity, world, source: None, pending_commit: None,
        }));
    }

    /// 待进入意图不会隐式启动编辑；投影只为这次明确请求准备同源基础画面。
    pub(crate) fn pending_scene_entry(&self) -> Option<&super::native_source::SceneNativeEntry> {
        self.scene_entry.as_ref().map(|(entry, _)| entry)
    }

    /// 工具栏只读已进入编辑的场景来源，避免为文件名复制草稿和实例票据。
    pub(crate) fn native_scene_path(&self) -> Option<&str> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        match &target.origin {
            super::native_source::NativeOrigin::Scene { source, .. } => Some(&source.path),
            super::native_source::NativeOrigin::Asset { binding, viewport: ViewportHost::Scene, .. } => Some(&binding.path),
            _ => None,
        }
    }

    /// 同一源文件可在场景和独立标签同时可见。只有当前标签、文件和节点都相符才展示网格选区。
    pub(crate) fn edits_file_node(&self, tab: u64, node: usize, path: &str) -> bool {
        let Some(EditTarget::Native(target)) = self.target.as_ref() else { return false; };
        target.node == node && matches!(&target.origin,
            super::native_source::NativeOrigin::Asset { binding, .. } if binding.tab == tab && binding.path == path)
    }

    /// 场景检查器只认领当前摆放或源节点，空气墙有独立的属性页。
    pub(crate) fn edits_placement(&self, scene: &feathrise_scene_content::SceneId, id: &str, node: Option<usize>) -> bool {
        match self.target.as_ref() {
            Some(EditTarget::Scene(target)) => target.boundary.is_none() && &target.scene_id == scene && target.record.id == id,
            Some(EditTarget::Native(target)) => matches!(&target.origin,
                super::native_source::NativeOrigin::Scene { object, .. } if &object.scene_id == scene &&
                    matches!(&object.key, crate::ui::scene_context_menu::SceneObjectKey::Placement { id: owner, mesh, .. }
                        if owner == id && mesh.as_ref().and_then(|mesh| mesh.node_index) == node)),
            None => false,
        }
    }

    pub(crate) fn native_mesh_parts(&self) -> Option<(usize, usize)> {
        let source = self.surface_source()?;
        Some((source.mesh, source.primitives.len()))
    }

    pub(crate) fn native_scene_base(&self) -> Option<super::native_source::SceneNativeEntry> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let super::native_source::NativeOrigin::Scene { object, source, edits, hash } = &target.origin else { return None; };
        // 表面修改替换真实实例期间，不能给尚未认领的根派发投影。
        if target.root == Entity::PLACEHOLDER && target.entity == Entity::PLACEHOLDER { return None; }
        Some(super::native_source::SceneNativeEntry { object: object.clone(), source: source.clone(),
            edits: edits.clone(), hash: hash.clone(), root: target.root, node: target.node,
            entity: target.entity, world: target.world })
    }

    /// 外链网格的历史由场景事务异步接管，等待回执期间保留手势画面。
    pub(crate) fn pending_scene_commit(&self) -> Option<u64> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        match &target.pending_commit.as_ref()?.receipt {
            CommitReceipt::Scene { request, .. } => *request,
            CommitReceipt::File(_) => None,
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.target.is_some()
    }

    /// 画布随文档切换，已捕获的网格手势不能出现在另一份文档上。
    pub(crate) fn viewport_host(&self) -> Option<ViewportHost> {
        Some(match self.target.as_ref()? {
            EditTarget::Native(target) => match &target.origin {
                super::native_source::NativeOrigin::Asset { viewport, .. } => *viewport,
                super::native_source::NativeOrigin::Scene { .. } | super::native_source::NativeOrigin::Boundary(_) => ViewportHost::Scene,
            },
            _ => ViewportHost::Scene,
        })
    }

    pub(crate) fn box_region(&self) -> Option<(Vec2, Vec2)> {
        let selection = self.box_selection.as_ref()?;
        selection.start.zip(selection.current)
    }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn input_ready(&self) -> bool {
        self.active() && self.world_mesh.is_some() && !self.moving()
            && !matches!(&self.target, Some(EditTarget::Native(target)) if target.pending_commit.is_some())
    }
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn mesh_counts(&self) -> Option<[usize; 3]> {
        Some(self.validation_mesh()?.counts())
    }
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn validation_mesh(&self) -> Option<ValidationMesh> {
        self.world_mesh.clone().map(ValidationMesh)
    }
    #[cfg(feature = "validation")]
    pub(crate) fn vertex_position(&self, index: usize) -> Option<Vec3> {
        self.world_mesh.as_ref()?.vertices.get(index).copied()
    }
    #[cfg(feature = "validation")]
    pub(crate) fn native_node(&self) -> Option<Entity> {
        match self.target.as_ref()? { EditTarget::Native(target) => Some(target.entity), _ => None }
    }

    pub(crate) fn placement_surface_root(&self) -> Option<Entity> {
        self.target.as_ref()?.scene()?.source.as_ref()?;
        self.scene_document.as_ref()?;
        self.placement_root
    }

    pub(crate) fn projection_base(&self) -> Option<NativeModelBase> {
        if let Some(root) = self.placement_surface_root() {
            let scene = self.scene_document.as_ref()?;
            return Some(NativeModelBase { document: scene.document.clone(), source: scene.source.path.clone().into(),
                tab: 0, node: scene.node, entity: root, world: scene.source.world });
        }
        self.native_model_base()
    }

    pub(crate) fn native_model_base(&self) -> Option<NativeModelBase> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let super::native_source::NativeOrigin::Asset { binding, document, .. } = &target.origin else { return None; };
        Some(NativeModelBase { document: document.clone(), source: binding.asset_root.join(&binding.path), tab: binding.tab,
            node: target.node, entity: target.entity, world: target.world })
    }

    /// 临时表面只属于当前手势，不是已提交的 GLB 草稿。
    pub(crate) fn native_surface_candidate(&self) -> Option<super::native_source::NativeSurfaceCandidate> {
        self.surface_candidate_for(self.movement.as_ref()?)
    }

    pub(super) fn surface_candidate_for(&self, movement: &ElementMove) -> Option<super::native_source::NativeSurfaceCandidate> {
        if let Some(root) = self.placement_surface_root() {
            let scene = self.scene_document.as_ref()?;
            let target = self.target.as_ref()?.scene()?;
            if !Arc::ptr_eq(target.source.as_ref()?, &movement.preview.source) { return None; }
            return super::native_source::placement_candidate(scene.document.clone(), root, movement);
        }
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        super::native_source::surface_candidate(target, movement)
    }

    /// 场景候选只影响当前实例；确认后的画面由场景草稿版本驱动。
    pub(crate) fn native_scene_surface_candidate(&self) -> Option<super::native_source::SceneNativeSurfaceCandidate> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        super::native_source::scene_surface_candidate(target, self.movement.as_ref()?)
    }

    /// 平移沿用公共手势算好的源角坐标。确认由已显示的正式草稿生成唯一可提交的回执。
    pub(crate) fn drag_positions(&self) -> Option<&[crate::authoring::source_glbs::SourcePrimitivePositionEdit]> {
        let movement = self.movement.as_ref()?;
        if movement.confirm_pending || movement.topology.is_some() || movement.tool != MeshEditTool::Move {
            return None;
        }
        let MeshDraft { change: Some(super::types::NativeChange::Positions(edits)), .. } =
            &movement.preview else { return None; };
        Some(edits)
    }

    /// 按键接收、实际启动和当帧来源状态只供真实窗口验收区分等待与取消。
    #[cfg(feature = "validation")]
    pub(crate) fn validation_move_key(&self) -> (u64, u64, &str) {
        (self.validation_move_key_serial, self.validation_move_key_started, &self.validation_move_key_context)
    }

    /// 保留真实左键按下帧的来源门和拾取结果，供窗口验收定位丢失的点击。
    #[cfg(feature = "validation")]
    pub(crate) fn validation_pick_press(&self) -> (u64, u64, &str) {
        (self.validation_pick_press_serial, self.validation_pick_press_handled, &self.validation_pick_press_context)
    }

    #[cfg(feature = "validation")]
    pub(crate) fn validation_pick_pending(&self) -> bool {
        self.waiting_pick.as_ref()
            .or_else(|| self.movement.as_ref()?.waiting_source.as_ref()?.pick.as_deref())
            .is_some_and(|pick| pick.serial == self.validation_pick_press_serial)
    }

    /// 手势诊断只读取已保存的输入和任务状态，不启动工作或修改验收结果。
    #[cfg(feature = "validation")]
    pub(crate) fn validation_motion_status(&self) -> String {
        let candidate = self.native_scene_surface_candidate().map(|candidate| candidate.ticket)
            .or_else(|| self.native_surface_candidate().map(|candidate| candidate.ticket));
        let motion = self.movement.as_ref().map(|movement| {
            let (scene_edits, topology_edits) = match &movement.preview {
                MeshDraft { change: Some(super::types::NativeChange::Positions(edits)), .. } => (Some(edits.len()), None),
                MeshDraft { change: Some(super::types::NativeChange::Topology(edits)), .. } => (None, Some(edits.len())),
                _ => (None, None),
            };
            format!("起点 {:?}，末输入 {:?}，有效 {}，手势票据 {}，点改动 {:?}，拓扑改动 {:?}",
                movement.start_cursor, movement.last_input.map(|(point, control, _)| (point, control)),
                movement.valid, movement.surface_ticket, scene_edits, topology_edits)
        });
        format!("手势 {:?}，候选请求 {:?}，后台 [{}]", motion, candidate, self.jobs.validation_status())
    }
    #[cfg(feature = "validation")]
    pub(crate) fn editing_wall(&self) -> bool {
        self.target.as_ref().and_then(EditTarget::scene).is_some_and(|target| target.boundary.is_some())
    }

    #[cfg(feature = "validation")]
    pub(crate) fn local_positions(&self) -> Option<Vec<[f32; 3]>> {
        Some(self.surface_source()?.primitives.iter().flat_map(|(points, _)| points.iter().map(|v| v.to_array())).collect())
    }

    #[cfg(feature = "validation")]
    pub(crate) fn selected_only(&self, kind: MeshElementKind, index: usize) -> bool {
        self.kind == kind && self.selected.len() == 1 && self.selected.contains(index)
    }

    pub(crate) fn supports_tool(&self, mode: ViewportMode) -> bool {
        match mode {
            ViewportMode::Scale => self.kind != MeshElementKind::Vertex,
            ViewportMode::Edit => false,
            _ => true,
        }
    }

    pub(super) fn transform_handles(&self) -> TransformHandles {
        TransformHandles {
            mode: self.tool,
            rotate: self.supports_tool(ViewportMode::Rotate)
                && (self.kind != MeshElementKind::Vertex || self.selected_count() > 1),
            scale: self.supports_tool(ViewportMode::Scale),
        }
    }

    /// 按场景、稳定墙 ID 和修订匹配。只展示本次手势已经采用的完整候选。
    pub(crate) fn wall_surface(&self, scene: &feathrise_scene_content::SceneId, index: usize,
        id: &str, revision: u64) -> Option<&(Handle<Mesh>, Transform)> {
        let target = self.target.as_ref()?.scene()?;
        if &target.scene_id != scene || target.index != index || target.record.id != id
            || target.author_revision != revision || target.boundary.is_none() {
            return None;
        }
        self.movement.as_ref()?.visual_mesh.as_ref()?;
        self.wall_preview.as_ref()
    }

    pub(crate) fn owns_mouse(&self) -> bool {
        self.active() || self.release_capture
    }

    /// 【需求设计】后台重建基础网格不占鼠标；真实手势、其任务和最后的释放边沿仍独占公共门。
    pub(crate) fn guards_other_mouse(&self) -> bool {
        self.owns_mouse() && (self.release_capture || self.uv_dragging() || self.movement.is_some() || self.boxing()
            || self.jobs.waiting().is_some_and(|kind| kind != JobKind::Enter))
    }

    pub(crate) fn moving(&self) -> bool {
        self.movement.is_some() || self.boxing() || self.jobs.waiting().is_some()
    }

    /// 建模手势及等待提交的候选仍占原文件；内置形状存在主 GLB，空气墙保存在自己的文档。
    pub(crate) fn changing_file(&self, draft: Option<&crate::authoring::EditorSceneDraft>) -> Option<std::path::PathBuf> {
        let target = self.target.as_ref()?;
        if self.movement.is_none() && !self.surface.paint.drawing()
            && !matches!(self.jobs.waiting(), Some(JobKind::Subdivide | JobKind::Motion | JobKind::Commit | JobKind::Texture))
            && !matches!(target, EditTarget::Native(target) if target.pending_commit.is_some()) {
            return None;
        }
        match target {
            EditTarget::Native(target) => Some(target.origin.file_path()),
            EditTarget::Scene(target) => {
                let draft = draft.filter(|draft| target.boundary.is_none() && target.scene_id == draft.scene_id
                    && draft.placement_glb_hash.is_some())?;
                Some(feathrise_editor_core::workspace_asset_root().join(draft.placements_path()))
            }
        }
    }
    pub(crate) fn boxing(&self) -> bool {
        self.box_selection.is_some()
    }
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn releasing_mouse(&self) -> bool {
        self.release_capture
    }
    /// 工具栏、检查器、状态栏都读当前元素选集，避免某一处沿用对象数量。
    pub(crate) fn selection_caption(&self, locale: feathrise_editor_ui::localization::EditorLocale) -> String {
        let (kind, selection) = self.display_selection();
        let mut caption = locale.format("mesh.edit.selection", &[
            ("count", selection.len().to_string()), ("kind", locale.editor_label(kind.label()).into()),
        ]);
        if self.symmetry_x {
            caption.push_str(" · ");
            caption.push_str(locale.editor_label("X 对称"));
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

    pub(super) fn display_selection(&self) -> (MeshElementKind, &MeshSelection) {
        self.movement.as_ref().and_then(|m| m.result_selection.as_ref())
            .map_or((self.kind, &self.selected), |(kind, selection)| (*kind, selection))
    }

    pub(crate) fn display_kind(&self) -> MeshElementKind {
        self.display_selection().0
    }

    pub(crate) fn selected_count(&self) -> usize {
        self.display_selection().1.len()
    }

    pub(super) fn selection_origin(&mut self, mesh: &WorldMesh) -> Option<Vec3> {
        if let Some((kind, selection, origin)) = &self.pivot
            && *kind == self.kind && selection.same_snapshot(&self.selected)
        {
            return *origin;
        }
        let origin = super::geometry::selection_center(
            &mesh.vertices, &mesh.selected_vertices(self.kind, &self.selected),
        );
        self.pivot = Some((self.kind, self.selected.clone(), origin));
        origin
    }

    pub(crate) fn quad_preview(&self) -> Option<QuadPreview> {
        match self.movement.as_ref()?.topology? {
            TopologyOperation::JoinTriangles(preview) => Some(preview),
            _ => None,
        }
    }

    pub(crate) fn subdivision_options(&self) -> Option<SubdivisionOptions> {
        match self.movement.as_ref()?.topology? {
            TopologyOperation::Subdivide(options) => Some(options),
            _ => None,
        }
    }

    // 验收对照画面保留的候选与最新鼠标位置，落点越界时两者可以不同。
    #[cfg(test)]
    pub(crate) fn scene_preview_for_validation(&self) -> Option<(&feathrise_scene_content::ScenePlacementRecord, bool)> {
        let movement = self.movement.as_ref()?;
        Some((movement.preview.scene().ok()?, movement.valid))
    }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn subdivision_preview_for_validation(&self) -> Option<(SubdivisionOptions, ValidationMesh, bool)> {
        let options = self.subdivision_options()?;
        let movement = self.movement.as_ref()?;
        Some((options, ValidationMesh(movement.visual_mesh.clone()?), movement.valid))
    }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn select_for_test(&mut self, kind: MeshElementKind, selected: u128) {
        self.kind = kind;
        self.selected = selected.into();
    }

    #[cfg(test)]
    pub(crate) fn wait_for_scene_entry_for_test(&mut self, entry: super::native_source::SceneNativeEntry) {
        self.scene_entry = Some((entry, ViewportMode::Select));
    }

    #[cfg(test)]
    pub(crate) fn start_entry_job_for_test(&mut self) {
        // 实际任务已登记并等待主线程收取，不伪造鼠标手势或释放边沿。
        self.jobs.submit(super::jobs::JobKind::Enter, || Err("测试任务结束".into()));
    }

    #[cfg(test)]
    pub(crate) fn activate_for_test(&mut self) {
        let record = serde_json::from_value(serde_json::json!({
            "id":"mesh-edit-ui-test","asset_path":"",
            "asset_target":feathrise_scene_content::ScenePlacementAssetTarget::DEFAULT_CUBOID,
            "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]
        }))
        .expect("UI 夹具使用合法内置记录");
        self.target = Some(EditTarget::Scene(SceneTarget {
            scene_id: feathrise_scene_content::SceneId::parse("MAP-mesh-edit-ui-test").unwrap(),
            index: 0,
            author_revision: 0,
            structure_revision: 0,
            record,
            boundary: None, source: None,
        }));
        self.selected = self.kind.all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_matches_the_editing_file_tab_and_node_together() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let document = Arc::new(feathrise_editor_animation_model::data::AnimationDocument::load(&path).unwrap());
        let mut state = MeshEditState::default();
        state.set_model_target_for_test(document, Entity::PLACEHOLDER, 0, Entity::PLACEHOLDER, Mat4::IDENTITY);
        assert!(state.edits_file_node(1, 0, "skinned_rig.glb"));
        assert!(!state.edits_file_node(2, 0, "skinned_rig.glb"));
        assert!(!state.edits_file_node(1, 1, "skinned_rig.glb"));
        assert!(!state.edits_file_node(1, 0, "other.glb"));
    }

    #[test]
    fn non_entry_jobs_keep_the_existing_mouse_guard() {
        for kind in [JobKind::Motion, JobKind::Subdivide, JobKind::BoxSelection] {
            let mut state = MeshEditState::default();
            state.activate_for_test();
            state.jobs.submit(kind, || Err("测试任务结束".into()));
            assert!(state.guards_other_mouse(), "交互任务完成前不能放行其他鼠标入口");
        }
    }
}
