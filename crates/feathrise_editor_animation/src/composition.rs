//! 导入角色动作复用原预览骨架映射。直接复制和明确要求的原地适配使用同一可撤销事务。

use super::{
    data::{AnimationDocument, Channel, Clip, ClipSnapshot, ContentKind, ContentSpan, validate_events},
    resources::{ClipImportPreview, Edit, EventSlot},
    types::{ClipImportAction, ClipImportPlan, ClipImportRow},
};
use feathrise_editor_animation_model::retarget::{Plan, sdk::{Mapping, RootChain}};
use std::{collections::{HashMap, HashSet}, sync::{Arc, Weak, atomic::{AtomicBool, Ordering}}};

mod panel;
pub use panel::{GlbHealth, GlbHealthAction};
pub(crate) use panel::{finish_export, start_export};
#[cfg(test)]
mod import_tests;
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

fn active(ticket: &Weak<()>, cancel: &AtomicBool) -> Result<(), String> {
    if ticket.strong_count() == 0 || cancel.load(Ordering::Acquire) { Err("本次动作导入已取消".into()) } else { Ok(()) }
}

#[cfg(test)]
pub(super) fn import_batch(
    target: &AnimationDocument, source: &AnimationDocument, rows: &[ContentSpan], adapt: bool,
    ticket: &std::sync::Weak<()>,
) -> Result<Edit, String> {
    let plan = clip_import_plan(target, source, rows, adapt, ticket, Arc::default())?;
    import_with_plan(target, source, rows, adapt, ticket, Some(&plan), None)
}

fn selection(
    target: &AnimationDocument, source: &AnimationDocument, rows: &[ContentSpan], ticket: &Weak<()>, cancel: &AtomicBool,
) -> Result<Vec<super::data::ContentItem>, String> {
    if rows.is_empty()
        || rows.iter().any(|s| s.kind != ContentKind::Animation)
        || target.read_only
        || source.read_only
    {
        return Err("导入动作需要选择独立 GLB 中的动画片段及可写目标".into());
    }
    source.resolve_content_checked(rows, || active(ticket, cancel).is_err())
}

/// 预检仅生成目录和默认决策，重计算留在同一文档任务。适配与同名替换必须让作者看见影响范围。
pub(super) fn clip_import_plan(
    target: &AnimationDocument, source: &AnimationDocument, rows: &[ContentSpan], adapt: bool,
    ticket: &Weak<()>, cancel: Arc<AtomicBool>,
) -> Result<ClipImportPlan, String> {
    active(ticket, &cancel)?;
    let selected = selection(target, source, rows, ticket, &cancel)?;
    let skins = target.clip_import_skins(adapt, &cancel)?;
    if adapt && skins.is_empty() { return Err("请打开已蒙皮的目标角色".into()); }
    let mut unique = AnimationDocument::clip_name_allocator(target.clips.iter().map(|c| c.name.clone()));
    let mut plan = ClipImportPlan {
        rows: Vec::with_capacity(selected.len()),
        skin: match skins.as_slice() { [only] => Some(*only), _ => None },
        skins, filtered: 0, conflicts: false, adapt, cancel,
        source_identity: Arc::downgrade(&source.source_identity),
        target_identity: Arc::downgrade(&target.source_identity),
    };
    for item in selected {
        active(ticket, &plan.cancel)?;
        let clip = &source.clips[source.clip_position(item.id).ok_or("动作选区已改变")?];
        let name = unique(AnimationDocument::checked_clip_name(&clip.name)?);
        let conflict = name != clip.name;
        let filtered = if adapt {
            clip.channels.iter().filter(|c| !c.keys.is_empty() && matches!(c.path.as_str(), "translation" | "scale")).count()
        } else { 0 };
        plan.filtered += filtered;
        plan.conflicts |= conflict;
        plan.rows.push(ClipImportRow { source: item.id, conflict, filtered, action: ClipImportAction::Append(name) });
    }
    active(ticket, &plan.cancel)?;
    Ok(plan)
}

pub(super) fn import_with_plan(
    target: &AnimationDocument, source: &AnimationDocument, rows: &[ContentSpan], adapt: bool,
    ticket: &Weak<()>, plan: Option<&ClipImportPlan>, prepared: Option<&Edit>,
) -> Result<Edit, String> {
    // 同一代普通粘贴保留各轨道的原节点，可以同时驱动多套骨架。重新加载后不能再按旧编号匹配。
    let local = plan.is_none() && !adapt && Arc::ptr_eq(&target.source_identity, &source.source_identity);
    let defaults;
    let plan = if let Some(plan) = plan {
        active(ticket, &plan.cancel)?;
        // 面板只允许修改目标骨架与逐项选择，不能把上次预检的编号投递到另一份文件或另一组选区。
        if plan.adapt != adapt || !plan.source_identity.ptr_eq(&Arc::downgrade(&source.source_identity))
            || !plan.target_identity.ptr_eq(&Arc::downgrade(&target.source_identity))
            || plan.skins != target.clip_import_skins(adapt, &plan.cancel)?
            || selection(target, source, rows, ticket, &plan.cancel)?.iter().map(|item| item.id).ne(plan.rows.iter().map(|row| row.source))
        {
            return Err("来源、目标或选区已变化，请重新粘贴动作".into());
        }
        plan
    } else {
        defaults = clip_import_plan(target, source, rows, adapt, ticket, Arc::default())?;
        if defaults.requires_confirmation() && !local || prepared.is_some() { return Err("请先确认动作名称、骨架及导入方式".into()); }
        &defaults
    };
    if !local && plan.skin.map_or(!plan.skins.is_empty(), |id| !plan.skins.contains(&id)) {
        return Err("请选择当前场景中要接收动作的目标骨架".into());
    }
    active(ticket, &plan.cancel)?;
    if let Some(prepared) = prepared {
        let mut edit = prepared.clone();
        let Edit::AppendClips { position, generated: false, review, .. } = &mut edit else {
            return Err("当前试播不属于此次动作导入".into());
        };
        let seen = review.take().ok_or("请重新试播本次动作")?;
        if *position != target.clips.len() || !seen.source_identity.ptr_eq(&plan.source_identity)
            || !seen.target_identity.ptr_eq(&plan.target_identity) || seen.skin != plan.skin
            || !Arc::ptr_eq(&seen.cancel, &plan.cancel) || seen.adapt != plan.adapt || seen.rows != plan.rows
        {
            return Err("试播后来源、目标骨架或动作选择已改变，请重新试播".into());
        }
        active(ticket, &plan.cancel)?;
        return Ok(edit);
    }
    let mapping = if adapt {
        Some(Plan::read_for_skin(source, target, plan.skin.ok_or("请选择目标骨架")?, &plan.cancel)?.mapping()?)
    } else { None };
    // 单套角色保留原有的完整节点树检查，包含非骨骼动画和同层重名歧义。
    let scope = plan.skin.filter(|_| plan.skins.len() > 1);
    let mut direct = (!adapt).then(|| target.direct_clip_mapping(source, scope, &plan.cancel)).transpose()?;
    let mut used: HashSet<_> = target.clips.iter().map(|c| c.name.as_str()).collect();
    let mut replaced = HashSet::new();
    let mut clips = Vec::new();
    let mut baked = Vec::new();
    let mut replacements = Vec::new();
    for row in &plan.rows {
        active(ticket, &plan.cancel)?;
        if row.action == ClipImportAction::Skip { continue; }
        let source_position = source.clip_position(row.source).ok_or("动作选区已改变")?;
        let source_clip = &source.clips[source_position];
        let is_baked = source.rig_is_baked(source_position);
        source.check_transfer_channels(source_clip)?;
        if adapt && let Some(channel) = source_clip.channels.iter().find(|c| !c.keys.is_empty()
            && !matches!(c.path.as_str(), "translation" | "rotation" | "scale")) {
            return Err(format!("「{}」含无法原地适配的 {} 通道", source_clip.name, channel.path));
        }
        let mut clip = if let Some(rig) = mapping.as_ref() {
            adapted_clip(target, source_clip, source.clip_duration(source_clip), rig, None, || active(ticket, &plan.cancel))?
        } else {
            direct.as_mut().ok_or("来源动作的骨架映射不可用")?.copy(source_clip, || active(ticket, &plan.cancel))?
        };
        if clip.channels.is_empty() { return Err(format!("「{}」没有可导入通道", clip.name)); }
        validate_events(&clip.events, clip.duration())?;
        match &row.action {
            ClipImportAction::Append(name) => {
                let name = AnimationDocument::checked_clip_name(name)?;
                if !used.insert(name) { return Err(format!("已有同名动画「{name}」，请改名或指定替换目标")); }
                clip.name = name.to_owned();
                if is_baked { baked.push(clips.len()); }
                clips.push(clip);
            }
            ClipImportAction::Replace(id) => {
                if !replaced.insert(*id) { return Err("不能在同一笔导入中多次替换同一片段".into()); }
                let position = target.clip_position(*id).ok_or("指定替换的目标片段不存在")?;
                let (before, after) = target.replacement_snapshots(position, clip, is_baked)?;
                replacements.push((position, before, after));
            }
            ClipImportAction::Skip => unreachable!(),
        }
    }
    active(ticket, &plan.cancel)?;
    if clips.is_empty() && replacements.is_empty() { return Err("全部动作已跳过，目标未改变".into()); }
    Ok(clip_batch(target, clips, baked, false, replacements))
}

/// 试播按整批最终决定转换一次，时间轴只读对应行。跳过、替换和追加分别计数，不能用原行号索引追加列表。
pub(super) fn prepare_clip_preview(
    target: &AnimationDocument, source: &AnimationDocument, rows: &[ContentSpan],
    plan: &ClipImportPlan, row: usize, ticket: &Weak<()>,
) -> Result<ClipImportPreview, String> {
    let selected = plan.rows.get(row).ok_or("请选择要试播的动作")?;
    // 作者在最后一项选择跳过后仍可确认。只在后台寻找实际参与试播的动作。
    let row = if selected.action == ClipImportAction::Skip {
        plan.rows.iter().position(|r| r.action != ClipImportAction::Skip).ok_or("全部动作已跳过，目标未改变")?
    } else { row };
    let mut edit = import_with_plan(target, source, rows, plan.adapt, ticket, Some(plan), None)?;
    let Edit::AppendClips { clips, baked, replacements, review, .. } = &mut edit else { unreachable!() };
    let snapshot = match &plan.rows[row].action {
        ClipImportAction::Skip => unreachable!(),
        ClipImportAction::Append(_) => {
            let index = plan.rows[..row].iter().filter(|r| matches!(r.action, ClipImportAction::Append(_))).count();
            let snapshot = ClipSnapshot::generated(clips[index].clone());
            if baked.binary_search(&index).is_ok() { snapshot.mark_baked()? } else { snapshot }
        }
        ClipImportAction::Replace(id) => replacements.iter().find(|(_, _, next)| next.clip.source_index == *id)
            .ok_or("指定替换的动作已改变")?.2.clone(),
    };
    *review = Some(Arc::new(plan.clone()));
    let duration = snapshot.clip.duration();
    let events = EventSlot::ordered(&snapshot.clip.events);
    active(ticket, &plan.cancel)?;
    Ok(ClipImportPreview { row, edit, snapshot, duration, events })
}

pub(super) fn append_clips(target: &AnimationDocument, mut clips: Vec<Clip>, generated: bool) -> Edit {
    let mut unique = AnimationDocument::clip_name_allocator(target.clips.iter().map(|c| c.name.clone()));
    for clip in &mut clips { clip.name = unique(&clip.name); }
    clip_batch(target, clips, Vec::new(), generated, Vec::new())
}

/// 所有追加从同一冻结目标的 next_clip_index 起算，跳过与原位替换均不消耗新编号。
fn clip_batch(target: &AnimationDocument, mut clips: Vec<Clip>, baked: Vec<usize>, generated: bool,
    replacements: Vec<(usize, ClipSnapshot, ClipSnapshot)>) -> Edit {
    for (offset, clip) in clips.iter_mut().enumerate() {
        clip.source_index += offset;
    }
    Edit::AppendClips { position: target.clips.len(), clips: clips.into_iter().map(Arc::new).collect(), baked: baked.into(),
        generated, cross_file: false, replacements: replacements.into(), review: None }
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
