//! 随拓扑增长的点、边、面选区；快照共享未改动的位集，取消与后台预览使用同一份选择。

use super::{mesh_geometry::WorldMesh, types::MeshElementKind};
use std::{collections::{BTreeMap, HashMap, HashSet}, sync::{Arc, OnceLock}};

/// 结构任务和网格重读是两次后台工作，以同一笔操作的实际输出编号交接选面。
pub(super) type AssignedFaces = OnceLock<HashSet<(usize, usize)>>;

/// 只存有选中元素的 64 位字。点选高编号顶点或跨越多个图元的一张面，不能为前面所有空位分配或遍历内存。
/// 快照保留计数与共享位集，工具栏、检查器和等待中的输入无需重扫选区。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MeshSelection(Arc<BTreeMap<usize, u64>>, usize);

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
        let mut words: BTreeMap<_, _> = (0..count / 64).map(|i| (i, u64::MAX)).collect();
        if count % 64 != 0 { words.insert(count / 64, (1u64 << (count % 64)) - 1); }
        Self(Arc::new(words), count)
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.0.get(&(index / 64)).is_some_and(|word| word & (1u64 << (index % 64)) != 0)
    }

    pub(super) fn insert(&mut self, index: usize) {
        let word = Arc::make_mut(&mut self.0).entry(index / 64).or_default();
        let bit = 1u64 << (index % 64);
        if *word & bit == 0 {
            *word |= bit;
            self.1 += 1;
        }
    }

    pub(super) fn remove(&mut self, index: usize) {
        if self.contains(index) {
            let words = Arc::make_mut(&mut self.0);
            let key = index / 64;
            let word = words.get_mut(&key).expect("选中位所在的字必须存在");
            *word &= !(1u64 << (index % 64));
            self.1 -= 1;
            if *word == 0 { words.remove(&key); }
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
        for (&key, &rhs) in other.0.iter() {
            let word = words.entry(key).or_default();
            self.1 += (!*word & rhs).count_ones() as usize;
            *word |= rhs;
        }
    }

    pub(super) fn subtract(&mut self, other: &Self) {
        let words = Arc::make_mut(&mut self.0);
        for (&key, &rhs) in other.0.iter() {
            let Some(word) = words.get_mut(&key) else { continue; };
            self.1 -= (*word & rhs).count_ones() as usize;
            *word &= !rhs;
            if *word == 0 { words.remove(&key); }
        }
    }

    pub(super) fn len(&self) -> usize {
        self.1
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 只核对最高一位；后台结果回到界面时不遍历选区。
    pub(super) fn fits(&self, count: usize) -> bool {
        self.0.last_key_value().is_none_or(|(&index, &word)| index * 64 + (word.ilog2() as usize) < count)
    }

    /// 撤销或重做仅修改编辑分组时，按原始三角来源恢复选面。共边合并可重排工作三角，不能按行号重用。
    pub(super) fn after_reload(self, kind: MeshElementKind, old: &WorldMesh, new: &WorldMesh) -> Self {
        if self.is_empty() || old.source_vertices() != new.source_vertices() { return Self::default(); }
        if old.edges() == new.edges() && old.faces() == new.faces() { return self; }
        if kind != MeshElementKind::Face { return Self::default(); }
        let (before, after) = (old.source_faces(), new.source_faces());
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
        self.0.iter().map(|(&index, &word)| (index, word)).flat_map(|(index, mut word)| {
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
        (0..128).filter(|&bit| mask & (1u128 << bit) != 0).collect()
    }
}

#[cfg(test)]
impl PartialEq<u128> for MeshSelection {
    fn eq(&self, mask: &u128) -> bool {
        self == &Self::from(*mask)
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
