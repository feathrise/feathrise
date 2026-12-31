//! 场景和模型投影至同一个 AnimationView。按所选通道能力控制操作，禁止按文档替换工具行。

use feathrise_editor_ui::{EditorChecked, UiInteraction, viewport_tools::{Tool, ToolRail}};
use feathrise_editor_core::viewport::ViewportMode;
use feathrise_editor_animation_model::{assembly::ClipFrameField, media::AssetPreviewSubAssetPanel, request::GlbTreeSelection};
use super::{
    components::*,
    control::{morph_selection, morph_track_target},
    docking::{BindModelButton, PropertySection},
    resources::AnimationEditorState,
    types::AnimationView,
};
use feathrise_editor_ui::colors;
use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick, NumericInputDisabled,
    NumericInputSetValue, NumericInputValue, NumericValue, round_to_decimals,
    localization::EditorLocale,
};

fn button_label(
    action: AnimationAction,
    view: &AnimationView,
    in_place: bool,
    editing: bool,
    locale: EditorLocale,
) -> String {
    match action {
        AnimationAction::CreateClip => locale.text("animation.mode.create").into(),
        AnimationAction::CreateMorphTrack => locale.editor_label("添加形态键轨道").into(),
        AnimationAction::PreviousMorphTarget => locale.editor_label("上一个").into(),
        AnimationAction::NextMorphTarget => locale.editor_label("下一个").into(),
        AnimationAction::ToggleEditing => locale.text(if editing {
            "animation.exit"
        } else {
            "animation.edit"
        }).into(),
        AnimationAction::PreviousBone => "上骨骼".into(),
        AnimationAction::NextBone => "下骨骼".into(),
        AnimationAction::SelectPose => "选择".into(),
        AnimationAction::ScalePose => "缩放 S".into(),
        AnimationAction::TransformPose => "变换".into(),
        AnimationAction::Quality(op) => locale.editor_label(match op {
            QualityAction::Previous => "上一项", QualityAction::Next => "下一项", QualityAction::Locate => "定位",
            QualityAction::Preview => "预览修复", QualityAction::Confirm => "确认新增副本",
            QualityAction::Cancel => "取消预览", QualityAction::Close => "关闭报告",
        }).into(),
        AnimationAction::ToggleIk => locale.editor_label("末端 IK").into(),
        AnimationAction::LockFoot => locale.editor_label("锁脚起点").into(),
        AnimationAction::AutoFootLock => locale.editor_label("自动锁脚").into(),
        AnimationAction::MirrorPose => locale.editor_label("镜像插帧").into(),
        AnimationAction::ToggleSkeletonTools => locale.editor_label("骨架工具").into(),
        AnimationAction::TogglePoseLibrary => locale.editor_label("姿势库").into(),
        AnimationAction::ToggleMotionPath => locale.editor_label("运动轨迹").into(),
        AnimationAction::ToggleOnion => locale.editor_label("洋葱皮").into(),
        AnimationAction::ToggleJointLimit => locale.editor_label("旋转限制").into(),
        AnimationAction::Rig(RigAction::Toggle) => locale.editor_label("控制与约束").into(),
        AnimationAction::Hinge(axis) => locale.editor_label(["绕 X 轴", "绕 Y 轴", "绕 Z 轴"][axis]).into(),
        AnimationAction::ClearJointLimit => locale.editor_label("解除限制").into(),
        AnimationAction::KeyJointLimit => locale.editor_label("限制插帧").into(),
        AnimationAction::Library(operation) => locale.editor_label(match operation {
            LibraryAction::Copy => "复制姿势", LibraryAction::Paste => "粘贴插帧",
            LibraryAction::Save => "另存姿势", LibraryAction::Apply => "应用插帧",
            LibraryAction::Previous => "上个姿势", LibraryAction::Next => "下个姿势",
            LibraryAction::Rename => "改名", LibraryAction::Delete => "删除姿势", LibraryAction::Refresh => "刷新",
        }).into(),
        AnimationAction::MovePose => "移动 G".into(),
        AnimationAction::RotatePose => "旋转 R".into(),
        AnimationAction::InsertPose if view.pose_bones > 1 => locale.format("animation.pose.insert", &[("count", view.pose_bones.to_string())]),
        AnimationAction::InsertPose => locale.editor_label("插入姿势").into(),
        AnimationAction::ToggleAutoKey => locale.text("label.auto-key").into(),
        AnimationAction::ResetPose => locale.editor_label("还原姿势").into(),
        AnimationAction::BindSelectedModel => locale.text("label.bind-selected-model").into(),
        AnimationAction::UnbindModel if in_place => locale.text("animation.binding.end").into(),
        AnimationAction::UnbindModel => locale.text("label.skeleton-only").into(),
        AnimationAction::PreviousClip => locale.text("label.previous-action").into(),
        AnimationAction::NextClip => locale.text("label.next-action").into(),
        AnimationAction::Reload => locale.editor_label("重载动作").into(),
        AnimationAction::Undo => "撤销".into(),
        AnimationAction::Redo => "重做".into(),
        AnimationAction::CycleInterpolation => match view.interpolation.as_str() {
            "LINEAR" => locale.text("animation.linear").into(),
            "STEP" => locale.text("animation.step").into(),
            "CUBICSPLINE" => locale.text("animation.cubic").into(),
            "" => "—".into(),
            raw => raw.into(),
        },
        _ => String::new(),
    }
}

fn enabled(
    action: AnimationAction,
    state: &AnimationEditorState,
    view: &AnimationView,
    writing_ui: bool,
) -> bool {
    if let AnimationAction::Quality(op) = action {
        return writing_ui && super::quality::ui::enabled(state, op);
    }
    if view.busy || super::quality::repair::active(state) {
        return false;
    }
    if let Some(common) = super::timeline::panel_action(action) {
        return state.current().is_some_and(|s| super::timeline::enabled(common, state, s, writing_ui));
    }
    let author = writing_ui && view.editable;
    let direct_source = !state.in_place_rig_preview();
    match action {
        AnimationAction::Mix(op) => writing_ui && super::mix::enabled(state, op),
        _ if state.mix_preview().is_some() && !matches!(action, AnimationAction::CloseTimeline | AnimationAction::ToggleEditing) => false,
        AnimationAction::CreateClip => state.can_create_clip(),
        AnimationAction::ToggleEditing => if state.editing_animation() {
            !view.pose_dirty
        } else {
            state.can_edit_selected()
        },
        // 临时姿势未处理时仍允许点击，让原状态栏说明需要先插入或还原。
        AnimationAction::CloseTimeline => true,
        AnimationAction::Reload => direct_source && author && !view.dirty,
        _ if !view.visible || view.clip_count == 0 => false,
        AnimationAction::PreviousClip | AnimationAction::NextClip => direct_source && !view.pose_dirty
            && action.adjacent_clip(view.clip_index, view.clip_count).is_some(),
        AnimationAction::BindSelectedModel => direct_source,
        AnimationAction::PreviousBone | AnimationAction::NextBone => state.current().is_some_and(|s|
            s.metadata.channel_trees.get(s.clip).is_some_and(|tree|
                tree.adjacent(s.selected_node, action == AnimationAction::NextBone).is_some())),
        AnimationAction::CycleInterpolation => {
            author && view.selected_channel.is_some() && !view.pose_dirty && state.current().is_some_and(|s|
                s.channel.and_then(|index| s.document.clips.get(s.clip)?.channels.get(index)).is_some_and(|c| !c.is_material()))
        }
        AnimationAction::CreateMorphTrack
        | AnimationAction::PreviousMorphTarget
        | AnimationAction::NextMorphTarget
        | AnimationAction::InsertPose
        | AnimationAction::SelectPose
        | AnimationAction::ScalePose
        | AnimationAction::TransformPose
        | AnimationAction::MovePose
        | AnimationAction::RotatePose => author,
        AnimationAction::ToggleAutoKey => writing_ui,
        AnimationAction::ToggleSkeletonTools | AnimationAction::ToggleIk | AnimationAction::MirrorPose | AnimationAction::TogglePoseLibrary
        | AnimationAction::ToggleMotionPath | AnimationAction::ToggleOnion | AnimationAction::ToggleJointLimit
        | AnimationAction::Library(_) => author && !state.retargeting(),
        AnimationAction::Hinge(_) | AnimationAction::ClearJointLimit | AnimationAction::KeyJointLimit =>
            author && !view.pose_dirty && !state.retargeting() && state.current().is_some_and(|s|
                s.show_joint_limit && s.selected_node.is_some_and(|i| s.document.can_limit_joint(i)
                    && (matches!(action, AnimationAction::Hinge(_)) || s.document.joint_limit(i).is_some()))),
        AnimationAction::LockFoot => author && !state.retargeting() && !view.pose_dirty
            && state.current().is_some_and(|session| session.selected_node.is_some() || session.foot_start.is_some()),
        AnimationAction::ResetPose => writing_ui && view.pose_dirty,
        _ => true,
    }
}

fn set_disabled(commands: &mut Commands, entity: Entity, enabled: bool, disabled: bool) {
    if enabled == disabled {
        if enabled {
            commands.entity(entity).remove::<InteractionDisabled>();
        } else {
            commands.entity(entity).insert(InteractionDisabled);
        }
    }
}

fn background(interaction: &UiInteraction, enabled: bool, selected: bool) -> BackgroundColor {
    BackgroundColor(if !enabled {
        colors::SLOT_BG_DISABLED
    } else if *interaction == UiInteraction::Pressed {
        colors::SELECT_BG_PRESSED
    } else if *interaction == UiInteraction::Hovered {
        colors::SELECT_BG_HOVER
    } else if selected {
        colors::SELECT_BG
    } else {
        colors::SLOT_BG
    })
}

pub(super) fn sync(
    mut commands: Commands,
    state: Res<AnimationEditorState>,
    dock: super::docking::Context,
    mut rails: Query<&mut ToolRail>,
    tools: Query<(Entity, &Tool, Has<AnimationButton>)>,
    mut nodes: Query<(
        &mut Node, Option<&AnimationPanel>, Option<&AnimationNumericSlot>,
        Option<&AssetPreviewSubAssetPanel>, Option<&AnimationWriteControls>, Has<AnimationDirectSourceControls>,
        Option<&PropertySection>, Has<BindModelButton>, Has<AnimationTimelineClose>, Has<ClipNavigation>,
    ), Or<(With<AnimationPanel>, With<AnimationNumericSlot>,
        With<AssetPreviewSubAssetPanel>, With<AnimationWriteControls>, With<AnimationDirectSourceControls>,
        With<PropertySection>, With<AnimationTimelineClose>, With<ClipNavigation>)>>,
    mut buttons: Query<(Entity, &mut AnimationButton, &UiInteraction, &mut BackgroundColor,
        Has<InteractionDisabled>, Option<&mut EditorButtonClick>, Option<&mut MorphTrackTarget>, Option<&mut EditorChecked>)>,
    mut labels: Query<(&AnimationLabel, &mut Text, &mut TextLayout)>,
    locale: Option<Res<EditorLocale>>,
    selection: Option<Res<GlbTreeSelection>>,
    active: Res<ActiveNumericInput>,
    mut active_scrub: ResMut<ActiveNumericInputScrub>,
    mut inputs: Query<(
        Entity,
        &mut AnimationNumericInput,
        &NumericInputValue,
        Has<NumericInputDisabled>,
    )>,
    mut set_values: MessageWriter<NumericInputSetValue>,
    library: Option<Res<super::pose_library::PoseLibrary>>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    let scene = dock.scene();
    // 场景拥有面板时不读取后台 GLB 的选区、临时姿势、形态键或播放头。
    let model = scene.is_none().then(|| state.view());
    let view = scene.map(|s| &s.view).or(model.as_ref()).expect("面板绑定唯一动画文档");
    let expanded_glb = dock.central_glb().is_some();
    let in_place = model.is_some() && state.in_place_rig_preview();
    let editing = scene.map_or_else(|| state.editing_animation(), |s| s.editing);
    let writing_ui = editing && (scene.is_some() || !dock.weights_own_viewport());
    let geometry_owns_viewport = model.is_some() && dock.geometry_owns_viewport();
    let clip_ui = view.visible && view.clip_count > 0;
    let ready = clip_ui && !geometry_owns_viewport && !view.busy && scene.is_none_or(|s| s.editable)
        && (scene.is_some() || !super::quality::repair::active(&state));
    let morph = model.as_ref().and_then(|_| morph_selection(&state));
    let path = if let Some(scene) = scene { scene.path } else {
        state.current().and_then(|s| Some(s.document.clips.get(s.clip)?.channels.get(s.channel?)?.path.as_str()))
    };
    let morph_track = model.as_ref().and_then(|_| morph_track_target(&state, selection.as_deref()));
    let binding_candidate = expanded_glb && dock.binding_candidate(&state);
    // 复用对象模式的同一组按钮。离开姿势时撤销旧文档的写权限和点击绑定。
    let previewing_mix = model.is_some() && state.mix_preview().is_some();
    let pose = model.is_some() && writing_ui && clip_ui && !geometry_owns_viewport
        && !previewing_mix && !super::quality::repair::active(&state);
    let ik = pose && state.current().is_some_and(|s| s.ik_enabled);
    let locking = pose && state.current().is_some_and(|s| s.foot_start.is_some());
    let skeleton = state.current().filter(|s| pose && !state.retargeting() && s.show_skeleton_tools);
    let show_library = skeleton.is_some_and(|s| s.show_pose_library);
    let show_path = skeleton.is_some_and(|s| s.show_motion_path);
    let onion = skeleton.map_or(0, |s| s.onion_frames);
    let limits = skeleton.filter(|s| s.show_joint_limit);
    let rig_source = skeleton.is_some() && expanded_glb && !dock.scene_reference();
    let rig = rig_source.then(|| super::rig_controls::Panel::open(&state)).flatten();
    let mix = model.as_ref().and_then(|_| state.mix_draft());
    let limit = limits.and_then(|s| s.document.joint_limit(s.selected_node?));
    if let Ok(mut rail) = rails.single_mut() {
        let mut selected = None;
        for (entity, tool, bound) in &tools {
            let action = match tool.0 {
                ViewportMode::Select => AnimationAction::SelectPose,
                ViewportMode::Move => AnimationAction::MovePose,
                ViewportMode::Rotate => AnimationAction::RotatePose,
                ViewportMode::Scale => AnimationAction::ScalePose,
                ViewportMode::Transform => AnimationAction::TransformPose,
                _ => continue,
            };
            if pose && action.pose_tool() == Some(view.pose_tool) { selected = Some(tool.0); }
            if pose && !bound {
                commands.entity(entity).insert(AnimationButton { action, binding: view.binding });
            } else if !pose && bound {
                commands.entity(entity).remove::<(AnimationButton, InteractionDisabled)>();
            }
        }
        if rail.pose != selected { rail.pose = selected; }
    }
    for (mut node, panel, numeric, subassets, write, direct, property, bind_model, close, navigation) in &mut nodes {
        if navigation {
            let shown = clip_ui && !in_place;
            node.display = if shown { Display::Flex } else { Display::None };
            continue;
        }
        if close {
            node.display = if expanded_glb || scene.is_some() { Display::Flex } else { Display::None };
            continue;
        }
        if panel.is_some() || write.is_some() || direct || property.is_some() {
            // 预览保留原片段和播放区，写按钮、数值框和姿势工具跟随显式编辑。
            let shown = if panel.is_some() {
                view.visible || editing
            } else if let Some(write) = write {
                match write {
                    AnimationWriteControls::SourceTools => !previewing_mix,
                    _ if !writing_ui => false,
                    AnimationWriteControls::Clip => clip_ui && !previewing_mix,
                    AnimationWriteControls::Skeleton => pose && !state.retargeting(),
                    AnimationWriteControls::SkeletonTools => skeleton.is_some(),
                    AnimationWriteControls::AutoFootLock => rig_source && !in_place,
                    AnimationWriteControls::PoseLibrary => show_library,
                    AnimationWriteControls::JointLimit => limits.is_some(),
                    AnimationWriteControls::RigPanel => rig.is_some(),
                    AnimationWriteControls::MixPanel => mix.is_some(),
                    AnimationWriteControls::QualityPanel => model.is_some() && clip_ui && super::quality::current(&state).is_some(),
                    AnimationWriteControls::ModelClipMenu => model.is_some() && clip_ui && !state.retargeting(),
                    AnimationWriteControls::RigButton(RigAction::Toggle) => rig_source,
                    AnimationWriteControls::RigButton(op) => rig.is_some_and(|panel| panel.visible(*op)),
                    AnimationWriteControls::History => true,
                    AnimationWriteControls::MorphTrack => clip_ui && morph_track.is_some(),
                    AnimationWriteControls::MorphValues => clip_ui && morph.is_some(),
                }
            } else if direct {
                model.is_some() && clip_ui && !in_place && (!bind_model || !expanded_glb || binding_candidate)
            } else if property == Some(&PropertySection::Binding) && scene.is_some() {
                false
            } else if expanded_glb && property == Some(&PropertySection::Binding) {
                // 默认内嵌动作没有独立绑定。只在实际绑定或工程动作预览时提供退出和状态。
                view.visible && state.preview_model_path().is_some()
            } else {
                clip_ui || (view.visible && (property == Some(&PropertySection::Clips) || in_place && property == Some(&PropertySection::Binding)))
            };
            let display = if shown && property == Some(&PropertySection::Clips) {
                Display::Grid
            } else if shown {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
        } else if let Some(slot) = numeric {
            let display = match slot.0 {
                AnimationNumericField::Range(_) if !clip_ui => Display::None,
                AnimationNumericField::OnionStep if onion == 0 => Display::None,
                AnimationNumericField::Rig(field) if rig.and_then(|panel| panel.value(field)).is_none() => Display::None,
                AnimationNumericField::Color(_) | AnimationNumericField::Roughness
                    if slot.0.material_axis(path).is_none() => Display::None,
                _ => Display::Flex,
            };
            if node.display != display {
                node.display = display;
            }
        } else if subassets.is_some()
            && !expanded_glb
            && view.visible
            && node.display != Display::None
        {
            // 中央 GLB 的子资产在右侧属性，其他动画预览仍沿用原紧凑布局。
            node.display = Display::None;
        }
    }
    for (entity, mut marker, interaction, mut color, disabled, click, target, checked) in &mut buttons {
        if marker.action.pose_tool().is_some() && !pose { continue; }
        if let Some(mut checked) = checked {
            checked.set_if_neq(EditorChecked(view.auto_key));
        }
        let mut target_changed = false;
        if let Some(mut target) = target && target.0 != morph_track {
            target.0 = morph_track;
            target_changed = true;
        }
        let binding = scene.map_or(view.binding, |s| s.button_binding());
        if marker.binding != binding || target_changed {
            if let Some(mut click) = click {
                click.invalidate();
            }
            marker.binding = binding;
        }
        let enabled = scene.map_or_else(|| {
            (!geometry_owns_viewport || marker.action == AnimationAction::CloseTimeline)
                && !state.weight_rest_active()
                && ((in_place && marker.action == AnimationAction::UnbindModel)
                    || enabled(marker.action, &state, view, writing_ui))
                && match marker.action {
                    AnimationAction::CreateMorphTrack => morph_track.is_some(),
                    AnimationAction::Library(op) => show_library && library.as_deref().is_some_and(|l| l.enabled(op, view.pose_dirty)),
                    AnimationAction::Rig(RigAction::Toggle) => rig_source && view.editable,
                    AnimationAction::AutoFootLock => rig_source && !in_place && view.editable && !state.playing && !view.pose_dirty,
                    AnimationAction::Rig(op) => rig.is_some_and(|panel| panel.enabled(op)),
                    AnimationAction::PreviousMorphTarget => morph.is_some_and(|morph| morph.index > 0),
                    AnimationAction::NextMorphTarget => morph.is_some_and(|morph| morph.index + 1 < morph.count),
                    _ => true,
                }
        }, |s| super::control::scene_command(s, marker.action).is_some());
        set_disabled(&mut commands, entity, enabled, disabled);
        if marker.action.pose_tool().is_some() { continue; } // 竖栏统一绘制工具状态。
        let selected = marker.action == AnimationAction::InsertPose
            || marker.action == AnimationAction::ToggleIk && ik
            || marker.action == AnimationAction::ToggleSkeletonTools && skeleton.is_some()
            || marker.action == AnimationAction::TogglePoseLibrary && show_library
            || marker.action == AnimationAction::ToggleMotionPath && show_path
            || marker.action == AnimationAction::ToggleOnion && onion > 0
            || marker.action == AnimationAction::ToggleJointLimit && limits.is_some()
            || marker.action == AnimationAction::Rig(RigAction::Toggle) && rig.is_some()
            || matches!(marker.action, AnimationAction::Mix(op) if mix.is_some_and(|draft| {
                let layer = draft.layers[draft.index];
                match op {
                    MixAction::Loop => layer.looping,
                    MixAction::Invert => layer.inverted,
                    MixAction::FullBody => layer.root.is_none(),
                    MixAction::Mask => layer.root.is_some(),
                    MixAction::Preview => draft.preview.is_some(),
                    _ => false,
                }
            }))
            || matches!(marker.action, AnimationAction::Rig(op) if rig.is_some_and(|panel| panel.selected(op)))
            || limit.is_some_and(|l| marker.action == AnimationAction::Hinge(l.axis))
            || marker.action == AnimationAction::LockFoot && locking
            || (marker.action == AnimationAction::ToggleEditing && (writing_ui || model.is_some() && state.can_edit_selected()));
        color.set_if_neq(background(interaction, enabled, selected));
    }
    for (kind, mut text, mut layout) in &mut labels {
        if matches!(kind, AnimationLabel::Clip) {
            // 属性栏允许长名称折行，时间轴内只显示一行，不能推移播放栏。
            let linebreak = if in_place { bevy::text::LineBreak::WordOrCharacter } else { bevy::text::LineBreak::NoWrap };
            if layout.linebreak != linebreak { layout.linebreak = linebreak; }
        }
        let value = match *kind {

            AnimationLabel::Clip if !in_place => view.clip_name.clone(),
            AnimationLabel::PoseSummary if show_library => library.as_deref().map(|l| l.summary(locale)).unwrap_or_default(),
            AnimationLabel::PoseSummary => String::new(),
            AnimationLabel::RigSummary => rig.map(|panel| panel.summary(locale)).unwrap_or_default(),
            AnimationLabel::MixSummary => super::mix::summary(&state, locale),
            AnimationLabel::QualitySummary => super::quality::ui::summary(&state, locale),
            AnimationLabel::Button(AnimationAction::Mix(op)) =>
                locale.editor_label(super::mix::label(op, mix.is_some_and(|d| d.preview.is_some()))).into(),
            AnimationLabel::Button(AnimationAction::Rig(op)) if op != RigAction::Toggle =>
                rig.map(|panel| panel.label(op, locale)).unwrap_or_default(),
            AnimationLabel::Button(AnimationAction::Library(LibraryAction::Delete))
                if library.as_deref().is_some_and(|l| l.confirming) => locale.editor_label("确认删除").into(),
            AnimationLabel::Clip => {
                if view.clip_count > 0 {
                    locale.format("animation.clip.current", &[
                        ("index", (view.clip_index + 1).to_string()),
                        ("count", view.clip_count.to_string()),
                        ("name", view.clip_name.clone()),
                    ])
                } else {
                    locale.text("label.animation-editor").into()
                }
            }
            AnimationLabel::ClipParameters => {
                if !in_place || view.clip_count == 0 {
                    String::new()
                } else {
                    // 属性只回显当前片段及稳定的播放参数。逐帧播放头仍由原时间轴展示。
                    locale.format("animation.clip.parameters", &[
                        ("duration", format!("{:.2}", view.duration)),
                        ("fps", view.fps.to_string()),
                        ("speed", view.speed.to_string()),
                        ("loop", locale.editor_label(view.playback.label()).into()),
                    ])
                }
            }
            AnimationLabel::ClipSummary => {
                let (index, count, duration) = (view.clip_index, view.clip_count, view.duration);
                locale.format("animation.summary", &[
                    ("index", (index + 1).to_string()), ("count", count.to_string()), ("duration", format!("{duration:.2}")),
                ])
            }
            AnimationLabel::Bone if view.bone_name.is_empty() => locale.editor_label("请选择节点").into(),
            AnimationLabel::Bone => {
                let joint = model.is_some() && state.current().is_some_and(|s|
                    s.selected_node.is_some_and(|node| s.metadata.joints.contains(&node)));
                let name = feathrise_editor_ui::animation_timeline::short_node_name(&view.bone_name);
                locale.format(if joint { "animation.pose.bone" } else { "animation.pose.node" },
                    &[("name", name.to_owned())])
            }
            AnimationLabel::Interpolation => locale.text("animation.interpolation").into(),
            AnimationLabel::Model => {
                if !view.model_status.is_empty() {
                    view.model_status.clone()
                } else {
                    locale.text("animation.binding.hint").into()
                }
            }
            AnimationLabel::MorphTarget => morph.map_or_else(String::new, |morph| {
                let name = morph.name.unwrap_or_else(|| locale.editor_label("形态键"));
                format!("{name} · {}/{}", morph.index + 1, morph.count)
            }),
            AnimationLabel::Hint if morph.is_some() => {
                if morph.is_some_and(|morph| morph.editable_weight) {
                    String::new()
                } else {
                    locale.editor_label("请移到已有关键帧，或开启自动插帧").into()
                }
            }
            AnimationLabel::Hint => locale.text("animation.timeline.zoom").into(),
            AnimationLabel::Status => {
                let mut status = if view.busy {
                    locale.text("animation.status.busy").to_owned()
                } else if !writing_ui || !view.editable {
                    locale.text("animation.status.read").to_owned()
                } else {
                    let file = if scene.is_some() { "scene.glb".into() }
                        else { state.source().and_then(|s| s.file_name()).unwrap_or_default().to_string_lossy() };
                    let key = if scene.is_none() && dock.scene_reference() {
                        "animation.status.edit_source"
                    } else { "animation.status.edit" };
                    let target = locale.format(key, &[("file", file.into_owned())]);
                    let saved = locale.text(if view.dirty { "document.unsaved" } else { "animation.status.saved" });
                    format!("{target} · {saved}")
                };
                if !view.status.is_empty() {
                    status.push_str(" · ");
                    // 求解器会在回退原因中附带具体约束诊断，只有这个参数也是编辑器文案。
                    let notice = locale.editor_notice_with("animation.rig.preview_error", &view.status,
                        |_, error| locale.editor_notice(error).into_owned())
                        .map_or_else(|| locale.editor_notice(&view.status), std::borrow::Cow::Owned);
                    status.push_str(&notice);
                }
                status
            }
            AnimationLabel::Button(AnimationAction::LockFoot) if locking => locale.editor_label("锁到此帧").into(),
            AnimationLabel::Button(action) => button_label(action, view, in_place, editing, locale),
        };
        if text.as_str() != value {
            **text = value;
        }
    }
    for (entity, mut marker, current, disabled) in &mut inputs {
        let target = match marker.field {
            AnimationNumericField::Range(field) => {
                let seconds = if field == ClipFrameField::Frame { view.position } else { view.duration };
                Some((seconds * view.fps as f32).round())
            }
            AnimationNumericField::Frame => view.key_time.map(|time| time * view.fps as f32),
            AnimationNumericField::Color(_) | AnimationNumericField::Roughness =>
                marker.field.material_axis(path).and_then(|axis| view.key_values.get(axis).copied()),
            AnimationNumericField::MorphWeight => morph.and_then(|morph| view.key_values.get(morph.index).copied()),
            AnimationNumericField::OnionStep => (onion > 0).then_some(onion as f32),
            AnimationNumericField::FootStride => skeleton.filter(|_| rig_source && !in_place)
                .map(|s| s.foot_stride.unwrap_or(0.)),
            AnimationNumericField::MinAngle => limit.map(|l| l.min),
            AnimationNumericField::MaxAngle => limit.map(|l| l.max),
            AnimationNumericField::Rig(field) => rig.and_then(|panel| panel.value(field)),
            AnimationNumericField::Mix(field) => mix.map(|draft| field.value(draft)),
        };
        let enabled = ready && target.is_some() && match marker.field {
            AnimationNumericField::Range(ClipFrameField::Frame) => !view.pose_dirty,
            AnimationNumericField::Rig(_) => rig.is_some_and(|panel| panel.writable()),
            AnimationNumericField::MorphWeight => writing_ui && view.editable && morph.is_some_and(|m| m.editable_weight),
            AnimationNumericField::Color(_) | AnimationNumericField::Roughness =>
                writing_ui && view.editable && (scene.is_some() || super::control::can_edit_value(&state)),
            _ => writing_ui && view.editable && !view.pose_dirty,
        };
        if enabled == disabled {
            if enabled {
                commands.entity(entity).remove::<NumericInputDisabled>();
            } else {
                commands.entity(entity).insert(NumericInputDisabled);
            }
        }
        let binding = scene.map_or(view.binding, |s| marker.field.scene_binding(s));
        let rebound = marker.binding != binding;
        if rebound { marker.binding = binding; }
        // 身份变化必须终止旧输入；同身份的表现刷新绝不覆盖正在录入或拖动的缓冲。
        let captured = active_scrub.entity == Some(entity);
        if captured && (rebound || !enabled) {
            // 公共SetValue只清字符焦点；本域仅在Committed写草稿，可直接结束旧捕获，避免松键改写新目标。
            *active_scrub = ActiveNumericInputScrub::default();
        }
        let editing = active.entity == Some(entity) || active_scrub.entity == Some(entity);
        let decimals = match marker.field {
            AnimationNumericField::Range(_) | AnimationNumericField::OnionStep => 0,
            AnimationNumericField::MinAngle | AnimationNumericField::MaxAngle => 2,
            AnimationNumericField::Frame | AnimationNumericField::FootStride => 3,
            AnimationNumericField::Rig(field) => field.spec().4,
            AnimationNumericField::Mix(field) => field.spec().4,
            AnimationNumericField::Color(_) | AnimationNumericField::Roughness | AnimationNumericField::MorphWeight => 5,
        };
        let target = round_to_decimals(target.unwrap_or(0.0), decimals).clamp(f32::MIN, f32::MAX);
        if rebound || (!enabled && editing) || (!editing && current.0.as_f32() != Some(target)) {
            set_values.write(NumericInputSetValue {
                entity,
                value: NumericValue::F32(target),
                cancel_edit: true,
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_actions_stay_read_only_until_explicit_edit_and_weights_hide_animation_writes() {
        use crate::{data::tests::test_document, resources::Session};
        use feathrise_editor_animation_model::host::AnimationHost;

        let source = std::path::PathBuf::from("fixture.glb");
        let mut state = AnimationEditorState::default();
        state.active = Some(source.clone());
        state.sessions.insert(source, Session::new(test_document()));
        state.visible = true;
        let mut app = App::new();
        app.insert_resource(state)
            .init_resource::<AnimationHost>()
            .init_resource::<ActiveNumericInput>()
            .init_resource::<ActiveNumericInputScrub>()
            .add_message::<NumericInputSetValue>()
            .add_systems(Update, sync);
        let world = app.world_mut();
        let spawn_button = |world: &mut World, action| {
            world.spawn((
                AnimationButton { action, ..default() },
                UiInteraction::None,
                Node::default(),
                BackgroundColor::default(),
            )).id()
        };
        let launch = spawn_button(world, AnimationAction::ToggleEditing);
        let insert = spawn_button(world, AnimationAction::InsertPose);
        let close = spawn_button(world, AnimationAction::CloseTimeline);
        world.entity_mut(insert).insert(AnimationWriteControls::Clip);
        let clip = spawn_button(world, AnimationAction::PreviousClip);
        let rail = world.spawn(ToolRail::default()).id();
        for mode in [ViewportMode::Select, ViewportMode::Move, ViewportMode::Rotate, ViewportMode::Scale, ViewportMode::Transform] {
            world.spawn((Tool(mode), UiInteraction::None, BackgroundColor::default(), ChildOf(rail)));
        }
        let pose_visible = |app: &App| app.world().get::<ToolRail>(rail).unwrap().pose.is_some();
        let history = world.spawn((AnimationWriteControls::History, Node::default())).id();
        let shown = |app: &App, entity| app.world().get::<Node>(entity).unwrap().display != Display::None;
        let available = |app: &App, entity| app.world().get::<InteractionDisabled>(entity).is_none();

        app.update();
        assert!(!available(&app, clip));
        assert!(!available(&app, launch));
        assert!(!available(&app, insert) && !shown(&app, insert));
        assert!(!pose_visible(&app) && !shown(&app, history));

        assert!(app.world_mut().resource_mut::<AnimationEditorState>().select_current_clip());
        app.update();
        assert!(available(&app, launch));
        assert!(!shown(&app, insert) && !pose_visible(&app));

        assert!(app.world_mut().resource_mut::<AnimationEditorState>().enter_animation_edit());
        app.update();
        assert!(available(&app, insert) && shown(&app, insert));
        assert!(pose_visible(&app) && shown(&app, history));
        app.world_mut().resource_mut::<AnimationEditorState>().pose_tool = ViewportMode::Transform;
        app.update();
        assert_eq!(app.world().get::<ToolRail>(rail).unwrap().pose, Some(ViewportMode::Transform));

        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
        app.update();
        assert!(!available(&app, clip));
        assert!(!available(&app, insert) && !shown(&app, insert));
        assert!(!pose_visible(&app) && !shown(&app, history));

        // 唯一片段撤销后，历史仍可见，骨架写控件随片段消失。
        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = false;
        app.world_mut().resource_mut::<AnimationHost>().geometry_owns_viewport = true;
        app.update();
        assert!(available(&app, close), "几何工具接管画布时仍可关闭时间轴");
        app.world_mut().resource_mut::<AnimationHost>().geometry_owns_viewport = false;
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        std::sync::Arc::make_mut(&mut state.current_mut().unwrap().document).clips.clear();
        app.update();
        assert!(available(&app, launch) && shown(&app, history));
        assert!(!shown(&app, insert) && !pose_visible(&app));
    }
}
