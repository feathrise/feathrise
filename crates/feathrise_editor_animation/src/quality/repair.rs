//! 单键缩放修复。预览独立于作者草稿，确认后才在动画工作槽中复制片段。
use super::scan::scale_anomaly;
use crate::{
    data::{AnimationDocument, Channel, Clip, ClipSnapshot, check_bake_cancel, sample_channel},
    preview::Pose,
    resources::{AnimationEditorState, QualityPreview},
    types::{BakeTarget, PoseDraft, PoseProperty},
};
use bevy::prelude::Vec3;
use std::{collections::HashMap, sync::{Arc, atomic::AtomicBool}};

#[cfg(test)]
pub(crate) mod tests;

/// 集合只限制修复目标。复制时保留其他骨骼的原轨道，即使其中有锁定成员。
fn writable_target(document: &AnimationDocument, node: usize) -> bool {
    document.can_animate_node(node) && document.bone_visible(node) && !document.bone_locked(node)
}

/// 复用整段复制的完整性校验。重复目标由播放顺序决定最终值，不能承诺修复指定键后的姿势。
/// 检查和确认各在后台扫描一次。前台预览直接使用绑定原文档版本的检查结果。
pub(super) fn scale_targets(document: &AnimationDocument, clip: &Clip) -> HashMap<usize, bool> {
    let mut unique = HashMap::new();
    if document.check_complete_channels(clip).is_ok() {
        for track in &clip.channels {
            if track.path == "scale" && writable_target(document, track.node) {
                unique.entry(track.node).and_modify(|v| *v = false).or_insert(true);
            }
        }
    }
    unique
}

/// 只接受线性曲线上左右完全相同的正缩放。中间键未越界的轴保留原值，
/// 阶梯切换、样条手柄和有趋势的相邻键都留给作者判断。
fn replacement(track: &Channel, key: usize, rest: [f32; 3]) -> Option<[f32; 3]> {
    if track.path != "scale" || track.interpolation != "LINEAR" { return None; }
    let [left, middle, right] = track.keys.get(key.checked_sub(1)?..=key.checked_add(1)?)? else {
        return None;
    };
    let reference: [f32; 3] = left.value.as_slice().try_into().ok()?;
    let mut fixed: [f32; 3] = middle.value.as_slice().try_into().ok()?;
    if left.value != right.value || !reference.iter().all(|v| v.is_finite() && *v > 0.)
        || !fixed.iter().all(|v| v.is_finite()) || !(left.time < middle.time && middle.time < right.time)
    {
        return None;
    }
    for ((value, base), bind) in fixed.iter_mut().zip(reference).zip(rest) {
        if !scale_anomaly(*value, base) {
            // 仍有越界轴不能由两侧解释时，禁止只改另一个轴却声称修好了这个键。
            if scale_anomaly(*value, bind) { return None; }
            continue;
        }
        // 两个同样异常的邻键不能作修复依据，例如静置为 1 时的 100 → 1 → 100。
        if !bind.is_finite() || bind <= 0. || scale_anomaly(base, bind) { return None; }
        *value = base;
    }
    (fixed.as_slice() != middle.value.as_slice()).then_some(fixed)
}

pub(super) fn repairable(track: &Channel, key: usize, rest: [f32; 3]) -> bool {
    replacement(track, key, rest).is_some()
}

/// 报告已绑定文档版本，预览另核对精确键秒值和当前模型，避免同帧多键串写。
fn selected(state: &AnimationEditorState) -> Option<(usize, usize, &Channel)> {
    let report = super::current(state)?;
    let finding = report.items.get(report.index)?;
    let (row, key) = (finding.channel?, finding.repair_key?);
    let s = state.current()?;
    if state.playing || s.pose.is_some() || !s.timeline_open
        || s.clip != finding.clip || s.position != finding.time || s.selected_node != Some(finding.node)
        || s.channel != Some(row) || !writable_target(&s.document, finding.node)
        || state.quality_preview.as_ref().is_some_and(|p|
            p.index != report.index || p.binding != state.model_binding_revision)
    {
        return None;
    }
    let track = s.document.clips.get(s.clip)?.channels.get(row)?;
    (track.node == finding.node && track.keys.get(key)?.time == finding.time).then_some((row, key, track))
}

pub(crate) fn active(state: &AnimationEditorState) -> bool { state.quality_preview.is_some() }

pub(crate) fn ready(state: &AnimationEditorState) -> bool {
    state.quality_preview.as_ref().is_some_and(|p| p.published) && !state.busy() && selected(state).is_some()
}

pub(crate) fn preview(state: &mut AnimationEditorState) {
    if state.busy() || !state.editable() { return; }
    let Some((_, key, track)) = selected(state) else {
        state.status = "请定位到可修复的异常缩放键，暂停播放并结束其他编辑".into();
        return;
    };
    let s = state.current().unwrap();
    let node = &s.document.nodes[track.node];
    let Some(scale) = replacement(track, key, node.scale) else {
        state.status = "缩放键已变化，无法创建修复副本".into();
        return;
    };
    // PoseDraft 覆盖整个局部变换。由节点索引读取平移、旋转，保留原动作的采样结果。
    let mut transform = node.rest_transform();
    for &row in &s.metadata.channels_by_node[s.clip][&track.node] {
        let other = &s.document.clips[s.clip].channels[row];
        if matches!(other.path.as_str(), "translation" | "rotation") {
            sample_channel(&mut transform, other, s.position);
        }
    }
    transform.scale = Vec3::from_array(scale);
    let mut draft = PoseDraft::default();
    draft.set(track.node, transform, PoseProperty::Scale);
    state.quality_preview = Some(QualityPreview {
        index: state.quality.as_ref().unwrap().index, binding: state.model_binding_revision,
        draft, published: false,
    });
    state.status = "正在准备缩放修复，请保持目标骨骼可见".into();
    state.changed();
}

pub(crate) fn draft(state: &AnimationEditorState) -> Option<&PoseDraft> {
    let preview = state.quality_preview.as_ref()?;
    selected(state)?;
    Some(&preview.draft)
}

/// 后台完成时隐藏容器可能还没写完。只有原视口发布同一姿势后，确认才可用。
pub(crate) fn published(state: &mut AnimationEditorState, pose: &Pose) {
    if pose.rig.error.is_none() && !pose.rig.mix && selected(state).is_some()
        && let Some(s) = state.current().filter(|s| pose.matches_session(s) && pose.time == s.position)
        && let Some(node) = s.selected_node
        && let Some(preview) = &mut state.quality_preview
        && pose.draft.as_ref() == Some(&preview.draft)
        && let Some(expected) = preview.draft.get(node)
        && pose.local.get(node).is_some_and(|t| t.scale == expected.transform.scale)
    {
        preview.published = true;
        state.status = "已显示缩放修复，确认后新增副本".into();
    }
}

pub(crate) fn poll(state: &mut AnimationEditorState) {
    // 换源和外部重载有自己的提示，不能用上一份文档的取消回执覆盖。
    if active(state) && selected(state).is_none() {
        state.quality_preview = None;
        state.changed();
    }
}

pub(crate) fn cancel(state: &mut AnimationEditorState) {
    if state.quality_preview.take().is_some() {
        state.status = "已取消缩放修复".into();
        state.changed();
    }
}

pub(crate) fn confirm(state: &mut AnimationEditorState) {
    if !ready(state) {
        state.status = "请等修复姿势显示后再确认".into();
        return;
    }
    let (channel, key, _) = selected(state).unwrap();
    state.quality_preview = None;
    state.changed();
    if let Err(error) = crate::rig::bake(state, BakeTarget::RepairScale { channel, key }) {
        state.status = error;
    }
}

/// ClipSlot 允许整段复制。改副本的键前仍要用扫描时的同一规则复核集合、唯一轨道与相邻键。
pub(crate) fn repaired_copy(
    document: &AnimationDocument, clip: usize, channel: usize, key: usize, cancel: &AtomicBool,
) -> Result<ClipSnapshot, String> {
    check_bake_cancel(cancel)?;
    let source = document.clips.get(clip).ok_or("动画片段已改变")?;
    let fixed = source.channels.get(channel)
        .filter(|track| scale_targets(document, source).get(&track.node) == Some(&true))
        .and_then(|track| replacement(track, key, document.nodes.get(track.node)?.scale))
        .ok_or("缩放键已变化，无法创建修复副本")?;
    let mut snapshot = document.duplicate_clip(clip)?;
    check_bake_cancel(cancel)?;
    let track = &mut Arc::make_mut(&mut snapshot.clip).channels[channel];
    track.keys[key].value.copy_from_slice(&fixed);
    track.validate()?;
    Ok(snapshot)
}
