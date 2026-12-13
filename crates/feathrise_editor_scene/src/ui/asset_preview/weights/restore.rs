//! 权重会话换代时冻结旧选区，并按真实关节节点恢复锁定和原始对照。

use super::{preview::WeightPreview, resources::{PreparedSession, Session}};
use bevy::prelude::*;
use feathrise_editor_glb_model::weights::{EditRequest, Operation, Skin, VertexWeights, WeightDocument};
use std::{collections::{BTreeMap, HashMap, LinkedList}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

struct PreviousSurface {
    original: Arc<[VertexWeights]>,
    selection: Arc<[u32]>,
    baseline: Option<Handle<Mesh>>,
}

/// 恢复与编码共用逐帧冻结：每批独立分配，避免扩容时复制整个图元表。
pub(super) struct SurfaceChunks<T> {
    batches: LinkedList<Vec<T>>,
    count: usize,
}

impl<T> Default for SurfaceChunks<T> {
    fn default() -> Self { Self { batches: LinkedList::new(), count: 0 } }
}

#[cfg(test)]
impl<T> From<Vec<T>> for SurfaceChunks<T> {
    fn from(values: Vec<T>) -> Self {
        let count = values.len();
        let mut batches = LinkedList::new();
        if !values.is_empty() { batches.push_back(values); }
        Self { batches, count }
    }
}

impl<T> SurfaceChunks<T> {
    /// 预览目录沿用冻结快照的分块结构；每次只分配一小块，扩展不复制已有图元。
    pub fn push(&mut self, value: T, chunk_size: usize) {
        self.try_push(value, chunk_size).expect("无法为预览图元分配固定块");
    }

    /// 姿态采样必须能在块分配失败时保留已有结果，由调用方撤销并后台回收。
    pub fn try_push(&mut self, value: T, chunk_size: usize) -> Result<(), String> {
        self.try_push_with(value, chunk_size, |batch, count|
            batch.try_reserve_exact(count).map_err(|_| "无法冻结权重图元".into()))
    }

    fn try_push_with(&mut self, value: T, chunk_size: usize,
        reserve: impl FnOnce(&mut Vec<T>, usize) -> Result<(), String>) -> Result<(), String> {
        if chunk_size == 0 { return Err("权重图元块大小无效".into()); }
        if self.batches.back().is_none_or(|batch| batch.len() >= chunk_size) {
            let mut batch = Vec::new();
            reserve(&mut batch, chunk_size)?;
            self.batches.push_back(batch);
        }
        self.batches.back_mut().expect("已创建图元块").push(value);
        self.count += 1;
        Ok(())
    }

    pub fn pop(&mut self) -> Option<T> {
        let batch = self.batches.back_mut()?;
        let value = batch.pop()?;
        self.count -= 1;
        if batch.is_empty() { self.batches.pop_back(); }
        Some(value)
    }

    pub fn len(&self) -> usize { self.count }
    pub fn is_empty(&self) -> bool { self.count == 0 }
    #[cfg(any(test, feature = "validation"))]
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &T> { self.batches.iter().flat_map(|batch| batch.iter()) }
    pub fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut T> { self.batches.iter_mut().flat_map(|batch| batch.iter_mut()) }

    pub fn advance(&mut self, total: usize, budget: usize,
        mut capture: impl FnMut(usize) -> Result<T, String>) -> Result<bool, String> {
        let end = self.count.saturating_add(budget).min(total);
        let mut batch = Vec::new();
        batch.try_reserve_exact(end - self.count).map_err(|_| "无法冻结权重图元")?;
        for index in self.count..end { batch.push(capture(index)?); }
        self.count = end;
        if !batch.is_empty() { self.batches.push_back(batch); }
        Ok(end == total)
    }

    pub fn into_batches(self) -> LinkedList<Vec<T>> { self.batches }
}

/// 只冻结已有共享数组的所有权；创建过程由现有单槽按帧预算推进。
pub(super) struct Snapshot {
    document: Arc<dyn WeightDocument>,
    surfaces: SurfaceChunks<PreviousSurface>,
    locks: BTreeMap<usize, Arc<Vec<bool>>>,
}

impl Snapshot {
    pub fn new(session: &Session) -> Self {
        Self { document: session.doc.clone(), surfaces: SurfaceChunks::default(), locks: BTreeMap::new() }
    }

    pub fn advance(&mut self, session: &Session, draw: &WeightPreview, cancel: &AtomicBool, budget: usize) -> Result<bool, String> {
        self.advance_inner(session, draw, cancel, budget, false)
    }

    /// 场景自身保存会触发 GLTF 热重载；仅已确认的场景历史允许冻结旧设置，随后仍要核对文件摘要。
    pub fn advance_scene(&mut self, session: &Session, draw: &WeightPreview, cancel: &AtomicBool, budget: usize) -> Result<bool, String> {
        self.advance_inner(session, draw, cancel, budget, true)
    }

    fn advance_inner(&mut self, session: &Session, draw: &WeightPreview, cancel: &AtomicBool, budget: usize,
        allow_stale: bool) -> Result<bool, String> {
        active(cancel)?;
        if session.stale && !allow_stale || !Arc::ptr_eq(&self.document, &session.doc)
            || session.doc.surface_count() != session.drafts.len()
        { return Err("权重会话已换代，保留原草稿并重新读取".into()); }
        let locks = &mut self.locks;
        self.surfaces.advance(session.drafts.len(), budget, |index| {
            let surface = session.doc.surface(index);
            let draft = &session.drafts[index];
            let current = session.locks.get(&surface.skin.index).ok_or("旧蒙皮缺少锁定表")?;
            if let Some(previous) = locks.get(&surface.skin.index) {
                if !Arc::ptr_eq(previous, current) { return Err("冻结期间骨骼锁定已变化".into()); }
            } else { locks.insert(surface.skin.index, current.clone()); }
            Ok(PreviousSurface { original: draft.original.clone(), selection: draft.selection.clone(),
                baseline: draw.baseline(index) })
        })
    }
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("权重会话恢复已取消".into()) } else { Ok(()) }
}

struct Mapping {
    slots: Vec<usize>,
    unchanged: bool,
    locks: Arc<Vec<bool>>,
}

/// 槽编号可以变化，节点身份不能变化；锁和原始权重使用同一双射。
fn mapping(old: &Skin, new: &Skin, locks: &Arc<Vec<bool>>, cancel: &AtomicBool) -> Result<Mapping, String> {
    if old.joints.len() != new.joints.len() || locks.len() != old.joints.len() {
        return Err("蒙皮关节数量已变化，不能继承旧对照".into());
    }
    let mut by_node = HashMap::new();
    by_node.try_reserve(new.joints.len()).map_err(|_| "无法建立关节节点索引")?;
    for (slot, joint) in new.joints.iter().enumerate() {
        if slot % 256 == 0 { active(cancel)?; }
        if by_node.insert(joint.node, slot).is_some() { return Err("新蒙皮含重复关节节点".into()); }
    }
    let mut slots = Vec::new();
    slots.try_reserve_exact(old.joints.len()).map_err(|_| "无法建立关节槽映射")?;
    let mut unchanged = true;
    let mut mapped_locks = Vec::new();
    mapped_locks.try_reserve_exact(old.joints.len()).map_err(|_| "无法恢复关节锁定表")?;
    while mapped_locks.len() < old.joints.len() {
        active(cancel)?;
        mapped_locks.resize(mapped_locks.len().saturating_add(4096).min(old.joints.len()), false);
    }
    for (slot, joint) in old.joints.iter().enumerate() {
        if slot % 256 == 0 { active(cancel)?; }
        let target = by_node.remove(&joint.node).ok_or("蒙皮关节节点已变化，不能继承旧对照")?;
        slots.push(target);
        unchanged &= target == slot;
        mapped_locks[target] = locks[slot];
    }
    Ok(Mapping { slots, unchanged, locks: if unchanged { locks.clone() } else { Arc::new(mapped_locks) } })
}

/// 后台完整准备后才允许新会话采用；只对确实换序的 skin 重建对照网格。
pub(super) fn prepare(snapshot: Snapshot, next: &mut PreparedSession, cancel: &AtomicBool) -> Result<(), String> {
    active(cancel)?;
    if snapshot.surfaces.count != snapshot.document.surface_count()
        || snapshot.surfaces.count != next.doc.surface_count()
    { return Err("权重图元数量已变化，不能继承旧对照".into()); }
    // 句柄表在后台按完整图元数预留，主线程之后仅逐个登记新网格。
    next.baseline_handles.try_reserve(snapshot.surfaces.count).map_err(|_| "无法为原始对照分配句柄表")?;
    let Snapshot { document, surfaces, locks: old_locks, .. } = snapshot;
    let mut mappings = BTreeMap::<(usize, usize), Mapping>::new();
    let mut locks = BTreeMap::<usize, Arc<Vec<bool>>>::new();
    for (index, prior) in surfaces.into_batches().into_iter().flatten().enumerate() {
        active(cancel)?;
        let old = document.surface(index);
        let new = next.doc.surface(index);
        if (old.node, old.primitive, old.original.len()) != (new.node, new.primitive, new.original.len())
            || prior.original.len() != new.original.len()
        { return Err("权重图元身份已变化，不能继承旧对照".into()); }
        let key = (old.skin.index, new.skin.index);
        if !mappings.contains_key(&key) {
            let prior_locks = old_locks.get(&old.skin.index).ok_or("旧蒙皮缺少锁定表")?;
            mappings.insert(key, mapping(&old.skin, &new.skin, prior_locks, cancel)?);
        }
        let map = &mappings[&key];
        if let Some(previous) = locks.get(&new.skin.index) {
            if !Arc::ptr_eq(previous, &map.locks) && !same_locks(previous, &map.locks, cancel)? {
                return Err("合并的蒙皮锁定状态不一致".into());
            }
        } else { locks.insert(new.skin.index, map.locks.clone()); }
        let original = if map.unchanged {
            prior.original.clone()
        } else {
            let mut original = Vec::new();
            original.try_reserve_exact(prior.original.len()).map_err(|_| "无法恢复原始权重")?;
            for (row, source) in prior.original.iter().enumerate() {
                if row % 4096 == 0 { active(cancel)?; }
                let mut vertex = *source;
                for joint in &mut vertex.joints {
                    *joint = *map.slots.get(*joint).ok_or("旧权重引用了无效关节")?;
                }
                original.push(vertex);
            }
            original.into()
        };
        if map.unchanged && let Some(baseline) = prior.baseline {
            next.baseline_handles.insert(index, baseline);
        } else if !map.unchanged || !same_weights(&original, &new.original, cancel)? {
            let result = next.doc.prepare(EditRequest { surface: index, before: new.original.clone(),
                selection: Arc::from([]), joint: 0, operation: Operation::History(original.clone()),
                heat_peers: Vec::new() }, cancel)?;
            let mesh = result.shaded.ok_or("无法生成换序后的原始对照网格")?;
            next.baseline_meshes.push((index, mesh));
        }
        next.drafts[index].original = original;
        next.drafts[index].selection = prior.selection.clone();
    }
    next.locks = locks;
    next.restored_from = Some(document);
    active(cancel)
}

fn same_weights(a: &[VertexWeights], b: &[VertexWeights], cancel: &AtomicBool) -> Result<bool, String> {
    if a.len() != b.len() { return Ok(false); }
    for (left, right) in a.chunks(4096).zip(b.chunks(4096)) {
        active(cancel)?;
        if left != right { return Ok(false); }
    }
    Ok(true)
}

fn same_locks(a: &[bool], b: &[bool], cancel: &AtomicBool) -> Result<bool, String> {
    if a.len() != b.len() { return Ok(false); }
    for (left, right) in a.chunks(4096).zip(b.chunks(4096)) {
        active(cancel)?;
        if left != right { return Ok(false); }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::resources::Key;
    use feathrise_editor_animation_model::{data::AnimationDocument, resources::ModelEditOwner};
    use feathrise_editor_glb_model::weights::{Joint, Prepared, SurfaceInfo};

    #[test]
    fn surface_chunks_capture_once_per_budget_and_preserve_shared_identity() {
        let values: Vec<Arc<usize>> = (0..513).map(Arc::new).collect();
        let mut chunks = SurfaceChunks::default();
        let mut seen = Vec::new();
        for expected in [256, 512, 513] {
            let complete = chunks.advance(values.len(), 256, |index| {
                seen.push(index);
                Ok(values[index].clone())
            }).unwrap();
            assert_eq!(seen.len(), expected);
            assert_eq!(complete, expected == values.len());
        }
        let frozen: Vec<_> = chunks.into_batches().into_iter().flatten().collect();
        assert_eq!(seen, (0..values.len()).collect::<Vec<_>>());
        assert!(frozen.iter().zip(&values).all(|(left, right)| Arc::ptr_eq(left, right)));
        let mut failed = SurfaceChunks::<usize>::default();
        assert!(failed.advance(4, 4, |index| if index == 2 { Err("取消".into()) } else { Ok(index) }).is_err());
        assert_eq!(failed.count, 0); // 未完成批次不可伪装成已冻结版本。
    }

    #[test]
    fn failed_chunk_reservation_preserves_previous_samples_and_allows_retry() {
        let mut chunks = SurfaceChunks::default();
        chunks.try_push(7, 1).unwrap();
        let failed = chunks.try_push_with(8, 1, |_, _| Err("模拟固定块分配失败".into()));
        assert!(failed.is_err());
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks.iter().copied().collect::<Vec<_>>(), vec![7]);
        chunks.try_push(9, 1).unwrap();
        assert_eq!(chunks.iter().copied().collect::<Vec<_>>(), vec![7, 9]);
        let mut overflow = SurfaceChunks::default();
        assert!(overflow.try_push(1_u64, usize::MAX).is_err(), "真实容量溢出必须返回错误");
        assert!(overflow.is_empty());
    }

    struct TestDoc(SurfaceInfo);
    impl WeightDocument for TestDoc {
        fn surface_count(&self) -> usize { 1 }
        fn surface(&self, _: usize) -> &SurfaceInfo { &self.0 }
        fn rigid_count(&self) -> usize { 0 }
        fn rigid_primitive(&self, _: usize) -> (usize, usize) { unreachable!() }
        fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
        fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
        fn prepare(&self, request: EditRequest, _: &AtomicBool) -> Result<Prepared, String> {
            let Operation::History(weights) = request.operation else { return Err("测试仅处理对照网格".into()) };
            let mesh = || Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::MAIN_WORLD);
            let mut shaded = mesh();
            let joints = weights.iter().map(|row| {
                let [a, b, c, d] = row.joints;
                let slot = |joint| u16::try_from(joint).map_err(|_| "测试对照关节槽溢出".to_string());
                Ok([slot(a)?, slot(b)?, slot(c)?, slot(d)?])
            }).collect::<Result<Vec<_>, String>>()?;
            shaded.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, bevy::mesh::VertexAttributeValues::Uint16x4(joints));
            Ok(Prepared { surface: request.surface, joint: request.joint, weights, selection: request.selection,
                picked_vertex: None, shaded: Some(shaded), heat: mesh(), peer_heat: Vec::new(), changed: 0 })
        }
        fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> { unreachable!() }
    }

    fn skin(index: usize, nodes: &[usize]) -> Skin {
        Skin { index, joints: nodes.iter().map(|&node| Joint { node, name: String::new(), parent: None,
            opposite: None, rest: Vec3::ZERO }).collect(), inverse_bindposes: Vec::new(), mirror: None }
    }

    #[test]
    fn joint_mapping_keeps_locked_node_through_a_wide_reordering_and_cancels() {
        let nodes: Vec<_> = (0..70_001).collect();
        let old = skin(0, &nodes);
        let mut reordered = nodes.clone();
        reordered.swap(0, 70_000);
        let new = skin(1, &reordered);
        let mut locks = vec![false; nodes.len()];
        locks[70_000] = true;
        let cancel = AtomicBool::new(false);
        let map = mapping(&old, &new, &Arc::new(locks), &cancel).unwrap();
        assert!(!map.unchanged && map.locks[0] && !map.locks[70_000]);
        assert_eq!((map.slots[0], map.slots[70_000]), (70_000, 0));
        cancel.store(true, Ordering::Release);
        assert!(mapping(&old, &new, &map.locks, &cancel).is_err());
        let mut missing = new;
        missing.joints[0].node = 70_001;
        cancel.store(false, Ordering::Release);
        assert!(mapping(&old, &missing, &map.locks, &cancel).is_err());
    }

    #[test]
    fn snapshot_restores_selection_locks_and_original_mesh_by_joint_node() {
        let row = VertexWeights { joints: [0, 1, 0, 0], weights: [0.75, 0.25, 0.0, 0.0] };
        let doc = |skin: Skin| -> Arc<dyn WeightDocument> { Arc::new(TestDoc(SurfaceInfo {
            node: 5, mesh: 0, primitive: 0, name: String::new(), skin: Arc::new(skin), original: vec![row].into(),
        })) };
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes()); bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        let source = Arc::new(AnimationDocument::from_glb_bytes(std::path::Path::new("fixture.glb"), bytes).unwrap());
        let key = Key { root: Default::default(), path: "fixture.glb".into(), tab: 1, scene: None };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 1 };
        let mut old = Session::new(key.clone(), Handle::default(), doc(skin(0, &[11, 12])), source.clone(), owner);
        old.drafts[0].selection = Arc::from([0]);
        old.locks.insert(0, Arc::new(vec![true, false]));
        let token = AtomicBool::new(false);
        let mut snapshot = Snapshot::new(&old);
        let draw = WeightPreview::default();
        assert!(!snapshot.advance(&old, &draw, &token, 0).unwrap());
        let other = Session::new(key, Handle::default(), doc(skin(0, &[11, 12])), source, owner);
        assert!(snapshot.advance(&other, &draw, &token, 1).is_err(), "相同编号不能认领另一文档的快照");
        assert!(snapshot.advance(&old, &draw, &token, 1).unwrap());
        let mut next = PreparedSession::new(doc(skin(1, &[12, 11])), &token).unwrap();
        prepare(snapshot, &mut next, &token).unwrap();
        assert_eq!(next.drafts[0].selection.as_ref(), &[0]);
        assert_eq!(next.drafts[0].original[0].joints, [1, 0, 1, 1]);
        assert_eq!(next.drafts[0].original[0].weights, row.weights);
        assert_eq!(next.locks[&1].as_slice(), &[false, true]);
        let (surface, mesh) = next.baseline_meshes.pop().expect("换序必须重建对照网格");
        assert_eq!(surface, 0);
        let bevy::mesh::VertexAttributeValues::Uint16x4(joints) = mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).unwrap()
            else { panic!("对照网格缺少 u16 关节槽") };
        assert_eq!(joints[0], [1, 0, 1, 1]);
        assert!(next.restored_from.as_ref().is_some_and(|document| Arc::ptr_eq(document, &old.doc)));
    }

    #[test]
    fn snapshot_is_bounded_and_rejects_a_changed_lock_table() {
        struct Many(TestDoc);
        impl WeightDocument for Many {
            fn surface_count(&self) -> usize { 513 }
            fn surface(&self, _: usize) -> &SurfaceInfo { &self.0.0 }
            fn rigid_count(&self) -> usize { 0 }
            fn rigid_primitive(&self, _: usize) -> (usize, usize) { unreachable!() }
            fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
            fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
            fn prepare(&self, _: EditRequest, _: &AtomicBool) -> Result<Prepared, String> { unreachable!() }
            fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> { unreachable!() }
        }
        let info = SurfaceInfo { node: 0, mesh: 0, primitive: 0, name: String::new(),
            skin: Arc::new(skin(0, &[11])), original: Arc::from([]) };
        let doc: Arc<dyn WeightDocument> = Arc::new(Many(TestDoc(info)));
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes()); bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        let source = Arc::new(AnimationDocument::from_glb_bytes(std::path::Path::new("fixture.glb"), bytes).unwrap());
        let key = Key { root: Default::default(), path: "fixture.glb".into(), tab: 1, scene: None };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 1 };
        let mut old = Session::new(key, Handle::default(), doc, source, owner);
        let draw = WeightPreview::default();
        let token = AtomicBool::new(false);
        let mut snapshot = Snapshot::new(&old);
        assert!(!snapshot.advance(&old, &draw, &token, 256).unwrap());
        assert_eq!(snapshot.surfaces.count, 256);
        old.locks.insert(0, Arc::new(vec![false]));
        assert!(snapshot.advance(&old, &draw, &token, 256).is_err());
        let mut snapshot = Snapshot::new(&old);
        assert!(!snapshot.advance(&old, &draw, &token, 256).unwrap());
        assert!(!snapshot.advance(&old, &draw, &token, 256).unwrap());
        assert!(snapshot.advance(&old, &draw, &token, 256).unwrap());
        assert_eq!(snapshot.surfaces.count, 513);
        token.store(true, Ordering::Release);
        assert!(snapshot.advance(&old, &draw, &token, 256).is_err());
    }
}
