//! 原生网格的数据适配：后台冻结完整草稿，确认时采用已显示的内存版本。

use super::{
    geometry::{WorldMesh, native_edit_mesh},
    operation_preview::{ElementTransform, NativePositionTransform, native_positions},
    selection::MeshSelection,
    topology_ops::NativePrimitiveTopology,
    types::{MeshDraft, NativeChange},
};
use crate::{
    authoring::{EditorAuthoringSession, source_glbs::{self, PreparedSceneMeshEdit, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit}},
    ui::{asset_preview::gltf_tree::TreeItemBinding, gltf_browser::EditorGltfMeshSelection,
        scene_context_menu::{SceneObjectKey, SceneObjectTarget}},
    viewport::components::ViewportHost,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::{AnimationDocument, GlbStructure, verify_scene_document_mesh_node_edit_base, verify_scene_mesh_node_edit};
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

/// 一次已采用手势的临时显示身份；正式草稿在后台计算一次，显示成功后才能进入历史。
pub(crate) struct NativeSurfaceCandidate {
    pub document: Arc<AnimationDocument>,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
    pub ticket: u64,
    mesh: usize,
    change: NativeChange,
    convert_recipe: bool,
}



impl NativeSurfaceCandidate {
    /// 文档继续引用冻结的外链和二进制块，画面与确认共用这一个版本。
    pub fn prepare(&self, cancel: &AtomicBool) -> Result<Option<Arc<AnimationDocument>>, String> {
        self.change.edit_document(&self.document, self.node, self.mesh, self.convert_recipe, cancel)
    }
}

pub(super) fn placement_candidate(document: Arc<AnimationDocument>, root: Entity, movement: &super::types::ElementMove)
    -> Option<NativeSurfaceCandidate> {
    let source = &movement.preview.source;
    Some(NativeSurfaceCandidate { document, node: source.node, entity: root, world: source.world,
        ticket: movement.surface_ticket, mesh: source.mesh, change: movement.preview.change.clone()?, convert_recipe: true })
}

fn native_change<'a>(target: &super::types::NativeTarget, movement: &'a super::types::ElementMove)
    -> Option<(usize, &'a NativeChange)> {
    let MeshDraft { source, change: Some(change), .. } = &movement.preview else { return None; };
    (source.origin.same_version(&target.origin) && source.node == target.node && source.world == target.world)
        .then_some((source.mesh, change))
}

pub(super) fn surface_candidate(target: &super::types::NativeTarget, movement: &super::types::ElementMove) -> Option<NativeSurfaceCandidate> {
    let NativeOrigin::Asset { document, .. } = &target.origin else { return None; };
    let (mesh, change) = native_change(target, movement)?;
    Some(NativeSurfaceCandidate { document: document.clone(), node: target.node, entity: target.entity,
        world: target.world, ticket: movement.surface_ticket, mesh, change: change.clone(), convert_recipe: target.convert_recipe })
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
    edit: NativeChange,
}

impl SceneNativeSurfaceCandidate {
    /// 手势和基础画面使用同一来源身份，避免确认时只按节点或票据匹配。
    pub(crate) fn entry(&self) -> SceneNativeEntry {
        SceneNativeEntry { object: self.object.clone(), source: self.source.clone(), edits: self.edits.clone(),
            hash: self.hash.clone(), root: self.root, node: self.node, entity: self.entity, world: self.world }
    }

    /// 在后台生成唯一候选；确认时复核并采用这份相同的草稿和历史。
    pub(crate) async fn prepare(&self, root: &Path, cancel: Arc<AtomicBool>)
        -> Result<Option<PreparedSceneMeshEdit>, String> {
        check_candidate_cancel(Some(&cancel))?;
        let operation = match &self.edit {
            NativeChange::Positions(edits) => SourceGlbOperation::MeshPositions {
                expected_hash: self.hash.clone(), expected_mesh: self.mesh, edits: edits.clone(),
            },
            NativeChange::Topology(edits) => SourceGlbOperation::MeshTopology {
                expected_hash: self.hash.clone(), expected_mesh: self.mesh, edits: edits.clone(),
            },
        };
        let result = source_glbs::edit_async_cancellable(root, &self.edits, self.source.clone(), operation, cancel.clone()).await?;
        check_candidate_cancel(Some(&cancel))?;
        Ok(result.map(|(after, bytes)| PreparedSceneMeshEdit {
            before: self.edits.clone(), after, source: self.source.clone(), bytes,
        }))
    }
}

fn check_candidate_cancel(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) { Err("网格候选已取消".into()) }
    else { Ok(()) }
}

pub(super) fn scene_surface_candidate(target: &super::types::NativeTarget, movement: &super::types::ElementMove) -> Option<SceneNativeSurfaceCandidate> {
    let NativeOrigin::Scene { object, source: target_source, edits, hash } = &target.origin else { return None; };
    let (mesh, edit) = native_change(target, movement)?;
    Some(SceneNativeSurfaceCandidate { object: object.clone(), source: target_source.clone(), edits: edits.clone(),
        hash: hash.clone(), root: target.root, node: target.node, entity: target.entity, world: target.world,
        ticket: movement.surface_ticket, mesh, edit: edit.clone() })
}

/// 同一模型文档可在场景原位或文件标签编辑。冻结视口归属，切换文档时不跨画布绘制旧选区。
#[derive(Clone)]
pub(super) enum NativeOrigin {
    Boundary(Arc<feathrise_scene_content::ScenePlacementRecord>),
    Asset { binding: TreeItemBinding, document: Arc<AnimationDocument>, viewport: ViewportHost },
    Scene { object: SceneObjectTarget, source: SourceGlbTarget, edits: SourceGlbEdits, hash: String },
}

impl NativeOrigin {
    pub(super) fn file_path(&self) -> std::path::PathBuf {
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
        if from == to || !old.valid { return false; }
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
    pub fn from_boundary(record: &feathrise_scene_content::ScenePlacementRecord)
        -> Result<(Self, Arc<WorldMesh>), String> {
        let (parts, editing) = super::mesh_geometry::record_parts(record).ok_or("缺少边界面角")?;
        let world = Mat4::from_scale_rotation_translation(Vec3::from_array(record.scale),
            crate::authoring::placement_pose::placement_rotation(record), Vec3::from_array(record.translation));
        Self::from_parts(NativeOrigin::Boundary(Arc::new(record.clone())), 0, world, (0, parts, vec![None], editing))
    }

    /// 不能只看焊接后的点数。限制本帧实际遍历的源顶点和三角面角，再决定是否走内置网格的小任务预算。
    pub(super) fn small_motion(&self) -> bool {
        use super::jobs::IMMEDIATE_VERTICES;
        self.morph_offsets.is_none()
            && self.primitives.len() <= IMMEDIATE_VERTICES
            && self.primitives.iter().map(|(points, _)| points.len()).sum::<usize>() <= IMMEDIATE_VERTICES
            && self.primitives.iter().map(|(_, indices)| indices.len()).sum::<usize>() <= IMMEDIATE_VERTICES
    }

    /// 所有 GLB 文档都在后台读取同一份面角和几何。仅创建参数需要先在隔离副本中展开。
    pub(super) fn from_document(document: &AnimationDocument, origin: NativeOrigin, node: usize, world: Mat4,
        cancel: &AtomicBool, convert_recipe: bool) -> Result<(Self, Arc<WorldMesh>), String> {
        if !convert_recipe {
            verify_scene_document_mesh_node_edit_base(document, node)?;
            let parts = document.inspect_structure(|structure| {
                verify_scene_mesh_node_edit(structure, node)?;
                source_glbs::read_editable_geometry(structure, node, cancel)
            })?;
            check_candidate_cancel(Some(cancel))?;
            return Self::from_parts(origin, node, world, parts);
        }
        let parts = document.inspect_structure(|structure| {
            let mut prepared = structure.clone();
            prepared.prepare_surface(node)?;
            source_glbs::read_editable_geometry(&prepared, node, cancel)
        })?;
        check_candidate_cancel(Some(cancel))?;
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
    pub fn preview_mesh(&self, change: Option<&NativeChange>) -> Result<WorldMesh, String> {
        let Some(NativeChange::Positions(edits)) = change else {
            return native_edit_mesh(&self.primitives, self.morph_offsets.as_deref().map(Vec::as_slice), self.world, self.editing.clone());
        };
        let primitives = edits.iter().map(|edit| (edit.positions.to_vec(), edit.expected_indices.to_vec())).collect::<Vec<_>>();
        let revised = if let Some(offsets) = &self.morph_offsets
            && edits.iter().any(|edit| edit.transform().changes_frames()) {
            let mut next = offsets.as_ref().clone();
            for (offsets, edit) in next.iter_mut().zip(edits.iter()) {
                if let Some(offsets) = offsets {
                    for (linear, vertices) in edit.transform().groups() {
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

    pub fn position_change(&self, positions: Vec<Vec<Vec3>>, transforms: Vec<NativePositionTransform>) -> Result<NativeChange, String> {
        position_change(&self.primitives, positions, transforms)
    }

    pub fn topology_change(&self, output: Arc<Vec<NativePrimitiveTopology>>) -> Result<NativeChange, String> {
        topology_change(&self.primitives, Arc::unwrap_or_clone(output))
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

}

fn position_change(primitives: &[Primitive], positions: Vec<Vec<Vec3>>, transforms: Vec<NativePositionTransform>)
    -> Result<NativeChange, String> {
    validate_positions(primitives, &positions, &transforms)?;
    Ok(NativeChange::Positions(primitives.iter().zip(positions).zip(transforms).enumerate().map(|(primitive, (((before, indices), after), transform))|
        SourcePrimitivePositionEdit { primitive, expected_positions: before.clone().into(),
            expected_indices: indices.clone().into(), positions: after.into(), local_linear: transform.local_linear,
            affected: transform.affected.into(), mirrored: transform.mirrored.into(), weighted: transform.weighted.into() }
    ).collect()))
}

fn topology_change(primitives: &[Primitive], output: Vec<NativePrimitiveTopology>) -> Result<NativeChange, String> {
    validate_topology(primitives, &output)?;
    Ok(NativeChange::Topology(primitives.iter().zip(output).enumerate().map(|(primitive, ((before, indices), result))|
        SourcePrimitiveTopologyEdit { primitive, expected_positions: before.clone().into(),
            faces: result.faces.into(), expected_indices: indices.clone().into(), vertices: result.vertices.into(),
            positions: result.positions.into(), indices: result.indices.into() }
    ).collect()))
}

#[cfg(test)]
fn apply_positions(structure: &mut GlbStructure, node: usize, mesh: usize, primitives: &[Primitive],
    positions: &[Vec<Vec3>], transforms: &[NativePositionTransform]) -> Result<bool, String> {
    let cancel = AtomicBool::new(false);
    verify_scene_mesh_node_edit(structure, node)?;
    source_glbs::verify_native_mesh_partition(structure, node, &cancel)?;
    let NativeChange::Positions(edits) = position_change(primitives, positions.to_vec(), transforms.to_vec())? else { unreachable!() };
    source_glbs::apply_positions(structure, node, mesh, &edits, &cancel)
}

pub(super) fn apply_topology(structure: &mut GlbStructure, node: usize, mesh: usize, primitives: &[Primitive],
    output: &[NativePrimitiveTopology]) -> Result<bool, String> {
    verify_scene_mesh_node_edit(structure, node)?;
    source_glbs::verify_native_mesh_partition(structure, node, &AtomicBool::new(false))?;
    let NativeChange::Topology(edits) = topology_change(primitives, output.to_vec())? else { unreachable!() };
    source_glbs::apply_topology(structure, node, mesh, &edits)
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
            ui::asset_preview::surface_projection::candidate_asset};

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
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 1]}],
            "nodes": [{"name": "Mesh", "mesh": 0}, {"name": "Sibling", "mesh": 0}],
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
            ticket: 1, mesh, edit: NativeChange::Positions(vec![SourcePrimitivePositionEdit {
                primitive: 0, expected_positions: positions.clone().into(), expected_indices: indices.clone().into(),
                positions: moved.clone().into(), local_linear: Mat3::IDENTITY, affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default(),
            }].into()),
        };
        let cancelled = Arc::new(AtomicBool::new(true));
        let error = match bevy::tasks::block_on(candidate.prepare(&fixture.0, cancelled)) {
            Err(error) => error,
            Ok(_) => panic!("已取消候选不能生成场景草稿"),
        };
        assert!(error.contains("取消"));
        assert_eq!(std::fs::read(fixture.0.join("model.glb")).unwrap(), original);
        let edit = bevy::tasks::block_on(candidate.prepare(&fixture.0,
            Arc::new(AtomicBool::new(false)))).unwrap().unwrap();
        let version = edit.after.version("model.glb").unwrap();
        let glb = version.structure().unwrap();
        candidate_asset::prepare(&glb, 0, false, &AtomicBool::new(false)).unwrap();
        assert_eq!(glb.primitive_geometry(0, 0).unwrap().0, moved);
        // 同一共享网格只分叉被移动的节点。目录先更新，树选区、重做和撤销均沿用原会话。
        let copied = glb.node(0).unwrap().mesh.unwrap();
        assert_ne!(copied, mesh);
        assert_eq!(glb.node(1).unwrap().mesh, Some(mesh));
        assert_eq!(glb.primitive_geometry(1, 0).unwrap().0, *positions);
        assert_eq!(source_glbs::read_mesh(&fixture.0, &candidate.source, &edit.after).unwrap().0, copied);
        let origin = |mesh: usize, edits: SourceGlbEdits, hash: String| {
            let mut source = candidate.source.clone();
            let mut object = candidate.object.clone();
            let index = Some(mesh as u32);
            source.node.as_mut().unwrap().mesh = index;
            object.key = SceneObjectKey::Placement { index: 0, id: "mesh".into(), mesh: Some(EditorGltfMeshSelection {
                placement_id: "mesh".into(), node_path: vec!["Mesh".into()], mesh_name: String::new(),
                mesh_index: index, node_index: Some(0), valid: true, orphaned_water_binding: false, empty_source_folder: false,
            }) };
            NativeOrigin::Scene { object, source, edits, hash }
        };
        let before = origin(mesh, candidate.edits.clone(), candidate.hash.clone());
        let after = origin(copied, edit.after.clone(), version.content_hash.clone());
        assert!(before.same_target(&after) && after.same_target(&before));
        assert!(!before.same_version(&after), "保留会话不能复用旧写回票据");
        assert!(!before.same_target(&origin(copied + 1, edit.after.clone(), version.content_hash.clone())));
        let external = origin(mesh, SourceGlbEdits::default(), "external-change".into());
        assert!(!after.same_target(&external) && !external.same_target(&after));
        assert!(version.has_deferred_geometry());
        // 只有显式导出自包含文件时才打包冻结的外链。
        let bytes = version.preview_bytes().unwrap();
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        assert!(gltf.images().all(|image| matches!(image.source(),
            bevy::gltf::gltf::image::Source::Uri { uri: "data:image/png;base64,iVBORw0KGgpvcmlnaW5hbCB0ZXh0dXJl", .. })));
        assert_eq!(std::fs::read(fixture.0.join("model.glb")).unwrap(), original);
        assert_eq!(std::fs::read(fixture.0.join("texture.png")).unwrap(), image);
        let (committed, _) = source_glbs::edit(&fixture.0, &candidate.edits, candidate.source.clone(),
            SourceGlbOperation::PreparedMesh(edit.clone())).unwrap().unwrap();
        assert!(committed.verify_current(&edit.after).is_ok(),
            "正式事务必须采用显示候选已经生成的同一作者版本");

        // 同一场景草稿先冻结外链后，磁盘改写不能混入下一次手势候选。
        let (_, _, external) = source_glbs::freeze_source(&fixture.0, &candidate.edits, "model.glb").unwrap();
        let file_hash = feathrise_scene_content::authoring_io::bytes_hash(&original);
        let mut frozen = candidate.clone();
        frozen.edits = SourceGlbEdits::for_scene("model.glb".into(), file_hash, external);
        std::fs::write(fixture.0.join("texture.png"), b"changed texture").unwrap();
        assert!(bevy::tasks::block_on(frozen.prepare(&fixture.0, Arc::new(AtomicBool::new(false)))).is_err());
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
