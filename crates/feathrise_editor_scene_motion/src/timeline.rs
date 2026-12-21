//! 轨道树构建与上一代索引释放共用单任务预算。只有当前请求可以替换面板可见目录。

use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_editor_core::{SceneEditorSystemSet, animation_timeline::{ChannelTree, Viewport}};
use feathrise_editor_scene_model::motion::{keys::{Channel, Tracks}, timeline::*};
use feathrise_editor_ui::animation_timeline::TimelineViewInputSet;
use std::sync::Arc;

#[derive(Default)]
struct Tasks {
    task: Option<Task<Index>>,
    retired: Option<Task<()>>,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<SceneTimeline>().add_systems(Update, update
        .in_set(BuildTimeline)
        .in_set(TimelineViewInputSet::Prepare)
        .in_set(SceneEditorSystemSet::Input));
}

fn build(identity: Identity, tracks: Tracks) -> Index {
    // 后台只保留稳定 ID，释放轨道快照后插键无需复制整份轨道指针数组。
    let entries = tracks.iter().map(|track| {
        (track.placement_id.as_str(), track.supports_material || !track.material.is_empty())
    }).chain(identity.unkeyed.iter().map(|(id, material)| (id.as_str(), *material)));
    let placements = entries.clone().map(|(id, _)| id.to_owned()).collect();
    // 素材未公开静态材质属性时仅显示变换通道。已存在的材质键仍保留可见。
    let tree = ChannelTree::new(entries.enumerate().flat_map(|(node, (_, has_material))| {
        Channel::ALL.into_iter().filter(move |channel| has_material || !channel.is_material())
            .map(move |channel| (node, node * Channel::COUNT + channel.index()))
    }));
    Index { identity, placements, tree }
}

fn update(mut timeline: ResMut<SceneTimeline>, mut work: Local<Tasks>) {
    // 切到模型标签只是隐藏场景工作台，返回后继续保留原视区和折叠状态。
    let Some(TimelineRequest { identity, tracks, duration, fps }) = timeline.request.take() else { return; };
    let changed_clip = timeline.wanted.as_ref().is_none_or(|old|
        !Arc::ptr_eq(&old.source, &identity.source) || old.scene != identity.scene || old.clip != identity.clip);
    let previous = timeline.duration;
    if changed_clip {
        timeline.viewport = Viewport::new(duration, fps);
    } else if duration != previous {
        // 与模型时间轴一起处理时长修改，包括从场景历史恢复的结束帧。
        timeline.viewport.resize_duration(previous, duration, fps);
    }
    timeline.duration = duration;
    timeline.wanted = Some(identity);
    if work.retired.as_mut().is_some_and(|task| check_ready(task).is_some()) { work.retired = None; }
    if work.retired.is_some() { return; }
    if let Some(completed) = work.task.as_mut().and_then(check_ready) {
        work.task = None;
        let (discarded, old_state) = if timeline.wanted.as_ref() == Some(&completed.identity) {
            // 折叠索引可能随对象数增长，主线程只换空状态，旧索引与旧树一并后台释放。
            let old_state = std::mem::take(&mut timeline.state);
            let count = timeline.state.len(0, &completed.tree);
            timeline.viewport.clamp_page(count);
            (timeline.index.replace(completed), Some(old_state))
        } else { (Some(completed), None) };
        if discarded.is_some() || old_state.is_some() {
            work.retired = Some(AsyncComputeTaskPool::get().spawn(async move { drop((discarded, old_state)); }));
        }
    }
    if work.task.is_none() && work.retired.is_none()
        && timeline.current().is_none()
        && let Some(identity) = timeline.wanted.clone()
    {
        work.task = Some(AsyncComputeTaskPool::get().spawn(async move { build(identity, tracks) }));
    }
}
