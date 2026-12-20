//! 仅移动顶点时复用候选图元组。源网格、方向属性、材质和历史都不参与临时写入。

use super::{CandidateLifecycle, CandidateProgress, CandidateSlot, MeshCandidateAsset, NodeSurfaces, PrimitiveEvidence};
use super::super::group_watch;
use crate::authoring::source_glbs::SourcePrimitivePositionEdit;
use bevy::{camera::primitives::Aabb, mesh::VertexAttributeValues, prelude::*};
use bevy::ecs::message::MessageCursor;
use std::{collections::{BTreeMap, HashSet}, sync::{Arc, OnceLock}};
use super::{MeshAssetVersions, MeshGroupVersion, MeshWatchGroup};

/// 私有位置副本也能通过句柄被改写。每批只认本次独占写入产生的事件，收口后按组常数时间检查。
pub(super) struct PositionWatch {
    pub(super) group: MeshWatchGroup,
    ids: HashSet<AssetId<Mesh>>,
    cursor: MessageCursor<AssetEvent<Mesh>>,
    settled: OnceLock<MeshGroupVersion>,
}

impl PositionWatch {
    fn begin<'a>(world: &mut World, watch: &'a mut Option<Self>) -> &'a mut Self {
        let cursor = world.resource::<Messages<AssetEvent<Mesh>>>().get_cursor_current();
        let watch = watch.get_or_insert_with(|| Self {
            group: world.resource_mut::<MeshAssetVersions>().new_group(), ids: default(),
            cursor: default(), settled: default(),
        });
        watch.cursor = cursor;
        watch.settled.take();
        watch
    }

    pub(super) fn verify(&self, world: &World, versions: &MeshAssetVersions) -> Result<(), String> {
        let version = versions.group_version(self.group).ok_or("拖动预览监听已失效")?;
        if let Some(expected) = self.settled.get() {
            if *expected != version { return Err("拖动预览网格已被修改".into()); }
            return Ok(());
        }
        // 共享资产屏障已收口。新副本一次 Added，复用时一次 Modified，同帧追加写也会多出事件。
        let events = world.resource::<Messages<AssetEvent<Mesh>>>();
        let mut cursor = self.cursor.clone();
        if cursor.missed_messages(events) != 0 || cursor.read(events).filter(|event| match event {
            AssetEvent::Added { id } | AssetEvent::Modified { id } | AssetEvent::Removed { id } => self.ids.contains(id),
            _ => false,
        }).count() != self.ids.len() {
            return Err("拖动预览写入期间网格已变化".into());
        }
        let _ = self.settled.set(version);
        Ok(())
    }
}

struct Positions {
    values: Vec<[f32; 3]>,
    flat: bool,
}

struct PositionFrame {
    handles: Vec<Handle<Mesh>>,
    bounds: Arc<Vec<Aabb>>,
    primitives: BTreeMap<usize, Positions>,
}

impl PositionFrame {
    /// 只接管能逐角核实、且在既有图元和字节预算内的静态平移。其他模型继续用完整候选。
    fn prepare(world: &World, base: &NodeSurfaces, edits: &[SourcePrimitivePositionEdit],
        budget: usize, mut bytes: usize) -> Option<Self> {
        if edits.is_empty() || edits.len() > budget || !base.accepts_primitive_count(edits.len())
            || base.requires_unskinned { return None; }
        let meshes = world.get_resource::<Assets<Mesh>>()?;
        let mut handles = vec![Handle::default(); edits.len()];
        let mut bounds = vec![Aabb::default(); edits.len()];
        let mut primitives = BTreeMap::new();
        for (&index, &source) in &base.originals {
            let edit = edits.get(index)?;
            handles[index] = world.get::<Mesh3d>(source)?.0.clone();
            let mesh = meshes.get(&handles[index])?;
            if edit.primitive != index || mesh.has_morph_targets() || edit.local_linear != Mat3::IDENTITY
                || edit.positions.len() != edit.expected_positions.len() { return None; }
            // 首帧会复制材质所需的全部顶点属性。预算按真实数据计算，不按焊接后的点数估计。
            for (_, values) in mesh.try_attributes().ok()? {
                bytes = bytes.checked_sub(values.get_bytes().len())?;
            }
            let indices = mesh.try_indices_option().ok()?;
            if let Some(indices) = indices {
                bytes = bytes.checked_sub(indices.len().checked_mul(4)?)?;
            }
            let VertexAttributeValues::Float32x3(original) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)? else { return None; };
            let positions = Positions::from_edit(original, indices.is_none(), edit)?;
            let first = Vec3::from_array(*positions.values.first()?);
            let (mut lo, mut hi) = (first, first);
            for &p in &positions.values {
                let p = Vec3::from_array(p);
                lo = lo.min(p);
                hi = hi.max(p);
            }
            bounds[index] = Aabb::from_min_max(lo, hi);
            primitives.insert(index, positions);
        }
        Some(Self { handles, bounds: Arc::new(bounds), primitives })
    }
}

impl Positions {
    fn from_edit(original: &[[f32; 3]], non_indexed: bool, edit: &SourcePrimitivePositionEdit) -> Option<Self> {
        // 缺少法线的 GLB 会被加载器沿索引展开为逐三角形的顶点。必须核对旧坐标再沿同一映射写入。
        let flat = original.len() != edit.positions.len();
        if flat && (!non_indexed || original.len() != edit.expected_indices.len() || !original.len().is_multiple_of(3)) {
            return None;
        }
        let mut values = Vec::with_capacity(original.len());
        for (i, old) in original.iter().enumerate() {
            let corner = if flat { edit.expected_indices[i] as usize } else { i };
            if *old != edit.expected_positions.get(corner)?.to_array() { return None; }
            values.push(edit.positions[corner].to_array());
        }
        Some(Self { values, flat })
    }
}

impl PrimitiveEvidence {
    pub(super) fn displayed_mesh(&self) -> &Handle<Mesh> {
        self.preview.as_ref().unwrap_or(&self.mesh)
    }
}

impl<I: Clone + Send + Sync + 'static, M: Default + Send + Sync + 'static> CandidateSlot<I, M> {
    /// 场景实例与独立标签共用调度预算。超出预算时继续异步准备，不限制模型大小。
    pub(super) fn try_preview_positions(&mut self, world: &mut World, base: &NodeSurfaces, node: usize, identity: I)
        -> Option<Result<CandidateProgress, String>> {
        let edits = world.get_resource::<crate::authoring::mesh_edit::MeshEditState>()?.drag_positions()?;
        let frame = PositionFrame::prepare(world, base, edits, super::super::BUDGET, 256 * 1024)?;
        Some(self.preview_positions(world, base, node, identity, frame))
    }


    /// 首帧沿用已核验的来源资产。未能一次准备完整组时交给退休槽，松手不能误发布半成品。
    fn preview_positions(&mut self, world: &mut World, base: &NodeSurfaces, node: usize,
        identity: I, mut frame: PositionFrame) -> Result<CandidateProgress, String> {
        if let Some(active) = self.visible.as_mut().filter(|candidate| candidate.is_position_preview()) {
            let updated = active.update_positions(world, base, identity, frame, true)?;
            return Ok(if updated { CandidateProgress::Ready } else { CandidateProgress::Pending });
        }
        let asset = MeshCandidateAsset::from_handles(node, std::mem::take(&mut frame.handles));
        if !self.start_with(|| CandidateLifecycle::from_asset(world, identity.clone(), asset,
            base.node, frame.bounds.clone(), M::default())) { return Ok(CandidateProgress::Pending); }
        let candidate = self.loading.as_mut().unwrap();
        // 静态图元各消耗一个工作单元，最后一次迭代只检查组是否完整。
        let progress = candidate.advance(world, base, node, base.node, None, frame.primitives.len() + 1)?;
        if matches!(progress, CandidateProgress::Ready)
            && candidate.update_positions(world, base, identity, frame, false)? {
            return Ok(CandidateProgress::Ready);
        }
        self.retire_loading();
        Ok(CandidateProgress::Pending)
    }
}

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateLifecycle<I, M> {
    pub(crate) fn is_position_preview(&self) -> bool {
        self.body.as_ref().and_then(|body| body.surface.proof.items.values().next())
            .is_some_and(|item| item.preview.is_some())
    }

    /// 同一独占系统内先核完整组再更新，每个图元只在首次拖动时复制一次 Mesh。
    /// 预览没有作者草稿，不能作为确认回执或写回来源。最终候选仍须走原发布校验。
    fn update_positions(&mut self, world: &mut World, base: &NodeSurfaces,
        identity: I, frame: PositionFrame, visible: bool) -> Result<bool, String> {
        group_watch::flush(world);
        if !self.readiness(world, base, visible)? { return Ok(false); }
        let surface = &mut self.body.as_mut().unwrap().surface;
        let items = &mut surface.proof.items;
        let meshes = world.resource::<Assets<Mesh>>();
        if items.len() != frame.primitives.len() || items.iter().any(|(index, item)| {
            !frame.primitives.contains_key(index) || meshes.get(&item.source_mesh).is_none()
                || meshes.get(item.displayed_mesh()).is_none()
                || item.child.is_none_or(|child| world.get::<Aabb>(child) != Some(&item.bounds)
                    || world.get::<Mesh3d>(child).is_none_or(|mesh| mesh.0 != *item.displayed_mesh()))
        }) { return Err("移动预览的图元已被接管".into()); }

        let watch = PositionWatch::begin(world, &mut surface.proof.positions);
        for (index, positions) in frame.primitives {
            let item = items.get_mut(&index).unwrap();
            let child = item.child.unwrap();
            let mut meshes = world.resource_mut::<Assets<Mesh>>();
            let update = |mesh: &mut Mesh| {
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.values);
                mesh.final_aabb = None;
                if positions.flat { mesh.compute_flat_normals(); }
            };
            let handle = if let Some(handle) = &item.preview {
                update(&mut meshes.get_mut(handle.id()).unwrap());
                handle
            } else {
                let mut copy = meshes.get(&item.source_mesh).unwrap().clone();
                update(&mut copy);
                let handle = item.preview.insert(meshes.add(copy));
                watch.ids.insert(handle.id());
                world.resource_mut::<MeshAssetVersions>().watch_group(watch.group, handle.id());
                handle
            };
            item.bounds = frame.bounds[index];
            world.get_mut::<Mesh3d>(child).unwrap().0 = handle.clone();
            *world.get_mut::<Aabb>(child).unwrap() = item.bounds;
            group_watch::accept_write(world, child);
        }
        surface.bounds = frame.bounds;
        self.identity = identity;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translate_first(points: Vec<Vec3>, indices: Vec<u32>) -> SourcePrimitivePositionEdit {
        let mut moved = points.clone();
        moved[0] += Vec3::X;
        SourcePrimitivePositionEdit {
            primitive: 0, expected_positions: points.into(), expected_indices: indices.into(),
            positions: moved.into(), local_linear: Mat3::IDENTITY, affected: vec![0].into(),
            mirrored: Default::default(), weighted: Default::default(),
        }
    }

    #[test]
    fn expanded_corners_follow_the_same_source_vertex_and_reject_stale_positions() {
        let edit = translate_first(vec![Vec3::ZERO, Vec3::X, Vec3::ONE, Vec3::Y], vec![0,1,2,0,2,3]);
        let mut old: Vec<_> = edit.expected_indices.iter().map(|&i| edit.expected_positions[i as usize].to_array()).collect();
        let positions = Positions::from_edit(&old, true, &edit).unwrap();
        assert!(positions.flat);
        assert_eq!(positions.values[0], Vec3::X.to_array());
        assert_eq!(positions.values[3], positions.values[0]);
        assert!(Positions::from_edit(&old, false, &edit).is_none());
        old[3] = Vec3::Z.to_array();
        assert!(Positions::from_edit(&old, true, &edit).is_none());
    }

    #[test]
    fn drag_mesh_is_private_bounded_and_not_authoritative_geometry() {
        check_private_mesh(false);
        check_private_mesh(true);
    }

    fn check_private_mesh(same_frame: bool) {
        let (mut app, base, mut candidate, source, child) = super::super::tests::single_fixture(());
        let world = app.world_mut();
        let original = world.get::<Mesh3d>(source).unwrap().0.clone();
        let mesh = world.resource::<Assets<Mesh>>().get(&original).unwrap();
        let VertexAttributeValues::Float32x3(points) = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() else { panic!() };
        let edit = translate_first(points.iter().copied().map(Vec3::from_array).collect(),
            mesh.indices().unwrap().iter().map(|i| i as u32).collect());
        let edits = std::slice::from_ref(&edit);
        assert!(PositionFrame::prepare(world, &base, edits, 1, 1).is_none());
        let frame = PositionFrame::prepare(world, &base, edits, 1, 256 * 1024).unwrap();
        assert!(candidate.update_positions(world, &base, (), frame, false).unwrap());
        let preview = world.get::<Mesh3d>(child).unwrap().0.clone();
        assert_ne!(preview, original);
        assert_eq!(world.get::<Mesh3d>(source).unwrap().0, original);
        assert!(candidate.is_position_preview() && candidate.geometry(0).is_none());
        let meshes = world.resource::<Assets<Mesh>>();
        for (handle, expected) in [(&original, &edit.expected_positions), (&preview, &edit.positions)] {
            let mesh = meshes.get(handle).unwrap();
            let VertexAttributeValues::Float32x3(points) = mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() else { panic!() };
            assert!(points.iter().copied().map(Vec3::from_array).eq(expected.iter().copied()));
        }
        let mut slot = CandidateSlot { loading: Some(candidate), ..default() };
        app.update();
        let world = app.world_mut();
        use super::super::Gesture;
        slot.adopt_gesture(world, &base, base.group, 0, &()).unwrap();
        assert!(matches!(slot.gesture(|_| true), Gesture::Displayed));
        slot.verify_gesture(world, Some((&base, &()))).unwrap();
        assert!(matches!(slot.gesture(|_| true), Gesture::Displayed),
            "临时位置能显示但不能成为确认回执");

        // 连续更新仍用同一副本，收口后不接受外部通过原句柄的写入。
        let frame = PositionFrame::prepare(world, &base, edits, 1, 256 * 1024).unwrap();
        assert!(slot.visible.as_mut().unwrap().update_positions(world, &base, (), frame, true).unwrap());
        assert_eq!(world.get::<Mesh3d>(child).unwrap().0, preview);
        if !same_frame {
            app.update();
            slot.verify_gesture(app.world(), Some((&base, &()))).unwrap();
        }
        app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&preview).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[4.0_f32; 3]; 3]);
        app.update();
        assert!(slot.verify_gesture(app.world(), Some((&base, &()))).is_err());
        assert!(!matches!(slot.gesture(|_| true), Gesture::Displayed));
        assert!(slot.visible.as_mut().unwrap().body.as_mut().unwrap().surface.proof.retire(app.world_mut(), 1));
        assert!(app.world().resource::<MeshAssetVersions>().pair(preview.id(), preview.id()).is_none());
    }
}
