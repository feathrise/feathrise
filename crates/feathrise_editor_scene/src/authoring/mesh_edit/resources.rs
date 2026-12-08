//! 编辑模式唯一状态，UI 和快捷键均发布同一种请求。

use super::{jobs::MeshEditJobs, mesh_geometry::WorldMesh, selection::MeshSelection, topology_ops::SubdivisionOptions, types::*};
use crate::viewport::{modes::ViewportMode, placement_move::{MoveHandle, TransformHandles}};
use bevy::prelude::*;
use std::sync::Arc;

/// 只认领当前文件编辑目标；表面基准由画布后台准备并以同一身份回执。
pub(crate) struct NativeModelBase {
    pub document: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
}

#[derive(Resource, Default)]
pub(crate) struct MeshEditState {
    pub(crate) embedded_revision: u64,
    pub(crate) embedded_preview: Option<feathrise_scene_content::embedded_author_preview::MeshPreview>,
    pub(crate) embedded_scene: Option<feathrise_scene_content::SceneId>,
    pub(crate) embedded_committed: bool,
    pub(crate) request: Option<MeshEditAction>,
    pub(super) scene_entry: Option<super::native_source::SceneNativeEntry>,
    pub(crate) kind: MeshElementKind,
    pub(crate) tool: ViewportMode,
    pub(super) target: Option<EditTarget>,
    pub(super) selected: MeshSelection,
    pub(super) world_mesh: Option<Arc<WorldMesh>>,
    pub(super) jobs: MeshEditJobs,
    pub(super) pivot: Option<(MeshElementKind, MeshSelection, Option<Vec3>)>,
    pub(super) hover: Option<usize>,
    pub(super) handle_hover: Option<MoveHandle>,
    pub(super) movement: Option<ElementMove>,
    pub(super) box_selection: Option<BoxSelection>,
    pub(super) release_capture: bool,
    pub(super) ghost: Option<Entity>,
    pub(super) ghost_mesh: Option<Handle<Mesh>>,
    pub(super) ghost_material: Option<Handle<StandardMaterial>>,
    pub(super) hidden_roots: Vec<HiddenRoot>,
}

impl MeshEditState {
    /// 待进入意图不会隐式启动编辑；投影只为这次明确请求准备同源基础画面。
    pub(crate) fn pending_scene_entry(&self) -> Option<&super::native_source::SceneNativeEntry> {
        self.scene_entry.as_ref()
    }

    pub(crate) fn native_scene_base(&self) -> Option<super::native_source::SceneNativeEntry> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let super::native_source::NativeOrigin::Scene { object, source, edits, hash } = &target.origin else { return None; };
        Some(super::native_source::SceneNativeEntry { object: object.clone(), source: source.clone(),
            edits: edits.clone(), hash: hash.clone(), root: target.root, node: target.node,
            entity: target.entity, world: target.world })
    }

    pub(crate) fn active(&self) -> bool {
        self.target.is_some()
    }
    #[cfg(feature = "validation")]
    pub(crate) fn input_ready(&self) -> bool {
        self.active() && self.world_mesh.is_some() && !self.moving()
    }
    pub(crate) fn native_node(&self) -> Option<Entity> {
        match self.target.as_ref()? { EditTarget::Native(target) => Some(target.entity), _ => None }
    }

    pub(crate) fn native_model_base(&self) -> Option<NativeModelBase> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        let super::native_source::NativeOrigin::Asset { document, .. } = &target.origin else { return None; };
        Some(NativeModelBase { document: document.clone(), node: target.node, entity: target.entity, world: target.world })
    }

    /// 临时表面只属于当前手势，不是已提交的 GLB 草稿。
    pub(crate) fn native_surface_candidate(&self) -> Option<super::native_source::NativeSurfaceCandidate> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        super::native_source::surface_candidate(target, self.movement.as_ref()?)
    }

    /// 场景候选只影响当前实例；确认后的画面由场景草稿版本驱动。
    pub(crate) fn native_scene_surface_candidate(&self) -> Option<super::native_source::SceneNativeSurfaceCandidate> {
        let EditTarget::Native(target) = self.target.as_ref()? else { return None; };
        super::native_source::scene_surface_candidate(target, self.movement.as_ref()?)
    }
    #[cfg(feature = "validation")]
    pub(crate) fn editing_wall(&self) -> bool {
        self.target.as_ref().and_then(EditTarget::scene).is_some_and(|target| target.boundary.is_some())
    }

    #[cfg(feature = "validation")]
    pub(crate) fn selected_only(&self, kind: MeshElementKind, index: usize) -> bool {
        self.kind == kind && self.selected.len() == 1 && self.selected.contains(index)
    }

    /// 验收只读取公共拾取器的可见命中与源顶点映射，选择仍须经过真实窗口输入。
    #[cfg(feature = "validation")]
    pub(crate) fn validation_pick_target(
        &self, camera: crate::viewport::placement_move::MoveCamera,
    ) -> Option<(usize, Vec2, Vec<usize>)> {
        let mesh = self.world_mesh.as_ref()?;
        let source = mesh.source_vertices()?;
        (0..mesh.count(self.kind)).find_map(|index| {
            let point = mesh.visible_representative(self.kind, index, camera)?;
            let screen = camera.project(point)?;
            if screen.abs().max_element() >= 0.48 || mesh.pick(self.kind, camera, screen) != Some(index) {
                return None;
            }
            let vertices = mesh.selected_vertices(self.kind, &MeshSelection::single(index));
            let affected: Vec<_> = source.iter().enumerate()
                .filter_map(|(source, &vertex)| vertices.contains(vertex).then_some(source)).collect();
            // 夹具需要可观察的局部变化，不能用整件移动冒充点、边、面编辑。
            (!affected.is_empty() && affected.len() < source.len()).then_some((index, screen, affected))
        })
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

    pub(crate) fn shows_wall_mesh(&self, index: usize, id: &str, revision: u64) -> bool {
        self.target.as_ref().and_then(EditTarget::scene).is_some_and(|target| target.index == index
            && target.author_revision == revision && target.boundary.is_some() && target.record.id == id)
            && self.ghost.is_some()
            && self.movement.as_ref().is_some_and(|movement| movement.visual_mesh.is_some())
    }

    pub(crate) fn owns_mouse(&self) -> bool {
        self.active() || self.release_capture
    }
    pub(crate) fn moving(&self) -> bool {
        self.movement.is_some() || self.boxing() || self.jobs.waiting().is_some()
    }
    pub(crate) fn boxing(&self) -> bool {
        self.box_selection.is_some()
    }
    pub(crate) fn releasing_mouse(&self) -> bool {
        self.release_capture
    }
    pub(crate) fn selected_count(&self) -> usize {
        self.movement.as_ref().and_then(|movement| movement.result_selection.as_ref())
            .unwrap_or(&self.selected).len()
    }

    pub(super) fn selection_origin(&mut self, mesh: &WorldMesh) -> Option<Vec3> {
        if let Some((kind, selection, origin)) = &self.pivot
            && *kind == self.kind && selection.same_storage(&self.selected)
        {
            return *origin;
        }
        let origin = super::geometry::selection_center(
            &mesh.vertices, &mesh.selected_vertices(self.kind, &self.selected),
        );
        self.pivot = Some((self.kind, self.selected.clone(), origin));
        origin
    }

    pub(crate) fn subdivision_options(&self) -> Option<SubdivisionOptions> {
        match self.movement.as_ref()?.topology? {
            TopologyOperation::Subdivide(options) => Some(options),
            _ => None,
        }
    }

    // 库测试和显式验收读取同一个已生成的细分预览。
    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn subdivision_preview_for_validation(
        &self,
    ) -> Option<(SubdivisionOptions, &feathrise_scene_content::ScenePlacementRecord, bool)> {
        let options = self.subdivision_options()?;
        let movement = self.movement.as_ref()?;
        Some((options, movement.preview.scene().ok()?, movement.valid))
    }

    #[cfg(any(test, feature = "validation"))]
    pub(crate) fn select_for_test(&mut self, kind: MeshElementKind, selected: u128) {
        self.kind = kind;
        self.selected = selected.into();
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
            boundary: None,
        }));
        self.selected = self.kind.all();
    }
}
