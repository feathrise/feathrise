//! 对照进入预览时的可靠回执和作者现有快照。只读小型身份，不访问磁盘或保留场景内容。

use super::{ConnectionState, EmbeddedStatus, connection_state, resources::Runtime};
use crate::viewport_mode::{ViewportMode, ViewportModeState};
use bevy::prelude::World;
use feathrise_editor_embedded_preview::embedded_snapshot::{self, EmbeddedSnapshotState};
use feathrise_editor_scene::standalone::embedded_sources::has_unsaved_scene_motion;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreviewMatch {
    Current,
    Changed,
    MotionUnsaved,
    Unconfirmed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PreviewVersion<'a> {
    pub scene_id: Option<&'a str>,
    pub revision: u64,
    pub draft_scene_id: Option<&'a str>,
    pub draft_revision: u64,
    pub state: PreviewMatch,
}

/// 只有稳定预览才有可对照的版本。返回、重连和退出都不能沿用上次预览的采用结果。
pub(crate) fn preview_version(world: &World) -> Option<PreviewVersion<'_>> {
    let status = world.get_resource::<EmbeddedStatus>()?;
    let runtime = world.get_non_send::<Runtime>()?;
    let applied = runtime.playing_snapshot.as_ref()?;
    if !status.playing || runtime.pending_edit || runtime.exit_requested
        || world.get_resource::<ViewportModeState>()?.selected != ViewportMode::EmbeddedWorld
        || connection_state(world) != ConnectionState::Connected
        || runtime.identity.as_ref() != Some(&applied.identity) || status.world_id != applied.world_id
        || status.applied_revision != applied.revision
    {
        return None;
    }
    let draft = world.get_resource::<EmbeddedSnapshotState>()?;
    if !draft.enabled || (applied.scene_id.is_none() && draft.scene_id.is_none()) {
        return None;
    }
    let scene_id = applied.scene_id.as_deref();
    let draft_scene_id = draft.scene_id.as_deref();
    let state = compare_versions(
        (scene_id, applied.revision),
        (draft_scene_id, draft.revision),
        |scene| has_unsaved_scene_motion(world, scene),
        || embedded_snapshot::ready_is_current(world),
    );
    Some(PreviewVersion {
        scene_id,
        revision: applied.revision,
        draft_scene_id,
        draft_revision: draft.revision,
        state,
    })
}

fn compare_versions(
    applied: (Option<&str>, u64),
    draft: (Option<&str>, u64),
    motion_dirty: impl FnOnce(&str) -> bool,
    ready_is_current: impl FnOnce() -> bool,
) -> PreviewMatch {
    // 切换场景后仍要先保存当前草稿的动画。重新预览只会加载主 GLB 中已保存的动画。
    if draft.0.is_some_and(motion_dirty) {
        PreviewMatch::MotionUnsaved
    } else if applied != draft {
        PreviewMatch::Changed
    } else if ready_is_current() {
        PreviewMatch::Current
    } else {
        // 笔划、保存或后台失败可能使同号草稿暂不可核实。
        PreviewMatch::Unconfirmed
    }
}

#[test]
fn switching_scenes_requires_saving_draft_motion_before_reentering_preview() {
    let playing = (Some("A"), 42);
    let draft = (Some("B"), 42);
    let dirty = |scene: &str| scene == "B";
    assert_eq!(compare_versions(playing, draft, dirty, || true), PreviewMatch::MotionUnsaved);
    assert_eq!(compare_versions(playing, draft, |_| false, || true), PreviewMatch::Changed);
    assert_eq!(compare_versions(draft, draft, dirty, || true), PreviewMatch::MotionUnsaved);
}
