//! 场景动画名称使用公共属性行，输入只绑定当前作者片段。

use bevy::{
    ecs::system::SystemParam,
    input_focus::{InputFocus, tab_navigation::TabIndex},
    prelude::*,
    text::EditableText,
    ui::InteractionDisabled,
};
use feathrise_editor_animation_model::request::{GlbTreeAction, GlbTreeSelection};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::{MAX_PLACEMENT_EDITOR_NAME_CHARS, SceneId};
use crate::ui::{
    asset_preview::DocumentState,
    scene_context_menu::SceneObjectKey,
    sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    text_input::replace_single_line_value,
};
use super::{Context, EditorAuthoringSession, SceneEditorState};

#[derive(Component, Clone, Copy, Default)]
pub(in crate::ui) struct ClipNameHeading;

#[derive(Component, Clone, Copy, Default)]
struct NamePanel;

#[derive(Component, Clone, Default)]
pub(super) struct NameField {
    binding: Option<Binding>,
    author_revision: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct Binding {
    scene: SceneId,
    clip: String,
    tree_revision: u64,
    name: String,
}

impl Binding {
    fn matches(&self, (scene, clip, revision): (&SceneId, &str, u64)) -> bool {
        &self.scene == scene && self.clip == clip && self.tree_revision == revision
    }
}

#[derive(Component, Clone, Copy)]
struct ConfirmName;

pub(in crate::ui) fn clip_name_row() -> impl Scene {
    bsn! {
        NamePanel Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0 }
        Children [@crate::ui::scene_objects::name_row(NameField::default(), ConfirmName)]
    }
}

#[derive(SystemParam)]
struct Scope<'w> {
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    tree: Option<Res<'w, GlbTreeSelection>>,
    documents: Option<Res<'w, DocumentState>>,
}

impl Scope<'_> {
    fn selected<'a>(&self, context: &'a Context, editor: &SceneEditorState, session: &'a EditorAuthoringSession)
        -> Option<(&'a SceneId, &'a str, u64)>
    {
        if self.sidebar.as_ref()?.right != EditorRightSidebarTab::Assets { return None; }
        let scene = context.scene(editor, session)?;
        let draft = session.draft.as_ref()?;
        let tree = self.tree.as_ref()?;
        let main = draft.motion.main_file()?;
        // 项目文件选择、源 GLB 和只读导入均可显示片段属性；只有当前主场景作者片段可改名。
        if draft.placement_glb_hash.is_none() || tree.path.as_deref() != Some(main.path())
            || !tree.matches_file(self.documents.as_ref()?.asset_root(), editor.selected_asset.as_deref()?)
            || tree.properties.as_ref()?.action != Some(GlbTreeAction::OpenClip)
        {
            return None;
        }
        let target = context.browser.selected_tree_clip()?;
        let SceneObjectKey::MainSceneAnimation(id) = &target.key else { return None; };
        (&target.scene_id == scene).then_some((scene, id.as_str(), tree.revision))
    }
}

#[derive(SystemParam)]
pub(super) struct NameInput<'w, 's> {
    scope: Scope<'w>,
    field: Query<'w, 's, (Entity, &'static NameField, &'static mut EditableText), Without<InteractionDisabled>>,
    apply: Query<'w, 's, &'static EditorButtonClick, (With<ConfirmName>, Changed<EditorButtonClick>, Without<InteractionDisabled>)>,
}

impl NameInput<'_, '_> {
    pub(super) fn read(
        &mut self, context: &Context, editor: &SceneEditorState, session: &EditorAuthoringSession,
        keyboard: Option<&mut ButtonInput<KeyCode>>, focus: Option<&mut InputFocus>,
    ) -> Option<(String, String)> {
        let current = self.scope.selected(context, editor, session)?;
        let (entity, field, mut input) = self.field.single_mut().ok()?;
        let binding = field.binding.as_ref().filter(|binding| binding.matches(current))?;
        let focused = focus.as_ref().is_some_and(|focus| focus.get() == Some(entity));
        if input.is_composing() { return None; }
        let confirm = self.apply.iter().any(EditorButtonClick::is_clicked);
        let enter = keyboard.as_ref().is_some_and(|keys|
            focused && keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter]));
        let cancel = keyboard.as_ref().is_some_and(|keys| focused && keys.just_pressed(KeyCode::Escape));
        if !confirm && !enter && !cancel { return None; }
        if let Some(keys) = keyboard {
            if enter {
                keys.clear_just_pressed(KeyCode::Enter);
                keys.clear_just_pressed(KeyCode::NumpadEnter);
            }
            if cancel { keys.clear_just_pressed(KeyCode::Escape); }
        }
        // 只提交可见字段确实显示的身份。撤销或菜单改名若已改变基准，先由回显刷新。
        if session.draft.as_ref()?.motion.clip_name_for(&binding.clip) != Some(binding.name.as_str()) {
            return None;
        }
        let value = input.value().to_string();
        let name = value.trim();
        if cancel || name == binding.name {
            if value != binding.name {
                replace_single_line_value(&mut input, &binding.name, MAX_PLACEMENT_EDITOR_NAME_CHARS);
            }
        }
        if (cancel || !name.is_empty()) && focused && let Some(focus) = focus { focus.clear(); }
        (!cancel && name != binding.name).then(|| (binding.clip.clone(), name.to_owned()))
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, sync.in_set(crate::SceneEditorSystemSet::Presentation));
}

fn sync(
    mut commands: Commands, context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    scope: Scope, mut focus: ResMut<InputFocus>,
    mut field: Query<(Entity, &mut NameField, &mut EditableText, Has<InteractionDisabled>)>,
    mut panels: Query<(&mut Node, Has<NamePanel>), Or<(With<NamePanel>, With<ClipNameHeading>)>>,
    mut buttons: Query<(Entity, &mut EditorButtonClick, Has<InteractionDisabled>), With<ConfirmName>>,
) {
    let Ok((entity, mut field, mut input, disabled)) = field.single_mut() else { return; };
    let selected = scope.selected(&context, &editor, &session);
    let changed = match (field.binding.as_ref(), selected) {
        (Some(bound), Some(current)) => !bound.matches(current),
        (None, None) => false,
        _ => true,
    };
    let refreshed = if changed || field.author_revision != session.revision {
        field.author_revision = session.revision;
        let next = selected.and_then(|(scene, clip, tree_revision)| {
            let name = session.draft.as_ref()?.motion.clip_name_for(clip)?;
            Some(Binding { scene: scene.clone(), clip: clip.into(), tree_revision, name: name.into() })
        });
        if field.binding != next {
            if let Some(binding) = &next {
                replace_single_line_value(&mut input, &binding.name, MAX_PLACEMENT_EDITOR_NAME_CHARS);
            }
            field.binding = next;
            true
        } else { false }
    } else { false };
    let active = field.binding.is_some();
    let editable = active && context.can_edit(&editor, &session);
    if (refreshed || !editable) && focus.get() == Some(entity) { focus.clear(); }
    for (mut node, form) in &mut panels {
        let display = if form == active { Display::Flex } else { Display::None };
        if display != node.display { node.display = display; }
    }
    if editable == disabled {
        let mut field = commands.entity(entity);
        if editable { field.remove::<InteractionDisabled>().insert(TabIndex(0)); }
        else { field.insert(InteractionDisabled).remove::<TabIndex>(); }
    }
    for (entity, mut click, disabled) in &mut buttons {
        if refreshed { click.invalidate(); } // 换片段时旧按钮的按下意图不能接管新输入。
        if editable == disabled {
            if editable { commands.entity(entity).remove::<InteractionDisabled>(); }
            else { commands.entity(entity).insert(InteractionDisabled); }
        }
    }
}
