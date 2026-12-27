//! 其他已打开场景的空气墙按修订分帧冻结，在后台验证，不依赖玩法物理状态。

use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_scene_content::{SceneBoundaryCapture, SceneId};
use feathrise_editor_scene_queries::boundary::{BoundaryCheck, BoundaryValidation};
use std::{sync::Arc, task::Poll};

#[derive(Clone, Debug, PartialEq)]
struct Identity {
    scene_id: SceneId,
    revision: u64,
    bounds: Rect,
}

#[derive(Default)]
struct PendingCheck {
    identity: Option<Identity>,
    capture: SceneBoundaryCapture,
    task: Option<Task<(Identity, Result<(), String>)>>, // 取消关闭仍保留CPU槽，直至真正完成。
    ready: Option<(Identity, Result<(), String>)>,
}

pub(super) fn validator() -> BoundaryValidation {
    let mut pending = PendingCheck::default();
    BoundaryValidation(Box::new(move |request| pending.poll(request)))
}

impl PendingCheck {
    fn poll(&mut self, request: BoundaryCheck<'_>) -> Poll<Result<(), String>> {
        let BoundaryCheck { scene_id, revision, bounds, source, document } = request;
        let identity = Identity { scene_id: scene_id.clone(), revision, bounds };
        if self.identity.as_ref() != Some(&identity) {
            self.identity = Some(identity.clone());
            self.capture = default();
            self.ready = None; // 场景/修订/范围变化都不能复用旧校验。
        }
        if let Some(result) = self.task.as_mut().and_then(check_ready) {
            self.task = None;
            if result.0 == identity {
                self.ready = Some(result);
            }
        }
        if let Some((_, result)) = self.ready.as_ref() {
            return Poll::Ready(result.clone());
        }
        if self.task.is_some() {
            return Poll::Pending;
        }
        let document = if let Some(shared) = source
            .filter(|source| source.scene_id.as_ref() == Some(scene_id) && source.revision == revision)
            .and_then(|source| source.document.as_ref())
        {
            Arc::clone(shared)
        } else {
            if !self.capture.step(document, 4096, 64) { return Poll::Pending; }
            let Some(document) = self.capture.take() else { return Poll::Pending; };
            Arc::new(document)
        };
        self.task = Some(AsyncComputeTaskPool::get().spawn(async move {
            let result = document.validate(&identity.scene_id, identity.bounds);
            (identity, result)
        }));
        Poll::Pending
    }
}
