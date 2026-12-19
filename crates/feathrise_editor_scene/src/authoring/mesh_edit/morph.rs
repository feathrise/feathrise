//! 形态键使用工作台的原生网格选区，后台把几何点映射回指定图元的源顶点。

use super::{
    MeshEditState, MeshElementKind, mesh_geometry::WorldMesh, native_source::NativeOrigin,
    selection::MeshSelection, types::{EditTarget, EntrySource},
};
use crate::{
    authoring::EditorAuthoringSession,
    ui::asset_preview::{AnimationEditorState, DocumentState, gltf_tree::TreeItemBinding, structure_edits},
};
use bevy::prelude::*;
use feathrise_editor_animation_model::media::AssetPreviewPrimitiveId;

#[derive(Clone, Eq)]
pub(crate) struct MorphSource {
    pub file: TreeItemBinding,
    pub node: usize,
    pub primitive: AssetPreviewPrimitiveId,
}

impl PartialEq for MorphSource {
    fn eq(&self, other: &Self) -> bool {
        self.file.same_model(&other.file) && self.node == other.node && self.primitive == other.primitive
    }
}

impl MorphSource {
    /// 形态键可以在相机或模型加载完成前请求进入。同一节点的等待状态也持有表单。
    pub fn matches(&self, state: &MeshEditState) -> bool {
        if let Some((EntrySource::File(file), _)) = &state.pending_entry {
            return self.file.same_model(&file.binding) && self.node == file.node;
        }
        matches!(state.target.as_ref(), Some(EditTarget::Native(target))
            if target.node == self.node && matches!(&target.origin,
                NativeOrigin::Asset { binding, .. } if binding.same_model(&self.file)))
    }

    pub fn has_selection(&self, state: &MeshEditState) -> bool {
        self.matches(state) && !state.moving() && !state.selected.is_empty()
            && state.world_mesh.is_some() && matches!(state.target.as_ref(),
                Some(EditTarget::Native(target)) if target.pending_commit.is_none() && target.source.is_some())
    }

    pub fn queue(&self, state: &MeshEditState, offset: Vec3, animation: &mut AnimationEditorState,
        session: &EditorAuthoringSession, documents: &DocumentState) -> Result<(), String>
    {
        let Some(EditTarget::Native(target)) = &state.target else { return Err("请重新选择 GLB 网格".into()); };
        let NativeOrigin::Asset { binding, document, .. } = &target.origin else { return Err("请先进入源 GLB 网格编辑".into()); };
        let Some((source, mesh)) = target.source.as_ref().zip(state.world_mesh.clone()) else {
            return Err("请等待基础网格就绪".into());
        };
        if !self.has_selection(state) || !source.origin.same_version(&target.origin)
            || source.node != self.node || source.mesh != self.primitive.mesh || source.world != target.world
        {
            return Err("网格或选区已变化，请重新选择".into());
        }
        let (node, primitive) = (self.node, self.primitive.primitive);
        let (primitives, kind, selected) = (source.primitives.clone(), state.kind, state.selected.clone());
        structure_edits::queue_from_if_changed(animation, binding, session, documents, document, move |draft| {
            let vertices = primitive_vertices(&mesh, &primitives, primitive, kind, &selected)?;
            draft.append_position_morph(node, primitive, &vertices, offset)?;
            Ok(true)
        })
    }
}

pub(super) fn primitive_vertices(mesh: &WorldMesh, primitives: &[(Vec<Vec3>, Vec<u32>)], primitive: usize,
    kind: MeshElementKind, selected: &MeshSelection) -> Result<Vec<usize>, String>
{
    let belongs = |face: usize| mesh.face_sources(face).is_some_and(|values| values.iter().all(|s| s.primitive == primitive));
    let outside = "请仅选择当前图元内的点、边或面";
    if kind == MeshElementKind::Face {
        // 面有明确的原三角角号，不能连带写入相邻面上同位置的 UV 拆点。
        let mut result = Vec::new();
        for face in selected.iter() {
            if !belongs(face) { return Err(outside.into()); }
            for source in mesh.face_sources(face).ok_or("图元面映射已失效")? { result.extend(source.corners); }
        }
        result.sort_unstable();
        result.dedup();
        return Ok(result);
    }
    if kind == MeshElementKind::Edge && !selected.iter().all(|edge| mesh.edge_faces(edge).any(belongs)) {
        return Err(outside.into());
    }
    // 共享点、边可以对应多个源角，限于选中的图元。其他图元由 GLB 写入器补零。
    let count = primitives.get(primitive).ok_or("所选图元已变化")?.0.len();
    let start: usize = primitives[..primitive].iter().map(|(positions, _)| positions.len()).sum();
    let indices = mesh.source_vertices().get(start..start + count).ok_or("图元顶点映射已失效")?;
    let vertices = mesh.selected_vertices(kind, selected);
    let mut covered = MeshSelection::default();
    let mut result = Vec::new();
    for (index, &vertex) in indices.iter().enumerate() {
        if vertices.contains(vertex) {
            covered.insert(vertex);
            result.push(index);
        }
    }
    if covered != vertices || result.is_empty() { return Err(outside.into()); }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::mesh_edit::mesh_geometry::native_world_mesh;

    #[test]
    fn morph_selection_maps_shared_edges_and_rejects_other_primitives() {
        let primitives = [
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
            (vec![Vec3::X, Vec3::X + Vec3::Y, Vec3::Y], vec![0, 1, 2]),
        ];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        let vertices = mesh.source_vertices();
        let shared = mesh.edges().iter().position(|edge|
            edge.contains(&vertices[1]) && edge.contains(&vertices[2])).unwrap();
        let pick = |kind, index| primitive_vertices(&mesh, &primitives, 1, kind, &MeshSelection::single(index));
        assert_eq!(pick(MeshElementKind::Face, 1).unwrap(), [0, 1, 2]);
        assert_eq!(pick(MeshElementKind::Edge, shared).unwrap(), [0, 2]);
        assert_eq!(pick(MeshElementKind::Vertex, vertices[1]).unwrap(), [0]);
        assert!(pick(MeshElementKind::Face, 0).is_err());
        assert!(pick(MeshElementKind::Vertex, vertices[0]).is_err());
        assert!(primitive_vertices(&mesh, &primitives, 1, MeshElementKind::Face, &MeshSelection::all(2)).is_err());
    }

    #[test]
    fn morph_selection_expands_split_corners_in_the_same_primitive() {
        let primitives = [(vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y],
            vec![0, 1, 2, 3, 4, 5])];
        let mesh = native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
        assert_eq!(primitive_vertices(&mesh, &primitives, 0, MeshElementKind::Face, &MeshSelection::single(0)).unwrap(), [0, 1, 2]);
        let selected = MeshSelection::single(mesh.source_vertices()[1]);
        assert_eq!(primitive_vertices(&mesh, &primitives, 0, MeshElementKind::Vertex, &selected).unwrap(), [1, 3]);
    }
}
