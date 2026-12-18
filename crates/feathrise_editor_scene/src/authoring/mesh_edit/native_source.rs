//! 原生网格的数据适配：后台冻结完整草稿，确认时经现有 GLB 文件事务原子提交。

use super::{
    geometry::{WorldMesh, native_edit_mesh},
    operation_preview::{ElementTransform, NativePositionTransform, native_positions},
    selection::MeshSelection,
    topology_ops::NativePrimitiveTopology,
};
use crate::{
    authoring::{EditorAuthoringSession, source_glbs::{self, PreparedSceneMeshEdit, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit}},
    ui::{asset_preview::{AnimationEditorState, DocumentState, gltf_tree::TreeItemBinding, structure_edits},
        scene_context_menu::SceneObjectTarget},
    viewport::components::ViewportHost,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::{AnimationDocument, GlbStructure, PrimitivePositionEdit, PrimitiveTopologyEdit, verify_scene_document_mesh_node_edit_base, verify_scene_mesh_node_edit};
use std::{path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}};

type Primitive = (Vec<Vec3>, Vec<u32>);

/// 主场景建模和调权使用同一来源身份；只冻结作者数据，不声称画面或姿态已经就绪。
pub(crate) fn main_scene_source(session: &EditorAuthoringSession, index: usize)
    -> Option<(SceneObjectTarget, SourceGlbTarget, String)>
{
    let draft = session.draft.as_ref()?;
    let record = draft.placements.placements.get(index)?;
    if record.asset_path != draft.placements_path() { return None; }
    let object = SceneObjectTarget {
        scene_id: draft.scene_id.clone(), revision: session.revision,
        key: crate::ui::scene_context_menu::SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None },
        name: record.editor.name.clone(), hidden: record.editor.hidden, locked: record.editor.locked, copyable: false,
    };
    let source = crate::ui::scene_source_glb::resolve_source_target(&object, draft, false).ok()?;
    let hash = direct_scene_content_hash(&draft.source_glb_edits, &source.path)?;
    Some((object, source, hash))
}

/// 来源摘要沿用打开时冻结的外链票据；当前草稿优先。
pub(super) fn direct_scene_content_hash(edits: &SourceGlbEdits, path: &str) -> Option<String> {
    edits.version(path).map(|version| version.content_hash.clone())
        .or_else(|| edits.scene_content_hash(path))
}

/// 只在用户请求进入时冻结实例和源版本，供后台画面准备认领，不代表已开启编辑。
#[derive(Clone)]
pub(crate) struct SceneNativeEntry {
    pub object: SceneObjectTarget,
    pub source: SourceGlbTarget,
    pub edits: SourceGlbEdits,
    pub hash: String,
    pub root: Entity,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
}

/// 一次已采用手势的临时显示身份；编码仅供同一后台显示管线调用，不写作者历史。
pub(crate) struct NativeSurfaceCandidate {
    pub document: Arc<AnimationDocument>,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
    pub ticket: u64,
    edit: NativeSurfaceEdit,
}

enum NativeSurfaceEdit {
    Positions(Arc<NativeSource>, Arc<Vec<Vec<Vec3>>>, Arc<Vec<NativePositionTransform>>),
    Topology(Arc<NativeSource>, Arc<Vec<NativePrimitiveTopology>>),
    Convert(Arc<NativeSource>, Arc<Vec<NativePrimitiveTopology>>),
    Author { before: feathrise_scene_content::ScenePlacementRecord, after: feathrise_scene_content::ScenePlacementRecord },
}

impl NativeSurfaceCandidate {
    /// 在后台复用最终提交的同一批量事务，空变化不生成临时文件。
    pub fn encode(&self, cancel: &AtomicBool) -> Result<Option<Vec<u8>>, String> {
        if cancel.load(Ordering::Acquire) { return Err("网格候选已取消".into()); }
        let candidate = match &self.edit {
            NativeSurfaceEdit::Positions(source, positions, transforms) =>
                self.document.edit_mesh_structure_if_changed(self.node, |structure| apply_positions_cancellable(
                    structure, self.node, source.mesh, &source.primitives, positions, transforms, cancel))?,
            NativeSurfaceEdit::Topology(source, topology) =>
                self.document.edit_mesh_structure_if_changed(self.node, |structure| apply_topology(
                    structure, self.node, source.mesh, &source.primitives, topology))?,
            NativeSurfaceEdit::Convert(source, topology) =>
                self.document.edit_surface_if_changed(self.node, |structure| apply_topology(
                    structure, self.node, source.mesh, &source.primitives, topology))?,
            NativeSurfaceEdit::Author { before, after } => self.document.edit_author_mesh_if_changed(
                self.node, &before.id, &before.asset_target, &after.asset_target)?,
        };
        if cancel.load(Ordering::Acquire) { return Err("网格候选已取消".into()); }
        // 手势画面只使用临时自包含副本，确认仍由原文档事务保留外链 URI。
        let encoded = candidate.map(|document| document.encode_self_contained_preview()).transpose()?;
        if cancel.load(Ordering::Acquire) { return Err("网格候选已取消".into()); }
        Ok(encoded)
    }
}

pub(super) fn surface_candidate(target: &super::types::NativeTarget, movement: &super::types::ElementMove) -> Option<NativeSurfaceCandidate> {
    let NativeOrigin::Asset { document, .. } = &target.origin else { return None; };
    let edit = match (&movement.before, &movement.preview) {
        (super::types::MeshDraft::Native { .. }, super::types::MeshDraft::Native { source, positions, transforms, topology, .. }) => {
            if !source.origin.same_version(&target.origin) || source.node != target.node || source.world != target.world { return None; }
            if let Some(topology) = topology { NativeSurfaceEdit::Topology(source.clone(), topology.clone()) }
            else { NativeSurfaceEdit::Positions(source.clone(), positions.as_ref()?.clone(), transforms.as_ref()?.clone()) }
        }
        (super::types::MeshDraft::Scene(before), super::types::MeshDraft::Native { source, topology: Some(output), .. })
            if target.author.as_ref() == Some(before) && source.origin.same_version(&target.origin)
                && source.node == target.node && source.world == target.world =>
            NativeSurfaceEdit::Convert(source.clone(), output.clone()),
        (super::types::MeshDraft::Scene(before), super::types::MeshDraft::Scene(after)) if target.author.as_ref() == Some(before) =>
            NativeSurfaceEdit::Author { before: before.clone(), after: after.clone() },
        _ => return None,
    };
    Some(NativeSurfaceCandidate { document: document.clone(), node: target.node, entity: target.entity,
        world: target.world, ticket: movement.surface_ticket, edit })
}

/// 场景实例的临时候选仍使用源草稿事务；root 和票据只认领本次手势，不代表已保存版本。
#[derive(Clone)]
pub(crate) struct SceneNativeSurfaceCandidate {
    pub object: SceneObjectTarget,
    pub source: SourceGlbTarget,
    pub edits: SourceGlbEdits,
    pub hash: String,
    pub root: Entity,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
    pub ticket: u64,
    mesh: usize,
    edit: SceneSurfaceEdit,
}

#[derive(Clone)]
enum SceneSurfaceEdit {
    Positions(Arc<[SourcePrimitivePositionEdit]>),
    Topology(Arc<[SourcePrimitiveTopologyEdit]>),
}

/// 显示副本可以内嵌外链；正式草稿保留原始 URI 并随候选共同交接。
pub(crate) struct EncodedSceneSurface {
    pub bytes: Arc<Vec<u8>>,
    pub edit: PreparedSceneMeshEdit,
}

impl SceneNativeSurfaceCandidate {
    /// 手势和基础画面使用同一来源身份，避免确认时只按节点或票据匹配。
    pub(crate) fn entry(&self) -> SceneNativeEntry {
        SceneNativeEntry { object: self.object.clone(), source: self.source.clone(), edits: self.edits.clone(),
            hash: self.hash.clone(), root: self.root, node: self.node, entity: self.entity, world: self.world }
    }

    /// 在后台生成唯一候选；确认时复核并采用这份相同的草稿和历史。
    #[cfg(test)]
    pub(crate) async fn encode(&self, root: &Path) -> Result<Option<EncodedSceneSurface>, String> {
        self.encode_inner(root, None).await
    }

    /// 共用候选退休时向源事务和预览编码传播真实取消令牌。
    pub(crate) async fn encode_cancellable(&self, root: &Path, cancel: Arc<AtomicBool>)
        -> Result<Option<EncodedSceneSurface>, String> {
        self.encode_inner(root, Some(cancel)).await
    }

    async fn encode_inner(&self, root: &Path, cancel: Option<Arc<AtomicBool>>) -> Result<Option<EncodedSceneSurface>, String> {
        check_candidate_cancel(cancel.as_deref())?;
        let operation = match &self.edit {
            SceneSurfaceEdit::Positions(edits) => SourceGlbOperation::MeshPositions {
                expected_hash: self.hash.clone(), expected_mesh: self.mesh, edits: edits.clone(),
            },
            SceneSurfaceEdit::Topology(edits) => SourceGlbOperation::MeshTopology {
                expected_hash: self.hash.clone(), expected_mesh: self.mesh, edits: edits.clone(),
            },
        };
        let result = match cancel.as_ref() {
            Some(cancel) => source_glbs::edit_async_cancellable(root, &self.edits, self.source.clone(), operation, cancel.clone()).await?,
            None => source_glbs::edit_async(root, &self.edits, self.source.clone(), operation).await?,
        };
        check_candidate_cancel(cancel.as_deref())?;
        let Some((candidate, bytes)) = result else {
            return Ok(None);
        };
        let version = candidate.version(&self.source.path).cloned().ok_or("场景 GLB 候选未产生对应来源版本")?;
        let edit = PreparedSceneMeshEdit { before: self.edits.clone(), after: candidate, source: self.source.clone(), bytes };
        bevy::tasks::AsyncComputeTaskPool::get().spawn(async move {
            check_candidate_cancel(cancel.as_deref())?;
            let bytes = version.preview_bytes()?;
            check_candidate_cancel(cancel.as_deref())?;
            Ok(Some(EncodedSceneSurface { bytes, edit }))
        }).await
    }
}

fn check_candidate_cancel(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) { Err("网格候选已取消".into()) }
    else { Ok(()) }
}

pub(super) fn scene_surface_candidate(target: &super::types::NativeTarget, movement: &super::types::ElementMove) -> Option<SceneNativeSurfaceCandidate> {
    let super::types::MeshDraft::Native { source, scene_edits, scene_topology_edits, .. } = &movement.preview else { return None; };
    let NativeOrigin::Scene { object, source: target_source, edits, hash } = &target.origin else { return None; };
    if !source.origin.same_version(&target.origin) || source.node != target.node || source.world != target.world {
        return None;
    }
    let edit = if let Some(topology) = scene_topology_edits { SceneSurfaceEdit::Topology(topology.clone()) }
        else { SceneSurfaceEdit::Positions(scene_edits.as_ref()?.clone()) };
    Some(SceneNativeSurfaceCandidate { object: object.clone(), source: target_source.clone(), edits: edits.clone(),
        hash: hash.clone(), root: target.root, node: target.node, entity: target.entity, world: target.world,
        ticket: movement.surface_ticket, mesh: source.mesh, edit })
}

/// 同一模型文档可在场景原位或文件标签编辑。冻结视口归属，切换文档时不跨画布绘制旧选区。
#[derive(Clone)]
pub(super) enum NativeOrigin {
    Asset { binding: TreeItemBinding, document: Arc<AnimationDocument>, viewport: ViewportHost },
    Scene { object: SceneObjectTarget, source: SourceGlbTarget, edits: SourceGlbEdits, hash: String },
}

impl NativeOrigin {
    pub(super) fn file_path(&self) -> std::path::PathBuf {
        match self {
            Self::Asset { binding, .. } => binding.asset_root.join(&binding.path),
            Self::Scene { source, .. } => feathrise_editor_core::workspace_asset_root().join(&source.path),
        }
    }

    pub fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Asset { binding: a, viewport: va, .. }, Self::Asset { binding: b, viewport: vb, .. }) =>
                va == vb && a.asset_root == b.asset_root && a.path == b.path && a.tab == b.tab,
            (Self::Scene { object: a, source: sa, .. }, Self::Scene { object: b, source: sb, .. }) =>
                a.scene_id == b.scene_id && a.key == b.key && sa.path == sb.path,
            _ => false,
        }
    }

    pub fn same_version(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Asset { document: a, .. }, Self::Asset { document: b, .. }) =>
                self.same_target(other) && Arc::ptr_eq(a, b),
            // 画面与写回都按完整场景对象核对。只有场景修订号变化时也要更新输入目标，
            // 否则投影仍在准备旧版本，而输入一直等待新版本。
            (Self::Scene { object: oa, source: sa, edits: a, hash: ah },
                Self::Scene { object: ob, source: sb, edits: b, hash: bh }) =>
                oa == ob && sa.same_address(sb) && ah == bh && a.verify_current(b).is_ok(),
            _ => false,
        }
    }
}

/// 保留每个图元原始浮点坐标和索引，不能转换为场景半毫米作者网格。
#[derive(Clone)]
pub(super) struct NativeSource {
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
    /// 不能只看焊接后的点数。限制本帧实际遍历的源顶点和三角面角，再决定是否走内置网格的小任务预算。
    pub(super) fn small_scene_motion(&self) -> bool {
        use super::jobs::IMMEDIATE_VERTICES;
        matches!(self.origin, NativeOrigin::Scene { .. }) && self.morph_offsets.is_none()
            && self.primitives.len() <= IMMEDIATE_VERTICES
            && self.primitives.iter().map(|(points, _)| points.len()).sum::<usize>() <= IMMEDIATE_VERTICES
            && self.primitives.iter().map(|(_, indices)| indices.len()).sum::<usize>() <= IMMEDIATE_VERTICES
    }

    /// 只在网格后台任务执行，避免完整草稿编码、解码和空间索引进入帧关键路径。
    pub async fn load(origin: NativeOrigin, node: usize, world: Mat4, cancel: Arc<AtomicBool>)
        -> Result<(Self, Arc<WorldMesh>), String> {
        let parts = match &origin {
            NativeOrigin::Asset { document, .. } => {
                verify_scene_document_mesh_node_edit_base(document, node)?;
                document.inspect_structure(|structure| {
                verify_scene_mesh_node_edit(structure, node)?;
                source_glbs::read_editable_geometry(structure, node, &cancel)
                })?
            },
            NativeOrigin::Scene { source, edits, hash, .. } => {
                let (mesh, primitives, offsets, editing, actual_hash) = source_glbs::read_mesh_async(
                    &feathrise_editor_core::workspace_asset_root(), source, edits, cancel.clone()).await?;
                if actual_hash != *hash { return Err("源 GLB 在读取网格时发生变化".into()); }
                (mesh, primitives, offsets, editing)
            }
        };
        if cancel.load(Ordering::Acquire) { return Err("网格读取已取消".into()); }
        Self::from_parts(origin, node, world, parts)
    }

    /// 场景临时表面和原生文件使用同一角映射与空间索引。
    pub fn from_parts(origin: NativeOrigin, node: usize, world: Mat4,
        (mesh, primitives, offsets, editing): (usize, Vec<Primitive>, Vec<Option<Vec<Vec3>>>,
            Arc<feathrise_editor_animation_model::data::MeshEditingData>)) -> Result<(Self, Arc<WorldMesh>), String> {
        let morph_offsets = offsets.iter().any(Option::is_some).then(|| Arc::new(offsets));
        let offsets = morph_offsets.as_deref().map(Vec::as_slice);
        let mut editing = editing;
        let world_mesh = Arc::new(match native_edit_mesh(&primitives, offsets, world, editing.clone()) {
            // 外部工具也可能只改了静置形态或将三角折成零面积。仅在读取时退回实际三角。
            Err(_) if !editing.faces.is_empty() => {
                editing = Arc::new(feathrise_editor_animation_model::data::MeshEditingData {
                    faces: Vec::new(), stale: true, seams: editing.seams.clone(),
                    corner_classes: editing.corner_classes.clone(), bad_normals: editing.bad_normals.clone(),
                    modifiers: editing.modifiers, modifiers_stale: editing.modifiers_stale,
                });
                native_edit_mesh(&primitives, offsets, world, editing.clone())?
            }
            result => result?,
        });
        Ok((Self { node, mesh, world, origin, primitives: Arc::new(primitives), morph_offsets, editing }, world_mesh))
    }

    /// 手势预览沿用当前源角映射，线性变换同时作用于静置形态位移。
    pub fn preview_mesh(&self, positions: Option<&[Vec<Vec3>]>, transforms: Option<&[NativePositionTransform]>)
        -> Result<WorldMesh, String> {
        let Some(positions) = positions else {
            return native_edit_mesh(&self.primitives, self.morph_offsets.as_deref().map(Vec::as_slice), self.world, self.editing.clone());
        };
        let transforms = transforms.ok_or("原生候选缺少形态变换")?;
        if positions.len() != self.primitives.len() || transforms.len() != self.primitives.len() {
            return Err("原生候选图元数量已变化".into());
        }
        let primitives = self.primitives.iter().zip(positions).map(|((_, indices), positions)|
            (positions.clone(), indices.clone())).collect::<Vec<_>>();
        let revised = if let Some(offsets) = &self.morph_offsets
            && transforms.iter().enumerate().any(|(p, transform)| transform.edit(p).changes_frames()) {
            let mut next = offsets.as_ref().clone();
            for (p, (offsets, transform)) in next.iter_mut().zip(transforms).enumerate() {
                if let Some(offsets) = offsets {
                    for (linear, vertices) in transform.edit(p).groups() {
                        for &index in vertices {
                            let offset = offsets.get_mut(index as usize).ok_or("形态顶点索引已变化")?;
                            *offset = linear * *offset;
                        }
                    }
                }
            }
            Some(next)
        } else { None };
        let offsets = revised.as_deref().or_else(|| self.morph_offsets.as_deref().map(Vec::as_slice));
        native_edit_mesh(&primitives, offsets, self.world, self.editing.clone())
    }

    /// 场景事务的原图元与新位置在候选任务中冻结，确认时只传递 Arc。
    pub fn scene_edits(&self, positions: &[Vec<Vec3>], transforms: &[NativePositionTransform]) -> Result<Option<Arc<[SourcePrimitivePositionEdit]>>, String> {
        validate_positions(&self.primitives, positions, transforms)?;
        if !matches!(self.origin, NativeOrigin::Scene { .. }) { return Ok(None); }
        Ok(Some(self.primitives.iter().zip(positions).zip(transforms).enumerate().map(|(primitive, (((before, indices), after), transform))|
            SourcePrimitivePositionEdit { primitive, expected_positions: before.clone().into(),
                expected_indices: indices.clone().into(), positions: after.clone().into(),
                local_linear: transform.local_linear, affected: transform.affected.clone().into(),
                mirrored: transform.mirrored.clone().into(), weighted: transform.weighted.clone().into() }
        ).collect::<Vec<_>>().into()))
    }

    pub fn scene_topology_edits(&self, output: &[NativePrimitiveTopology]) -> Result<Option<Arc<[SourcePrimitiveTopologyEdit]>>, String> {
        validate_topology(&self.primitives, output)?;
        if !matches!(self.origin, NativeOrigin::Scene { .. }) { return Ok(None); }
        Ok(Some(self.primitives.iter().zip(output).enumerate().map(|(primitive, ((before, indices), result))|
            SourcePrimitiveTopologyEdit { primitive, expected_positions: before.clone().into(),
                faces: result.faces.clone().into(),
                expected_indices: indices.clone().into(), vertices: result.vertices.clone().into(),
                positions: result.positions.clone().into(), indices: result.indices.clone().into() }
        ).collect::<Vec<_>>().into()))
    }

    /// 候选从冻结的原始数据重算，拖动不会累计浮点舍入，也不修改作者草稿。
    pub fn transform(
        &self,
        mesh: &WorldMesh,
        selected: &MeshSelection,
        transform: ElementTransform,
        weights: &[f32],
    ) -> Result<(Vec<Vec<Vec3>>, Vec<NativePositionTransform>), String> {
        native_positions(&self.primitives, mesh, selected, self.world, transform, weights)
    }

    /// 所有图元在一个文件任务内复核节点、mesh、坐标和索引，再以一笔历史同时写入。
    pub fn commit(
        &self,
        positions: Arc<Vec<Vec<Vec3>>>,
        transforms: Arc<Vec<NativePositionTransform>>,
        animation: &mut AnimationEditorState,
        session: &EditorAuthoringSession,
        documents: &DocumentState,
        target: feathrise_editor_animation_model::resources::MeshGeometryTarget,
        project: &feathrise_editor_animation_model::host::AnimationProjectIdentity,
    ) -> Result<bool, String> {
        let NativeOrigin::Asset { binding, document, .. } = &self.origin else { return Err("请重新选中源 GLB 网格".into()); };
        let source = binding.asset_root.join(&binding.path);
        if animation.sessions.get(&source).is_none_or(|session|
            session.source_changed || !Arc::ptr_eq(&session.document, document)) {
            return Err("GLB 草稿已变化，请重新进入网格编辑".into());
        }
        let (node, mesh, primitives) = (self.node, self.mesh, Arc::clone(&self.primitives));
        structure_edits::queue_from_if_changed(animation, binding, session, documents, document, Some((node, target, project.clone())), move |structure| {
            apply_positions(structure, node, mesh, &primitives, &positions, &transforms)
        })?;
        Ok(true)
    }

    pub fn commit_topology(
        &self,
        output: Arc<Vec<NativePrimitiveTopology>>,
        animation: &mut AnimationEditorState,
        session: &EditorAuthoringSession,
        documents: &DocumentState,
        target: feathrise_editor_animation_model::resources::MeshGeometryTarget,
        project: &feathrise_editor_animation_model::host::AnimationProjectIdentity,
    ) -> Result<bool, String> {
        let NativeOrigin::Asset { binding, document, .. } = &self.origin else { return Err("请重新选中源 GLB 网格".into()); };
        let (node, mesh, primitives) = (self.node, self.mesh, Arc::clone(&self.primitives));
        structure_edits::queue_from_if_changed(animation, binding, session, documents, document, Some((node, target, project.clone())), move |structure| {
            apply_topology(structure, node, mesh, &primitives, &output)
        })?;
        Ok(true)
    }
}

fn apply_positions(structure: &mut GlbStructure, node: usize, mesh: usize, primitives: &[Primitive],
    positions: &[Vec<Vec3>], transforms: &[NativePositionTransform]) -> Result<bool, String> {
    apply_positions_cancellable(structure, node, mesh, primitives, positions, transforms, &AtomicBool::new(false))
}

fn apply_positions_cancellable(structure: &mut GlbStructure, node: usize, mesh: usize, primitives: &[Primitive],
    positions: &[Vec<Vec3>], transforms: &[NativePositionTransform], cancel: &AtomicBool) -> Result<bool, String> {
    verify_scene_mesh_node_edit(structure, node)?;
    source_glbs::verify_native_mesh_partition(structure, node, cancel)?;
    validate_positions(primitives, positions, transforms)?;
    let edits: Vec<_> = primitives.iter().zip(positions).enumerate()
        .map(|(primitive, ((expected_positions, expected_indices), positions))| PrimitivePositionEdit {
            primitive, expected_positions, expected_indices, positions,
        }).collect();
    let transforms = transforms.iter().enumerate().map(|(p, transform)| transform.edit(p)).collect::<Vec<_>>();
    structure.replace_mesh_positions_transformed_cancellable(node, mesh, &edits, &transforms, cancel)
}

pub(super) fn apply_topology(structure: &mut GlbStructure, node: usize, mesh: usize, primitives: &[Primitive],
    output: &[NativePrimitiveTopology]) -> Result<bool, String> {
    verify_scene_mesh_node_edit(structure, node)?;
    source_glbs::verify_native_mesh_partition(structure, node, &AtomicBool::new(false))?;
    validate_topology(primitives, output)?;
    let edits = primitives.iter().zip(output).enumerate().map(|(primitive, ((before, indices), result))|
        PrimitiveTopologyEdit { primitive, expected_positions: before, expected_indices: indices,
            vertices: &result.vertices, positions: &result.positions, indices: &result.indices }
    ).collect::<Vec<_>>();
    structure.replace_editable_topology(node, mesh, &edits, output.iter().flat_map(|part| &part.faces))
}

/// 数量核对必须在后台先于 zip；否则缺少末尾图元会被静默截断。
fn validate_positions(primitives: &[Primitive], positions: &[Vec<Vec3>], transforms: &[NativePositionTransform]) -> Result<(), String> {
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

fn validate_topology(primitives: &[Primitive], output: &[NativePrimitiveTopology]) -> Result<(), String> {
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

#[cfg(test)]
use super::geometry::native_world_mesh_morphed;
#[cfg(test)]
#[path = "partitioned_modeling_tests.rs"]
mod partitioned_modeling_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_animation_model::data::VertexSource;

    #[test]
    fn join_triangles_on_skinned_glb_records_and_replays_a_metadata_only_edit() {
        use super::super::topology_ops::join_triangles::JoinPlan;
        use feathrise_editor_animation_model::{data::tests::skin_partition_fixture, resources::Edit};

        let bytes = skin_partition_fixture::original();
        let document = AnimationDocument::from_glb_bytes(Path::new("quad.glb"), bytes.clone()).unwrap();
        let source = GlbStructure::from_bytes(&bytes).unwrap();
        let cancel = AtomicBool::new(false);
        let (mesh, primitives, _) = source_glbs::read_native_mesh_geometry(&source, 0, &cancel).unwrap();
        let read = |glb: &GlbStructure| {
            let data = glb.mesh_editing_data(mesh, &primitives, &cancel).unwrap();
            native_edit_mesh(&primitives, None, Mat4::IDENTITY, Arc::new(data)).unwrap()
        };
        let world = read(&source);
        assert_eq!(world.faces().len(), 2);
        let joined = JoinPlan::build(&world, &MeshSelection::all(2), 15, &cancel).unwrap()
            .native(&world, &primitives).unwrap();
        let change = |next: &mut GlbStructure| apply_topology(next, 0, mesh, &primitives, &joined.primitives);
        let mut after = document.edit_mesh_structure_if_changed(0, change).unwrap().expect("面分组改变必须写入历史");
        let saved = after.encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&bytes, &saved, 0).unwrap();
        assert_eq!(gltf::binary::Glb::from_slice(&bytes).unwrap().bin, gltf::binary::Glb::from_slice(&saved).unwrap().bin);
        assert_eq!(read(&GlbStructure::from_bytes(&saved).unwrap()).faces().len(), 1);
        assert!(after.edit_mesh_structure_if_changed(0, change).unwrap().is_none());
        let history = Edit::MeshGeometry { node: 0, before: Arc::new(document), after: Arc::new(after.clone()) };
        for (forward, count) in [(false, 2), (true, 1)] {
            history.apply(&mut after, forward).unwrap();
            assert_eq!(read(&GlbStructure::from_bytes(&after.encode().unwrap()).unwrap()).faces().len(), count);
        }
    }

    #[test]
    fn scene_gesture_embeds_the_frozen_external_geometry_and_image() {
        use crate::{authoring::source_glbs::SourceNodeAddress,
            ui::{asset_preview::surface_projection::candidate_asset, scene_context_menu::SceneObjectKey}};

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                    let _ = std::fs::remove_dir_all(&self.0); // 只清理本测试创建的独立目录。
                }
            }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!("feathrise-scene-gesture-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let fixture = Fixture(directory);
        let geometry: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .into_iter().flat_map(f32::to_le_bytes).collect();
        let image = b"\x89PNG\r\n\x1a\noriginal texture";
        std::fs::write(fixture.0.join("geometry.bin"), &geometry).unwrap();
        std::fs::write(fixture.0.join("texture.png"), image).unwrap();
        let value = serde_json::json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "Mesh", "mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}],
            "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
            "textures": [{"source": 0}], "images": [{"uri": "texture.png"}],
            "buffers": [{"uri": "geometry.bin", "byteLength": geometry.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": geometry.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3,
                "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}]
        });
        let mut json = serde_json::to_vec(&value).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut original = b"glTF".to_vec();
        original.extend(2_u32.to_le_bytes());
        original.extend((20 + json.len() as u32).to_le_bytes());
        original.extend((json.len() as u32).to_le_bytes());
        original.extend(b"JSON");
        original.extend(json);
        std::fs::write(fixture.0.join("model.glb"), &original).unwrap();

        let source = SourceGlbTarget { path: "model.glb".into(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 0, path: vec!["Mesh".into()].into(), mesh: Some(0) }) };
        let draft = SourceGlbEdits::default();
        let (mesh, primitives, hash) = source_glbs::read_mesh(&fixture.0, &source, &draft).unwrap();
        let (positions, indices) = &primitives[0];
        let mut moved = positions.clone();
        moved[0] += Vec3::Z;
        let entity = Entity::from_raw_u32(1).unwrap();
        let candidate = SceneNativeSurfaceCandidate {
            object: SceneObjectTarget { scene_id: feathrise_scene_content::SceneId::parse("MAP-gesture").unwrap(),
                revision: 1, key: SceneObjectKey::Placement { index: 0, id: "mesh".into(), mesh: None },
                name: "网格".into(), hidden: false, locked: false, copyable: true },
            source, edits: draft, hash, root: entity, node: 0, entity, world: Mat4::IDENTITY,
            ticket: 1, mesh, edit: SceneSurfaceEdit::Positions(vec![SourcePrimitivePositionEdit {
                primitive: 0, expected_positions: positions.clone().into(), expected_indices: indices.clone().into(),
                positions: moved.clone().into(), local_linear: Mat3::IDENTITY, affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default(),
            }].into()),
        };
        let cancelled = Arc::new(AtomicBool::new(true));
        let error = match bevy::tasks::block_on(candidate.encode_cancellable(&fixture.0, cancelled)) {
            Err(error) => error,
            Ok(_) => panic!("已取消候选不能生成场景草稿"),
        };
        assert!(error.contains("取消"));
        assert_eq!(std::fs::read(fixture.0.join("model.glb")).unwrap(), original);
        let encoded = bevy::tasks::block_on(candidate.encode_cancellable(&fixture.0,
            Arc::new(AtomicBool::new(false)))).unwrap().unwrap();
        let prepared = candidate_asset::prepare(encoded.bytes.as_ref().clone(), 0, false).unwrap();
        let glb = GlbStructure::from_bytes(&prepared.bytes).unwrap();
        assert_eq!(glb.primitive_geometry(0, 0).unwrap().0, moved);
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&prepared.bytes).unwrap();
        assert!(gltf.images().all(|image| matches!(image.source(),
            bevy::gltf::gltf::image::Source::Uri { uri: "data:image/png;base64,iVBORw0KGgpvcmlnaW5hbCB0ZXh0dXJl", .. })));
        assert_eq!(std::fs::read(fixture.0.join("model.glb")).unwrap(), original);
        assert_eq!(std::fs::read(fixture.0.join("texture.png")).unwrap(), image);
        let (committed, _) = source_glbs::edit(&fixture.0, &candidate.edits, candidate.source.clone(),
            SourceGlbOperation::PreparedMesh(encoded.edit.clone())).unwrap().unwrap();
        assert!(committed.verify_current(&encoded.edit.after).is_ok(),
            "正式事务必须采用显示候选已经生成的同一作者版本");

        // 同一场景草稿先冻结外链后，磁盘改写不能混入下一次手势候选。
        let (_, _, external) = source_glbs::freeze_source(&fixture.0, &candidate.edits, "model.glb").unwrap();
        let file_hash = feathrise_scene_content::authoring_io::bytes_hash(&original);
        let mut frozen = candidate.clone();
        frozen.edits = SourceGlbEdits::for_scene("model.glb".into(), file_hash, external);
        std::fs::write(fixture.0.join("texture.png"), b"changed texture").unwrap();
        assert!(bevy::tasks::block_on(frozen.encode(&fixture.0)).is_err());
    }

    #[test]
    fn candidate_validation_rejects_truncated_or_mismatched_primitives() {
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
        ];
        let positions = primitives.iter().map(|(points, _)| points.clone()).collect::<Vec<_>>();
        let transforms = (0..2).map(|_| NativePositionTransform {
            local_linear: Mat3::IDENTITY, affected: vec![0, 1], mirrored: Vec::new(), weighted: Vec::new(),
        }).collect::<Vec<_>>();
        assert!(validate_positions(&primitives, &positions, &transforms).is_ok());
        assert!(validate_positions(&primitives, &positions[..1], &transforms).is_err());
        assert!(validate_positions(&primitives, &positions, &transforms[..1]).is_err());
        let mut bad_transform = transforms.clone();
        bad_transform[1].affected.push(3);
        assert!(validate_positions(&primitives, &positions, &bad_transform).is_err());

        let topology = primitives.iter().map(|(points, indices)| NativePrimitiveTopology {
            faces: vec![],
            vertices: (0..points.len()).map(VertexSource::Original).collect(),
            positions: points.clone(), indices: indices.clone(),
        }).collect::<Vec<_>>();
        assert!(validate_topology(&primitives, &topology).is_ok());
        assert!(validate_topology(&primitives, &topology[..1]).is_err());
        let mut bad_topology = topology.clone();
        bad_topology[1].indices[2] = 3;
        assert!(validate_topology(&primitives, &bad_topology).is_err());
    }
}
