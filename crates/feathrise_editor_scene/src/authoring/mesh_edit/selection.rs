//! 随拓扑增长的点、边、面选区；快照共享未改动的位集，取消与后台预览使用同一份选择。

use super::{mesh_geometry::WorldMesh, types::MeshElementKind};
use std::{collections::{HashMap, HashSet}, sync::{Arc, OnceLock}};

/// 结构任务和网格重读是两次后台工作，以同一笔操作的实际输出编号交接选面。
pub(super) type AssignedFaces = OnceLock<HashSet<(usize, usize)>>;

/// 计数随选区快照一起复制和撤销，避免工具栏、检查器、状态栏各自逐帧扫描整个位集。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct MeshSelection(Arc<Vec<u64>>, usize);

/// 跨文档换代时，只在后台将原选区映射到已读回的实际编辑面。
#[derive(Clone)]
pub(super) enum SelectionTransfer {
    Elements(MeshElementKind, MeshSelection),
    Reload(Arc<WorldMesh>, MeshElementKind, MeshSelection),
    Surface(usize, MeshSelection, Arc<AssignedFaces>),
}

impl SelectionTransfer {
    pub(super) fn restore(self, mesh: &WorldMesh) -> MeshSelection {
        match self {
            Self::Elements(kind, selected) if selected.fits(mesh.count(kind)) => selected,
            Self::Reload(old, kind, selected) => selected.after_reload(kind, &old, mesh),
            Self::Surface(count, selected, assigned) if count == mesh.faces().len() => {
                match assigned.get() {
                    Some(triangles) => selected.after_surface(mesh, triangles),
                    None => selected,
                }
            }
            _ => MeshSelection::default(),
        }
    }
}

/// 配方点号与 GLB 的拆角及边序不同。按唯一的本地位置恢复控制点，再按无向端点恢复边。
pub(super) fn recipe_selection(owner: &WorldMesh, native: &WorldMesh, parts: &[(Vec<bevy::math::Vec3>, Vec<u32>)], kind: MeshElementKind,
    selected: &MeshSelection, cancel: &std::sync::atomic::AtomicBool) -> Result<MeshSelection, String> {
    use super::mesh_geometry::point_key;
    let vertices = owner.recipe_points().ok_or("缺少作者网格")?;
    let ids = native.source_vertices().ok_or("缺少图元顶点映射")?;
    let mut index = HashMap::new();
    for (&id, &point) in ids.iter().zip(parts.iter().flat_map(|part| &part.0)) {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) { return Err("已取消桥接".into()); }
        if index.insert(point_key(point), id).is_some_and(|old| old != id) { return Err("开口含重合顶点，无法唯一映射".into()); }
    }
    let vertex = |id: usize| {
        let key = point_key(bevy::math::Vec3::from_array(vertices[id].map(|v| v as f32 * 0.0005)));
        index.get(&key).copied().ok_or("桥接边界顶点已变化")
    };
    if kind == MeshElementKind::Vertex {
        return selected.iter().map(vertex).collect::<Result<_, _>>().map_err(String::from);
    }
    if kind != MeshElementKind::Edge { return Err("请选择边界或边界顶点".into()); }
    let order = |[a,b]: [usize; 2]| [a.min(b), a.max(b)];
    let edges: HashMap<_, _> = native.edges().iter().enumerate().map(|(id, &pair)| (order(pair), id)).collect();
    let mut mapped = MeshSelection::default();
    for i in selected.iter() {
        let [a,b] = owner.edges()[i];
        mapped.insert(*edges.get(&order([vertex(a)?, vertex(b)?])).ok_or("无法定位要桥接的边")?);
    }
    Ok(mapped)
}

impl MeshSelection {
    /// 等待票据只需判断共享选区是否换代，不在交互帧逐位比较大选区。
    pub(super) fn same_snapshot(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(super) fn pick(&mut self, hit: Option<usize>, shift: bool) {
        match (hit, shift) {
            (Some(index), true) => self.toggle(index),
            (Some(index), false) => *self = Self::single(index),
            (None, false) => *self = Self::default(),
            (None, true) => {}
        }
    }

    pub(super) fn single(index: usize) -> Self {
        let mut selection = Self::default();
        selection.insert(index);
        selection
    }

    pub(super) fn all(count: usize) -> Self {
        let mut words = vec![u64::MAX; count / 64];
        if count % 64 != 0 {
            words.push((1u64 << (count % 64)) - 1);
        }
        Self(Arc::new(words), count)
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.0.get(index / 64).is_some_and(|word| word & (1u64 << (index % 64)) != 0)
    }

    pub(super) fn insert(&mut self, index: usize) {
        let words = Arc::make_mut(&mut self.0);
        let word = index / 64;
        if words.len() <= word {
            words.resize(word + 1, 0);
        }
        let bit = 1u64 << (index % 64);
        if words[word] & bit == 0 {
            words[word] |= bit;
            self.1 += 1;
        }
    }

    pub(super) fn remove(&mut self, index: usize) {
        if self.contains(index) {
            let words = Arc::make_mut(&mut self.0);
            words[index / 64] &= !(1u64 << (index % 64));
            self.1 -= 1;
            trim(words);
        }
    }

    pub(super) fn toggle(&mut self, index: usize) {
        if self.contains(index) {
            self.remove(index);
        } else {
            self.insert(index);
        }
    }

    pub(super) fn union_with(&mut self, other: &Self) {
        let words = Arc::make_mut(&mut self.0);
        if words.len() < other.0.len() {
            words.resize(other.0.len(), 0);
        }
        for (word, rhs) in words.iter_mut().zip(other.0.iter()) {
            self.1 += (!*word & rhs).count_ones() as usize;
            *word |= rhs;
        }
    }

    pub(super) fn subtract(&mut self, other: &Self) {
        let words = Arc::make_mut(&mut self.0);
        for (word, rhs) in words.iter_mut().zip(other.0.iter()) {
            self.1 -= (*word & rhs).count_ones() as usize;
            *word &= !rhs;
        }
        trim(words);
    }

    pub(super) fn len(&self) -> usize {
        self.1
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 位集尾部始终没有空字。采用后台选区时只核对最高一位，避免全选后在界面帧遍历所有面。
    pub(super) fn fits(&self, count: usize) -> bool {
        self.0.last().is_none_or(|word| self.0.len() * 64 - word.leading_zeros() as usize <= count)
    }

    /// 撤销或重做仅修改编辑分组时，按原始三角来源恢复选面。共边合并可重排工作三角，不能按行号重用。
    pub(super) fn after_reload(self, kind: MeshElementKind, old: &WorldMesh, new: &WorldMesh) -> Self {
        if self.is_empty() || old.source_vertices() != new.source_vertices() { return Self::default(); }
        if old.edges() == new.edges() && old.faces() == new.faces() { return self; }
        if kind != MeshElementKind::Face { return Self::default(); }
        let (Some(before), Some(after)) = (old.source_faces(), new.source_faces()) else { return Self::default(); };
        if before.len() != after.len() { return Self::default(); }
        let mut sources = HashMap::with_capacity(before.len());
        for (triangle, source) in before.iter().enumerate() {
            let selected = old.triangle_face(triangle).is_some_and(|id| self.contains(id));
            sources.insert((source.primitive, source.triangle), (source.corners, selected));
        }
        let mut result = Self::default();
        for face in 0..new.faces().len() {
            let Some(triangles) = new.face_sources(face) else { return Self::default(); };
            let mut selected = true;
            for source in triangles {
                let Some((corners, active)) = sources.get(&(source.primitive, source.triangle)) else { return Self::default(); };
                if *corners != source.corners { return Self::default(); }
                selected &= *active;
            }
            if selected { result.insert(face); }
        }
        result
    }

    /// 同一次分配可能同时拆出、合入图元，图元数量不变也会重排。只按写回的真实三角恢复完整编辑面。
    fn after_surface(self, new: &WorldMesh, assigned: &HashSet<(usize, usize)>) -> Self {
        let mut result = Self::default();
        let mut used = 0;
        for face in 0..new.faces().len() {
            let Some(triangles) = new.face_sources(face) else { return Self::default(); };
            if triangles.iter().all(|s| assigned.contains(&(s.primitive, s.triangle))) {
                result.insert(face);
                used += triangles.len();
            }
        }
        if result.len() == self.len() && used == assigned.len() { result } else { Self::default() }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().copied().enumerate().flat_map(|(index, mut word)| {
            std::iter::from_fn(move || {
                if word == 0 {
                    return None;
                }
                let next = word.trailing_zeros() as usize;
                word &= word - 1;
                Some(index * 64 + next)
            })
        })
    }
}

impl FromIterator<usize> for MeshSelection {
    fn from_iter<T: IntoIterator<Item = usize>>(indices: T) -> Self {
        let mut selection = Self::default();
        for index in indices {
            selection.insert(index);
        }
        selection
    }
}

#[cfg(any(test, feature = "validation"))]
impl From<u128> for MeshSelection {
    fn from(mask: u128) -> Self {
        let mut words = vec![mask as u64, (mask >> 64) as u64];
        trim(&mut words);
        Self(Arc::new(words), mask.count_ones() as usize)
    }
}

#[cfg(test)]
impl PartialEq<u128> for MeshSelection {
    fn eq(&self, mask: &u128) -> bool {
        self == &Self::from(*mask)
    }
}

fn trim(words: &mut Vec<u64>) {
    while words.last() == Some(&0) {
        words.pop();
    }
}

#[test]
fn scene_surface_selection_follows_assigned_polygons_and_mixed_unchanged_parts() -> Result<(), String> {
    use bevy::math::Mat4;
    use feathrise_editor_animation_model::data::{GlbStructure, MeshSurfaceEdit};
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementAssetTarget, write_scene_placements_glb};
    use std::sync::atomic::AtomicBool;

    let mut scene = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121])).placements;
    scene.schema_version = SCENE_SCHEMA_VERSION;
    let mut record = crate::viewport::placement_move::interaction_tests::record();
    record.asset_path.clear();
    record.water_surfaces.clear();
    record.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    scene.placements.push(record);
    let mut glb = GlbStructure::from_bytes(&write_scene_placements_glb(&scene, "scene.glb", None)?)?;
    glb.prepare_surface(1)?;
    let read = |glb: &GlbStructure| -> Result<_, String> {
        let (id, parts, _, editing) = crate::authoring::source_glbs::read_editable_geometry(glb, 1, &AtomicBool::new(false))?;
        let mesh = super::mesh_geometry::native_edit_mesh(&parts, None, Mat4::IDENTITY, editing)?;
        Ok((id, parts, mesh))
    };
    let color = || MeshSurfaceEdit::Create { color: [1., 0., 0., 1.], image: None };
    for (selected, edit, expected, parts) in [
        (MeshSelection::all(6), color(), MeshSelection::all(6), 1),
        (MeshSelection::single(0), color(), MeshSelection::single(5), 2),
        ([0, 5].into_iter().collect(), MeshSurfaceEdit::Assign(2), [4, 5].into_iter().collect(), 2),
        (MeshSelection::single(0), MeshSurfaceEdit::Assign(2), MeshSelection::single(5), 2),
        ((3..6).collect(), MeshSurfaceEdit::Assign(1), (3..6).collect(), 1),
    ] {
        let (id, _, old) = read(&glb)?;
        let chosen = selected.iter().flat_map(|f| old.face_sources(f).unwrap())
            .map(|source| (source.primitive, source.triangle)).collect::<Vec<_>>();
        let mut mapped = HashSet::new();
        assert!(glb.edit_mesh_surface_mapped(1, id, &chosen, edit, &AtomicBool::new(false), Some(&mut mapped))?);
        glb = GlbStructure::from_bytes(&glb.encode()?)?;
        let (_, after, new) = read(&glb)?;
        assert_eq!(after.len(), parts);
        assert_eq!(new.faces().len(), 6);
        let receipt = Arc::new(AssignedFaces::from(mapped));
        assert_eq!(SelectionTransfer::Surface(6, selected, receipt).restore(&new), expected);
    }
    Ok(())
}

#[test]
fn count_follows_word_boundaries_and_shared_snapshots() {
    let original = MeshSelection::all(65);
    assert!(original.fits(65) && !original.fits(64));
    assert!(MeshSelection::default().fits(0));
    let mut selected = original.clone();
    selected.insert(64);
    selected.toggle(63);
    selected.toggle(129);
    assert_eq!(selected.len(), 65);
    let group = [0, 64, 127, 129, 130, 130].into_iter().collect();
    selected.union_with(&group);
    assert_eq!(selected.len(), 67);
    selected.subtract(&group);
    assert_eq!(selected.len(), 62);
    assert_eq!(selected.len(), selected.iter().count());
    assert_eq!(original.len(), 65);
    selected.subtract(&original);
    assert!(selected.is_empty());
    assert_eq!(selected.len(), 0);
    assert_eq!(MeshSelection::from(1_u128 << 127).len(), 1);
}
