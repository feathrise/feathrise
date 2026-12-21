//! 捕获状态机只非阻塞轮询；来源换代、手势未收口和编码失败都不能发布半份运行场景。

use super::{
    EmbeddedSnapshot, EmbeddedSnapshotState,
    capture::{Capture, source_identity},
    encode,
};
use super::resources::SnapshotWorker;
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_scene_model::embedded::ScenePreviewSources;
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, futures::check_ready},
};
use std::sync::Arc;

pub(super) fn busy_reason(world: &World) -> Option<&'static str> {
    (world.get_resource::<ScenePreviewSources>()?.busy_reason)(world)
}

pub fn advance(world: &mut World) {
    let mut state = world.remove_resource::<EmbeddedSnapshotState>().unwrap();
    world.resource_scope(|world, mut worker: Mut<SnapshotWorker>| {
        advance_inner(world, &mut state, &mut worker);
    });
    world.insert_resource(state);
}

fn retire<T: Send + Sync + 'static>(world: &mut World, value: T) {
    world.resource_mut::<AuthoringRetirement>().push(value);
}

fn advance_inner(world: &mut World, state: &mut EmbeddedSnapshotState, worker: &mut SnapshotWorker) {
    let current = state.enabled.then(|| source_identity(world)).flatten();
    if current != worker.source {
        state.revision = state.revision.wrapping_add(1).max(1);
        worker.source = current.clone();
        state.scene_id = current.as_ref().map(|identity| identity.scene_id.0.clone());
        state.error = None;
        if let Some(capture) = worker.capture.take() {
            retire(world, capture);
        }
        // 上一完整字节可以继续作为已显示画面的来源，ready_is_current 明确拒绝用它启动新试玩。
        state.pending = current.is_some();
    }
    if let Some((source, revision, result)) = worker.task.as_mut().and_then(check_ready) {
        worker.task = None;
        if worker.source.as_ref() == Some(&source) && state.revision == revision && state.enabled {
            match result {
                Ok(ready) => {
                    if let Some(previous) = state.ready.replace(ready) {
                        retire(world, previous);
                    }
                    state.pending = false;
                    state.error = None;
                }
                Err(error) => {
                    state.pending = false;
                    state.error = Some(error);
                }
            }
        } else if let Ok(stale) = result {
            retire(world, stale);
        }
    }
    let Some(current) = current else {
        state.pending = false;
        if let Some(previous) = state.ready.take() {
            retire(world, previous);
        }
        return;
    };
    if busy_reason(world).is_some() {
        state.pending = true;
        return;
    }
    if worker.task.is_some() || state.error.is_some() {
        return;
    }
    if state
        .ready
        .as_ref()
        .is_some_and(|ready| ready.author_revision == state.revision)
    {
        state.pending = false;
        return;
    }
    if worker.capture.is_none() {
        match Capture::new(world, current.clone()) {
            Ok(capture) => worker.capture = Some(capture),
            Err(error) => {
                state.pending = false;
                state.error = Some(error);
                return;
            }
        }
    }
    match worker.capture.as_mut().unwrap().step(world) {
        Ok(false) => {
            state.pending = true;
        }
        Err(error) => {
            if let Some(capture) = worker.capture.take() {
                retire(world, capture);
            }
            state.pending = false;
            state.error = Some(error);
        }
        Ok(true) => {
            let capture = worker.capture.take().unwrap();
            let revision = state.revision;
            state.pending = true;
            worker.task = Some(AsyncComputeTaskPool::get().spawn(async move {
                let source = capture.source.clone();
                let scene_id = source.scene_id.0.clone();
                let pose_targets = Arc::new(super::EmbeddedPoseTargets::capture(&capture.manifest));
                let result = encode::encode(capture).map(|bytes| {
                    Arc::new(EmbeddedSnapshot {
                        scene_id,
                        author_revision: revision,
                        bytes: Arc::new(bytes),
                        pose_targets,
                    })
                });
                (source, revision, result)
            }));
        }
    }
}
