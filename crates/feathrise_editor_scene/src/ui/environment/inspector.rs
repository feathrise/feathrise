//! 环境页静态布局与当前场景适配。

use bevy::prelude::*;
use feathrise_editor_ui::{InteractionButton, colors, metrics};
use super::library::{self, EnvironmentPage, LibraryButton, LibraryPanel};
use crate::authoring::{EditorAuthoringSession, EditorSceneDraft};
use crate::resources::SceneEditorState;
pub(super) use feathrise_editor_scene_model::environment::panel::{Caption, Group, font};

#[derive(Component, Clone, Copy)]
pub(crate) struct GroupArrow(pub(super) Group);

pub(super) fn caption(field: Caption, size: f32, color: Color) -> impl Scene {
    bsn! { ~{field} Text("") @font(size) TextColor(color) Pickable::IGNORE
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter } }
}

pub(super) fn label(text: &'static str) -> impl Scene {
    bsn! { Text(text) @feathrise_editor_ui::localization::label_scene(text)
        @font(metrics::FONT_CONTROL) TextColor(colors::TEXT_MUTED) Pickable::IGNORE }
}

pub(super) fn group(kind: Group, content: impl Scene) -> impl Scene {
    bsn! { ~{library::column(Display::Flex)} Children [
        InteractionButton ~{LibraryButton::Fold(kind)}
        Node { width: percent(100), min_height: px(29), min_width: px(0), flex_shrink: 0.0,
            align_items: AlignItems::Center, column_gap: px(5), padding: UiRect::horizontal(px(7)), border: UiRect::top(px(1)) }
        BackgroundColor(colors::PANEL_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@label(kind.title()) TextColor(colors::TEXT_PRIMARY)--
            ~{Caption::Summary(kind)} Text("") @font(metrics::FONT_HINT) TextColor(colors::TEXT_HINT)
            TextLayout { justify: Justify::Right, linebreak: bevy::text::LineBreak::NoWrap }
            Node { margin: UiRect::left(Val::Auto), min_width: px(0), overflow: Overflow::clip_x() } Pickable::IGNORE--
            ~{GroupArrow(kind)} ImageNode::default() Pickable::IGNORE Node { width: px(13), height: px(13), flex_shrink: 0.0 }]
        -- ~{LibraryPanel::Expanded(kind)} Node { display: Display::None, width: percent(100),
            min_width: px(0), flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(3),
            padding: UiRect::axes(px(6), px(3)) } Children [@content]
    ] }
}

pub(crate) fn active_draft<'a>(editor: &SceneEditorState, session: &'a EditorAuthoringSession) -> Option<&'a EditorSceneDraft> {
    session.draft.as_ref().filter(|draft| !editor.scene_transition_in_progress
        && editor.selected_scene_id.as_ref() == Some(&draft.scene_id) && draft.manifest.is_data_driven())
}

pub(super) fn hero() -> impl Scene {
    use feathrise_editor_scene_model::environment::panel::{SkySource, sky_view};
    let sky = sky_view(SkySource::Scene, EnvironmentPage::Scene, Node {
        position_type: PositionType::Absolute, width: percent(100), height: percent(100), ..default()
    });
    // 左侧遮罩只为文字提供对比度，右侧保留天空本色和资源状态。
    let shade = BackgroundGradient::from(LinearGradient::new(90_f32.to_radians(),
        vec![Color::srgba(0.02, 0.04, 0.07, 0.80).into(), Color::srgba(0.02, 0.04, 0.07, 0.).into()]));
    bsn! { ~{LibraryPanel::SceneOptions}
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
            border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip() }
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [ @sky--
            ~{shade} Pickable::IGNORE
            Node { width: percent(100), min_height: px(84), flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::End, row_gap: px(2), padding: UiRect::axes(px(8), px(6)) }
            Children [
                Text("当前生效环境") @feathrise_editor_ui::localization::label_scene("当前生效环境")
                @font(metrics::FONT_HINT) TextColor(Color::WHITE) Pickable::IGNORE--
                @caption(Caption::Heading, 16., Color::WHITE)--
                @caption(Caption::TimeWeather, metrics::FONT_CONTROL, Color::WHITE)
            ]
        ] }
}
