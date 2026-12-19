//! 两类来源共用的手势时序。来源核实当前实例和文档，槽负责画面与确认资格。

use std::sync::{Arc, atomic::AtomicBool};

use bevy::prelude::*;
use feathrise_editor_animation_model::{data::AnimationDocument, media::ModelGestureStatus};

use super::{CandidateProgress, CandidateSlot, NodeSurfaces};
use crate::authoring::{AuthoringRetirement, mesh_edit::MeshEditState};

/// 临时位置只能驱动点线面显示；只有完整、仍归当前手势所有的可见文档能进入历史。
pub(crate) enum GestureUpdate {
    Pending,
    Displayed,
    Visible,
    Unchanged,
    Failed(String),
}

impl GestureUpdate {
    /// 等待和临时顶点不签发回执，完整发布、无变化和失败互斥。
    pub(crate) fn into_receipt(self) -> Option<ModelGestureStatus> {
        Some(match self {
            Self::Pending | Self::Displayed => return None,
            Self::Visible => ModelGestureStatus::Visible,
            Self::Unchanged => ModelGestureStatus::Unchanged,
            Self::Failed(error) => ModelGestureStatus::Failed(error),
        })
    }
}

/// 读取同一来源、同一手势的确认结果。即使回执曾经有效，画面已撤回时也不得提交。
pub(crate) fn confirmed_status(status: &ModelGestureStatus, displayed: bool) -> Option<ModelGestureStatus> {
    match status {
        ModelGestureStatus::Visible if displayed => Some(ModelGestureStatus::Visible),
        ModelGestureStatus::Unchanged => Some(ModelGestureStatus::Unchanged),
        ModelGestureStatus::Failed(error) => Some(ModelGestureStatus::Failed(error.clone())),
        _ => None,
    }
}

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateSlot<I, M> {
    /// 交接和手势走同一发布门。资产事件未收口时不得翻转原组，也不得丢弃已准备好的候选。
    pub(crate) fn try_publish(&mut self, world: &mut World, base: &NodeSurfaces, fallback: Entity)
        -> Result<bool, String> {
        let Some(loading) = self.loading() else { return Ok(false); };
        if self.retiring() || !loading.readiness(world, base, false)? { return Ok(false); }
        self.publish(world, fallback)?;
        Ok(true)
    }

    /// 旧画面直到替换或取消才可撤回。退出、无变化和提交失败都要先恢复正确的基础画面。
    pub(crate) fn withdraw(&mut self, world: &mut World, fallback: Entity) -> Result<(), String> {
        self.restore(world, fallback)?;
        self.retire_visible();
        Ok(())
    }
}

impl<I: PartialEq + Clone + Send + Sync + 'static, M: Default + Send + Sync + 'static> CandidateSlot<I, M> {
    /// 新票据先取消旧准备，保留上一次成功画面。确认交接中的空请求不能触发回退。
    pub(crate) fn sync_gesture(&mut self, world: &mut World, requested: Option<&I>, committing: bool,
        fallback: Entity) -> Result<bool, String> {
        if self.loading().is_some_and(|loading| Some(loading.identity()) != requested) {
            self.retire_loading();
            return Ok(false);
        }
        if self.retiring() { return Ok(false); }
        if requested.is_none() && !committing && self.visible().is_some() {
            self.withdraw(world, fallback)?;
            return Ok(false);
        }
        Ok(requested.is_some())
    }

    /// 传播后、输入前均重验同一份凭据。旧手势仍可维持画面，但不能为新手势签发回执。
    pub(crate) fn gesture_proof(&self, world: &World, base: &NodeSurfaces, requested: &I)
        -> Result<GestureUpdate, String> {
        let Some(visible) = self.visible() else { return Ok(GestureUpdate::Pending); };
        if !visible.readiness(world, base, true)? || visible.identity() != requested {
            return Ok(GestureUpdate::Pending);
        }
        Ok(if visible.is_position_preview() { GestureUpdate::Displayed } else { GestureUpdate::Visible })
    }

    /// 连续拖动只更新已有私有副本；即使票据未变，松手后也必须生成完整文档。
    pub(crate) fn prepare_gesture<F>(&mut self, world: &mut World, base: &NodeSurfaces, fallback: Entity,
        node: usize, identity: I, morph: Option<&[f32]>, budget: usize, prepare: impl FnOnce(Arc<AtomicBool>) -> F)
        -> GestureUpdate
    where F: Future<Output = Result<Option<(Arc<AnimationDocument>, M)>, String>> + Send + 'static {
        if self.visible().is_some_and(|candidate| candidate.identity() == &identity
            && (!candidate.is_position_preview() || world.get_resource::<MeshEditState>()
                .is_some_and(|state| state.drag_positions().is_some()))) {
            return GestureUpdate::Pending;
        }
        if self.retiring() { return GestureUpdate::Pending; }
        let positions = if self.loading().is_none() {
            self.try_preview_positions(world, base, node, identity.clone())
        } else { None };
        match positions.unwrap_or_else(|| self.prepare_document(world, base, node, identity, morph, budget, prepare)) {
            Ok(CandidateProgress::Ready) if self.loading().is_none() => GestureUpdate::Displayed,
            Ok(CandidateProgress::Ready | CandidateProgress::Pending) => GestureUpdate::Pending,
            Ok(CandidateProgress::Unchanged) => {
                // 无变化的任务没有生成表面，不占用图元退休槽，避免挡住上一个可见候选的回收。
                let empty = self.loading.take().expect("只有完整文档任务可返回无变化");
                debug_assert!(empty.body.is_none() && empty.task.is_none());
                world.resource_mut::<AuthoringRetirement>().push(empty);
                match self.withdraw(world, fallback) {
                    Ok(()) => GestureUpdate::Unchanged,
                    Err(error) => GestureUpdate::Failed(error),
                }
            }
            Err(error) => {
                self.retire_loading();
                GestureUpdate::Failed(error)
            }
        }
    }

    /// 仅在变换传播后执行。可见画面失效交给来源处理；新候选失败只撤销本次准备。
    pub(crate) fn adopt_gesture(&mut self, world: &mut World, base: &NodeSurfaces, fallback: Entity,
        node: usize, identity: &I) -> Result<GestureUpdate, String> {
        if self.retiring() { return Ok(GestureUpdate::Pending); }
        if let Some(shown) = self.visible() {
            if !shown.readiness(world, base, true)? { return Ok(GestureUpdate::Pending); }
            if self.loading().is_none() && shown.is_position_preview() && shown.identity() != identity {
                // Update 被同帧资产写入阻塞时，收口后只补现有临时组的最后一个落点。
                if let Some(result) = self.try_preview_positions(world, base, node, identity.clone()) {
                    return Ok(match result {
                        Ok(CandidateProgress::Ready) => GestureUpdate::Displayed,
                        Ok(_) => GestureUpdate::Pending,
                        Err(error) => GestureUpdate::Failed(error),
                    });
                }
            }
        }
        if let Some(loading) = self.loading() {
            if loading.identity() != identity { return Ok(GestureUpdate::Pending); }
            match self.try_publish(world, base, fallback) {
                Ok(false) => return Ok(GestureUpdate::Pending),
                Err(error) => {
                    self.retire_loading();
                    return Ok(GestureUpdate::Failed(error));
                }
                Ok(true) => {}
            }
        }
        self.gesture_proof(world, base, identity)
    }
}
