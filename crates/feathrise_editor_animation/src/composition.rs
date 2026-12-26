//! 导入角色动作复用原预览骨架映射。直接复制和明确要求的原地适配使用同一可撤销事务。

use super::{
    data::{AnimationDocument, Clip, ContentKind, ContentSpan, Keyframe},
    resources::Edit,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::retarget::RigRetarget;
use std::collections::{HashMap, HashSet};

mod panel;
mod bridge;
#[cfg(test)]
mod tests;
#[cfg(feature = "validation")]
pub(crate) use panel::original_button;
pub(super) use panel::{install, material_slots, scene};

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
        .then(|| super::retarget::mapping(source, target))
        .transpose()?;
    let mut direct = mapping
        .is_none()
        .then(|| target.direct_clip_mapping(source));
    let mut clips = Vec::new();
    for item in source.resolve_content(rows)? {
        active(ticket)?;
        let source_clip = source.selected_clip(item.id)?;
        let mut clip = if let Some(rig) = mapping.as_ref().and_then(|m| m.retarget.as_deref()) {
            adapted_clip(target, source, source_clip, rig, ticket)?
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
    Edit::AppendClips { position: target.clips.len(), clips: clips.into(), generated }
}

fn adapted_clip(
    target: &AnimationDocument,
    source: &AnimationDocument,
    clip: &Clip,
    rig: &RigRetarget,
    ticket: &std::sync::Weak<()>,
) -> Result<Clip, String> {
    let mut result = target.new_imported_clip(&clip.name);
    let mapped = rig.target.as_ref().ok_or("缺少适配目标骨架")?;
    result.events = clip.events.clone();
    let duration = source.clip_duration(clip);
    let mut channels = HashMap::new();
    for channel in clip.channels.iter().filter(|ch| ch.path == "rotation" && !ch.keys.is_empty()) {
        if !mapped.contributing[channel.node] {
            // 经作者在对应表中确认的空白部位（例如低细节角色缺少的手指）不参与输出。
            // 未确认的旋转通道仍须报错，不因同批其他片段可转换就静默截断。
            if mapped.omitted.contains(&channel.node) { continue; }
            return Err(format!(
                "旋转通道「{}」缺少对应关节，请在「骨架映射」指定或确认留空",
                channel.node_name
            ));
        }
        channels.insert(channel.node, channel);
    }
    if channels.is_empty() {
        return Err("所选动作没有可按预览适配的旋转通道".into());
    }
    for (i, correction) in rig.corrections.iter().enumerate() {
        active(ticket)?;
        let Some(correction) = correction else {
            continue;
        };
        let target_node = mapped.source_to_target[i].ok_or("适配目标关节已改变")?;
        let name = &target.nodes[target_node].name;
        if !target.can_animate_node(target_node) {
            return Err(format!("适配目标「{name}」使用只读矩阵"));
        }
        let chain = &mapped.bridges[i];
        if chain.iter().any(|node| channels.contains_key(node)) {
            let mut channel = bridge::bake(source, chain, i, correction, &channels, duration, ticket)?;
            channel.node = target_node;
            channel.node_name.clone_from(name);
            result.push_existing_channel(channel)?;
            continue;
        }
        let before = chain.iter().fold(correction.before, |q, &index|
            q * Quat::from_array(source.nodes[index].rotation));
        // 左、右乘单位四元数都是四维线性变换。对三次切线用同一矩阵而不归一化，保留导数。
        let basis = [Vec4::X, Vec4::Y, Vec4::Z, Vec4::W].map(|q| {
            Vec4::from_array(
                (before * Quat::from_array(q.to_array()) * correction.after).to_array(),
            )
        });
        let transform = Mat4::from_cols(basis[0], basis[1], basis[2], basis[3]);
        if let Some(channel) = channels.get(&i) {
            let mut channel = (*channel).clone();
            channel.node = target_node;
            channel.node_name.clone_from(name);
            for (index, key) in channel.keys.iter_mut().enumerate() {
                if index % 1024 == 0 { active(ticket)?; }
                for (values, is_rotation) in [
                    (&mut key.value, true),
                    (&mut key.in_tangent, false),
                    (&mut key.out_tangent, false),
                ] {
                    if values.is_empty() {
                        continue;
                    }
                    let value = transform * Vec4::from_slice(values);
                    values.copy_from_slice(
                        &if is_rotation {
                            value.normalize()
                        } else {
                            value
                        }
                        .to_array(),
                    );
                }
            }
            channel.hold_until(duration);
            result.push_existing_channel(channel)?;
        } else {
            // 预览也校正静止关节。写入常量旋转，独立播放器不再依赖这套映射。
            let rotation = (transform * Vec4::from_array(source.nodes[i].rotation)).normalize();
            let key = Keyframe {
                time: 0.,
                value: rotation.to_array().into(),
                in_tangent: vec![],
                out_tangent: vec![],
            };
            result.push_transform_channel(target_node, name, "rotation", vec![key])?;
        }
    }
    Ok(result)
}
