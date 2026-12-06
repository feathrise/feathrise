//! 方案库和引用选择器共用同一种卡片。目录修订维护列表结构，时间与天气变化只更新读数和标记。

use bevy::prelude::*;
use feathrise_editor_ui::{InteractionButton, localization::EditorLocale, metrics};
use feathrise_scene_content::EnvironmentSimulation;

use super::inspector::{font, marker_width, page_index, time_bar, weather};
use super::library::{EnvironmentPage, EnvironmentPageState, LibraryButton, ProfileList};
use crate::{authoring::GlobalEnvironmentAuthoringState, resources::SceneEditorState};
use crate::ui::{sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}, theme as colors};
use crate::world_environment_controls::format_hour;

#[derive(Component, Clone)]
pub(crate) struct CardTimeMarker(pub(super) String);
#[derive(Component, Clone)]
pub(crate) struct CardDetail {
    id: String,
    // 名称和默认标记由目录修订维护。其他参数拖动时无需重新格式化所有卡片。
    hour: f32,
    weather: u8,
}

pub(super) fn list(page: EnvironmentPage) -> impl Scene {
    bsn! { ~{ProfileList(page)} Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
        flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Stretch, column_gap: px(4), row_gap: px(4) } }
}

fn detail(sim: EnvironmentSimulation, locale: EditorLocale) -> String {
    format!("{} · {}", format_hour(sim.hour), weather(sim, locale))
}

pub(crate) fn sync_profile_cards(
    mut commands: Commands,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    state: Res<EnvironmentPageState>,
    global: Res<GlobalEnvironmentAuthoringState>,
    locale: Option<Res<EditorLocale>>,
    mut versions: Local<[Option<(Entity, u64, EditorLocale)>; 2]>,
    lists: Query<(Entity, &ProfileList, Option<&Children>)>,
    mut markers: Query<(&CardTimeMarker, &mut Node)>,
    mut details: Query<(&mut CardDetail, &mut Text)>,
) {
    if !editor.open || sidebar.right != EditorRightSidebarTab::Environment { return; }
    let language = locale.as_deref().copied().unwrap_or_default();
    let library = &global.draft.library;
    for (host, list, children) in &lists {
        if state.page != list.0 || (list.0 == EnvironmentPage::Scene && state.choosing_shared.is_none()) { continue; }
        let stamp = (host, global.library_listing_revision, language);
        let version = &mut versions[page_index(list.0)];
        if *version == Some(stamp) { continue; }
        *version = Some(stamp);
        for child in children.into_iter().flat_map(|children| children.iter()) { commands.entity(child).despawn(); }
        for (id, profile) in library.profiles.iter() {
            let button = if list.0 == EnvironmentPage::Library { LibraryButton::Select(id.clone()) }
                else { LibraryButton::UseShared(id.clone()) };
            let sim = profile.appearance.simulation;
            let marker = CardTimeMarker(id.clone());
            let bar = time_bar(bsn! { ~{marker} }, sim.hour);
            let name = Text::new(profile.name.clone());
            let summary = CardDetail { id: id.clone(), hour: sim.hour, weather: sim.weather_mode_index };
            let reading = Text::new(detail(sim, language));
            let badge = (*id == library.default_profile_id).then(|| bsn! {
                ~{Text::new(format!("★ {}", language.editor_label("工程默认")))}
                @font(metrics::FONT_HINT) TextColor(colors::TEXT_ACCENT) Pickable::IGNORE
            });
            commands.spawn_scene(bsn! {
                ~{button} InteractionButton
                Node { flex_basis: percent(31.5), min_width: px(65), flex_direction: FlexDirection::Column,
                    padding: UiRect::all(px(4)), row_gap: px(3), border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)) }
                BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
                Children [
                    ~{name} @font(metrics::FONT_CONTROL) TextColor(colors::TEXT_PRIMARY)
                    TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter } Pickable::IGNORE--
                    @bar--
                    ~{summary} ~{reading} @font(metrics::FONT_HINT) TextColor(colors::TEXT_HINT)
                    TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter } Pickable::IGNORE--
                    @badge
                ]
            }).insert(ChildOf(host));
        }
    }
    if !global.is_changed() && !state.is_changed() && !sidebar.is_changed()
        && !locale.is_some_and(|locale| locale.is_changed()) { return; }
    for (id, mut marker) in &mut markers {
        if let Some(profile) = library.profiles.get(&id.0) {
            let width = marker_width(profile.appearance.simulation.hour);
            if marker.width != width { marker.width = width; }
        }
    }
    for (mut card, mut text) in &mut details {
        let Some(profile) = library.profiles.get(&card.id) else { continue; };
        let sim = profile.appearance.simulation;
        if card.hour == sim.hour && card.weather == sim.weather_mode_index { continue; }
        card.hour = sim.hour;
        card.weather = sim.weather_mode_index;
        let value = detail(sim, language);
        if text.as_str() != value { **text = value; }
    }
}
