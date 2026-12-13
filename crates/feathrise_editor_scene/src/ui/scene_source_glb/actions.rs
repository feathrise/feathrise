//! 源网格与文件夹的名称输入、源网格应用变换。实际写入经原源 GLB 后台事务。

use super::{
    SourceGlbRequest,
    file_node::{FileContext, FileEdit},
    pose::{AdoptNodeSnapshot, Inspector, is_mesh},
};
use crate::{
    SceneEditorSystemSet,
    authoring::EditorAuthoringSession,
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        gltf_browser::EditorGltfBrowserState,
        placement_transform::{
            apply_transform::{ApplyPart, transform_apply_menu},
            property_button_visual,
        },
        scene_context_menu::{SceneMenuAction, SceneObjectTarget},
        scene_motion::OpenSceneAnimation,
        scene_objects, text_input,
    },
};
use bevy::{
    input_focus::{InputFocus, tab_navigation::TabIndex},
    prelude::*,
    text::EditableText,
    ui::InteractionDisabled,
};
use feathrise_editor_ui::{ActiveNumericInput, EditorButtonClick, UiInteraction};

#[derive(Component, Clone, Copy, Default)]
struct NameInput;

#[derive(Component, Clone, Copy)]
enum Action {
    Rename,
    Animation,
    Apply(Option<ApplyPart>),
}

#[derive(Component, Clone, Copy, Default)]
struct ApplyItems;

#[derive(Resource, Default)]
struct Controls {
    bound: Option<(SceneObjectTarget, String)>,
    open: bool,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Controls>()
        .add_systems(Update, input.after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, sync.after(AdoptNodeSnapshot).in_set(SceneEditorSystemSet::Presentation));
}

pub(super) fn name_row() -> impl Scene {
    scene_objects::name_row(NameInput, Action::Rename)
}

pub(super) fn animation_button() -> impl Scene {
    super::properties::property_button("编辑动画", Action::Animation)
}

pub(super) fn apply_menu() -> impl Scene {
    transform_apply_menu(Action::Apply, ApplyItems)
}

#[cfg(feature = "validation")]
pub(crate) fn edit_animation_button_for_validation(world: &mut World) -> Option<Entity> {
    world.query_filtered::<(Entity, &Action), Without<InteractionDisabled>>().iter(world)
        .find_map(|(id, action)| (matches!(action, Action::Animation)
            && crate::standalone::validation_fixture::ui_visible(world, id)).then_some(id))
}

#[cfg(feature = "validation")]
pub(crate) fn source_name_input_for_validation(world: &mut World) -> Option<Entity> {
    world
        .query_filtered::<Entity, (With<NameInput>, Without<InteractionDisabled>)>()
        .single(world)
        .ok()
}

fn input(
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    inspector: Res<Inspector>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    keys: Res<ButtonInput<KeyCode>>,
    mut focus: ResMut<InputFocus>,
    mut controls: ResMut<Controls>,
    names: Query<(Entity, &EditableText), (With<NameInput>, Without<InteractionDisabled>)>,
    buttons: Query<
        (&Action, &EditorButtonClick),
        (Changed<EditorButtonClick>, Without<InteractionDisabled>),
    >,
    mut requests: MessageWriter<SourceGlbRequest>,
    mut animations: Option<MessageWriter<OpenSceneAnimation>>,
    mut file: FileContext,
) {
    if keys.just_pressed(KeyCode::Escape) {
        controls.open = false;
    }
    if guard.blocked()
        || editor.new_scene_dialog_open
        || editor.unsaved_changes_confirmation_open()
        || session.source_glb_busy
    {
        return;
    }
    let source = inspector.identity().filter(|&(target, hash)| {
        controls.bound.as_ref().is_some_and(|(bound, old)| target == bound && hash == old)
            && inspector.editable_target(&browser, &editor, &session) == Some(target)
    });
    let model = inspector.file.as_ref().filter(|model| model.enabled);
    if source.is_none() && model.is_none() && inspector.joint.is_none() {
        return;
    }
    let Some((action, _)) = buttons.iter().find(|(_, click)| click.is_clicked()) else {
        return;
    };
    match *action {
        Action::Rename => {
            let Ok((entity, text)) = names.single() else {
                return;
            };
            if text.is_composing() {
                editor.status = "请先确认名称的输入法候选".into();
                return;
            }
            let value = text.value().to_string();
            let name = value.trim();
            if name.is_empty() {
                editor.status = "名称不能为空".into();
                return;
            }
            if let Some((target, _)) = source && let Err(error) = target.validate_name(name) {
                editor.status = error.into();
                return;
            }
            if focus.get() == Some(entity) {
                focus.clear();
            }
            if let Some(model) = model && name != model.name() {
                file.submit(model, &mut editor, &session, FileEdit::Rename(name.into()));
            } else if let Some((target, hash)) = source && name != target.name {
                requests.write(SourceGlbRequest::Rename {
                    target: target.clone(),
                    expected_hash: hash.into(),
                    name: name.into(),
                });
            }
        }
        Action::Animation => {
            if let Some(model) = model {
                file.submit(model, &mut editor, &session, FileEdit::OpenAnimation);
            } else if let Some(target) = source.map(|(target, _)| target).or_else(|| inspector.joint.as_ref()
                .filter(|joint| file.scene_joint(&editor, &browser, &session).as_ref() == Some(*joint))
                .map(|joint| &joint.target))
                && target.allows(SceneMenuAction::EditSourceGlbAnimation)
                && let Some(opens) = animations.as_mut()
            {
                opens.write(OpenSceneAnimation(target.clone()));
            }
        }
        Action::Apply(None) => controls.open = !controls.open,
        Action::Apply(Some(part)) if controls.open => {
            let Some(mut pose) = model.map(|model| model.pose).or_else(|| inspector
                .selected_pose(&browser, &editor, &session).map(|(_, pose, _)| pose))
            else {
                return;
            };
            controls.open = false;
            // 显示档只改变回显。应用始终归零源节点的对应局部分量，与 GLB 文件中的姿势一致。
            if matches!(part, ApplyPart::Position | ApplyPart::All) {
                pose.translation = Vec3::ZERO;
            }
            if matches!(part, ApplyPart::Rotation | ApplyPart::All) {
                pose.rotation = Quat::IDENTITY;
            }
            if matches!(part, ApplyPart::Scale | ApplyPart::All) {
                pose.scale = Vec3::ONE;
            }
            if let Some(model) = model {
                file.submit(model, &mut editor, &session, FileEdit::Bake(pose));
            } else if let Some((target, hash)) = source {
                requests.write(SourceGlbRequest::ApplyTransform {
                    target: target.clone(),
                    expected_hash: hash.into(),
                    remaining: pose,
                });
            }
        }
        _ => {}
    }
}

fn sync(
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    inspector: Res<Inspector>,
    active: Res<ActiveNumericInput>,
    mut controls: ResMut<Controls>,
    mut focus: ResMut<InputFocus>,
    mut names: Query<(Entity, &mut EditableText, Has<InteractionDisabled>), With<NameInput>>,
    mut items: Query<&mut Node, With<ApplyItems>>,
    mut slots: Query<&mut EditorButtonClick, (
        With<feathrise_editor_animation_model::assembly::MaterialSlotsButton>, Without<Action>,
    )>,
    mut buttons: Query<(
        Entity,
        &Action,
        &UiInteraction,
        Has<InteractionDisabled>,
        &mut EditorButtonClick,
        &mut BackgroundColor,
        &mut BorderColor,
    )>,
    mut commands: Commands,
) {
    let identity = inspector.identity();
    let model = inspector.file.as_ref();
    let changed = inspector.selection_changed || identity
        != controls
            .bound
            .as_ref()
            .map(|(target, hash)| (target, hash.as_str()));
    let enabled = !session.source_glb_busy
        && (model.is_some_and(|model| model.enabled && model.can_rename)
            || inspector.editable_target(&browser, &editor, &session).is_some());
    let apply = enabled && (model.is_some_and(|model| model.has_mesh && model.animation.is_none())
        || identity.is_some_and(|(target, _)| is_mesh(target)));
    let can_animate = if let Some(joint) = &inspector.joint {
        !session.source_glb_busy && joint.target.allows(SceneMenuAction::EditSourceGlbAnimation)
    } else {
        !session.source_glb_busy && (model.is_some_and(|model| model.enabled && model.can_animate && !model.editing)
            || inspector.editable_target(&browser, &editor, &session).is_some_and(|target|
                is_mesh(target) && target.allows(SceneMenuAction::EditSourceGlbAnimation)))
    };
    if changed {
        for mut click in &mut slots { click.invalidate(); }
        controls.bound = identity.map(|(target, hash)| (target.clone(), hash.to_owned()));
        controls.open = false;
    }
    if !apply || active.entity.is_some() {
        controls.open = false;
    }
    for (entity, mut text, disabled) in &mut names {
        if (changed || !enabled) && focus.get() == Some(entity) {
            focus.clear();
        }
        if changed {
            text_input::replace_single_line_value(
                &mut text,
                model.map(|model| model.name()).or_else(|| inspector.joint.as_ref().map(|joint| joint.target.name.as_str()))
                    .or_else(|| identity.map(|(target, _)| target.name.as_str())).unwrap_or_default(),
                feathrise_scene_content::MAX_PLACEMENT_EDITOR_NAME_CHARS,
            );
        }
        set_enabled(&mut commands, entity, enabled, disabled);
        if enabled == disabled {
            if enabled {
                commands.entity(entity).insert(TabIndex(0));
            } else {
                commands.entity(entity).remove::<TabIndex>();
            }
        }
    }
    for mut node in &mut items {
        let display = if controls.open {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    for (entity, action, hover, disabled, mut click, mut background, mut border) in &mut buttons {
        let available = match action {
            Action::Rename => enabled,
            Action::Animation => can_animate,
            Action::Apply(None) => apply,
            Action::Apply(Some(_)) => apply && controls.open,
        };
        if changed {
            click.invalidate();
        }
        set_enabled(&mut commands, entity, available, disabled);
        let (bg, edge) = property_button_visual(
            if available {
                *hover
            } else {
                UiInteraction::None
            },
            matches!(action, Action::Apply(None)) && controls.open,
        );
        background.set_if_neq(bg);
        border.set_if_neq(edge);
    }
}

fn set_enabled(commands: &mut Commands, entity: Entity, enabled: bool, disabled: bool) {
    if enabled == disabled {
        if enabled {
            commands.entity(entity).remove::<InteractionDisabled>();
        } else {
            commands.entity(entity).insert(InteractionDisabled);
        }
    }
}
