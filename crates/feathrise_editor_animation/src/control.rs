//! 同一面板先校验控件绑定与输入，再把操作交给当前动画文档。

use feathrise_editor_animation_model::{
    assembly::{ClipFrameField, SceneClipCommand, SceneTimelineHost},
    host::AnimationHost,
    media::{AssetPreviewWorkspace, AssetPreviewState},
    request::GlbTreeSelection,
};
use super::{components::*, context::AnimationContext, data::{ContentKind, Keyframe}, preview::PreviewRuntime, resources::*};
use bevy::prelude::*;
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted, NumericValue,
};

/// 按钮使能和点击共用同一条命令映射。没有对应能力的轨道不回退到后台模型。
pub(super) fn scene_command(scene: &SceneTimelineHost, action: AnimationAction) -> Option<SceneClipCommand> {
    use AnimationAction::*;
    use SceneClipCommand as Cmd;
    if !scene.editable { return None; }
    let view = &scene.view;
    Some(match action {
        CloseTimeline => Cmd::Close,
        CreateClip if scene.can_create && !scene.can_reset => Cmd::Create,
        _ if scene.identity.is_none() => return None,
        ToggleEditing if !scene.can_reset => Cmd::ToggleEditing,
        PreviousClip | NextClip if !scene.can_reset => Cmd::Select(action.adjacent_clip(view.clip_index, view.clip_count)?),
        PreviousBone | NextBone if !scene.can_reset && scene.can_step[usize::from(action == NextBone)] =>
            Cmd::StepNode(action == NextBone),
        _ if !view.editable => return None,
        ToggleAutoKey => Cmd::ToggleAutoKey,
        InsertPose if scene.can_insert => Cmd::InsertPose,
        CycleInterpolation if scene.can_interpolate && !scene.can_reset => Cmd::CycleInterpolation,
        ResetPose if scene.can_reset => Cmd::ResetPose,
        _ => return None,
    })
}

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
    fields: Query<&AnimationNumericInput, Without<feathrise_editor_ui::NumericInputDisabled>>,
    scene: Option<ResMut<SceneTimelineHost>>,
    management: Option<Res<super::clip_management::ClipManagement>>,
    mut library: Option<ResMut<super::pose_library::PoseLibrary>>,
    names: Query<(&super::clip_management::Field, &bevy::text::EditableText)>,
) {
    let host = &context.host;
    state.sync_animation_scope(host.tab, host.open && !host.closing && !host.switching_scene, host.weights_own_viewport);
    state.mouse_owned = false;
    state.wheel_owned = false;
    let mut scene = scene.filter(|s| s.open);
    let view_available = scene.is_none() && context.view_available(&preview, &media)
        && state.visible
        && !state.weight_rest_active()
        && context.source_matches(&state, &preview, &media, documents.asset_root());
    let available = view_available && !host.geometry_owns_viewport;
    // 结构历史和烘焙属于中央 GLB 的原动作。侧栏预览、重定向和场景轨道不认领文件写入。
    let rig_source = available && media.active(host.tab) && !state.retargeting()
        && media.model_tool_target(host.tab).is_some() && media.scene_animation.is_none();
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
        if event.outcome != NumericInputCommitOutcome::Accepted || !event.changed && !event.edited { continue; }
        let Ok(field) = fields.get(event.entity) else { continue; };
        let NumericValue::F32(value) = event.value else { continue; };
        if !value.is_finite() { continue; }
        if let Some(scene) = scene.as_deref_mut() {
            // 松开数字拖动时，鼠标保护只拦重复点击，必须接收本次已确认的数值。
            if !scene.editable || field.binding != field.field.scene_binding(scene) { continue; }
            scene.command = Some(match field.field {
                AnimationNumericField::Range(ClipFrameField::Frame) if !scene.can_reset =>
                    SceneClipCommand::Frame(ClipFrameField::Frame, value),
                _ if !scene.view.editable => continue,
                AnimationNumericField::Range(range) if !scene.can_reset => SceneClipCommand::Frame(range, value),
                AnimationNumericField::Frame if scene.view.key_time.is_some() && !scene.can_reset =>
                    SceneClipCommand::SetKeyFrame(value),
                AnimationNumericField::Color(_) | AnimationNumericField::Roughness => {
                    let Some(axis) = field.field.material_axis(scene.path) else { continue; };
                    if axis >= scene.view.key_values.len() { continue; }
                    SceneClipCommand::SetMaterial(axis, value)
                }
                _ => continue,
            });
            continue;
        }
        if !available || state.busy() || field.binding != state.revision || super::quality::repair::active(&state) { continue; }
        if let AnimationNumericField::Range(range) = field.field {
            let Some(session) = state.current().filter(|s| s.pose.is_none()) else { continue; };
            let Some(clip) = session.document.clips.get(session.clip) else { continue; };
            let time = (f64::from(value).round() / f64::from(state.fps)) as f32;
            let duration = state.playback_duration();
            match range {
                ClipFrameField::Frame => {
                    state.playing = false;
                    state.seek(time.clamp(0., duration));
                }
                ClipFrameField::EndFrame if state.editable() && event.changed => {
                    let id = clip.source_index;
                    state.playing = false;
                    state.pending = Some(PendingAction::Command(super::editing::Command::SetClipEnd { id, duration: time }));
                }
                _ => {}
            }
            continue;
        }
        if !state.editable() || !event.changed { continue; }
        match field.field {
            AnimationNumericField::Mix(field) => {
                super::mix::numeric(&mut state, field, value);
                continue;
            }
            AnimationNumericField::Rig(field) => {
                if rig_source { super::rig_controls::numeric(&mut state, field, value); }
                continue;
            }
            AnimationNumericField::FootStride => {
                if rig_source && !state.in_place_rig_preview() && value.is_finite() && value >= 0.
                    && let Some(s) = state.current_mut().filter(|s| s.show_skeleton_tools && s.pose.is_none())
                {
                    // 失焦与按钮可在同帧发生。参数本身不更换文档身份，让按钮读到刚确认的值。
                    s.foot_stride = (value > 0.).then_some(value);
                }
                continue;
            }
            AnimationNumericField::MinAngle | AnimationNumericField::MaxAngle => {
                change_joint_limit(&mut state, |old| {
                    let mut limit = old?;
                    if field.field == AnimationNumericField::MinAngle { limit.min = value; }
                    else { limit.max = value; }
                    Some(limit)
                });
                continue;
            }
            AnimationNumericField::OnionStep => {
                if !state.retargeting() && let Some(s) = state.current_mut().filter(|s| s.onion_frames > 0) {
                    s.onion_frames = value.round().max(1.) as u32;
                    state.changed();
                }
                continue;
            }
            _ => {}
        }
        if let Some(edit) = numeric_edit(&state, field.field, value) {
            state.playing = false;
            state.pending = Some(PendingAction::Edit(edit));
        }
    }
    if let Some(mut scene) = scene {
        // 失焦的数字先交给仍绑定的目标，不能被同帧的按钮覆盖。
        if scene.command.is_none() && !context.guard.blocked() {
            scene.command = buttons.iter().find_map(|(button, click, _)| {
                if button.binding != scene.button_binding() || !click.is_clicked() { return None; }
                scene_command(&scene, button.action)
            });
        }
        return;
    }
    if !available {
        state.mouse_owned = state.drag.take().is_some() || state.timeline_held;
        // 几何工具占用画布时只放行关闭按钮，仍经过相同的模态、焦点和忙碌门。
        if !host.geometry_owns_viewport || !view_available { return; }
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
    if available && state.in_place_rig_preview() && buttons.iter().any(|(button, click, _)| {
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
        if !available && button.action != AnimationAction::CloseTimeline { continue; }
        if matches!(button.action, AnimationAction::Rig(_) | AnimationAction::AutoFootLock) && !rig_source { continue; }
        if click.is_clicked() && button.binding == state.revision {
            // 动作管理的目标已按时间轴文档复验，只有来自文件属性的命令跟随右栏选择。
            let from_timeline = match button.action {
                AnimationAction::ToggleEditing => media.animation_target(host.tab).is_some() && state.timeline_shown(),
                AnimationAction::CreateClip => !state.in_place_rig_preview()
                    && management.as_ref().is_some_and(|menu| menu.open()),
                _ => false,
            };
            if matches!(button.action, AnimationAction::CreateClip | AnimationAction::ToggleEditing)
                && (host.weights_own_viewport || !from_timeline && (!host.sidebar_assets_visible || host.selected_asset != preview.selected_path)) {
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
            if let AnimationAction::Quality(op) = button.action {
                super::quality::ui::operate(&mut state, op, selection.as_deref_mut());
            } else if super::quality::repair::active(&state) {
                continue;
            } else if button.action == AnimationAction::Rig(RigAction::Controller) {
                let Some((_, name)) = names.iter().find(|(kind, _)| **kind == super::clip_management::Field::ControllerName)
                    .filter(|(_, name)| !name.is_composing()) else { continue; };
                if let Err(error) = super::rig_controls::operate(&mut state, RigAction::Controller, &name.value().to_string(), runtime.as_deref()) {
                    state.status = error;
                }
            } else if let AnimationAction::Library(operation) = button.action {
                if let Some(library) = library.as_deref_mut() {
                    // 仅命名操作读取输入框。内存剪贴板与库中选中的条目、名称编辑互不依赖。
                    let name = if matches!(operation, LibraryAction::Save | LibraryAction::Rename) {
                        let Some((_, name)) = names.iter().find(|(kind, _)| **kind == super::clip_management::Field::PoseName)
                            .filter(|(_, name)| !name.is_composing()) else { continue; };
                        name.value().to_string()
                    } else { String::new() };
                    library.operate(&mut state, operation, &name, host.project_identity.as_ref());
                }
            } else if button.action == AnimationAction::CreateMorphTrack {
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

}

/// 材质与形态键共用写入条件。关闭自动插帧后只能修改播放头精确时间上的已有键。
pub(super) fn can_edit_value(state: &AnimationEditorState) -> bool {
    state.current().is_some_and(|session| {
        session.pose.is_none() && session.channel
            .and_then(|row| session.document.clips.get(session.clip)?.channels.get(row))
            .is_some_and(|channel| state.auto_key || channel.key_at(session.position).is_some())
    })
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
        editable_weight: can_edit_value(state),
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
    if !channel.is_material() && !session.document.can_animate_node(channel.node) {
        return None;
    }
    let (before, after) = match field {
        AnimationNumericField::Frame => {
            let before = channel.keys.get(session.key?)?.clone();
            let mut after = before.clone();
            after.time = value.max(0.0) / state.fps as f32;
            (Some(before), after)
        }
        AnimationNumericField::MorphWeight | AnimationNumericField::Color(_) | AnimationNumericField::Roughness => {
            let axis = if field == AnimationNumericField::MorphWeight {
                morph_selection(state).filter(|morph| morph.editable_weight)?.index
            } else {
                if !can_edit_value(state) { return None; }
                field.material_axis(Some(&channel.path))?
            };
            // 已有键保留三次切线；新键沿用播放头处的整组采样，只改所选分量。
            let before = channel.key_at(session.position).cloned();
            let mut after = before.clone().unwrap_or_else(|| Keyframe {
                time: session.position,
                value: session.document.channel_value(channel, session.position),
                in_tangent: Vec::new(),
                out_tangent: Vec::new(),
            });
            *after.value.get_mut(axis)? = value;
            (before, after)
        }
        _ => return None,
    };
    (before.as_ref() != Some(&after)).then_some(Edit::Key {
        clip: session.clip,
        channel: channel_index,
        before,
        after: Some(after),
    })
}

/// 关节配置与插帧共用同一历史，调整上下限不改旧键。未完成的姿势不能被另一笔历史清除。
fn change_joint_limit(state: &mut AnimationEditorState, update: impl FnOnce(Option<super::data::JointLimit>)
    -> Option<super::data::JointLimit>) {
    if state.busy() || !state.editable() || state.retargeting() { return; }
    let Some(session) = state.current().filter(|s| s.show_joint_limit && s.pose.is_none()) else { return; };
    let Some(node) = session.selected_node.filter(|&i| session.document.can_limit_joint(i)) else { return; };
    let before = session.document.joint_limit(node);
    let after = update(before);
    if before != after {
        state.playing = false;
        state.pending = Some(PendingAction::Edit(Edit::JointLimit { node, before, after }));
    }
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
        Undo | Redo | InsertKey | DeleteKey | CycleInterpolation | InsertPose | PasteKeys
            | SelectPose | MovePose | RotatePose | ScalePose | TransformPose | ToggleAutoKey | ResetPose
            | ToggleIk | LockFoot | AutoFootLock | MirrorPose
            | TogglePoseLibrary | ToggleMotionPath | Library(_) | Rig(_)
            | ToggleSkeletonTools | ToggleOnion | ToggleJointLimit | Hinge(_) | ClearJointLimit | KeyJointLimit
            | PreviousMorphTarget | NextMorphTarget
    ) && !state.editable()
    {
        return;
    }
    // 临时姿势尚未进入曲线历史；其他曲线事务采用时会清姿势，必须先要求明确插入或还原。
    if state.current().is_some_and(|s| s.pose.is_some()) {
        if action == Undo {
            state.revert_temporary_pose();
            return;
        }
        if matches!(
            action,
            Reload
                | Redo
                | CreateClip
                | InsertKey
                | DeleteKey
                | CycleInterpolation
                | LockFoot | AutoFootLock
                | Hinge(_) | ClearJointLimit | KeyJointLimit
                | PasteKeys
                | PreviousClip
                | NextClip
                | TogglePlayback
        ) {
            state.status = "请先插入或还原临时姿势".into();
            return;
        }
    }
    if state.active_document().is_none_or(|document| document.clips.is_empty())
        && !(state.mix_preview().is_some() && matches!(action, TogglePlayback | ToggleLoop))
        && !matches!(action, CreateClip | ToggleEditing | CloseTimeline | Undo | Redo | Reload | UnbindModel)
    {
        return;
    }
    match action {
        CreateMorphTrack | Quality(_) => {} // 需核对或同步场景树选区，由 input 处理。
        Mix(operation) => super::mix::operate(state, operation),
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
            if let Err(error) = state.queue_new_clip(None) {
                state.status = error;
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
        CloseTimeline => { state.close_animation_timeline(); }
        PreviousBone | NextBone => {
            let next = state.current().and_then(|s| s.metadata.channel_trees.get(s.clip)?
                .adjacent(s.selected_node, action == NextBone));
            if let Some(node) = next { state.select_pose_node(node); }
        }
        SelectPose | MovePose | RotatePose | ScalePose | TransformPose => {
            let tool = action.pose_tool().unwrap();
            state.pose_tool = tool;
            // 切换工具仅定位对应通道；手柄松开后由原姿势事务提交历史。
            if let Some(session) = state.current_mut() {
                session.ik_enabled = false;
                session.select_tool_channel(tool);
            }
            state.changed();
        }
        Library(_) => return, // 依赖工程目录和输入框，已在控件释放时交给姿势库。
        Rig(operation) => {
            if let Err(error) = super::rig_controls::operate(state, operation, "", None) { state.status = error; }
        }
        Hinge(axis) => change_joint_limit(state, |old| Some(super::data::JointLimit {
            axis, min: old.map_or(-180., |l| l.min), max: old.map_or(180., |l| l.max),
        })),
        ClearJointLimit => change_joint_limit(state, |_| None),
        KeyJointLimit => {
            if state.retargeting() || state.busy() { return; }
            let Some(s) = state.current().filter(|s| s.show_joint_limit) else { return; };
            let Some(node) = s.selected_node.filter(|&i| s.document.joint_limit(i).is_some()) else { return; };
            state.pending = Some(PendingAction::Command(super::editing::Command::LimitPose {
                clip: s.clip, time: s.position, node,
            }));
            state.playing = false;
        }
        ToggleSkeletonTools | TogglePoseLibrary | ToggleMotionPath | ToggleOnion | ToggleJointLimit => {
            if state.retargeting() || state.busy() { return; }
            let Some(session) = state.current_mut() else { return; };
            match action {
                ToggleSkeletonTools => session.show_skeleton_tools = !session.show_skeleton_tools,
                TogglePoseLibrary => {
                    session.show_pose_library = !session.show_pose_library;
                    session.show_joint_limit = false;
                    session.rig_controls.open = false;
                }
                ToggleJointLimit => {
                    session.show_joint_limit = !session.show_joint_limit;
                    session.show_pose_library = false;
                    session.rig_controls.open = false;
                    if session.show_joint_limit { state.status = "选中关节，按静置局部轴限制姿势旋转。限制插帧只改当前帧".into(); }
                }
                ToggleOnion => {
                    session.onion_frames = if session.onion_frames == 0 { 1 } else { 0 };
                    if session.onion_frames > 0 { state.status = "洋葱皮显示前后帧骨架，调整间隔帧可比较更远的姿势".into(); }
                }
                _ => {
                    session.show_motion_path = !session.show_motion_path;
                    if session.show_motion_path { state.status = "选中关节查看整段运动轨迹，蓝色起始，橙色结束".into(); }
                }
            }
            state.changed();
        }
        AutoFootLock => {
            let Some(session) = state.current().filter(|s| s.show_skeleton_tools) else { return; };
            let target = super::types::BakeTarget::AutoFootLock { stride: session.foot_stride };
            if let Err(error) = super::rig::bake(state, target) { state.status = error; }
        }
        ToggleIk | LockFoot | MirrorPose => {
            if state.retargeting() || state.busy() { return; }
            state.playing = false;
            let fps = state.fps;
            let Some(session) = state.current_mut() else { return; };
            let (clip, time) = (session.clip, session.position);
            match action {
                ToggleIk => {
                    session.ik_enabled = !session.ik_enabled;
                    let enabled = session.ik_enabled;
                    session.select_tool_channel(super::types::PoseTool::Move);
                    state.pose_tool = super::types::PoseTool::Move;
                    state.status = if enabled { "末端 IK 已开启，选择手腕或脚掌并拖动移动手柄" }
                        else { "已恢复普通移动手柄" }.into();
                }
                LockFoot => {
                    if let Some(anchor) = session.foot_start.take() {
                        if anchor.time == time {
                            state.status = "已取消锁脚起点".into();
                        } else {
                            state.pending = Some(PendingAction::Command(super::types::Command::LockFoot {
                                clip, anchor, end: time, fps,
                            }));
                            state.status = "正在把锁脚区间写入关节旋转轨道".into();
                        }
                    } else if let Some(node) = session.selected_node {
                        session.foot_start = Some(super::types::FootAnchor { node, time, document: session.document.clone() });
                        state.status = "已标记脚掌，定位另一帧后点「锁到此帧」，原地再点取消".into();
                    }
                }
                MirrorPose => {
                    let draft = session.pose.clone();
                    state.pending = Some(PendingAction::Command(super::types::Command::MirrorPose { clip, time, draft }));
                    state.status = "正在镜像当前姿势并插帧".into();
                }
                _ => unreachable!(),
            }
            state.changed();
        }
        ToggleAutoKey => state.toggle_auto_key(),
        ResetPose => {
            if let Some(s) = state.current_mut() {
                s.pose = None;
            }
            state.changed();
        }
        InsertPose => state.insert_pose(),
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
            super::timeline::toggle_playback(state);
        }
        ToggleLoop => {
            state.playback = state.playback.next();
            if let Some(session) = state.current_mut() { session.elapsed = f64::from(session.position); }
            state.changed();
        }
        PreviousClip | NextClip => {
            if let Some(session) = state.current_mut() {
                let Some(clip) = action.adjacent_clip(session.clip, session.document.clips.len()) else { return; };
                session.select_clip(clip);
            }
            // 浏览内嵌片段只换播放内容。真实文件选片段和新建流程负责授权。
            state.return_to_animation_preview();
            state.playing = false;
            state.changed();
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
        InsertKey => state.insert_keys(false),
        DeleteKey => {
            let Some(session) = state.current() else { return; };
            let selection = if session.selected.0.is_empty() {
                let Some((row, key)) = session.channel.zip(session.key) else { return; };
                let Some(key) = session.document.clips[session.clip].channels.get(row).and_then(|c| c.keys.get(key)) else { return; };
                super::types::KeySelection::single(row, key.time)
            } else {
                session.selected.clone()
            };
            state.pending = Some(PendingAction::Command(super::editing::Command::Delete { clip: session.clip, selection }));
        }
        CycleInterpolation => {
            let Some(session) = state.current() else { return; };
            let Some(index) = session.channel else { return; };
            let Some(channel) = session.document.clips.get(session.clip).and_then(|c| c.channels.get(index)) else { return; };
            if channel.is_material() { return; }
            state.pending = Some(PendingAction::Edit(Edit::Interpolation {
                clip: session.clip,
                channel: index,
                before: channel.interpolation.clone(),
                after: channel.next_interpolation().to_owned(),
            }));
        }
    }
}
