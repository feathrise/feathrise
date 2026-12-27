//! 导入角色动作复用原预览骨架映射。直接复制和明确要求的原地适配使用同一可撤销事务。

use super::{
    data::{AnimationDocument, Channel, Clip, ContentKind, ContentSpan},
    resources::Edit,
};
use feathrise_editor_animation_model::retarget::{Plan, sdk::{Mapping, RootChain}};
use std::collections::{HashMap, HashSet};

mod panel;
#[cfg(test)]
mod tests;
#[cfg(feature = "validation")]
pub(crate) use panel::original_button;
pub(super) use panel::{install, material_slots, scene};
pub(super) use panel::State as CompositionPanel;

#[cfg(test)]
pub(super) fn import(
    target: &AnimationDocument,
    source: &AnimationDocument,
    rows: &[ContentSpan],
    adapt: bool,
) -> Result<Edit, String> {
    let owner = std::sync::Arc::new(());
    import_batch(target, source, rows, adapt, &std::sync::Arc::downgrade(&owner))
}

fn active(ticket: &std::sync::Weak<()>) -> Result<(), String> {
    if ticket.strong_count() == 0 { Err("本次动作导入已取消".into()) } else { Ok(()) }
}

pub(super) fn import_batch(
    target: &AnimationDocument, source: &AnimationDocument, rows: &[ContentSpan], adapt: bool,
    ticket: &std::sync::Weak<()>,
) -> Result<Edit, String> {
    active(ticket)?;
    if rows.is_empty()
        || rows.iter().any(|s| s.kind != ContentKind::Animation)
        || target.read_only
        || source.read_only
    {
        return Err("导入动作需要选择独立 GLB 中的动画片段及可写目标".into());
    }
    let mapping = adapt
        .then(|| Plan::read(source, target)?.mapping())
        .transpose()?;
    let mut direct = mapping
        .is_none()
        .then(|| target.direct_clip_mapping(source));
    let mut clips = Vec::new();
    for item in source.resolve_content_checked(rows, || ticket.strong_count() == 0)? {
        active(ticket)?;
        let source_clip = source.selected_clip(item.id)?;
        let mut clip = if let Some(rig) = mapping.as_ref() {
            adapted_clip(target, source_clip, source.clip_duration(source_clip), rig, None, || active(ticket))?
        } else {
            direct.as_mut().ok_or("来源动作的骨架映射不可用")?.copy(source_clip)?
        };
        clip.name.clone_from(&source_clip.name);
        clips.push(clip);
    }
    let edit = append_clips(target, clips, false);
    active(ticket)?;
    Ok(edit)
}

/// 生成与跨文件粘贴都从同一冻结文档起算，保证批次内外名称唯一，复用稀疏源索引和撤销。
pub(super) fn append_clips(target: &AnimationDocument, mut clips: Vec<Clip>, generated: bool) -> Edit {
    let mut names: HashSet<_> = target.clips.iter().map(|c| c.name.clone()).collect();
    for (offset, clip) in clips.iter_mut().enumerate() {
        if !names.insert(clip.name.clone()) {
            clip.name = (2..).map(|i| format!("{}_{i}", clip.name))
                .find(|s| names.insert(s.clone())).unwrap();
        }
        clip.source_index += offset;
    }
    Edit::AppendClips { position: target.clips.len(), clips: clips.into(), generated, cross_file:false }
}

/// 普通粘贴要求有旋转贡献。根运动已从原始髋链取样，仍须验证其余旋转的映射与留空许可。
pub(super) fn adapted_clip(
    target: &AnimationDocument,
    clip: &Clip,
    duration: f32,
    mapping: &Mapping,
    extracted: Option<&RootChain>,
    check: impl Fn() -> Result<(), String>,
) -> Result<Clip, String> {
    if let Some(root) = extracted {
        let consumed: HashSet<_> = root.chain.iter().copied().collect();
        mapping.coverage(clip.rotation_channels().map(|c| c.node).filter(|i| !consumed.contains(i)))?;
    } else {
        clip.check_rotation_coverage(mapping)?;
    }
    let mut result = target.new_imported_clip(&clip.name);
    result.events = clip.events.clone();
    let mut channels = HashMap::new();
    for channel in clip.rotation_channels() {
        check()?;
        channels.insert(channel.node, channel.rotation_track()?);
    }
    for pair in mapping.pairs() {
        check()?;
        let name = &target.nodes[pair.target].name;
        if !target.can_animate_node(pair.target) {
            return Err(format!("适配目标「{name}」使用只读矩阵"));
        }
        // 固定校正、辅助链动态折叠和切线转换由 SDK 按试播顺序完成。这里仅绑定目标 GLB 和片尾停顿。
        let track = pair.bake(mapping.source.local(), &channels, duration, &check)?;
        let mut channel = Channel::from_rotation_track(track);
        channel.node = pair.target;
        channel.node_name.clone_from(name);
        channel.hold_until(duration);
        result.push_existing_channel(channel)?;
    }
    Ok(result)
}
