//! 原生网格的数据适配：后台冻结完整草稿，确认时采用已显示的内存版本。

use super::{
    geometry::{WorldMesh, native_edit_mesh_checked},
    operation_preview::{ElementTransform, NativePositionTransform, native_positions},
    selection::MeshSelection,
    topology_ops::NativePrimitiveTopology,
    types::{MeshEditTool, NativeChange},
};
use crate::{
    authoring::{EditorAuthoringSession, source_glbs::{self, surface::SurfaceDraft, SourceGlbEdits, SourceGlbTarget, SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit}},
    ui::{asset_preview::gltf_tree::TreeItemBinding, gltf_browser::EditorGltfMeshSelection,
        scene_context_menu::{SceneObjectKey, SceneObjectTarget}},
    viewport::components::ViewportHost,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::{AnimationDocument, GlbStructure, verify_scene_mesh_node_edit};
use std::sync::{Arc, atomic::AtomicBool};

type Primitive = (Vec<Vec3>, Vec<u32>);

/// 主场景建模和调权使用同一来源身份；只冻结作者数据，不声称画面或姿态已经就绪。
pub(crate) fn main_scene_source(session: &EditorAuthoringSession, index: usize)
    -> Option<(SceneObjectTarget, SourceGlbTarget, String)>
{
    let draft = session.draft.as_ref()?;
    let record = draft.placements.placements.get(index)?;
    if record.asset_path != draft.placements_path() { return None; }
    let object = SceneObjectTarget::mesh_placement(&draft.scene_id, session.revision, index, record);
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

/// 输入、投影和写回共享同一份版本定义，逐帧比较不复制名称、路径和草稿。
pub(super) struct SceneVersion<'a> {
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
    pub(super) fn from_target(target: &super::types::NativeTarget) -> Option<Self> {
        Self::bind(&target.origin, target.root, target.node, target.entity, target.world)
    }

    pub(super) fn bind(origin: &NativeOrigin, root: Entity, node: usize, entity: Entity, world: Mat4) -> Option<Self> {
        // 真实实例换代间隙不认领尚未挂接的表面。
        if root == Entity::PLACEHOLDER && entity == Entity::PLACEHOLDER { return None; }
        let NativeOrigin::Scene { object, source, edits, hash } = origin else { return None; };
        Some(Self { object: object.clone(), source: source.clone(), edits: edits.clone(), hash: hash.clone(),
            root, node, entity, world })
    }

    pub(super) fn version(&self) -> SceneVersion<'_> {
        SceneVersion { object: &self.object, source: &self.source, edits: &self.edits, hash: &self.hash }
    }

    pub(crate) fn same_instance(&self, other: &Self) -> bool {
        self.root == other.root && self.entity == other.entity
    }

    pub(crate) fn same_entry(&self, other: &Self) -> bool {
        self.same_instance(other) && self.node == other.node && self.world == other.world
            && self.version() == other.version()
    }

    /// 已确认的手势可替换草稿版本，但不能改变位置、来源地址、实际节点和姿态。
    pub(crate) fn same_location(&self, other: &Self) -> bool {
        self.same_instance(other) && self.node == other.node && self.world == other.world
            && self.object.scene_id == other.object.scene_id && self.object.key == other.object.key
            && self.source.same_address(&other.source)
    }
}

/// 【功能设计】手势只从冻结文档计算一次。文件与场景共用同一显示输入，
/// 候选可见后才允许把原 Arc 交给对应的历史事务。取消或换代不会留下版本。
#[derive(Clone)]
pub(crate) struct NativeSurfaceCandidate {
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
    /// 临时位置与手势票据一起冻结。松手即改走完整文档，投影无需再查询编辑器的活动手势。
    pub(crate) fn drag_positions(&self) -> Option<&[SourcePrimitivePositionEdit]> {
        match &self.change {
            NativeChange::Positions(edits) if self.moving => Some(edits),
            _ => None,
        }
    }

    pub(crate) async fn prepare(self, cancel: Arc<AtomicBool>)
        -> Result<Option<(Arc<AnimationDocument>, Option<Arc<AnimationDocument>>)>, String> {
        Ok(self.change.edit_document(&self.document, self.node, self.mesh, &cancel)?
            .map(|document| (document.clone(), Some(document))))
    }
}

pub(super) fn native_candidate(document: Arc<AnimationDocument>, target: &super::types::NativeTarget,
    movement: &super::types::ElementMove) -> Option<NativeSurfaceCandidate> {
    let source = &movement.preview.source;
    if !source.origin.same_version(&target.origin) || source.node != target.node || source.world != target.world {
        return None;
    }
    Some(NativeSurfaceCandidate { document, node: source.node, entity: target.entity, world: source.world,
        ticket: movement.surface_ticket, mesh: source.mesh, change: movement.preview.change.clone()?,
        moving: !movement.confirm_pending && movement.topology.is_none() && movement.tool == MeshEditTool::Move })
}

pub(crate) struct SceneNativeSurfaceCandidate {
    pub entry: SceneNativeEntry,
    pub input: NativeSurfaceCandidate,
}

pub(super) fn scene_surface_candidate(target: &super::types::NativeTarget, movement: &super::types::ElementMove,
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
pub(super) enum NativeOrigin {
    Boundary(Arc<feathrise_scene_content::ScenePlacementRecord>),
    Asset { binding: TreeItemBinding, document: Arc<AnimationDocument>, viewport: ViewportHost },
    Scene { object: SceneObjectTarget, source: SourceGlbTarget, edits: SourceGlbEdits, hash: String },
}

impl NativeOrigin {
    pub(super) fn scene_version(&self) -> Option<SceneVersion<'_>> {
        let Self::Scene { object, source, edits, hash } = self else { return None; };
        Some(SceneVersion { object, source, edits, hash })
    }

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
        Self::from_parts(NativeOrigin::Boundary(Arc::new(record.clone())), 0, world, (0, parts, vec![None], editing), &Default::default())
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

    /// 候选从冻结的原始数据重算，拖动不会累计浮点舍入，也不修改作者草稿。
    pub fn transform(
        &self,
        mesh: &WorldMesh,
        selected: &MeshSelection,
        transform: ElementTransform,
        weights: &[f32], cancel: &AtomicBool,
    ) -> Result<(Vec<Vec<Vec3>>, Vec<NativePositionTransform>), String> {
        native_positions(&self.primitives, mesh, selected, self.world, transform, weights, cancel)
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

pub(super) fn apply_topology(structure: &mut GlbStructure, node: usize, mesh: usize, primitives: &[Primitive],
    output: Arc<Vec<NativePrimitiveTopology>>, cancel: &AtomicBool) -> Result<bool, String> {
    verify_scene_mesh_node_edit(structure, node)?;
    source_glbs::verify_native_mesh_partition(structure, node, cancel)?;
    let NativeChange::Topology(edits) = topology_change(primitives, Arc::unwrap_or_clone(output))? else { unreachable!() };
    source_glbs::check_edit_cancel(cancel)?;
    source_glbs::apply_topology(structure, node, mesh, &edits, cancel)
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
    use std::path::Path;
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
            native_edit_mesh_checked(&primitives, None, Mat4::IDENTITY, Arc::new(data), &cancel).unwrap()
        };
        let world = read(&source);
        assert_eq!(world.faces().len(), 2);
        let joined = JoinPlan::build(&world, &MeshSelection::all(2), 15, &cancel).unwrap()
            .native(&world, &primitives, &cancel).unwrap();
        let change = |next: &mut GlbStructure| apply_topology(next, 0, mesh, &primitives, joined.primitives.clone(), &cancel);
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
        use crate::{authoring::source_glbs::{SourceNodeAddress, SourceGlbOperation, surface::{MeshCommitKind, open_node_fixture}},
            ui::mesh_projection::candidate_asset};
        use bevy::tasks::block_on;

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
        let scene = open_node_fixture(&fixture.0, &draft, &source).unwrap();
        let candidate = NativeSurfaceCandidate {
            document: scene.document.clone(), node: scene.node, entity: Entity::from_raw_u32(1).unwrap(),
            world: Mat4::IDENTITY, ticket: 1, mesh, moving: false, change: NativeChange::Positions(vec![SourcePrimitivePositionEdit {
                primitive: 0, expected_positions: positions.clone().into(), expected_indices: indices.clone().into(),
                positions: moved.clone().into(), local_linear: Mat3::IDENTITY, affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default(),
            }].into()),
        };
        assert!(block_on(candidate.clone().prepare(Arc::new(AtomicBool::new(true)))).err().unwrap().contains("取消"));

        // 打开后外部资源换代。预览只使用本次会话冻结的几何和贴图，确认却必须拒绝旧版本。
        let cancel = AtomicBool::new(false);
        std::fs::write(fixture.0.join("model.glb"), b"external change").unwrap();
        std::fs::write(fixture.0.join("geometry.bin"), b"changed geometry").unwrap();
        std::fs::write(fixture.0.join("texture.png"), b"changed texture").unwrap();
        let (preview, metadata) = block_on(candidate.prepare(Arc::new(AtomicBool::new(false)))).unwrap().unwrap();
        assert!(Arc::ptr_eq(&preview, &metadata.unwrap()));
        let geometry_snapshot = preview.structure_snapshot().unwrap();
        candidate_asset::prepare(&geometry_snapshot, 0, false, &cancel).unwrap();
        assert_eq!(geometry_snapshot.primitive_geometry(0, 0).unwrap().0, moved);
        let confirm = || block_on(scene.commit_document(&fixture.0, &cancel, preview.clone(), MeshCommitKind::Geometry));
        assert!(confirm().err().unwrap().contains("外部修改"));
        std::fs::write(fixture.0.join("model.glb"), &original).unwrap();
        assert!(confirm().err().unwrap().contains("外部资源"));
        std::fs::write(fixture.0.join("geometry.bin"), &geometry).unwrap();
        assert!(confirm().err().unwrap().contains("外部资源"));
        assert!(draft.version("model.glb").is_none());
        std::fs::write(fixture.0.join("texture.png"), image).unwrap();
        let edit = confirm().unwrap();
        let version = edit.after.version("model.glb").unwrap();
        let glb = version.structure().unwrap();
        assert!(Arc::ptr_eq(&preview, &version.mesh_document()) && Arc::ptr_eq(&geometry_snapshot, &glb));
        // 同一共享网格只分叉被移动的节点。目录先更新，树选区、重做和撤销均沿用原会话。
        let copied = glb.node(0).unwrap().mesh.unwrap();
        assert_ne!(copied, mesh);
        assert_eq!(glb.node(1).unwrap().mesh, Some(mesh));
        assert_eq!(glb.primitive_geometry(1, 0).unwrap().0, *positions);
        assert_eq!(source_glbs::read_mesh(&fixture.0, &source, &edit.after).unwrap().0, copied);
        let origin = |mesh: usize, edits: SourceGlbEdits, hash: String| {
            let mut source = source.clone();
            let mut object = scene.input.object.clone();
            let index = Some(mesh as u32);
            source.node.as_mut().unwrap().mesh = index;
            object.key = SceneObjectKey::Placement { index: 0, id: "mesh".into(), mesh: Some(EditorGltfMeshSelection {
                placement_id: "mesh".into(), node_path: vec!["Mesh".into()], mesh_name: String::new(),
                mesh_index: index, node_index: Some(0), valid: true, empty_source_folder: false,
            }) };
            NativeOrigin::Scene { object, source, edits, hash }
        };
        let before = origin(mesh, draft.clone(), hash);
        let after = origin(copied, edit.after.clone(), version.content_hash.clone());
        assert!(before.same_target(&after) && after.same_target(&before));
        let mut wrong = after.clone();
        let NativeOrigin::Scene { source: address, .. } = &mut wrong else { unreachable!() };
        address.node.as_mut().unwrap().scene = 1;
        assert!(!before.same_target(&wrong), "不能跨场景认领复制后的网格");
        let mut wrong = after.clone();
        let NativeOrigin::Scene { source: address, .. } = &mut wrong else { unreachable!() };
        address.world = Mat4::from_translation(Vec3::X);
        assert!(!before.same_target(&wrong), "不能跨摆放姿态认领网格");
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
        let (committed, _) = source_glbs::edit(&fixture.0, &draft, source.clone(),
            SourceGlbOperation::PreparedMesh(edit.clone())).unwrap().unwrap();
        assert!(committed.verify_current(&edit.after).is_ok(),
            "正式事务必须采用显示候选已经生成的同一作者版本");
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
