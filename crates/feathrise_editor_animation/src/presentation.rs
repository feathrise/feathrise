//! 显示 GLB 的片段设置、骨骼姿势和曲线数值，目标变化时取消旧数字输入。

use feathrise_editor_ui::{EditorChecked, UiInteraction};
use feathrise_editor_animation_model::{media::AssetPreviewSubAssetPanel, request::GlbTreeSelection};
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
        AnimationAction::MovePose => "移动 G".into(),
        AnimationAction::RotatePose => "旋转 R".into(),
        AnimationAction::InsertPose if view.pose_bones > 0 => locale.format("animation.pose.insert", &[("count", view.pose_bones.to_string())]),
        AnimationAction::InsertPose => locale.editor_label("插入姿势").into(),
        AnimationAction::ToggleAutoKey => locale.text("label.auto-key").into(),
        AnimationAction::ResetPose => locale.editor_label("还原姿势").into(),
        AnimationAction::BindSelectedModel => "绑定所选模型".into(),
        AnimationAction::UnbindModel if in_place => "结束动作预览".into(),
        AnimationAction::UnbindModel => "仅骨架".into(),
        AnimationAction::PreviousClip => "前动作".into(),
        AnimationAction::NextClip => "后动作".into(),
        AnimationAction::Save => if view.dirty { "保存 *" } else { "保存" }.into(),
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
    if view.busy {
        return false;
    }
    if let Some(common) = super::timeline::panel_action(action) {
        return state.current().is_some_and(|s| super::timeline::enabled(common, state, s, writing_ui));
    }
    let author = writing_ui && view.editable;
    let direct_source = !state.in_place_rig_preview();
    match action {
        AnimationAction::CreateClip => state.can_create_clip(),
        AnimationAction::ToggleEditing => if state.editing_animation() {
            !view.pose_dirty
        } else {
            state.can_edit_selected()
        },
        // 临时姿势未处理时仍允许点击，让原状态栏说明需要先插入或还原。
        AnimationAction::CloseTimeline => true,
        // 撤销唯一的新动画之后，保存和历史仍属于当前源。
        AnimationAction::Save => author && view.dirty && !view.pose_dirty,
        AnimationAction::Reload => direct_source && author && !view.dirty,
        _ if !view.visible || view.clip_count == 0 => false,
        AnimationAction::PreviousClip => direct_source && view.clip_index > 0,
        AnimationAction::NextClip => direct_source && view.clip_index + 1 < view.clip_count,
        AnimationAction::BindSelectedModel => direct_source,
        AnimationAction::CycleInterpolation => {
            author && view.selected_channel.is_some() && !view.pose_dirty
        }
        AnimationAction::CreateMorphTrack
        | AnimationAction::PreviousMorphTarget
        | AnimationAction::NextMorphTarget
        | AnimationAction::InsertPose
        | AnimationAction::SelectPose
        | AnimationAction::ScalePose
        | AnimationAction::MovePose
        | AnimationAction::RotatePose => author,
        AnimationAction::ToggleAutoKey => writing_ui,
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
    curve: Option<Res<super::curve_editor::CurveEditor>>,
    mut nodes: Query<(
        &mut Node, Option<&AnimationPanel>, Option<&AnimationPoseToolbar>, Option<&AnimationNumericSlot>,
        Option<&AssetPreviewSubAssetPanel>, Option<&AnimationWriteControls>, Has<AnimationDirectSourceControls>,
        Option<&PropertySection>, Has<BindModelButton>, Has<AnimationChannelFooter>, Has<AnimationTimelineClose>,
    ), Or<(With<AnimationPanel>, With<AnimationPoseToolbar>, With<AnimationNumericSlot>,
        With<AssetPreviewSubAssetPanel>, With<AnimationWriteControls>, With<AnimationDirectSourceControls>,
        With<PropertySection>, With<AnimationChannelFooter>, With<AnimationTimelineClose>)>>,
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
        Option<&mut feathrise_editor_ui::NumericInputScrubConfig>,
    )>,
    mut set_values: MessageWriter<NumericInputSetValue>,
) {
    let view = state.view();
    let locale = locale.as_deref().copied().unwrap_or_default();
    let expanded_glb = dock.central_glb().is_some();
    let in_place = state.in_place_rig_preview();
    let editing = state.editing_animation();
    let writing_ui = editing && !dock.weights_own_viewport();
    let geometry_owns_viewport = dock.geometry_owns_viewport();
    let ready = view.visible && !geometry_owns_viewport && !view.busy && view.clip_count > 0;
    let clip_ui = view.visible && view.clip_count > 0;
    let morph = morph_selection(&state);
    let path = state.current().and_then(|session| {
        Some(session.document.clips.get(session.clip)?.channels.get(session.channel?)?.path.as_str())
    });
    let morph_track = morph_track_target(&state, selection.as_deref());
    let binding_candidate = expanded_glb && dock.binding_candidate(&state);
    // 展开时按工具行（含 XYZ 与换行提示）和曲线的真实高度排版。
    // 停靠区放不下时仍由原滚动区收缩，让曲线手柄可达。
    let footer_height = if curve.as_ref().is_some_and(|curve| curve.open_for(&state)) { Val::Auto } else { px(52) };
    for (mut node, panel, toolbar, numeric, subassets, write, direct, property, bind_model, footer, close) in &mut nodes {
        if close {
            node.display = if expanded_glb { Display::Flex } else { Display::None };
            continue;
        }
        if footer {
            if node.height != footer_height { node.height = footer_height; }
            continue;
        }
        if panel.is_some() || toolbar.is_some() || write.is_some() || direct || property.is_some() {
            // 预览保留原片段和播放区，写按钮、数值框和姿势工具跟随显式编辑。
            let shown = if panel.is_some() {
                view.visible || editing
            } else if let Some(write) = write {
                writing_ui && match write {
                    AnimationWriteControls::Clip => clip_ui,
                    AnimationWriteControls::History => true,
                    AnimationWriteControls::MorphTrack => clip_ui && morph_track.is_some(),
                    AnimationWriteControls::MorphValues => clip_ui && morph.is_some(),
                }
            } else if toolbar.is_some() {
                writing_ui && clip_ui
            } else if direct {
                clip_ui && !in_place && (!bind_model || !expanded_glb || binding_candidate)
            } else if expanded_glb && property == Some(&PropertySection::Binding) {
                // 默认内嵌动作没有独立绑定。只在实际绑定或工程动作预览时提供退出和状态。
                view.visible && state.preview_model_path().is_some()
            } else {
                clip_ui || (view.visible && in_place && property == Some(&PropertySection::Binding))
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
                AnimationNumericField::Value(_) if morph.is_some() => Display::None,
                AnimationNumericField::Value(axis) if axis >= view.key_values.len() && axis > 2 => {
                    Display::None
                }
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
        if let Some(mut checked) = checked {
            checked.set_if_neq(EditorChecked(view.auto_key));
        }
        let mut target_changed = false;
        if let Some(mut target) = target && target.0 != morph_track {
            target.0 = morph_track;
            target_changed = true;
        }
        if marker.binding != view.binding || target_changed {
            if let Some(mut click) = click {
                click.invalidate();
            }
            marker.binding = view.binding;
        }
        let enabled = (!geometry_owns_viewport || marker.action == AnimationAction::CloseTimeline)
            && !state.weight_rest_active()
            && ((in_place && marker.action == AnimationAction::UnbindModel)
                || enabled(marker.action, &state, &view, writing_ui))
            && match marker.action {
                AnimationAction::CreateMorphTrack => morph_track.is_some(),
                AnimationAction::PreviousMorphTarget => morph.is_some_and(|morph| morph.index > 0),
                AnimationAction::NextMorphTarget => morph.is_some_and(|morph| morph.index + 1 < morph.count),
                _ => true,
            };
        set_disabled(&mut commands, entity, enabled, disabled);
        let selected = marker.action == AnimationAction::InsertPose
            || (marker.action == AnimationAction::ToggleEditing && (writing_ui || state.can_edit_selected()))
            || marker.action.pose_tool() == Some(view.pose_tool);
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
                    let key = if view.looping { "animation.loop.on" } else { "animation.loop.off" };
                    locale.format("animation.clip.parameters", &[
                        ("duration", format!("{:.2}", view.duration)),
                        ("fps", view.fps.to_string()),
                        ("speed", view.speed.to_string()),
                        ("loop", locale.text(key).into()),
                    ])
                }
            }
            AnimationLabel::ClipSummary => locale.format("animation.summary", &[
                ("index", (view.clip_index + 1).to_string()),
                ("count", view.clip_count.to_string()),
                ("duration", format!("{:.2}", view.duration)),
            ]),
            AnimationLabel::Bone => match state.current().and_then(|s| s.selected_node.map(|node| s.metadata.joints.contains(&node))) {
                None => String::new(),
                Some(joint) => locale.format(if joint { "animation.pose.bone" } else { "animation.pose.node" },
                    &[("name", view.bone_name.clone())]),
            },
            AnimationLabel::Interpolation => locale.text("animation.interpolation").into(),
            AnimationLabel::Channel => match path {
                Some("rotation") => locale.text("animation.status.unit").into(),
                Some(path) => super::timeline::channel_name(path, locale),
                None => String::new(),
            },
            AnimationLabel::Model => {
                if !view.model_status.is_empty() {
                    view.model_status.clone()
                } else {
                    "在资产列表选角色，再绑定预览".into()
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
                    let file = state.source().and_then(|source| source.file_name()).unwrap_or_default();
                    let target = locale.format("animation.status.edit", &[("file", file.to_string_lossy().into_owned())]);
                    let saved = locale.text(if view.dirty { "document.unsaved" } else { "animation.status.saved" });
                    format!("{target} · {saved}")
                };
                if !view.status.is_empty() {
                    status.push_str(" · ");
                    status.push_str(&locale.editor_notice(&view.status));
                }
                status
            }
            AnimationLabel::Button(action) => button_label(action, &view, in_place, editing, locale),
        };
        if text.as_str() != value {
            **text = value;
        }
    }
    for (entity, mut marker, current, disabled, config) in &mut inputs {
        let target = match marker.field {
            AnimationNumericField::Frame => view.key_time.map(|time| time * view.fps as f32),
            AnimationNumericField::Value(_) if morph.is_some() => None,
            AnimationNumericField::Value(axis) => view.key_values.get(axis).copied(),
            AnimationNumericField::MorphWeight => morph.and_then(|morph| view.key_values.get(morph.index).copied()),
        };
        let enabled = ready
            && writing_ui
            && view.editable
            && target.is_some()
            && (marker.field != AnimationNumericField::MorphWeight
                || morph.is_some_and(|morph| morph.editable_weight))
            && !(view.pose_dirty && marker.field == AnimationNumericField::Frame);
        if enabled == disabled {
            if enabled {
                commands.entity(entity).remove::<NumericInputDisabled>();
            } else {
                commands.entity(entity).insert(NumericInputDisabled);
            }
        }
        let rebound = marker.binding != view.binding;
        if rebound {
            marker.binding = view.binding;
        }
        // 身份变化必须终止旧输入；同身份的表现刷新绝不覆盖正在录入或拖动的缓冲。
        let captured = active_scrub.entity == Some(entity);
        if captured && (rebound || !enabled) {
            // 公共SetValue只清字符焦点；本域仅在Committed写草稿，可直接结束旧捕获，避免松键改写新目标。
            *active_scrub = ActiveNumericInputScrub::default();
        }
        let editing = active.entity == Some(entity) || active_scrub.entity == Some(entity);
        if !editing
            && matches!(marker.field, AnimationNumericField::Value(_))
            && let Some(mut config) = config
        {
            let rotation = path == Some("rotation");
            // 角度按半度/像素拖动，避免沿用四元数的千分之一灵敏度导致手感迟钝。
            let step = if rotation { 0.5 } else { 0.01 };
            config.mapping = feathrise_editor_ui::NumericInputScrubMapping::Linear {
                units_per_pixel: step,
            };
            config.drag_step = if rotation { 0.1 } else { 0.001 };
        }
        let decimals = match marker.field {
            AnimationNumericField::Frame => 3,
            AnimationNumericField::Value(_) | AnimationNumericField::MorphWeight => 5,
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
        let pose = world.spawn((AnimationPoseToolbar, Node::default())).id();
        let history = world.spawn((AnimationWriteControls::History, Node::default())).id();
        let shown = |app: &App, entity| app.world().get::<Node>(entity).unwrap().display != Display::None;
        let available = |app: &App, entity| app.world().get::<InteractionDisabled>(entity).is_none();

        app.update();
        assert!(!available(&app, clip));
        assert!(!available(&app, launch));
        assert!(!available(&app, insert) && !shown(&app, insert));
        assert!(!shown(&app, pose) && !shown(&app, history));

        assert!(app.world_mut().resource_mut::<AnimationEditorState>().select_current_clip());
        app.update();
        assert!(available(&app, launch));
        assert!(!shown(&app, insert) && !shown(&app, pose));

        assert!(app.world_mut().resource_mut::<AnimationEditorState>().enter_animation_edit());
        app.update();
        assert!(available(&app, insert) && shown(&app, insert));
        assert!(shown(&app, pose) && shown(&app, history));

        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
        app.update();
        assert!(!available(&app, clip));
        assert!(!available(&app, insert) && !shown(&app, insert));
        assert!(!shown(&app, pose) && !shown(&app, history));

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
        assert!(!shown(&app, insert) && !shown(&app, pose));
    }
}
