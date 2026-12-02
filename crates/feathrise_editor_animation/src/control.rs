//! 播放、时间轴定位与关键帧事务；固定槽身份在输入前复验，数值一次提交形成一条历史。

use feathrise_editor_animation_model::{
    host::AnimationHost,
    media::{AssetPreviewWorkspace, AssetPreviewState},
    request::GlbTreeSelection,
};
use super::{components::*, context::AnimationContext, data::{Channel, ContentKind, Keyframe}, preview::PreviewRuntime, resources::*, types::PoseProperty};
use bevy::prelude::*;
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted, NumericValue,
};

pub(super) fn input(
    context: AnimationContext,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    documents: Res<AnimationHost>,
    mut commits: MessageReader<NumericInputCommitted>,
    runtime: Option<Res<PreviewRuntime>>,
    mut state: ResMut<AnimationEditorState>,
    mut selection: Option<ResMut<GlbTreeSelection>>,
    buttons: Query<(&AnimationButton, &EditorButtonClick, Option<&MorphTrackTarget>), Changed<EditorButtonClick>>,
    channels: Query<(&AnimationChannelButton, &EditorButtonClick, Has<feathrise_editor_ui::animation_timeline::ChannelDisclosure>), Changed<EditorButtonClick>>,
    fields: Query<&AnimationNumericInput>,
) {
    let host = &context.host;
    state.sync_animation_scope(host.tab, host.open && !host.closing && !host.switching_scene, host.weights_own_viewport);
    state.mouse_owned = false;
    state.wheel_owned = false;
    let available = context.available(&preview, &media)
        && state.visible
        && !state.weight_rest_active()
        && context.source_matches(&state, &preview, &media, documents.asset_root());
    if available
        && context
            .numeric
            .as_ref()
            .and_then(|n| n.entity)
            .or_else(|| context.numeric_text.as_ref().and_then(|n| n.entity))
            .is_some_and(|entity| fields.contains(entity))
    {
        state.playing = false;
    }
    // 消息始终消费。模态、切源或后台任务期间的旧数字提交不得在恢复后重放。
    for event in commits.read() {
        if !available
            || state.busy()
            || !state.editable()
            || event.outcome != NumericInputCommitOutcome::Accepted
            || !event.changed
        {
            continue;
        }
        let Ok(field) = fields.get(event.entity) else {
            continue;
        };
        if field.binding != state.revision {
            continue;
        }
        let NumericValue::F32(value) = event.value else {
            continue;
        };
        if !value.is_finite() {
            continue;
        }
        // 有临时姿势时沿用整组提交，以保留先前手动修改的其他分量。
        if let AnimationNumericField::Value(axis) = field.field
            && (!state.auto_key || state.current().is_some_and(|session| session.pose.is_some()))
        {
            if let Some(s) = state.current_mut()
                && let Some(channel) = s.channel.and_then(|i| s.document.clips[s.clip].channels.get(i))
                && let Some(property) = PoseProperty::from_path(&channel.path)
                && s.document.can_animate_node(channel.node)
            {
                let node = channel.node;
                let mut pose = s
                    .pose
                    .as_ref()
                    .and_then(|draft| draft.get(node))
                    .map_or_else(|| super::pose::local_at(s, node), |pose| pose.transform);
                match property {
                    PoseProperty::Translation if axis < 3 => pose.translation[axis] = value,
                    PoseProperty::Scale if axis < 3 => pose.scale[axis] = value,
                    PoseProperty::Rotation => {
                        let Some(rotation) = rotation_with_angle(pose.rotation, axis, value) else {
                            continue;
                        };
                        pose.rotation = rotation;
                    }
                    _ => continue,
                }
                s.set_pose(node, pose, property);
                state.playing = false;
                state.changed();
                if state.auto_key {
                    action(&mut state, AnimationAction::InsertPose);
                }
            }
            continue;
        }
        // 普通数值自动插帧只编辑所选通道，避免给同骨骼的其他曲线补键。
        if let Some(edit) = numeric_edit(&state, field.field, value) {
            state.playing = false;
            state.pending = Some(PendingAction::Edit(edit));
        }
    }
    if !available {
        state.mouse_owned = state.drag.take().is_some() || state.gesture.take().is_some();
        return;
    }
    if context.guard.blocked()
        || context.numeric.as_ref().is_some_and(|s| s.entity.is_some())
        || context
            .numeric_text
            .as_ref()
            .is_some_and(|s| s.entity.is_some())
        || context.host.scene_dragging
        || context.text.as_ref().is_some_and(|s| s.block_shortcuts)
    {
        return;
    }
    if state.in_place_rig_preview() && buttons.iter().any(|(button, click, _)| {
        button.action == AnimationAction::UnbindModel
            && click.is_clicked() && button.binding == state.revision
    }) {
        // 结束预览只撤销当前意图，旧读取会在原任务槽结束后退役。
        action(&mut state, AnimationAction::UnbindModel);
        state.mouse_owned = true;
        return;
    }
    if state.busy() {
        return;
    }
    for (button, click, target) in &buttons {
        if click.is_clicked() && button.binding == state.revision {
            if matches!(
                button.action, AnimationAction::CreateClip | AnimationAction::ToggleEditing
            ) && (host.weights_own_viewport || !host.sidebar_assets_visible || host.selected_asset != preview.selected_path) {
                // 只接受当前 GLB 自己的属性按钮，丢弃切换属性来源后的旧释放。
                continue;
            }
            if button.action == AnimationAction::ToggleEditing
                && state.in_place_rig_preview() && !state.editing_animation() && state.playing && state.can_edit_selected()
                && let Some(time) = runtime.as_ref().and_then(|runtime| runtime.published_weight_time(&state))
            {
                // 后台采样可能落后于播放头。留在当前标签编辑用户实际看到的帧。
                state.seek(time);
            }
            if button.action == AnimationAction::CreateMorphTrack {
                let Some((_, node)) = morph_track_target(&state, selection.as_deref())
                    .filter(|candidate| target.is_some_and(|target| target.0 == Some(*candidate)))
                else {
                    continue;
                };
                if !state.editable() {
                    continue;
                }
                let clip = state.active_clip();
                state.playing = false;
                state.pending = Some(PendingAction::Command(super::editing::Command::CreateMorphTrack { clip, node }));
            } else if button.action == AnimationAction::BindSelectedModel {
                if state.in_place_rig_preview() {
                    continue;
                }
                if let Some(path) = context
                    .host
                    .selected_asset
                    .as_ref()
                    .filter(|p| p.to_lowercase().ends_with(".glb"))
                {
                    if let Some(session) = state.current_mut() {
                        session.model_path = Some(path.clone());
                        session.retarget_model = false;
                    }
                    state.model_status = "正在检查所选模型的骨架兼容性".into();
                    state.model_binding_revision = state.model_binding_revision.wrapping_add(1);
                    state.changed();
                } else {
                    state.status = "先在资产列表选中角色GLB，再点击绑定所选模型".into();
                }
            } else {
                action(&mut state, button.action);
                if matches!(button.action, AnimationAction::PreviousBone | AnimationAction::NextBone)
                    && let Some(selection) = selection.as_deref_mut()
                {
                    selection.inspect_animation_node(&state);
                }
            }
            state.mouse_owned = true;
            break;
        }
    }
    for (button, click, disclosure) in &channels {
        if !click.is_clicked() || button.binding != state.revision {
            continue;
        }
        let tool = state.pose_tool;
        if let Some(node) = button.group
            && let Some(session) = state.current_mut()
        {
            if disclosure { session.toggle_group(node); }
            else {
                session.select_channel_row(node, None);
                session.select_tool_channel(tool);
            }
            state.changed();
            state.mouse_owned = true;
        } else if !disclosure && let Some(index) = button.index
            && let Some(session) = state.current_mut()
        {
            let node = session.document.clips[session.clip].channels[index].node;
            session.select_channel_row(node, Some(index));
            state.changed();
            state.mouse_owned = true;
        }
        if !disclosure && let Some(selection) = selection.as_deref_mut() {
            selection.inspect_animation_node(&state);
        }
        break;
    }
}

fn key_at(channel: &Channel, time: f32) -> Option<&Keyframe> {
    let index = channel.keys.partition_point(|key| key.time < time);
    channel.keys.get(index).filter(|key| key.time == time)
}

#[derive(Clone, Copy)]
pub(super) struct MorphSelection<'a> {
    pub index: usize,
    pub count: usize,
    pub name: Option<&'a str>,
    pub editable_weight: bool,
}

pub(super) fn morph_selection(state: &AnimationEditorState) -> Option<MorphSelection<'_>> {
    let session = state.current()?;
    let channel = session.document.clips.get(session.clip)?.channels.get(session.channel?)?;
    if channel.path != "weights" || channel.dimensions() == 0 {
        return None;
    }
    let count = channel.dimensions();
    let index = state.morph_component.min(count - 1);
    let name = session.document.morph_target_name(channel.node, index);
    Some(MorphSelection {
        index, count, name,
        editable_weight: session.pose.is_none() && (state.auto_key || key_at(channel, session.position).is_some()),
    })
}

pub(super) fn morph_track_target(state: &AnimationEditorState, selection: Option<&GlbTreeSelection>) -> Option<(u64, usize)> {
    let selection = selection?;
    let item = selection.item.filter(|item| item.kind == ContentKind::Node)?;
    if state.in_place_rig_preview() || !selection.contains(state.source()?, item) {
        return None;
    }
    let session = state.current().filter(|session| session.pose.is_none())?;
    let clip = session.document.clips.get(session.clip)?;
    session.document.morph_weights(item.id)?;
    if !session.document.can_animate_node(item.id) {
        return None;
    }
    let exists = session.metadata.channels_by_node.get(session.clip)?.get(&item.id)
        .is_some_and(|indices| indices.iter().any(|&index| clip.channels[index].path == "weights"));
    (!exists).then_some((selection.revision, item.id))
}

fn rotation_with_angle(rotation: Quat, axis: usize, degrees: f32) -> Option<Quat> {
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    let mut angles = [x, y, z];
    *angles.get_mut(axis)? = degrees.to_radians();
    let edited = Quat::from_euler(EulerRot::XYZ, angles[0], angles[1], angles[2]);
    // 三次样条直接插值四元数分量，等价符号翻转会改变相邻帧之间的轨迹。
    Some(if edited.dot(rotation) < 0.0 { -edited } else { edited })
}

fn numeric_edit(
    state: &AnimationEditorState,
    field: AnimationNumericField,
    value: f32,
) -> Option<Edit> {
    let session = state.current().filter(|session| session.pose.is_none())?;
    let channel_index = session.channel?;
    let channel = session
        .document
        .clips
        .get(session.clip)?
        .channels
        .get(channel_index)?;
    if !session.document.can_animate_node(channel.node) {
        return None;
    }
    let morph = match field {
        AnimationNumericField::MorphWeight => Some(morph_selection(state).filter(|morph| morph.editable_weight)?),
        AnimationNumericField::Value(_) if channel.path == "weights" => return None,
        _ => None,
    };
    let before = match field {
        AnimationNumericField::Frame => Some(channel.keys.get(session.key?)?.clone()),
        AnimationNumericField::Value(_) | AnimationNumericField::MorphWeight => key_at(channel, session.position).cloned(),
    };
    let mut after = before.clone().unwrap_or_else(|| Keyframe {
        time: session.position,
        value: channel.sample(session.position),
        in_tangent: Vec::new(),
        out_tangent: Vec::new(),
    });
    match field {
        AnimationNumericField::Frame => after.time = value.max(0.0) / state.fps as f32,
        AnimationNumericField::Value(index) if channel.path == "rotation" => {
            let rotation = Quat::from_array(after.value.as_slice().try_into().ok()?).normalize();
            after.value = rotation_with_angle(rotation, index, value)?.to_array().to_vec();
        }
        AnimationNumericField::Value(index) => *after.value.get_mut(index)? = value,
        AnimationNumericField::MorphWeight => {
            // 已有键保留三次切线；新键沿用播放头处的整组采样，只改所选分量。
            *after.value.get_mut(morph?.index)? = value;
        }
    }
    (before.as_ref() != Some(&after)).then_some(Edit::Key {
        clip: session.clip,
        channel: channel_index,
        before,
        after: Some(after),
    })
}

pub(super) fn action(state: &mut AnimationEditorState, action: AnimationAction) {
    use AnimationAction::*;
    if state.in_place_rig_preview()
        && (matches!(action, Reload | BindSelectedModel | PreviousClip | NextClip)
            || (action == CopyKeys && !state.editable()))
    {
        return;
    }
    if matches!(
        action,
        Save | Undo | Redo | InsertKey | DeleteKey | CycleInterpolation | InsertPose | PasteKeys
            | SelectPose | MovePose | RotatePose | ScalePose | ToggleAutoKey | ResetPose
            | PreviousMorphTarget | NextMorphTarget
    ) && !state.editable()
    {
        return;
    }
    // 临时姿势尚未进入曲线历史；其他曲线事务采用时会清姿势，必须先要求明确插入或还原。
    if state.current().is_some_and(|s| s.pose.is_some()) {
        if action == Undo {
            if let Some(s) = state.current_mut() {
                s.pose = None;
            }
            state.changed();
            return;
        }
        if matches!(
            action,
            Save | Reload
                | Redo
                | CreateClip
                | InsertKey
                | DeleteKey
                | CycleInterpolation
                | PasteKeys
                | PreviousClip
                | NextClip
                | FirstFrame
                | PreviousFrame
                | NextFrame
                | LastFrame
                | PreviousKey
                | NextKey
                | TogglePlayback
        ) {
            state.status = "请先插入或还原临时姿势".into();
            return;
        }
    }
    if state.active_document().is_none_or(|document| document.clips.is_empty())
        && !matches!(action, CreateClip | ToggleEditing | Save | Undo | Redo | Reload | UnbindModel)
    {
        return;
    }
    let duration = state.current().map_or(0.0, |s| {
        s.metadata.durations.get(s.clip).copied().unwrap_or(0.0)
    });
    match action {
        CreateMorphTrack => {} // 需要被冻结的场景树选区，由 input 核对后提交。
        PreviousMorphTarget | NextMorphTarget => {
            if let Some(morph) = morph_selection(state) {
                let index = if action == PreviousMorphTarget {
                    morph.index.saturating_sub(1)
                } else {
                    (morph.index + 1).min(morph.count - 1)
                };
                if index != morph.index {
                    state.morph_component = index;
                    state.changed();
                }
            }
        }
        CreateClip => {
            if !state.busy() && state.can_create_clip() {
                // 在当前 GLB 建立草稿并选中新片段。之后仍由明确的编辑按钮授予曲线写权限。
                state.exit_animation_edit();
                state.stop_rig_preview();
                state.playing = false;
                state.pending = Some(PendingAction::Command(super::editing::Command::CreateClip));
            }
        }
        ToggleEditing => {
            if state.editing_animation() {
                if state.current().is_some_and(|session| session.pose.is_some()) {
                    state.status = "请先插入或还原临时姿势".into();
                } else {
                    state.exit_animation_edit();
                }
            } else {
                state.enter_animation_edit();
            }
        }
        FitTimeline => {
            super::timeline::navigate(state, |view, duration, fps| view.fit(duration, fps));
        }
        ZoomIn | ZoomOut => {
            super::timeline::zoom(state, if action == ZoomIn { 1.0 } else { -1.0 }, 0.5);
        }
        PreviousBone | NextBone => {
            let tool = state.pose_tool;
            if let Some(s) = state.current_mut() {
                let bones = &s.metadata.bones[s.clip];
                if !bones.is_empty() {
                    let i = s
                        .selected_node
                        .and_then(|node| bones.iter().position(|n| *n == node))
                        .unwrap_or(0);
                    let i = if action == PreviousBone {
                        (i + bones.len() - 1) % bones.len()
                    } else {
                        (i + 1) % bones.len()
                    };
                    s.select_node(bones[i]);
                    s.select_tool_channel(tool);
                }
            }
            state.changed();
        }
        SelectPose | MovePose | RotatePose | ScalePose => {
            let tool = action.pose_tool().unwrap();
            state.pose_tool = tool;
            // 切换工具仅定位对应通道；手柄松开后由原姿势事务提交历史。
            if let Some(session) = state.current_mut() {
                session.select_tool_channel(tool);
            }
            state.changed();
        }
        ToggleAutoKey => {
            state.auto_key = !state.auto_key;
            state.changed();
        }
        ResetPose => {
            if let Some(s) = state.current_mut() {
                s.pose = None;
            }
            state.changed();
        }
        InsertPose => {
            if let Some(s) = state.current() {
                use super::editing::Command;
                let command = if let Some(draft) = &s.pose {
                    Command::Pose { clip: s.clip, time: s.position, draft: draft.clone() }
                } else if let Some(node) = s.selected_node {
                    Command::CapturePose { clip: s.clip, time: s.position, node }
                } else { return; };
                state.pending = Some(PendingAction::Command(command));
            }
        }
        UnbindModel => {
            if state.in_place_rig_preview() {
                if state.current().is_some_and(|session| session.pose.is_some()) {
                    state.status = "请先插入或还原临时姿势".into();
                } else {
                    state.stop_rig_preview();
                }
                return;
            }
            if let Some(s) = state.current_mut() {
                s.model_path = None;
                s.retarget_model = false;
            }
            state.model_status.clear();
            state.changed();
        }
        BindSelectedModel => {}
        CopyKeys | PasteKeys => {
            if let (Some(s), Some(source)) = (state.current(), state.source().map(std::path::Path::to_path_buf)) {
                let command = if action == CopyKeys {
                    super::editing::Command::Copy {
                        clip: s.clip,
                        selection: s.selected.clone(),
                        source,
                    }
                } else if let Some(clipboard) = state.clipboard.clone() {
                    super::editing::Command::Paste {
                        clip: s.clip,
                        at: s.position,
                        source,
                        clipboard,
                    }
                } else {
                    return;
                };
                state.pending = Some(PendingAction::Command(command));
            }
        }
        TogglePlayback => {
            if state.current().is_some_and(|s| s.pose.is_some()) {
                state.status = "请先插入或还原临时姿势".into();
                return;
            }
            if duration <= 0.0 {
                return;
            }
            if state.position() >= duration {
                state.seek(0.0);
            }
            state.playing = !state.playing;
        }
        ToggleLoop => state.looping = !state.looping,
        ToggleFps => {
            state.fps = if state.fps == 30 { 60 } else { 30 };
            state.changed();
        }
        CycleSpeed => {
            state.speed = if state.speed < 0.75 {
                1.0
            } else if state.speed < 1.5 {
                2.0
            } else {
                0.5
            }
        }
        FirstFrame | PreviousFrame | NextFrame | LastFrame => {
            let at = match action {
                FirstFrame => 0.0,
                LastFrame => duration,
                PreviousFrame => state.position() - 1.0 / state.fps as f32,
                _ => state.position() + 1.0 / state.fps as f32,
            };
            state.seek(at);
            state.playing = false;
        }
        PreviousKey | NextKey => {
            if let Some(session) = state.current_mut()
                && let Some(channel) = session.channel.and_then(|index| {
                    session
                        .document
                        .clips
                        .get(session.clip)?
                        .channels
                        .get(index)
                })
                && !channel.keys.is_empty()
            {
                let index = match (action, session.key) {
                    (PreviousKey, Some(index)) => index.saturating_sub(1),
                    (PreviousKey, None) => channel.keys.len() - 1,
                    (_, Some(index)) => (index + 1).min(channel.keys.len() - 1),
                    _ => 0,
                };
                session.key = Some(index);
                session.position = channel.keys[index].time;
                session.selected =
                    super::types::KeySelection::single(session.channel.unwrap(), session.position);
                if session.position < session.window_start
                    || session.position > session.window_start + session.window_span
                {
                    session.window_start = (session.position - session.window_span * 0.5).max(0.0);
                }
            }
            state.playing = false;
            state.changed();
        }
        PreviousClip | NextClip => {
            if let Some(session) = state.current_mut() {
                let count = session.document.clips.len();
                if count == 0 {
                    return;
                }
                if session.pose.is_some() {
                    return;
                }
                let clip = if action == PreviousClip {
                    (session.clip + count - 1) % count
                } else {
                    (session.clip + 1) % count
                };
                if clip == session.clip {
                    return;
                }
                session.select_clip(clip);
            }
            // 浏览内嵌片段只换播放内容。真实文件选片段和新建流程负责授权。
            state.return_to_animation_preview();
            state.playing = false;
            state.changed();
        }
        PreviousChannelPage | NextChannelPage => {
            if let Some(s) = state.current_mut() {
                let count = s.tree_len();
                s.page = if action == PreviousChannelPage {
                    s.page.saturating_sub(s.page_size)
                } else {
                    s.page.saturating_add(s.page_size).min(count.saturating_sub(s.page_size))
                };
            }
            state.changed();
        }
        Save => {
            if state.current().is_some_and(Session::dirty) {
                state.pending = Some(PendingAction::Save);
            }
        }
        Reload => {
            if state.current().is_some_and(|s| !s.dirty()) {
                state.pending = Some(PendingAction::Reload);
            }
        }
        Undo => {
            if state.current().is_some_and(|s| s.cursor > 0) {
                state.pending = Some(PendingAction::Undo);
            }
        }
        Redo => {
            if state.current().is_some_and(|s| s.cursor < s.history.len()) {
                state.pending = Some(PendingAction::Redo);
            }
        }
        InsertKey | DeleteKey | CycleInterpolation => {
            if action == DeleteKey
                && let Some(s) = state.current()
                && !s.selected.0.is_empty()
            {
                state.pending = Some(PendingAction::Command(super::editing::Command::Delete {
                    clip: s.clip,
                    selection: s.selected.clone(),
                }));
                return;
            }
            let Some(session) = state.current() else {
                return;
            };
            let Some(channel_index) = session.channel else {
                return;
            };
            let Some(channel) = session
                .document
                .clips
                .get(session.clip)
                .and_then(|c| c.channels.get(channel_index))
            else {
                return;
            };
            let edit = match action {
                CycleInterpolation => Edit::Interpolation {
                    clip: session.clip,
                    channel: channel_index,
                    before: channel.interpolation.clone(),
                    after: match channel.interpolation.as_str() {
                        "LINEAR" => "STEP",
                        "STEP" => "CUBICSPLINE",
                        _ => "LINEAR",
                    }
                    .to_owned(),
                },
                DeleteKey => {
                    let Some(before) = session.key.and_then(|i| channel.keys.get(i)).cloned()
                    else {
                        return;
                    };
                    Edit::Key {
                        clip: session.clip,
                        channel: channel_index,
                        before: Some(before),
                        after: None,
                    }
                }
                _ => {
                    // 显示帧率只负责帧号和步进，插入采用播放头的精确秒值。
                    let time = session.position;
                    if key_at(channel, time).is_some() {
                        state.status = "当前帧已有关键帧，请选择菱形修改数值".to_owned();
                        return;
                    }
                    let value = channel.sample(time);
                    let key = Keyframe {
                        time,
                        in_tangent: Vec::new(),
                        out_tangent: Vec::new(),
                        value,
                    };
                    Edit::Key {
                        clip: session.clip,
                        channel: channel_index,
                        before: None,
                        after: Some(key),
                    }
                }
            };
            state.pending = Some(PendingAction::Edit(edit));
        }
    }
}
