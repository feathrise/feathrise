//! 随拓扑增长的点、边、面选区；快照共享未改动的位集，取消与后台预览使用同一份选择。

use super::{jobs::check_cancel, mesh_geometry::WorldMesh, types::MeshElementKind};
use std::{collections::{BTreeMap, HashMap, HashSet}, sync::{Arc, OnceLock, atomic::AtomicBool}};

/// 结构任务和网格重读是两次后台工作，以同一笔操作的实际输出编号交接选面。
pub(super) type AssignedFaces = OnceLock<HashSet<(usize, usize)>>;

/// 选区以 64 位为一字。按字编号的最高非零字节分页，低编号直接留在本页。
/// 每深入一层去掉一个非零字节，单击高编号点也只需沿一条路径写时复制。
/// 这样等待来源、画布和支点仍持有旧快照时，Shift 增减不会复制整个选区。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Words {
    local: BTreeMap<usize, u64>,
    pages: BTreeMap<usize, Arc<Words>>,
}

impl Words {
    fn page(key: usize) -> usize {
        let shift = key.ilog2() / 8 * 8;
        key >> shift << shift
    }

    fn get(&self, key: usize) -> u64 {
        if key <= u8::MAX as usize { return self.local.get(&key).copied().unwrap_or(0); }
        let page = Self::page(key);
        self.pages.get(&page).map_or(0, |words| words.get(key - page))
    }

    fn set(&mut self, key: usize, word: u64) {
        if key <= u8::MAX as usize {
            if word == 0 { self.local.remove(&key); } else { self.local.insert(key, word); }
            return;
        }
        let page = Self::page(key);
        let children = Arc::make_mut(self.pages.entry(page).or_default());
        children.set(key - page, word);
        if children.local.is_empty() && children.pages.is_empty() { self.pages.remove(&page); }
    }

    // 每页的字编号构成互不相交的有序区间，逆序首项就是最高选中位。
    fn iter(&self) -> impl DoubleEndedIterator<Item = (usize, u64)> + '_ {
        self.local.iter().map(|(&key, &word)| (key, word))
            .chain(self.pages.iter().flat_map(|(&base, page)| page.offset_words(base)))
    }

    fn offset_words(&self, base: usize) -> Box<dyn DoubleEndedIterator<Item = (usize, u64)> + '_> {
        Box::new(self.iter().map(move |(key, word)| (base + key, word)))
    }
}

/// 快照保留计数与共享位集，工具栏、检查器和等待中的输入无需重扫选区。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MeshSelection(Arc<Words>, usize);

/// 绘制缓存只核对快照身份，旧任务退出后不在绘制帧持有并释放整份选区页。
#[derive(Clone)]
pub(super) struct WeakSelection(std::sync::Weak<Words>, usize);

impl WeakSelection {
    pub(super) fn matches(&self, selected: &MeshSelection) -> bool {
        std::ptr::eq(self.0.as_ptr(), selected.0.as_ref())
    }

    pub(super) fn upgrade(&self) -> Option<MeshSelection> {
        Some(MeshSelection(self.0.upgrade()?, self.1))
    }
}

/// 跨文档换代时，只在后台将原选区映射到已读回的实际编辑面。
#[derive(Clone)]
pub(super) enum SelectionTransfer {
    Elements(MeshElementKind, MeshSelection),
    Reload(Arc<WorldMesh>, MeshElementKind, MeshSelection),
    Surface(usize, MeshSelection, Arc<AssignedFaces>),
}

impl SelectionTransfer {
    pub(super) fn restore(self, mesh: &WorldMesh, cancel: &AtomicBool) -> Result<(MeshElementKind, MeshSelection), String> {
        check_cancel(cancel)?;
        Ok(match self {
            Self::Elements(kind, selected) => {
                (kind, if selected.fits(mesh.count(kind)) { selected } else { MeshSelection::default() })
            }
            Self::Reload(old, kind, selected) => (kind, selected.after_reload(kind, &old, mesh, cancel)?),
            Self::Surface(count, selected, assigned) => (MeshElementKind::Face, match assigned.get() {
                _ if count != mesh.faces().len() => MeshSelection::default(),
                Some(triangles) => selected.after_surface(mesh, triangles, cancel)?,
                None => selected,
            }),
        })
    }
}

impl MeshSelection {
    pub(super) fn downgrade(&self) -> WeakSelection {
        WeakSelection(Arc::downgrade(&self.0), self.1)
    }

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

    #[cfg(any(test, feature = "validation"))]
    pub(super) fn all(count: usize) -> Self {
        Self::all_checked(count, &AtomicBool::new(false)).expect("即时全选没有取消来源")
    }

    pub(super) fn all_checked(count: usize, cancel: &AtomicBool) -> Result<Self, String> {
        let mut words = Words::default();
        for key in 0..count / 64 {
            check_cancel(cancel)?;
            words.set(key, u64::MAX);
        }
        if count % 64 != 0 { words.set(count / 64, (1u64 << (count % 64)) - 1); }
        Ok(Self(Arc::new(words), count))
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.0.get(index / 64) & (1u64 << (index % 64)) != 0
    }

    fn update(&mut self, key: usize, bits: u64, remove: bool) {
        let before = self.0.get(key);
        let after = if remove { before & !bits } else { before | bits };
        if before != after {
            self.1 = self.1 - before.count_ones() as usize + after.count_ones() as usize;
            Arc::make_mut(&mut self.0).set(key, after);
        }
    }

    pub(super) fn insert(&mut self, index: usize) { self.update(index / 64, 1u64 << (index % 64), false); }

    pub(super) fn remove(&mut self, index: usize) { self.update(index / 64, 1u64 << (index % 64), true); }

    pub(super) fn toggle(&mut self, index: usize) {
        if self.contains(index) {
            self.remove(index);
        } else {
            self.insert(index);
        }
    }

    pub(super) fn combine(&mut self, other: &Self, subtract: bool, cancel: &AtomicBool) -> Result<(), String> {
        for (key, bits) in other.0.iter() {
            check_cancel(cancel)?;
            self.update(key, bits, subtract);
        }
        Ok(())
    }

    pub(super) fn len(&self) -> usize {
        self.1
    }

    pub(super) fn is_empty(&self) -> bool {
        self.1 == 0
    }

    /// 只核对最高一位；后台结果回到界面时不遍历选区。
    pub(super) fn fits(&self, count: usize) -> bool {
        self.0.iter().next_back().is_none_or(|(index, word)| index * 64 + (word.ilog2() as usize) < count)
    }

    /// 撤销或重做仅修改编辑分组时，按原始三角来源恢复选面。共边合并可重排工作三角，不能按行号重用。
    pub(super) fn after_reload(self, kind: MeshElementKind, old: &WorldMesh, new: &WorldMesh, cancel: &AtomicBool) -> Result<Self, String> {
        if self.is_empty() || old.source_vertices() != new.source_vertices() { return Ok(Self::default()); }
        if old.edges() == new.edges() && old.faces() == new.faces() { return Ok(self); }
        if kind != MeshElementKind::Face { return Ok(Self::default()); }
        let (before, after) = (old.source_faces(), new.source_faces());
        if before.len() != after.len() { return Ok(Self::default()); }
        let mut sources = HashMap::with_capacity(before.len());
        for (triangle, source) in before.iter().enumerate() {
            check_cancel(cancel)?;
            let selected = old.triangle_face(triangle).is_some_and(|id| self.contains(id));
            sources.insert((source.primitive, source.triangle), (source.corners, selected));
        }
        let mut result = Self::default();
        for face in 0..new.faces().len() {
            check_cancel(cancel)?;
            let Some(triangles) = new.face_sources(face) else { return Ok(Self::default()); };
            let mut selected = true;
            for source in triangles {
                let Some((corners, active)) = sources.get(&(source.primitive, source.triangle)) else { return Ok(Self::default()); };
                if *corners != source.corners { return Ok(Self::default()); }
                selected &= *active;
            }
            if selected { result.insert(face); }
        }
        Ok(result)
    }

    /// 同一次分配可能同时拆出、合入图元，图元数量不变也会重排。只按写回的真实三角恢复完整编辑面。
    fn after_surface(self, new: &WorldMesh, assigned: &HashSet<(usize, usize)>, cancel: &AtomicBool) -> Result<Self, String> {
        let mut result = Self::default();
        let mut used = 0;
        for face in 0..new.faces().len() {
            check_cancel(cancel)?;
            let Some(triangles) = new.face_sources(face) else { return Ok(Self::default()); };
            if triangles.iter().all(|s| assigned.contains(&(s.primitive, s.triangle))) {
                result.insert(face);
                used += triangles.len();
            }
        }
        Ok(if result.len() == self.len() && used == assigned.len() { result } else { Self::default() })
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().flat_map(|(index, mut word)| {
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
        assert_eq!(SelectionTransfer::Surface(6, selected, receipt).restore(&new, &Default::default())?,
            (MeshElementKind::Face, expected));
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
    selected.combine(&group, false, &Default::default()).unwrap();
    assert_eq!(selected.len(), 67);
    selected.combine(&group, true, &Default::default()).unwrap();
    assert_eq!(selected.len(), 62);
    assert_eq!(selected.len(), selected.iter().count());
    assert_eq!(original.len(), 65);
    selected.combine(&original, true, &Default::default()).unwrap();
    assert!(selected.is_empty());
    assert_eq!(selected.len(), 0);
    assert_eq!(MeshSelection::from(1_u128 << 127).len(), 1);
}

#[test]
fn shift_pick_changes_one_path_without_copying_other_pages() {
    let mut selected = MeshSelection::all(1_000_000);
    let before = selected.clone();
    selected.pick(Some(50_001), true);
    assert_eq!(selected.len(), before.len() - 1);
    assert!(before.contains(50_001) && !selected.contains(50_001));
    let copied = before.0.pages.iter().filter(|&(key, p)| !Arc::ptr_eq(p, &selected.0.pages[key])).count();
    assert_eq!(copied, 1);
    selected.pick(Some(50_001), true);
    assert_eq!(selected, before);

    let ids = [0, 63, 64, 16383, 16384, 65535, 65536, 1 << 30, usize::MAX - 1, usize::MAX];
    let mut sparse: MeshSelection = ids.into_iter().rev().collect();
    assert_eq!(sparse.iter().collect::<Vec<_>>(), ids);
    assert!(!sparse.fits(usize::MAX));
    for &id in ids.iter().rev() { sparse.remove(id); assert!(sparse.fits(id)); }
    assert_eq!(sparse, MeshSelection::default());
}
