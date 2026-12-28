//! 整体对象只桥接原工具已发布的姿态；引用查找与编码留在原有单飞后台槽。
use super::resources::{EmbeddedAuthorPreviewState, Key, PoseTargetCredit, Version};
use feathrise_editor_scene_model::embedded::ScenePreviewSources;
use feathrise_scene_content::SceneManifestAsset;
use bevy::prelude::*;
use feathrise_scene_content::{
    SceneId, SceneInstanceAuthorPreview, SceneInstanceId, SceneInstancePlacement, SceneTerrainObject,
    TerrainId, TerrainObjectTransform, embedded_author_preview::AuthorPreview,
};
use feathrise_scene::TerrainObjectTransformPreview;
use std::{collections::VecDeque, sync::Arc};

const MAX_EDGES: usize = 32;

#[derive(Clone)]
pub(super) enum FrozenPose {
    Subscene {
        id: SceneInstanceId,
        source: Arc<[SceneInstancePlacement]>,
        active: bool,
    },
    Terrain {
        id: TerrainId,
        source: Option<Arc<[SceneTerrainObject]>>,
        preview: Option<TerrainObjectTransform>,
        active: bool,
    },
}
impl FrozenPose {
    fn target(&self) -> EndTarget {
        match self {
            Self::Subscene { id, .. } => EndTarget::Subscene(id.clone()),
            Self::Terrain { id, .. } => EndTarget::Terrain(id.clone()),
        }
    }
    fn active(&self) -> bool {
        match self {
            Self::Subscene { active, .. } | Self::Terrain { active, .. } => *active,
        }
    }
    fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Subscene { id: a, .. }, Self::Subscene { id: b, .. }) => a == b,
            (Self::Terrain { id: a, .. }, Self::Terrain { id: b, .. }) => a == b,
            _ => false,
        }
    }
    fn same_value(&self, other: &Self) -> bool {
        if !self.same_target(other) || self.active() != other.active() {
            return false;
        }
        match (self, other) {
            (Self::Subscene { source: a, .. }, Self::Subscene { source: b, .. }) => Arc::ptr_eq(a, b),
            (
                Self::Terrain {
                    preview: a,
                    source: sa,
                    ..
                },
                Self::Terrain {
                    preview: b,
                    source: sb,
                    ..
                },
            ) => {
                a == b
                    && (self.active()
                        || match (sa, sb) {
                            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                            (None, None) => true,
                            _ => false,
                        })
            }
            _ => false,
        }
    }
    pub(super) fn encode(self, scene_id: SceneId, revision: u64) -> AuthorPreview {
        match self {
            Self::Subscene { id, source, active } => {
                let pose = source
                    .iter()
                    .find(|value| value.id == id)
                    .map(|value| value.transform);
                AuthorPreview::SubscenePose {
                    scene_id,
                    revision,
                    id,
                    pose,
                    active,
                }
            }
            Self::Terrain {
                id,
                source,
                preview,
                active,
            } => {
                let pose = preview.or_else(|| {
                    source
                        .as_ref()?
                        .iter()
                        .find(|value| value.id == id)
                        .map(|value| value.transform)
                });
                AuthorPreview::TerrainPose {
                    scene_id,
                    revision,
                    id,
                    pose,
                    active,
                }
            }
        }
    }
}

#[derive(Clone)]
pub(super) enum EndTarget {
    Subscene(SceneInstanceId),
    Terrain(TerrainId),
}

impl EndTarget {
    fn authoritative(self, manifest: &SceneManifestAsset) -> FrozenPose {
        match self {
            Self::Subscene(id) => FrozenPose::Subscene {
                id,
                source: manifest.subscenes.clone(),
                active: false,
            },
            Self::Terrain(id) => FrozenPose::Terrain {
                id,
                source: manifest.terrains.clone(),
                preview: None,
                active: false,
            },
        }
    }
}

#[derive(Default)]
pub(super) struct PoseMailbox {
    observed: Option<FrozenPose>,
    queue: VecDeque<(u64, FrozenPose)>,
    ticket: u64,
    retired: Vec<FrozenPose>,
}
impl PoseMailbox {
    #[cfg(feature = "test-support")]
    pub(super) fn pending_count(&self) -> usize { self.queue.len() }

    pub(super) fn clear(&mut self) {
        // 序号不回退。旧正文全部撤下，快照确认后再根据当前源重建。
        self.retired.extend(self.observed.take());
        self.retired
            .extend(self.queue.drain(..).map(|(_, value)| value));
    }
    fn push(&mut self, value: FrozenPose) -> bool {
        if self
            .observed
            .as_ref()
            .is_some_and(|old| old.same_value(&value))
        {
            return true;
        }
        let merge = value.active()
            && self
                .queue
                .back()
                .is_some_and(|(_, last)| last.active() && last.same_target(&value));
        // 为当前笔的可靠结束保留席位；背压时不承认新 Begin，稍后重读原工具当前姿态。
        if !merge
            && self.queue.len()
                >= if value.active() {
                    MAX_EDGES - 1
                } else {
                    MAX_EDGES
                }
        {
            return false;
        }
        let Some(ticket) = self.ticket.checked_add(1) else {
            return false;
        };
        self.ticket = ticket;
        self.retired.extend(self.observed.replace(value.clone()));
        if merge {
            self.retired
                .extend(self.queue.pop_back().map(|(_, value)| value));
        }
        self.queue.push_back((ticket, value));
        true
    }
    fn observe(&mut self, current: Option<FrozenPose>, manifest: &SceneManifestAsset, carried: Option<&EndTarget>) {
        // 新快照首帧只恢复结束职责。同目标仍拖动时直接采用最新姿态，换目标先结束旧目标。
        let end = match &self.observed {
            Some(previous) if previous.active() && current.as_ref().is_none_or(|value| !previous.same_target(value)) => {
                Some(previous.target().authoritative(manifest))
            }
            None => carried.cloned().map(|target| target.authoritative(manifest))
                .filter(|end| current.as_ref().is_none_or(|value| !end.same_target(value))),
            _ => None,
        };
        if let Some(end) = end && !self.push(end) {
            return;
        }
        if let Some(current) = current {
            self.push(current);
        }
    }
    fn acknowledge(&mut self, revision: u64) {
        while self
            .queue
            .front()
            .is_some_and(|(ticket, _)| *ticket <= revision)
        {
            self.retired
                .extend(self.queue.pop_front().map(|(_, value)| value));
        }
    }
    fn capture(&self, key: Key) -> Option<(Key, Version, super::source::Frozen)> {
        let (revision, pose) = self.queue.front()?;
        Some((
            key,
            Version {
                revision: *revision,
                present: pose.active(),
            },
            super::source::Frozen::Pose(pose.clone()),
        ))
    }
}

pub(super) fn remember_sent(state: &mut EmbeddedAuthorPreviewState, sequence: u64) {
    let Some(credit) = state.applied_pose_targets.as_mut() else { return; };
    if credit.pose_flight.is_some() || state.pending_pose_targets.is_some()
        || !state.enabled || credit.session != state.session || credit.generation != state.generation
        || !state.ready.as_ref().is_some_and(|ready| ready.sequence == sequence
            && ready.session == credit.session && ready.generation == credit.generation
            && ready.scene_id == credit.scene_id.as_str())
    {
        return;
    }
    let Some((key, version, _)) = &state.offered else { return; };
    let mailbox = match key {
        Key::SubscenePose => &state.subscene_pose,
        Key::TerrainPose => &state.terrain_pose,
        _ => return,
    };
    // 队首只合并同目标的更新；若已换目标，结束帧必先于新目标。
    if let Some((_, pose)) = mailbox.queue.front() {
        credit.pose_flight = Some((sequence, version.present, pose.target()));
    }
}

pub(super) fn settle_ack(state: &mut EmbeddedAuthorPreviewState) {
    let sequence = state.acknowledged_sequence;
    // 只结算宿主真正送出的姿态，编码就绪或其他作者域的回执均不能改变当前目标。
    let Some(credit) = state.applied_pose_targets.as_mut() else { return; };
    let Some((_, active, target)) = credit.pose_flight.take_if(|(sent, _, _)| *sent == sequence) else {
        return;
    };
    let slot = match target {
        EndTarget::Subscene(_) => &mut credit.subscene_end,
        EndTarget::Terrain(_) => &mut credit.terrain_end,
    };
    *slot = active.then_some(target);
}

/// 只从真实采用记录交接结束职责，连续快照不能带回已经确认的结束帧。
pub(super) fn carry_ends(state: &EmbeddedAuthorPreviewState, next: &mut PoseTargetCredit) {
    let Some(old) = state.pending_pose_targets.as_ref().or(state.applied_pose_targets.as_ref())
        .filter(|old| state.enabled && old.session == next.session
            && old.generation == next.generation && old.scene_id == next.scene_id)
    else { return; };
    let carry = |previous: &Option<EndTarget>| {
        previous.as_ref().filter(|id| match id {
            EndTarget::Subscene(id) => next.targets.subscenes.contains(id),
            EndTarget::Terrain(id) => next.targets.terrains.contains(id),
        }).cloned()
    };
    next.subscene_end = carry(&old.subscene_end);
    next.terrain_end = carry(&old.terrain_end);
}

pub(super) fn observe(world: &World, state: &mut EmbeddedAuthorPreviewState, map: &SceneId) {
    if !state.enabled || state.pending_pose_targets.is_some() {
        return; // 本轮完整快照尚未确认，不能依据旧名单提前编码。
    }
    let Some(draft) = ScenePreviewSources::live_scene(world).filter(|draft| draft.scene_id == map) else {
        return;
    };
    let known = state.applied_pose_targets.as_ref().filter(|known| {
        known.session == state.session
            && known.generation == state.generation
            && &known.scene_id == map
    });
    if let Some((sent, _, _)) = known.and_then(|credit| credit.pose_flight.as_ref())
        && state.ready.as_ref().is_none_or(|ready| ready.sequence != *sent)
    {
        return; // 断源后队首已撤销，待上一帧真实采用再判断旧目标是否仍需结束。
    }
    let subscene = (world.resource::<ScenePreviewSources>().subscene_target)(world);
    let subscene = subscene
        .filter(|id| known.is_some_and(|known| known.targets.subscenes.contains(id)))
        .and_then(|id| {
            world
                .get_resource::<SceneInstanceAuthorPreview>()
                .filter(|source| source.scene_id.as_ref() == Some(map))
                .map(|source| FrozenPose::Subscene {
                    id,
                    source: source.instances.clone(),
                    active: true,
                })
        });
    let terrain = world
        .get_resource::<TerrainObjectTransformPreview>()
        .and_then(|source| source.pose.as_ref())
        .filter(|(owner, id, _)| {
            owner == map && known.is_some_and(|known| known.targets.terrains.contains(id))
        })
        .map(|(_, id, pose)| FrozenPose::Terrain {
            id: id.clone(),
            source: draft.manifest.terrains.clone(),
            preview: Some(*pose),
            active: true,
        });
    state.subscene_pose.observe(subscene, draft.manifest, known.and_then(|k| k.subscene_end.as_ref()));
    state.terrain_pose.observe(terrain, draft.manifest, known.and_then(|k| k.terrain_end.as_ref()));
}

pub(super) fn acknowledge(world: &mut World, state: &mut EmbeddedAuthorPreviewState) {
    for (key, mailbox) in [
        (Key::SubscenePose, &mut state.subscene_pose),
        (Key::TerrainPose, &mut state.terrain_pose),
    ] {
        if let Some(version) = state.acknowledged.get(&key) {
            mailbox.acknowledge(version.revision);
        }
    }
    retire_stale(world, state);
}

pub(super) fn retire_stale(world: &mut World, state: &mut EmbeddedAuthorPreviewState) {
    let (enabled, session, generation) = (state.enabled, state.session, state.generation);
    let stale = |credit: &PoseTargetCredit| {
        !enabled || credit.session != session || credit.generation != generation
    };
    let pending = if state.pending_pose_targets.as_ref().is_some_and(stale) {
        state.pending_pose_targets.take()
    } else {
        None
    };
    let applied = if state.applied_pose_targets.as_ref().is_some_and(stale) {
        state.applied_pose_targets.take()
    } else {
        None
    };
    if pending.is_none()
        && applied.is_none()
        && state.subscene_pose.retired.is_empty()
        && state.terrain_pose.retired.is_empty()
    {
        return;
    }
    world
        .resource_mut::<feathrise_editor_core::retirement::AuthoringRetirement>()
        .push((
            std::mem::take(&mut state.subscene_pose.retired),
            std::mem::take(&mut state.terrain_pose.retired),
            pending,
            applied,
        ));
}

pub(super) fn capture(
    state: &EmbeddedAuthorPreviewState,
    terrain: bool,
) -> Option<(Key, Version, super::source::Frozen)> {
    if terrain {
        state.terrain_pose.capture(Key::TerrainPose)
    } else {
        state.subscene_pose.capture(Key::SubscenePose)
    }
}

#[cfg(test)]
mod tests;
