//! 文件和场景共用同一份手势回执。来源只核实当前实例和文档，槽负责显示、确认及撤回。

use std::sync::{Arc, atomic::AtomicBool};

use bevy::prelude::*;
use feathrise_editor_animation_model::data::AnimationDocument;

use super::{CandidateProgress, CandidateSlot, NodeSurfaces};
use crate::authoring::{AuthoringRetirement, source_glbs::SourcePrimitivePositionEdit};

/// 写入历史的文档只能来自通过本帧校验的可见候选。临时位置仅用于绘制。
pub(crate) enum Gesture {
    Pending,
    Displayed,
    Visible(Arc<AnimationDocument>),
    Unchanged,
    Failed(String),
}

impl Gesture {
    pub(crate) fn displayed(&self) -> bool {
        matches!(self, Self::Displayed | Self::Visible(_) | Self::Unchanged)
    }
}

/// 显示凭据不另存票据或文档，二者随实际候选一同换代。无变化和失败没有实体，独自持有来源。
pub(super) enum Receipt<I> {
    Verified,
    Unchanged(I),
    Failed(I, String),
}

impl<I: Send + Sync + 'static> CandidateSlot<I, Option<Arc<AnimationDocument>>> {
    pub(crate) fn gesture(&self, matches: impl Fn(&I) -> bool) -> Gesture {
        match &self.receipt {
            Some(Receipt::Unchanged(id)) if matches(id) => Gesture::Unchanged,
            Some(Receipt::Failed(id, reason)) if matches(id) => Gesture::Failed(reason.clone()),
            Some(Receipt::Verified) => {
                let Some(shown) = self.visible().filter(|shown| matches(shown.identity())) else { return Gesture::Pending; };
                if shown.is_position_preview() { return Gesture::Displayed; }
                shown.metadata().cloned().flatten().map_or(Gesture::Pending, Gesture::Visible)
            }
            _ => Gesture::Pending,
        }
    }
}

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateSlot<I, M> {
    pub(crate) fn invalidate_gesture(&mut self) {
        if matches!(self.receipt, Some(Receipt::Verified)) { self.receipt = None; }
    }

    pub(crate) fn clear_gesture(&mut self, world: &mut World) {
        if let Some(receipt @ (Receipt::Failed(..) | Receipt::Unchanged(_))) = self.receipt.take() {
            world.resource_mut::<AuthoringRetirement>().push(receipt);
        }
    }

    pub(crate) fn fail_gesture(&mut self, world: &mut World, identity: I, error: String) {
        if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
            editor.status = format!("网格表面预览失败：{error}");
        }
        self.receipt = Some(Receipt::Failed(identity, error));
    }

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
    /// 收口后不能二次计算无变化或失败的手势。临时组必须在松手后继续生成正式文档。
    fn finished(&self, id: &I) -> bool {
        match &self.receipt {
            Some(Receipt::Failed(current, _) | Receipt::Unchanged(current)) => current == id,
            Some(Receipt::Verified) => self.visible().is_some_and(|v| v.identity() == id && !v.is_position_preview()),
            _ => false,
        }
    }

    /// 新票据先取消旧准备，保留上一次成功画面。确认交接中的空请求不能触发回退。
    pub(crate) fn sync_gesture(&mut self, world: &mut World, requested: Option<&I>, committing: bool,
        fallback: Entity) -> Result<bool, String> {
        if let Some(Receipt::Unchanged(id) | Receipt::Failed(id, _)) = &self.receipt
            && requested != Some(id) {
            self.clear_gesture(world);
        }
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

    /// 输入前和传播后都要重验。来源暂缺时只收回确认资格，保留上一次完整画面。
    pub(crate) fn verify_gesture(&mut self, world: &World, request: Option<(&NodeSurfaces, &I)>)
        -> Result<(), String> {
        self.invalidate_gesture();
        if let Some((base, requested)) = request && self.receipt.is_none()
            && let Some(shown) = self.visible()
            && shown.identity() == requested && shown.readiness(world, base, true)? {
            self.receipt = Some(Receipt::Verified);
        }
        Ok(())
    }

    /// 连续拖动只更新已有私有副本；即使票据未变，松手后也必须生成完整文档。
    pub(crate) fn prepare_gesture<F>(&mut self, world: &mut World, base: &NodeSurfaces, fallback: Entity,
        node: usize, identity: I, edits: Option<&[SourcePrimitivePositionEdit]>,
        morph: Option<&[f32]>, budget: usize, prepare: impl FnOnce(Arc<AtomicBool>) -> F)
    where F: Future<Output = Result<Option<(Arc<AnimationDocument>, M)>, String>> + Send + 'static {
        if self.finished(&identity) || self.retiring() { return; }
        if self.visible().is_some_and(|candidate| candidate.identity() == &identity
            && (!candidate.is_position_preview() || edits.is_some())) { return; }
        let positions = if self.loading().is_none() {
            self.try_preview_positions(world, base, node, identity.clone(), edits)
        } else { None };
        match positions.unwrap_or_else(|| self.prepare_document(world, base, node, identity.clone(), morph, budget, prepare)) {
            Ok(CandidateProgress::Ready) if self.loading().is_none() => self.receipt = Some(Receipt::Verified),
            Ok(CandidateProgress::Ready | CandidateProgress::Pending) => {}
            Ok(CandidateProgress::Unchanged) => {
                // 无变化的任务没有生成表面，不占用图元退休槽，避免挡住上一个可见候选的回收。
                let empty = self.loading.take().expect("只有完整文档任务可返回无变化");
                debug_assert!(empty.body.is_none() && empty.task.is_none());
                world.resource_mut::<AuthoringRetirement>().push(empty);
                match self.withdraw(world, fallback) {
                    Ok(()) => self.receipt = Some(Receipt::Unchanged(identity)),
                    Err(error) => self.fail_gesture(world, identity, error),
                }
            }
            Err(error) => {
                self.retire_loading();
                self.fail_gesture(world, identity, error);
            }
        }
    }

    /// 仅在变换传播后执行。可见画面失效交给来源处理；新候选失败只撤销本次准备。
    pub(crate) fn adopt_gesture(&mut self, world: &mut World, base: &NodeSurfaces, fallback: Entity,
        node: usize, identity: &I, edits: Option<&[SourcePrimitivePositionEdit]>) -> Result<(), String> {
        if self.finished(identity) || self.retiring() { return Ok(()); }
        if let Some(shown) = self.visible() {
            if !shown.readiness(world, base, true)? { return Ok(()); }
            if self.loading().is_none() && shown.is_position_preview() && shown.identity() != identity {
                // Update 被同帧资产写入阻塞时，收口后只补现有临时组的最后一个落点。
                if let Some(result) = self.try_preview_positions(world, base, node, identity.clone(), edits) {
                    match result {
                        Ok(CandidateProgress::Ready) => self.receipt = Some(Receipt::Verified),
                        Ok(_) => {}
                        Err(error) => self.fail_gesture(world, identity.clone(), error),
                    }
                    return Ok(());
                }
            }
        }
        if let Some(loading) = self.loading() {
            if loading.identity() != identity { return Ok(()); }
            match self.try_publish(world, base, fallback) {
                Ok(false) => return Ok(()),
                Err(error) => {
                    self.retire_loading();
                    self.fail_gesture(world, identity.clone(), error);
                    return Ok(());
                }
                Ok(true) => {}
            }
        }
        self.verify_gesture(world, Some((base, identity)))
    }
}
