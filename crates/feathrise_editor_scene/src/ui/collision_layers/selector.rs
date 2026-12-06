//! 碰撞配置、创建面板和检查器共用下拉交互。检查器的选择仍交回原摆放事务。
use super::{LayerSelection, OpenCollisionSettings};
use crate::{
    authoring::EditorAuthoringSession,
    ui::{
        gltf_browser::EditorGltfBrowserState,
        placement_transform::{
            self, PlacementTransformAction, SceneEditorPlacementTransformActionButton,
        },
        terrain_objects::TerrainObjectsEditorState,
    },
};
use bevy::prelude::*;
use feathrise_editor_ui::{EditorButtonClick, InteractionButton};
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId};

#[derive(Component, Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum Location {
    #[default]
    Creation,
    Inspector,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Menu {
    Layer(Location),
    Response(CollisionLayerId, CollisionLayerId),
}
#[derive(Component, Clone, Copy)]
pub(super) struct ToggleMenu(pub Menu);
#[derive(Component, Clone, Copy)]
pub(super) struct DismissMenu;
#[derive(Component, Clone, Copy)]
struct Choose(Location, CollisionLayerId);
#[derive(Component, Clone, Copy)]
struct Choices(Location);
#[derive(Component, Clone, Copy)]
struct Caption(Location);
#[derive(Resource, Default)]
pub(super) struct Expanded(Option<(Menu, Entity)>);

impl Expanded {
    pub fn response(&self) -> Option<(CollisionLayerId, CollisionLayerId, Entity)> {
        match self.0 {
            Some((Menu::Response(from, to), entity)) => Some((from, to, entity)),
            _ => None,
        }
    }

    pub fn close_response(&mut self) {
        if self.response().is_some() {
            self.0 = None;
        }
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Expanded>()
        .add_systems(Update, input.in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(
            Update,
            present.in_set(crate::SceneEditorSystemSet::Presentation),
        );
}

/// 创建和属性面板都让开关与层选择共用一行。展开的选项留在下拉按钮下方。
pub(crate) fn row(location: Location, toggle: impl Scene) -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), align_items: AlignItems::FlexStart,
            column_gap: px(4), flex_shrink: 0.0 }
        Children [
            Node { width: px(74), flex_shrink: 0.0 } Children [@toggle]--
            @control(location)
        ]
    }
}

fn control(location: Location) -> impl Scene {
    bsn! { ~{location} Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0),
        flex_direction: FlexDirection::Column, row_gap: px(2) }
    Children [
        InteractionButton ~{ToggleMenu(Menu::Layer(location))} Node { height: px(26), align_items: AlignItems::Center,
            column_gap: px(4), padding: UiRect::horizontal(px(6)) }
        BackgroundColor(feathrise_editor_ui::colors::BUTTON_DEV_SMALL_NORMAL)
        Children [
            ~{Caption(location)} Text("碰撞层") TextLayout::no_wrap() Pickable::IGNORE
            TextFont { font: bevy::text::FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)), font_size: px(13) }
            Node { flex_shrink: 1.0, min_width: px(0), overflow: Overflow::clip() }--
            Text("▼") TextLayout::no_wrap() Pickable::IGNORE
            TextFont { font: bevy::text::FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)), font_size: px(11) }
            Node { flex_shrink: 0.0 }
        ]--
        ~{Choices(location)} Node { display: Display::None, flex_direction: FlexDirection::Column, row_gap: px(2) }
    ] }
}

fn input(
    mut expanded: ResMut<Expanded>,
    selection: LayerSelection,
    mut creation: ResMut<TerrainObjectsEditorState>,
    toggles: Query<(Entity, &ToggleMenu, &EditorButtonClick), Changed<EditorButtonClick>>,
    dismissals: Query<&EditorButtonClick, (With<DismissMenu>, Changed<EditorButtonClick>)>,
    choices: Query<(&Choose, &EditorButtonClick), Changed<EditorButtonClick>>,
) {
    for (entity, toggle, click) in &toggles {
        if click.is_clicked() {
            expanded.0 = (!expanded.0.is_some_and(|(menu, _)| menu == toggle.0))
                .then_some((toggle.0, entity));
        }
    }
    if dismissals.iter().any(EditorButtonClick::is_clicked) {
        expanded.0 = None;
    }
    for (choice, click) in &choices {
        if click.is_clicked() && choice.0 == Location::Creation && selection.available(choice.1) {
            creation.creation_layer = choice.1;
        }
    }
}

fn present(
    mut commands: Commands,
    expanded: Res<Expanded>,
    catalog: Res<CollisionCatalog>,
    mut creation: ResMut<TerrainObjectsEditorState>,
    session: Res<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    server: Res<AssetServer>,
    mut hosts: Query<(&Location, &mut Node), Without<Choices>>,
    mut roots: Query<(Entity, Ref<Choices>, &mut Node), Without<Location>>,
    mut labels: Query<(Ref<Caption>, &mut Text)>,
    mut previous: Local<[Option<CollisionLayerId>; 2]>,
) {
    if catalog.layer(creation.creation_layer).is_none() {
        creation.creation_layer = CollisionLayerId::WORLD;
    }
    let selected = placement_transform::selected_target(&browser, &session).and_then(|target| {
        session
            .draft
            .as_ref()?
            .placements
            .placements
            .get(target.record_index)
    });
    let show = |loc| match loc {
        Location::Creation => creation.cuboid_collision,
        Location::Inspector => {
            selected.and_then(placement_transform::cuboid::collision_state) == Some(true)
        }
    };
    for (loc, mut node) in &mut hosts {
        super::visible(&mut node, show(*loc));
    }
    for (caption, mut text) in &mut labels {
        let id = if caption.0 == Location::Creation {
            creation.creation_layer
        } else {
            selected.map(|p| p.collision_layer).unwrap_or_default()
        };
        let previous_id = &mut previous[usize::from(caption.0 == Location::Inspector)];
        if *previous_id == Some(id) && !catalog.is_changed() && !caption.is_added() {
            continue;
        }
        *previous_id = Some(id);
        let value = format!(
            "碰撞层　{}",
            catalog.layer(id).map_or("层已缺失", |l| l.name.as_str())
        );
        if text.0 != value {
            text.0 = value;
        }
    }
    for (entity, place, mut node) in &mut roots {
        let open = expanded
            .0
            .is_some_and(|(menu, _)| menu == Menu::Layer(place.0))
            && show(place.0);
        super::visible(&mut node, open);
        if !open || !(expanded.is_changed() || catalog.is_changed() || place.is_added()) {
            continue;
        }
        let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
        commands
            .entity(entity)
            .despawn_related::<Children>()
            .with_children(|p| {
                for l in &catalog.layers {
                    let mut button = super::button(p, &font, &l.name, Choose(place.0, l.id));
                    button.insert(DismissMenu);
                    if place.0 == Location::Inspector {
                        button.insert(SceneEditorPlacementTransformActionButton(
                            PlacementTransformAction::ChooseCollisionLayer(l.id),
                        ));
                    }
                }
                super::button(p, &font, "管理工程碰撞层…", OpenCollisionSettings)
                    .insert(DismissMenu);
            });
    }
}
