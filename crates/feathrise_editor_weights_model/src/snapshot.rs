//! 权重、姿态及原始对照按帧冻结，共用有界分块存储。
use crate::session::Session;
use bevy::prelude::*;
use feathrise_editor_glb_model::weights::{VertexWeights, WeightDocument};
use std::{collections::{BTreeMap, LinkedList}, sync::{Arc, atomic::{AtomicBool, Ordering}}};

pub struct PreviousSurface {
    pub original: Arc<[VertexWeights]>,
    pub selection: Arc<[u32]>,
    pub baseline: Option<Handle<Mesh>>,
}

/// 恢复与编码共用逐帧冻结：每批独立分配，避免扩容时复制整个图元表。
pub struct SurfaceChunks<T> {
    batches: LinkedList<Vec<T>>,
    count: usize,
}

impl<T> Default for SurfaceChunks<T> {
    fn default() -> Self { Self { batches: LinkedList::new(), count: 0 } }
}

#[cfg(any(test, feature = "test-support"))]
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

    pub fn try_push_with(&mut self, value: T, chunk_size: usize,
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
    #[cfg(any(test, feature = "validation", feature = "test-support"))]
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
pub struct Snapshot {
    pub document: Arc<dyn WeightDocument>,
    pub surfaces: SurfaceChunks<PreviousSurface>,
    pub locks: BTreeMap<usize, Arc<Vec<bool>>>,
}

impl Snapshot {
    pub fn new(session: &Session) -> Self {
        Self { document: session.doc.clone(), surfaces: SurfaceChunks::default(), locks: BTreeMap::new() }
    }

    pub fn advance(&mut self, session: &Session, baseline: impl Fn(usize) -> Option<Handle<Mesh>>, cancel: &AtomicBool, budget: usize) -> Result<bool, String> {
        if cancel.load(Ordering::Acquire) { return Err("权重会话恢复已取消".into()); }
        if session.stale || !Arc::ptr_eq(&self.document, &session.doc)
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
                baseline: baseline(index) })
        })
    }
}
