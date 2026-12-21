//! 原生网格的数据适配：后台冻结完整草稿，确认时采用已显示的内存版本。

use feathrise_editor_mesh_model::{NativePositionTransform, quality::SourceGeometry, topology::NativePrimitiveTopology};
use super::{
    mesh_geometry::{WorldMesh, native_edit_mesh_checked},
    types::{MeshEditTool, NativeChange},
};
use crate::{
    source_glbs::{self, surface::SurfaceDraft, SourceGlbEdits, SourceGlbTarget, SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit},
    tree::{TreeItemBinding, EditorGltfMeshSelection, SceneObjectKey, SceneObjectTarget},
};
use crate::viewport::ViewportHost;
use feathrise_editor_mesh_model::preview::PreviewSource;
use bevy::prelude::*;
use feathrise_editor_animation_model::data::{AnimationDocument, GlbStructure, verify_scene_mesh_node_edit};
use std::sync::{Arc, atomic::AtomicBool};

pub type Primitive = (Vec<Vec3>, Vec<u32>);

/// 只在用户请求进入时冻结实例和源版本，供后台画面准备认领，不代表已开启编辑。
#[derive(Clone)]
pub struct SceneNativeEntry {
    pub object: SceneObjectTarget,
    pub source: SourceGlbTarget,
    pub edits: SourceGlbEdits,
    pub hash: String,
    pub root: Entity,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
}

/// 输入、投影和写回共享同一份版本定义，逐帧比较不复制名称、路径和草稿。
pub struct SceneVersion<'a> {
    object: &'a SceneObjectTarget,
    source: &'a SourceGlbTarget,
    edits: &'a SourceGlbEdits,
    hash: &'a str,
}

impl PartialEq for SceneVersion<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.object == other.object && self.source.same_address(other.source)
            && self.hash == other.hash && self.edits.verify_current(other.edits).is_ok()
    }
}

impl SceneNativeEntry {
    pub fn from_target(target: &super::types::NativeTarget) -> Option<Self> {
        Self::bind(&target.origin, target.root, target.node, target.entity, target.world)
    }

    pub fn bind(origin: &NativeOrigin, root: Entity, node: usize, entity: Entity, world: Mat4) -> Option<Self> {
        // 真实实例换代间隙不认领尚未挂接的表面。
        if root == Entity::PLACEHOLDER && entity == Entity::PLACEHOLDER { return None; }
        let NativeOrigin::Scene { object, source, edits, hash } = origin else { return None; };
        Some(Self { object: object.clone(), source: source.clone(), edits: edits.clone(), hash: hash.clone(),
            root, node, entity, world })
    }

    pub fn version(&self) -> SceneVersion<'_> {
        SceneVersion { object: &self.object, source: &self.source, edits: &self.edits, hash: &self.hash }
    }

    pub fn same_instance(&self, other: &Self) -> bool {
        self.root == other.root && self.entity == other.entity
    }

    pub fn same_entry(&self, other: &Self) -> bool {
        self.same_instance(other) && self.node == other.node && self.world == other.world
            && self.version() == other.version()
    }

    /// 已确认的手势可替换草稿版本，但不能改变位置、来源地址、实际节点和姿态。
    pub fn same_location(&self, other: &Self) -> bool {
        self.same_instance(other) && self.node == other.node && self.world == other.world
            && self.object.scene_id == other.object.scene_id && self.object.key == other.object.key
            && self.source.same_address(&other.source)
    }
}

/// 【功能设计】手势只从冻结文档计算一次。文件与场景共用同一显示输入，
/// 候选可见后才允许把原 Arc 交给对应的历史事务。取消或换代不会留下版本。
#[derive(Clone)]
pub struct NativeSurfaceCandidate {
    pub document: Arc<AnimationDocument>,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
    pub ticket: u64,
    mesh: usize,
    moving: bool,
    change: NativeChange,
}

impl NativeSurfaceCandidate {
    #[cfg(feature = "test-support")]
    pub fn for_document_test(document: Arc<AnimationDocument>, node: usize, mesh: usize, change: NativeChange) -> Self {
        Self { document, node, mesh, change, ticket: 1, entity: Entity::from_raw_u32(1).unwrap(), world: Mat4::IDENTITY, moving: false }
    }

    /// 临时位置与手势票据一起冻结。松手即改走完整文档，投影无需再查询编辑器的活动手势。
    pub fn drag_positions(&self) -> Option<&[SourcePrimitivePositionEdit]> {
        match &self.change {
            NativeChange::Positions(edits) if self.moving => Some(edits),
            _ => None,
        }
    }

    pub async fn prepare(self, cancel: Arc<AtomicBool>)
        -> Result<Option<(Arc<AnimationDocument>, Option<Arc<AnimationDocument>>)>, String> {
        Ok(self.change.edit_document(&self.document, self.node, self.mesh, &cancel)?
            .map(|document| (document.clone(), Some(document))))
    }
}

pub fn native_candidate(document: Arc<AnimationDocument>, target: &super::types::NativeTarget,
    movement: &super::types::ElementMove) -> Option<NativeSurfaceCandidate> {
    let source = &movement.preview.source;
    if !source.origin.same_version(&target.origin) || source.node != target.node || source.world != target.world {
        return None;
    }
    Some(NativeSurfaceCandidate { document, node: source.node, entity: target.entity, world: source.world,
        ticket: movement.surface_ticket, mesh: source.mesh, change: movement.preview.change.clone()?,
        moving: !movement.gesture.confirm_pending && movement.gesture.topology.is_none() && movement.gesture.tool == MeshEditTool::Move })
}

pub struct SceneNativeSurfaceCandidate {
    pub entry: SceneNativeEntry,
    pub input: NativeSurfaceCandidate,
}

pub fn scene_surface_candidate(target: &super::types::NativeTarget, movement: &super::types::ElementMove,
    scene: &SurfaceDraft) -> Option<SceneNativeSurfaceCandidate> {
    if scene.input.builtin().is_some() { return None; }
    let entry = SceneNativeEntry::from_target(target)?;
    if scene.node != entry.node || scene.hash != entry.hash || !scene.source.same_confirmed_address(&entry.source)
        || !scene.input.edits().same_working_copy(&entry.edits) { return None; }
    let input = native_candidate(scene.document.clone(), target, movement)?;
    Some(SceneNativeSurfaceCandidate { entry, input })
}

/// 同一模型文档可在场景原位或文件标签编辑。冻结视口归属，切换文档时不跨画布绘制旧选区。
#[derive(Clone)]
pub enum NativeOrigin {
    Boundary(Arc<feathrise_scene_content::ScenePlacementRecord>),
    Asset { binding: TreeItemBinding, document: Arc<AnimationDocument>, viewport: ViewportHost },
    Scene { object: SceneObjectTarget, source: SourceGlbTarget, edits: SourceGlbEdits, hash: String },
}

impl NativeOrigin {
    pub fn scene_version(&self) -> Option<SceneVersion<'_>> {
        let Self::Scene { object, source, edits, hash } = self else { return None; };
        Some(SceneVersion { object, source, edits, hash })
    }

    pub fn file_path(&self) -> std::path::PathBuf {
        match self {
            Self::Boundary(_) => unreachable!("边界没有 GLB 文件"),
            Self::Asset { binding, .. } => binding.asset_root.join(&binding.path),
            Self::Scene { source, .. } => feathrise_editor_core::workspace_asset_root().join(&source.path),
        }
    }

    /// 场景树会先刷新复制后的 mesh 编号，视口稍后才拿到新源帧。
    /// 仅在这个交接窗口沿用选区，接收输入和写回仍需 same_version 的完整核验。
    pub fn keeps_selection(&self, next: &EditorGltfMeshSelection, current: &SourceGlbEdits, current_hash: Option<&str>) -> bool {
        let Self::Scene { object, source, edits, hash } = self else { return false; };
        let SceneObjectKey::Placement { mesh: Some(old), .. } = &object.key else { return false; };
        if old == next { return true; }
        let (Some(node), Some(from), Some(to)) = (old.node_index, old.mesh_index, next.mesh_index) else { return false; };
        // 无名网格也能沿已核验的本地写时复制记录迁移选区。过期名称不能借此恢复。
        if from == to || (!old.valid && !old.mesh_name.trim().is_empty()) { return false; }
        let mut expected = old.clone();
        expected.mesh_index = Some(to);
        if expected != *next { return false; }
        let before = edits.version(&source.path);
        let after = current.version(&source.path);
        after.is_some_and(|v| v.copied_mesh_from(before, Some(hash), node, from, to))
            || before.is_some_and(|v| v.copied_mesh_from(after, current_hash, node, to, from))
    }

    pub fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Asset { binding: a, viewport: va, .. }, Self::Asset { binding: b, viewport: vb, .. }) =>
                va == vb && a.asset_root == b.asset_root && a.path == b.path && a.tab == b.tab,
            (Self::Scene { object: a, source: sa, .. }, Self::Scene { object: b, source: sb, edits, hash }) =>
                a.scene_id == b.scene_id && sa.path == sb.path && (a.key == b.key
                    || matches!((&a.key, &b.key),
                        (SceneObjectKey::Placement { index: i, id, .. },
                         SceneObjectKey::Placement { index: j, id: next, mesh: Some(selection) })
                        if i == j && id == next && sa.same_confirmed_location(sb)
                            && self.keeps_selection(selection, edits, Some(hash)))),
            _ => false,
        }
    }

    pub fn same_version(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Asset { binding: left, document: a, viewport: va }, Self::Asset { binding: right, document: b, viewport: vb }) =>
                va == vb && left.same_model(right) && Arc::ptr_eq(a, b),
            // 画面与写回都按完整场景对象核对。只有场景修订号变化时也要更新输入目标，
            // 否则投影仍在准备旧版本，而输入一直等待新版本。
            (Self::Scene { .. }, Self::Scene { .. }) => self.scene_version() == other.scene_version(),
            _ => false,
        }
    }
}

/// 保留每个图元原始浮点坐标和索引，不能转换为场景半毫米作者网格。
#[derive(Clone)]
pub struct NativeSource {
    pub editing: Arc<feathrise_editor_animation_model::data::MeshEditingData>,
    pub node: usize,
    pub mesh: usize,
    pub world: Mat4,
    pub origin: NativeOrigin,
    pub primitives: Arc<Vec<Primitive>>,
    /// 每个原始角的静置显示位移；全零时不分配，与来源文档同票据退休。
    pub morph_offsets: Option<Arc<Vec<Option<Vec<Vec3>>>>>,
}

impl NativeSource {
    pub fn inspection_geometry(&self) -> SourceGeometry<'_> {
        SourceGeometry {
            primitives: &self.primitives,
            offsets: self.morph_offsets.as_deref().map(Vec::as_slice),
            bad_normals: &self.editing.bad_normals,
        }
    }

    pub fn from_boundary(record: &feathrise_scene_content::ScenePlacementRecord, cancel: &AtomicBool)
        -> Result<(Self, Arc<WorldMesh>), String> {
        let (parts, editing) = super::mesh_geometry::record_parts(record).ok_or("缺少边界面角")?;
        let world = Mat4::from_scale_rotation_translation(Vec3::from_array(record.scale),
            record.rotation(), Vec3::from_array(record.translation));
        Self::from_parts(NativeOrigin::Boundary(Arc::new(record.clone())), 0, world, (0, parts, vec![None], editing), cancel)
    }

    /// 不能只看焊接后的点数。限制本帧实际遍历的源顶点和三角面角，再决定是否走内置网格的小任务预算。
    pub fn small_motion(&self) -> bool {
        use super::jobs::IMMEDIATE_VERTICES;
        self.morph_offsets.is_none()
            && self.primitives.len() <= IMMEDIATE_VERTICES
            && self.primitives.iter().map(|(points, _)| points.len()).sum::<usize>() <= IMMEDIATE_VERTICES
            && self.primitives.iter().map(|(_, indices)| indices.len()).sum::<usize>() <= IMMEDIATE_VERTICES
    }

    /// 所有 GLB 文档都在后台读取同一份面角和几何。仅创建参数需要先在隔离副本中展开。
    pub fn from_document(document: &AnimationDocument, origin: NativeOrigin, node: usize, world: Mat4,
        cancel: &AtomicBool) -> Result<(Self, Arc<WorldMesh>), String> {
        let parts = document.inspect_editable_mesh(node, |structure|
            source_glbs::read_editable_geometry(structure, node, cancel))?;
        source_glbs::check_edit_cancel(cancel)?;
        Self::from_parts(origin, node, world, parts, cancel)
    }

    /// 场景临时表面和原生文件使用同一角映射与空间索引。
    pub fn from_parts(origin: NativeOrigin, node: usize, world: Mat4,
        (mesh, primitives, offsets, editing): (usize, Vec<Primitive>, Vec<Option<Vec<Vec3>>>,
            Arc<feathrise_editor_animation_model::data::MeshEditingData>), cancel: &AtomicBool) -> Result<(Self, Arc<WorldMesh>), String> {
        let morph_offsets = offsets.iter().any(Option::is_some).then(|| Arc::new(offsets));
        let offsets = morph_offsets.as_deref().map(Vec::as_slice);
        let mut editing = editing;
        let world_mesh = Arc::new(match native_edit_mesh_checked(&primitives, offsets, world, editing.clone(), cancel) {
            // 外部工具也可能只改了静置形态或将三角折成零面积。仅在读取时退回实际三角。
            Err(_) if !editing.faces.is_empty() => {
                source_glbs::check_edit_cancel(cancel)?;
                editing = Arc::new(feathrise_editor_animation_model::data::MeshEditingData {
                    faces: Vec::new(), stale: true, seams: editing.seams.clone(),
                    corner_classes: editing.corner_classes.clone(), bad_normals: editing.bad_normals.clone(),
                    modifiers: editing.modifiers, modifiers_stale: editing.modifiers_stale,
                });
                native_edit_mesh_checked(&primitives, offsets, world, editing.clone(), cancel)?
            }
            result => result?,
        });
        Ok((Self { node, mesh, world, origin, primitives: Arc::new(primitives), morph_offsets, editing }, world_mesh))
    }

    /// 手势预览沿用当前源角映射，线性变换同时作用于静置形态位移。
    pub fn preview_mesh(&self, change: Option<&NativeChange>, cancel: &AtomicBool) -> Result<WorldMesh, String> {
        let Some(NativeChange::Positions(edits)) = change else {
            return native_edit_mesh_checked(&self.primitives, self.morph_offsets.as_deref().map(Vec::as_slice), self.world, self.editing.clone(), cancel);
        };
        let primitives = edits.iter().map(|edit| (edit.positions.to_vec(), edit.expected_indices.to_vec())).collect::<Vec<_>>();
        let revised = if let Some(offsets) = &self.morph_offsets
            && edits.iter().any(|edit| edit.transform().changes_frames()) {
            let mut next = offsets.as_ref().clone();
            for (offsets, edit) in next.iter_mut().zip(edits.iter()) {
                if let Some(offsets) = offsets {
                    for (linear, vertices) in edit.transform().groups() {
                        for &index in vertices {
                            source_glbs::check_edit_cancel(cancel)?;
                            let offset = offsets.get_mut(index as usize).ok_or("形态顶点索引已变化")?;
                            *offset = linear * *offset;
                        }
                    }
                }
            }
            Some(next)
        } else { None };
        let offsets = revised.as_deref().or_else(|| self.morph_offsets.as_deref().map(Vec::as_slice));
        native_edit_mesh_checked(&primitives, offsets, self.world, self.editing.clone(), cancel)
    }

    pub fn position_change(&self, positions: Vec<Vec<Vec3>>, transforms: Vec<NativePositionTransform>) -> Result<NativeChange, String> {
        position_change(&self.primitives, positions, transforms)
    }

    pub fn topology_change(&self, output: Arc<Vec<NativePrimitiveTopology>>) -> Result<NativeChange, String> {
        topology_change(&self.primitives, Arc::unwrap_or_clone(output))
    }
}

pub fn position_change(primitives: &[Primitive], positions: Vec<Vec<Vec3>>, transforms: Vec<NativePositionTransform>)
    -> Result<NativeChange, String> {
    validate_positions(primitives, &positions, &transforms)?;
    Ok(NativeChange::Positions(primitives.iter().zip(positions).zip(transforms).enumerate().map(|(primitive, (((before, indices), after), transform))|
        SourcePrimitivePositionEdit { primitive, expected_positions: before.clone().into(),
            expected_indices: indices.clone().into(), positions: after.into(), local_linear: transform.local_linear,
            affected: transform.affected.into(), mirrored: transform.mirrored.into(), weighted: transform.weighted.into() }
    ).collect()))
}

pub fn topology_change(primitives: &[Primitive], output: Vec<NativePrimitiveTopology>) -> Result<NativeChange, String> {
    validate_topology(primitives, &output)?;
    Ok(NativeChange::Topology(primitives.iter().zip(output).enumerate().map(|(primitive, ((before, indices), result))|
        SourcePrimitiveTopologyEdit { primitive, expected_positions: before.clone().into(),
            faces: result.faces.into(), expected_indices: indices.clone().into(), vertices: result.vertices.into(),
            positions: result.positions.into(), indices: result.indices.into() }
    ).collect()))
}

pub fn apply_topology(structure: &mut GlbStructure, node: usize, mesh: usize, primitives: &[Primitive],
    output: Arc<Vec<NativePrimitiveTopology>>, cancel: &AtomicBool) -> Result<bool, String> {
    verify_scene_mesh_node_edit(structure, node)?;
    source_glbs::verify_native_mesh_partition(structure, node, cancel)?;
    let NativeChange::Topology(edits) = topology_change(primitives, Arc::unwrap_or_clone(output))? else { unreachable!() };
    source_glbs::check_edit_cancel(cancel)?;
    source_glbs::apply_topology(structure, node, mesh, &edits, cancel)
}

/// 数量核对必须在后台先于 zip；否则缺少末尾图元会被静默截断。
pub fn validate_positions(primitives: &[Primitive], positions: &[Vec<Vec3>], transforms: &[NativePositionTransform]) -> Result<(), String> {
    if primitives.len() != positions.len() || primitives.len() != transforms.len() {
        return Err("位置候选的图元或方向数量不匹配".into());
    }
    for (((before, _), after), transform) in primitives.iter().zip(positions).zip(transforms) {
        if before.len() != after.len() || transform.edit(0).groups().flat_map(|(_, ids)| ids).any(|&index| index as usize >= before.len()) {
            return Err("位置候选的顶点或变换来源不匹配".into());
        }
    }
    Ok(())
}

pub fn validate_topology(primitives: &[Primitive], output: &[NativePrimitiveTopology]) -> Result<(), String> {
    if primitives.len() != output.len() { return Err("拓扑候选的图元数量不匹配".into()); }
    for primitive in output {
        if primitive.vertices.len() != primitive.positions.len() || primitive.indices.len() % 3 != 0
            || primitive.indices.iter().any(|&index| index as usize >= primitive.positions.len())
        {
            return Err("拓扑候选的顶点来源或三角索引不匹配".into());
        }
    }
    Ok(())
}

impl crate::source_glbs::surface::SurfaceDraft {
    pub fn origin(&self) -> NativeOrigin {
        NativeOrigin::Scene { object: self.input.object.clone(), source: self.source.clone(),
            edits: self.input.edits().clone(), hash: self.hash.clone() }
    }
}

impl NativeSource {
    pub fn preview_source<'a>(&'a self, change: Option<&'a NativeChange>) -> PreviewSource<'a> {
        PreviewSource {
            geometry: self.inspection_geometry(),
            world: self.world,
            previous: match change { Some(NativeChange::Positions(edits)) => Some(edits), _ => None },
        }
    }
}
