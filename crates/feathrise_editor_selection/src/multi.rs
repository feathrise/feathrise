//! 普通对象和网格工具共用一层框选矩形和完整选集计数。
use bevy::{picking::Pickable, prelude::*};
use feathrise_editor_core::{EditorSettings, SceneEditorSystemSet};
use feathrise_editor_scene_model::{viewport::ViewportHost, selection::{multi::*,projection::selection_color}};
use feathrise_editor_ui::{DocumentCanvas, localization::EditorLocale};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (setup_multi_selection_ui,present)
        .chain().after(SelectionSample)
        .run_if(resource_exists::<SelectionPresentation>)
        .in_set(SceneEditorSystemSet::Presentation));
}

pub fn setup_multi_selection_ui(
    mut commands: Commands,
    assets: Res<AssetServer>,
    viewports: Query<Entity, Added<DocumentCanvas>>,
) {
    for entity in &viewports {
        commands.entity(entity).with_children(|parent| {
            parent.spawn((
                MultiSelectionRectangle,
                Pickable::IGNORE,
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BorderColor::default(),
                BackgroundColor::default(),
                ZIndex(30),
            ));
            parent.spawn((
                MultiSelectionBadge,
                Pickable::IGNORE,
                Text::new(""),
                TextFont {
                    font: feathrise_editor_core::editor_font(&assets, feathrise_editor_core::FONT_PATH).into(),
                    font_size: 11.0.into(),
                    ..default()
                },
                TextColor(feathrise_editor_ui::colors::TEXT_PRIMARY),
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    left: px(8),
                    bottom: px(8),
                    max_width: percent(90),
                    ..default()
                },
                ZIndex(31),
            ));
        });
    }
}

pub fn present(
    presentation: Res<SelectionPresentation>,
    settings: Option<Res<EditorSettings>>,
    locale: Option<Res<EditorLocale>>,
    mut last_badge: Local<(Option<ViewportHost>, usize, bool, EditorLocale)>,
    mut rectangles: Query<(&mut Node, &mut BorderColor, &mut BackgroundColor),
        (With<MultiSelectionRectangle>, Without<MultiSelectionBadge>)>,
    mut badges: Query<(&mut Node, &mut Text), With<MultiSelectionBadge>>,
) {
    let SelectionPresentation { region, host, count, eligible } = *presentation;
    for (mut node, mut border, mut fill) in &mut rectangles {
        node.display = if region.is_some() { Display::Flex } else { Display::None };
        if let Some((start, end)) = region {
            let color = Color::from(selection_color(settings.as_deref()));
            *border = BorderColor::all(color);
            fill.0 = color.with_alpha(0.08);
            let min = start.min(end);
            let max = start.max(end);
            node.left = percent((min.x + 0.5) * 100.0);
            node.top = percent((min.y + 0.5) * 100.0);
            node.width = percent((max.x - min.x) * 100.0);
            node.height = percent((max.y - min.y) * 100.0);
        }
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let badge = (host, count, eligible, locale);
    for (mut node, mut text) in &mut badges {
        if count > 1 && (node.display == Display::None || badge != *last_badge) {
            let key = match host {
                Some(ViewportHost::Asset) if eligible => "selection.asset.rows",
                Some(ViewportHost::Asset) => "selection.asset.items",
                Some(ViewportHost::Scene) if eligible => "selection.scene.actions",
                _ => "selection.scene.items",
            };
            **text = locale.format(key, &[("count", count.to_string())]);
        }
        node.display = if count > 1 { Display::Flex } else { Display::None };
    }
    *last_badge = badge;
}

#[test]
fn glb_tree_badge_refreshes_actions_and_language_at_the_same_count() {
    let mut app = App::new();
    app.insert_resource(SelectionPresentation {
        host: Some(ViewportHost::Asset), count: 2, ..default()
    }).add_systems(Update, present);
    let badge = app.world_mut().spawn((MultiSelectionBadge, Text::default(), Node::default())).id();
    app.update();
    assert_eq!(app.world().get::<Text>(badge).unwrap().0, "已选 2 项");
    app.insert_resource(EditorLocale::English);
    app.update();
    assert_eq!(app.world().get::<Text>(badge).unwrap().0, "2 items selected");
    app.world_mut().resource_mut::<SelectionPresentation>().eligible = true;
    app.update();
    assert!(app.world().get::<Text>(badge).unwrap().contains("Show or hide"));
}
