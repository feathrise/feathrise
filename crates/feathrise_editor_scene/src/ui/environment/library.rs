//! 环境页签切换、环境来源与方案库作者事务。

use bevy::{input_focus::InputFocus, prelude::*, text::EditableText};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, metrics, localization::EditorLocale};
use feathrise_scene_content::{ActiveDynamicScene, SceneEnvironmentSource, SceneId, SceneSkyMode};

use crate::authoring::{
    EditorAuthoringSession, GlobalEnvironmentAuthoringState,
    environment_library::EnvironmentLibraryEditRequest as Edit,
};
use crate::resources::SceneEditorState;
use crate::ui::file_manager::{FileManagerState, SkyboxTarget, TextureTarget};
use super::inspector::{self, Caption, Group, active_draft, linked_id, page_index};
use crate::ui::{
    placement_transform::{property_button, property_button_visual},
    sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    text_input::{EditorTextInput, EditorTextInputGuard, replace_single_line_value},
    theme as colors,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum EnvironmentPage {
    #[default]
    Scene,
    Library,
}

impl EnvironmentPage {
    pub(crate) fn owns_skybox(self, target: &SkyboxTarget, editor: &SceneEditorState,
        session: &EditorAuthoringSession, global: &GlobalEnvironmentAuthoringState) -> bool {
        match (self, target) {
            (Self::Scene, SkyboxTarget::Scene(id)) => active_draft(editor, session).is_some_and(|draft|
                &draft.scene_id == id && crate::authoring::environment_library::scene_environment_editable(&draft.manifest.environment)),
            (Self::Library, SkyboxTarget::Profile(id)) => global.selected_environment_id.as_ref() == Some(id)
                && global.selected_environment().is_some(),
            _ => false,
        }
    }

    /// 天气输出只有一份，只能作为当前运行场景或其实际引用方案的实时风级。
    pub(crate) fn live_wind_grade(self, editor: &SceneEditorState, session: &EditorAuthoringSession,
        global: &GlobalEnvironmentAuthoringState, active: Option<&ActiveDynamicScene>,
        weather: Option<&feathrise_atmosphere::WeatherOutput>) -> Option<f32> {
        let draft = active_draft(editor, session)?;
        if active?.scene_id.as_ref() != Some(&draft.scene_id) { return None; }
        if self == Self::Library {
            let linked = linked_id(Some(&draft.manifest.environment.source), global)?;
            if global.selected_environment_id.as_deref() != Some(linked) { return None; }
        }
        Some(weather?.wind_grade).filter(|grade| grade.is_finite())
    }
}

#[derive(Resource)]
pub(crate) struct EnvironmentPageState {
    pub(crate) page: EnvironmentPage,
    /// 引用列表属于打开它的场景，切换草稿后旧卡片的点击必须失效。
    pub(super) choosing_shared: Option<SceneId>,
    naming: Option<NameAction>,
    folds: [[bool; 5]; 2],
}

impl Default for EnvironmentPageState {
    fn default() -> Self {
        Self { page: EnvironmentPage::Scene, choosing_shared: None, naming: None,
            folds: [[true, false, false, false, false]; 2] }
    }
}

impl EnvironmentPageState {
    pub(super) fn expanded(&self, group: Group) -> bool { self.folds[page_index(self.page)][group as usize] }
    pub(super) fn toggle(&mut self, group: Group) {
        let open = &mut self.folds[page_index(self.page)][group as usize];
        *open = !*open;
    }
}

/// 三个来源按钮表示实际采用的环境。旧场景的逐项配置和缺失方案时的回退都来自场景自身。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceChoice { ProjectDefault, Shared, Scene }

impl SourceChoice {
    pub(super) fn current(source: Option<&SceneEnvironmentSource>, shared: &super::SharedEnvironment) -> Option<Self> {
        Some(match source? {
            SceneEnvironmentSource::Legacy | SceneEnvironmentSource::Local => Self::Scene,
            _ if shared.value().is_some_and(|env| env.missing_profile.is_some()) => Self::Scene,
            SceneEnvironmentSource::InheritDefault => Self::ProjectDefault,
            SceneEnvironmentSource::Shared(_) => Self::Shared,
        })
    }

    pub(super) fn label(self) -> &'static str {
        match self { Self::ProjectDefault => "工程默认", Self::Shared => "引用方案", Self::Scene => "场景自身" }
    }
}

enum NameAction { New, Copy(String), Rename(String) }

#[derive(Component, Clone, Copy)]
pub(crate) enum LibraryPanel {
    Page(EnvironmentPage),
    SceneOptions,
    SharedPicker,
    SelectedProfile, OtherProfile, Naming, Linked, Parameters, ReadOnlySimulation,
    SceneDetails, SkyboxBrightness, Expanded(Group),
    LegacyOverride, IndependentAction,
    Simulation,
}

#[derive(Component, Clone)]
pub(crate) enum LibraryButton {
    Page(EnvironmentPage),
    Source(SourceChoice), OpenLinked, Fold(Group), ConfirmName, CancelName,
    MakeLocal,
    UseShared(String),
    Select(String),
    Create,
    Duplicate,
    Rename,
    SetDefault,
    GlobalSkyMode(SceneSkyMode),
    ChooseSkybox,
    ClearSkybox,
}

#[derive(Component, Clone, Copy)]
pub(crate) struct ProfileList(pub(super) EnvironmentPage);

#[derive(Component, Clone, Copy, Default)]
pub(crate) struct ProfileName;

pub(super) fn column(display: Display) -> Node {
    Node {
        display, width: percent(100), min_width: px(0), flex_shrink: 0.0,
        flex_direction: FlexDirection::Column, row_gap: px(3), ..default()
    }
}

pub(super) fn button_pair(first: (&str, LibraryButton), second: (&str, LibraryButton)) -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), column_gap: px(3), flex_shrink: 0.0 }
        Children [@property_button(first.0, first.1, 0.0)-- @property_button(second.0, second.1, 0.0)]
    }
}

pub(super) fn tabs() -> impl Scene {
    button_pair(("场景环境", LibraryButton::Page(EnvironmentPage::Scene)),
        ("全局环境库", LibraryButton::Page(EnvironmentPage::Library)))
}

pub(super) fn scene_options() -> impl Scene {
    let choices = [SourceChoice::ProjectDefault, SourceChoice::Shared, SourceChoice::Scene].into_iter()
        .map(|choice| property_button(choice.label(), LibraryButton::Source(choice), 0.0)).collect::<Vec<_>>();
    bsn! { ~{LibraryPanel::SceneOptions} ~{column(Display::None)} Children [
        @inspector::caption(Caption::ActiveSource, metrics::FONT_BODY, colors::TEXT_PRIMARY)--
        Node { width: percent(100), min_width: px(0), column_gap: px(2), flex_shrink: 0.0 } Children [{choices}]--
        ~{LibraryPanel::SharedPicker} ~{column(Display::None)} Children [
            @inspector::label("选择要引用的方案")-- @super::cards::list(EnvironmentPage::Scene)
        ]
    ] }
}

pub(super) fn library_list() -> impl Scene {
    bsn! { ~{column(Display::Flex)} Children [
        Node { width: percent(100), min_width: px(0), align_items: AlignItems::Center, column_gap: px(5) }
        Children [@inspector::label("工程方案")-- @inspector::caption(Caption::Count, metrics::FONT_HINT, colors::TEXT_HINT)--
            Node { flex_grow: 2.0 } Pickable::IGNORE-- @property_button("新建方案", LibraryButton::Create, 78.0)]--
        @super::cards::list(EnvironmentPage::Library)--
        ~{LibraryPanel::SelectedProfile} Node { width: percent(100), min_width: px(0), column_gap: px(3) }
        Children [@property_button("复制方案", LibraryButton::Duplicate, 0.0)--
            @property_button("改名", LibraryButton::Rename, 0.0)--
            ~{LibraryPanel::OtherProfile} @property_button("设为工程默认", LibraryButton::SetDefault, 0.0)]--
        ~{LibraryPanel::Naming} ~{column(Display::None)} Children [
            @inspector::label("方案名称")--
            ProfileName EditorTextInput ~{bevy::ui::FocusPolicy::Block} ~{bevy::input_focus::tab_navigation::TabIndex(0)}
            ~{EditableText { allow_newlines: false, ..default() }} bevy::text::TextCursorStyle::default() TextLayout::no_wrap()
            @inspector::font(metrics::FONT_CONTROL) TextColor(colors::TEXT_VALUE) BackgroundColor(colors::INPUT_BG)
            BorderColor::all(colors::COPPER_BORDER_WEAK)
            Node { width: percent(100), height: px(26), min_width: px(0), border: px(1), padding: UiRect::horizontal(px(4)), overflow: Overflow::clip() }--
            @button_pair(("确认", LibraryButton::ConfirmName), ("取消", LibraryButton::CancelName))
        ]--
        @inspector::caption(Caption::Impact, metrics::FONT_HINT, colors::TEXT_HINT)
    ] }
}

pub(crate) fn handle_environment_library_buttons(
    mut editor: ResMut<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    guard: Option<Res<EditorTextInputGuard>>,
    global: Res<GlobalEnvironmentAuthoringState>,
    shared: Res<super::SharedEnvironment>,
    mut state: ResMut<EnvironmentPageState>,
    save: Res<crate::authoring::GlobalEnvironmentSaveTask>,
    mut focus: Option<ResMut<InputFocus>>,
    mut name: Query<(Entity, &mut EditableText), With<ProfileName>>,
    session: Res<EditorAuthoringSession>,
    locale: Option<Res<EditorLocale>>,
    buttons: Query<(&LibraryButton, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut requests: MessageWriter<Edit>,
    mut files: ResMut<FileManagerState>,
) {
    let scene_id = active_draft(&editor, &session).map(|draft| &draft.scene_id);
    let visible = editor.open && sidebar.right == EditorRightSidebarTab::Environment;
    if state.choosing_shared.is_some() && (!visible || state.choosing_shared.as_ref() != scene_id) {
        state.choosing_shared = None;
    }
    if !visible {
        if let Ok((entity, _)) = name.single() && let Some(focus) = focus.as_mut() && focus.get() == Some(entity) {
            focus.clear();
        }
        return;
    }
    if guard.is_some_and(|guard| guard.block_shortcuts) { return; }
    let Some(button) = buttons.iter().find_map(|(button, click)| click.is_clicked().then_some(button)) else { return };
    let locale = locale.as_deref().copied().unwrap_or_default();
    let selected = global.selected_environment_id.as_deref();
    let request = match button {
        LibraryButton::Page(page) => {
            state.page = *page;
            state.choosing_shared = None;
            state.naming = None;
            None
        }
        LibraryButton::Fold(group) => { state.toggle(*group); return; }
        LibraryButton::OpenLinked => {
            let source = active_draft(&editor, &session).map(|draft| &draft.manifest.environment.source);
            let Some(id) = linked_id(source, &global).filter(|id| global.draft.library.profiles.contains_key(*id))
                else { return };
            state.page = EnvironmentPage::Library;
            state.naming = None;
            state.choosing_shared = None;
            Some(Edit::Select(id.to_owned()))
        }
        LibraryButton::Source(SourceChoice::Shared) => {
            state.choosing_shared = if state.choosing_shared.is_some() { None } else { scene_id.cloned() };
            return;
        }
        LibraryButton::Source(SourceChoice::ProjectDefault) => Some(Edit::UseProjectDefault),
        LibraryButton::Source(SourceChoice::Scene) => {
            // 已在使用场景自身时，再点选只收起列表。结束旧场景的逐项继承必须使用明确的独立配置动作。
            state.choosing_shared = None;
            let source = active_draft(&editor, &session).map(|draft| &draft.manifest.environment.source);
            SourceChoice::current(source, &shared).is_some_and(|choice| choice != SourceChoice::Scene).then_some(Edit::MakeLocal)
        }
        LibraryButton::MakeLocal => Some(Edit::MakeLocal),
        LibraryButton::UseShared(id) => state.choosing_shared.is_some().then(|| Edit::UseShared(id.clone())),
        LibraryButton::Select(id) => { state.naming = None; Some(Edit::Select(id.clone())) }
        LibraryButton::Create | LibraryButton::Duplicate | LibraryButton::Rename => {
            let (intent, initial) = match (button, selected.zip(global.selected_environment())) {
                (LibraryButton::Create, _) => (NameAction::New, format!("{} {}", locale.editor_label("环境"), global.draft.library.profiles.len() + 1)),
                (LibraryButton::Duplicate, Some((id, profile))) => (NameAction::Copy(id.to_owned()),
                    format!("{} · {}", profile.name, locale.editor_label("副本"))),
                (LibraryButton::Rename, Some((id, profile))) => (NameAction::Rename(id.to_owned()), profile.name.clone()),
                _ => return,
            };
            if let Ok((entity, mut text)) = name.single_mut() {
                replace_single_line_value(&mut text, &initial, None);
                state.naming = Some(intent);
                if let Some(focus) = focus.as_mut() { focus.set(entity, bevy::input_focus::FocusCause::Navigated); }
            }
            return;
        }
        LibraryButton::CancelName => { state.naming = None; None }
        LibraryButton::ConfirmName => {
            if session.saving || save.task.is_some() { return; }
            let Ok((_, input)) = name.single() else { return };
            let value = input.value().to_string();
            if let Err(message) = crate::authoring::environment_library::valid_name(&value) {
                editor.status = message;
                return;
            }
            match state.naming.take() {
                Some(NameAction::New) => Some(Edit::Create { name: value, copy_from: None }),
                Some(NameAction::Copy(id)) => Some(Edit::Create { name: value, copy_from: Some(id) }),
                Some(NameAction::Rename(id)) => Some(Edit::Rename(id, value)),
                None => None,
            }
        }
        LibraryButton::SetDefault => selected.map(|id| Edit::SetDefault(id.to_owned())),
        LibraryButton::GlobalSkyMode(mode) => Some(Edit::SetGlobalSkyMode(*mode)),
        LibraryButton::ChooseSkybox => {
            if session.saving || save.task.is_some() { return; }
            let (target, path) = match state.page {
                EnvironmentPage::Scene => {
                    let Some(draft) = active_draft(&editor, &session) else { return; };
                    if !crate::authoring::environment_library::scene_environment_editable(&draft.manifest.environment) {
                        editor.status = "请在全局环境库编辑引用方案，或先使用场景自身配置".into();
                        return;
                    }
                    (SkyboxTarget::Scene(draft.scene_id.clone()), draft.manifest.environment.skybox_path.as_deref())
                }
                EnvironmentPage::Library => {
                    let Some((id, profile)) = selected.zip(global.selected_environment()) else { return; };
                    (SkyboxTarget::Profile(id.to_owned()), profile.appearance.skybox_path.as_deref())
                }
            };
            if !files.open_texture_picker(TextureTarget::Skybox(target), path) {
                editor.status = "当前无法打开工程资产选择窗口".into();
            }
            return;
        }
        LibraryButton::ClearSkybox => match state.page {
            EnvironmentPage::Library => Some(Edit::ClearGlobalSkybox),
            EnvironmentPage::Scene => {
                editor.environment_action_requested = Some(crate::types::EnvironmentEditAction::ClearSkybox);
                None
            }
        },
    };
    if let Some(request) = request {
        state.choosing_shared = None;
        requests.write(request);
    }
    if state.naming.is_none() && let Ok((entity, _)) = name.single()
        && let Some(focus) = focus.as_mut() && focus.get() == Some(entity) { focus.clear(); }
}

pub(crate) fn sync_environment_library(
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    session: Res<EditorAuthoringSession>,
    global: Res<GlobalEnvironmentAuthoringState>,
    shared: Res<super::SharedEnvironment>,
    state: Res<EnvironmentPageState>,
    server: Res<AssetServer>,
    mut icons: Local<Option<[Handle<Image>; 2]>>,
    mut arrows: Query<(&inspector::GroupArrow, &mut ImageNode)>,
    mut controls: ParamSet<(
        Query<(&LibraryPanel, &mut Node)>,
        Query<(&LibraryButton, &UiInteraction, &mut BackgroundColor, &mut BorderColor, &mut Node)>,
    )>,
) {
    if !editor.open || sidebar.right != EditorRightSidebarTab::Environment { return }
    let library = &global.draft.library;
    let authored = active_draft(&editor, &session).map(|draft| &draft.manifest.environment);
    let source = authored.map(|env| &env.source);
    let current = SourceChoice::current(source, &shared);
    let linked = linked_id(source, &global);
    let selected = global.selected_environment();
    let selected_id = global.selected_environment_id.as_deref();
    let scene = state.page == EnvironmentPage::Scene;
    let editable_sim = if scene { matches!(source, Some(SceneEnvironmentSource::Local)) } else { selected.is_some() };
    let sky = if scene {
        shared.value().map(|r| r.environment.sky_mode).or_else(|| authored.map(|env| env.sky_mode))
    } else { selected.map(|profile| profile.appearance.sky_mode) };
    let icons = icons.get_or_insert_with(|| crate::ui::scene_sidebar::load_tree_branch_images(&server));
    for (arrow, mut image) in &mut arrows {
        crate::ui::scene_sidebar::sync_tree_branch_icon(!state.expanded(arrow.0), true, icons, &mut image);
    }
    // 「设为工程默认」既是按钮也是按条件显示的面板，先更新可见性，再更新按钮样式。
    for (panel, mut node) in &mut controls.p0() {
        let visible = match *panel {
            LibraryPanel::Page(page) => state.page == page,
            LibraryPanel::SceneOptions => source.is_some(),
            LibraryPanel::SceneDetails => scene && !editor.scene_transition_in_progress && session.draft.as_ref()
                .is_some_and(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id)),
            LibraryPanel::SharedPicker => state.choosing_shared.is_some() && source.is_some(),
            LibraryPanel::Linked => linked.is_some_and(|id| library.profiles.contains_key(id)),
            LibraryPanel::SelectedProfile => selected.is_some(),
            LibraryPanel::OtherProfile => selected.is_some() && selected_id != Some(&library.default_profile_id),
            LibraryPanel::Naming => state.naming.is_some(),
            LibraryPanel::LegacyOverride => matches!(source, Some(SceneEnvironmentSource::Legacy)),
            LibraryPanel::IndependentAction => current == Some(SourceChoice::Scene) && !matches!(source, Some(SceneEnvironmentSource::Local)),
            LibraryPanel::Simulation => editable_sim,
            LibraryPanel::ReadOnlySimulation => scene && authored.is_some() && !editable_sim,
            LibraryPanel::Parameters => if scene { authored.is_some() } else { selected.is_some() },
            LibraryPanel::SkyboxBrightness => sky == Some(SceneSkyMode::Skybox),
            LibraryPanel::Expanded(group) => state.expanded(group),
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for (button, interaction, mut background, mut border, mut node) in &mut controls.p1() {
        let highlighted = match button {
            LibraryButton::Page(page) => state.page == *page,
            LibraryButton::Source(choice) => current == Some(*choice),
            LibraryButton::Select(id) => selected_id == Some(id.as_str()),
            LibraryButton::UseShared(id) => matches!(source, Some(SceneEnvironmentSource::Shared(active)) if active == id),
            LibraryButton::GlobalSkyMode(mode) => selected.is_some_and(|profile| profile.appearance.sky_mode == *mode),
            LibraryButton::Fold(group) => state.expanded(*group),
            _ => false,
        };
        let (new_background, mut new_border) = property_button_visual(*interaction, highlighted);
        if matches!(button, LibraryButton::Source(_)) {
            // 加粗底边在悬停、按下及灰阶主题下仍能指明当前项，不依赖背景色差。
            let bottom = if highlighted { px(3) } else { px(1) };
            if node.border.bottom != bottom { node.border.bottom = bottom; }
            if highlighted { new_border.bottom = colors::TEXT_PRIMARY; }
        }
        background.set_if_neq(new_background);
        border.set_if_neq(new_border);
    }
}
