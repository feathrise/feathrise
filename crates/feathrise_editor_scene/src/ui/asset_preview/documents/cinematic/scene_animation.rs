//! 在现有演出属性栏选择当前主场景中已经保存的可播放片段。
use super::{model::*, view, *};
use crate::{
    authoring::{EditorAuthoringSession, scene_motion::SceneMotionDocument},
    ui::menu_style,
};
use bevy::ui::FocusPolicy;
use feathrise_cinematic::{SceneAnimationAction, SceneAnimationTrack};
use feathrise_editor_ui::{EditorButtonClick, colors};

// 属性栏复用固定数量的菜单行，翻页可访问完整片段目录。
const PAGE_SIZE: usize = 6;

#[derive(Component)]
pub(super) struct Menu;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum Entry {
    Clip(usize),
    Previous,
    Next,
}

#[derive(Default)]
pub(super) struct Picker {
    opened: Option<Scope>,
    first: usize,
}

struct Scope {
    form_revision: u64,
    scene: Arc<()>,
    save_sequence: u64,
}

impl Scope {
    fn matches(
        &self,
        studio: &Studio,
        session: &EditorAuthoringSession,
        motion: &SceneMotionDocument,
    ) -> bool {
        self.form_revision == studio.form_revision
            && Arc::ptr_eq(&self.scene, &motion.source)
            && self.save_sequence == session.successful_save_sequence
    }
}

fn active_motion(session: Option<&EditorAuthoringSession>) -> Option<&SceneMotionDocument> {
    Some(&session?.draft.as_ref()?.motion)
}

pub(super) fn clip_name<'a>(
    session: Option<&'a EditorAuthoringSession>,
    track: &SceneAnimationTrack,
) -> Option<&'a str> {
    if track.instance.is_some() {
        return None;
    }
    active_motion(session)?.cinematic_clip_name(&track.clip_id)
}

pub(super) fn check_binding(
    session: Option<&EditorAuthoringSession>,
    film: &feathrise_cinematic::Cinematic,
    form: &Form,
) -> Result<(), String> {
    if !form.instance.is_empty() {
        return film
            .scene_animations
            .iter()
            .any(|track| {
                track.instance.as_deref() == Some(form.instance.as_str())
                    && track.clip_id == form.target
            })
            .then_some(())
            .ok_or_else(|| "请选择当前主场景中的动画片段".into());
    }
    if form.target.is_empty() {
        return Err("请先选择已保存的场景动画片段".into());
    }
    if active_motion(session)
        .and_then(|motion| motion.cinematic_clip_name(&form.target))
        .is_none()
    {
        return Err("场景动画片段已删除或尚未保存，请重新选择".into());
    }
    Ok(())
}

pub(super) fn bind_track(studio: &mut Studio, index: usize) {
    if let Some(track) = studio
        .timeline
        .as_ref()
        .and_then(|t| t.film.scene_animations.get(index))
    {
        studio.draft.form.bind_scene_animation(track);
        studio.reset_form_baseline();
    }
}

pub(super) fn mount(parent: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    parent.spawn(view::row()).with_children(|row| {
        view::button(row, font, "选择场景动画…", view::Action::PickSceneAnimation);
    });
    parent
        .spawn((
            Menu,
            Node {
                display: Display::None,
                flex_direction: FlexDirection::Column,
                row_gap: px(2),
                ..default()
            },
        ))
        .with_children(|list| {
            for (entry, label) in (0..PAGE_SIZE)
                .map(|slot| (Entry::Clip(slot), ""))
                .chain([(Entry::Previous, "上一页片段"), (Entry::Next, "下一页片段")])
            {
                list.spawn((entry, FocusPolicy::Block, menu_style::item()))
                    .with_child(menu_style::label(
                        Text::new(label),
                        font,
                        colors::TEXT_PRIMARY,
                    ));
            }
        });
    parent.spawn(view::row()).with_children(|row| {
        use SceneAnimationAction::*;
        for action in [Play, Pause, Resume] {
            view::button(
                row,
                font,
                scene_animation_action_label(action),
                view::Action::SceneAnimationAction(action),
            );
        }
    });
}

pub(super) fn picker(
    mut studio: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    authoring: Option<Res<EditorAuthoringSession>>,
    mut picker: Local<Picker>,
    toggles: Query<(&view::Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    clicks: Query<(&Entry, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut menus: Query<&mut Node, (With<Menu>, Without<Entry>)>,
    mut entries: Query<(&Entry, &mut Node, &Children), Without<Menu>>,
    mut entry_labels: Query<&mut Text, Without<view::OptionLabel>>,
    mut captions: Query<(&view::OptionLabel, &mut Text)>,
) {
    let visible = studio.timeline.is_some()
        && !studio.draft.settings
        && studio.draft.lane == Lane::Animation
        && active(&docs).is_some_and(|key| Some(&key) == studio.key.as_ref());
    let source = authoring
        .as_deref()
        .zip(active_motion(authoring.as_deref()))
        .filter(|_| visible);
    if picker.opened.as_ref().is_some_and(|scope| {
        source.is_none_or(|(session, motion)| !scope.matches(&studio, session, motion))
    }) {
        picker.opened = None;
    }

    if !studio.pending_text
        && !studio.busy()
        && let Some((session, motion)) = source
    {
        if let Some((entry, _)) = clicks.iter().find(|(_, click)| click.is_clicked())
            && picker.opened.is_some()
        {
            match entry {
                Entry::Previous => picker.first = picker.first.saturating_sub(PAGE_SIZE),
                Entry::Next if picker.first + PAGE_SIZE < motion.cinematic_clip_count() => {
                    picker.first += PAGE_SIZE
                }
                Entry::Clip(slot) => {
                    if let Some((id, _)) = motion.cinematic_clip_at(picker.first + slot) {
                        studio.draft.form.target = id.into();
                        studio.draft.form.instance.clear();
                        studio.refresh();
                        studio.protect_form(&mut docs);
                        picker.opened = None;
                    }
                }
                Entry::Next => {}
            }
        } else if toggles
            .iter()
            .any(|(a, click)| *a == view::Action::PickSceneAnimation && click.is_clicked())
        {
            if picker.opened.is_some() {
                picker.opened = None;
            } else if motion.cinematic_clip_count() != 0 {
                picker.opened = Some(Scope {
                    form_revision: studio.form_revision,
                    scene: motion.source.clone(),
                    save_sequence: session.successful_save_sequence,
                });
                picker.first = 0;
            } else {
                studio.notice = "当前场景没有带关键帧的已保存动画片段".into();
            }
        }
    }

    let show_menu = picker.opened.is_some();
    for mut menu in &mut menus {
        set_display(&mut menu, show_menu);
    }
    if let Some((_, motion)) = source {
        let form = &studio.draft.form;
        let clip = form
            .instance
            .is_empty()
            .then(|| motion.cinematic_clip_name(&form.target))
            .flatten();
        let caption = clip.unwrap_or(if form.target.is_empty() {
            "选择场景动画…"
        } else {
            "重新选择场景动画…"
        });
        for (action, mut text) in &mut captions {
            if action.0 == view::Action::PickSceneAnimation && text.as_str() != caption {
                **text = caption.into();
            }
        }
        if !show_menu {
            return;
        }
        for (entry, mut node, children) in &mut entries {
            let shown = match entry {
                Entry::Previous => picker.first != 0,
                Entry::Next => picker.first + PAGE_SIZE < motion.cinematic_clip_count(),
                Entry::Clip(slot) => {
                    let choice = motion.cinematic_clip_at(picker.first + slot);
                    if let Some((_, name)) = choice
                        && let Some(&child) = children.first()
                        && let Ok(mut text) = entry_labels.get_mut(child)
                        && text.as_str() != name
                    {
                        **text = name.into();
                    }
                    choice.is_some()
                }
            };
            set_display(&mut node, shown);
        }
    }
}

fn set_display(node: &mut Mut<Node>, visible: bool) {
    let display = if visible {
        Display::Flex
    } else {
        Display::None
    };
    if node.display != display {
        node.display = display;
    }
}
