//! 碰撞配置、创建面板和检查器共用下拉交互。检查器的选择仍交回原摆放事务。
use super::{CollisionStage, OpenCollisionSettings, SceneEditorSystemSet, button, visible};
use bevy::prelude::*;
use feathrise_editor_preset_workspace::collision::{
    Caption, Choices, Choose, LayerTargets, Location,
};
pub(super) use feathrise_editor_preset_workspace::collision::{DismissMenu, Menu, ToggleMenu};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId};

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
        .init_resource::<LayerTargets>()
        .add_systems(Update, input.in_set(SceneEditorSystemSet::Input))
        .add_systems(
            Update,
            present
                .in_set(CollisionStage::Selector)
                .in_set(SceneEditorSystemSet::Presentation),
        );
}

fn input(
    mut expanded: ResMut<Expanded>,
    toggles: Query<(Entity, &ToggleMenu, &EditorButtonClick), Changed<EditorButtonClick>>,
    dismissals: Query<&EditorButtonClick, (With<DismissMenu>, Changed<EditorButtonClick>)>,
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
}

fn present(
    mut commands: Commands,
    expanded: Res<Expanded>,
    catalog: Res<CollisionCatalog>,
    targets: Res<LayerTargets>,
    server: Res<AssetServer>,
    mut hosts: Query<(&Location, &mut Node), Without<Choices>>,
    mut roots: Query<(Entity, Ref<Choices>, &mut Node), Without<Location>>,
    mut labels: Query<(Ref<Caption>, &mut Text)>,
    mut previous: Local<[Option<CollisionLayerId>; 2]>,
) {
    let selected = |loc| match loc {
        Location::Creation => targets.creation,
        Location::Inspector => targets.inspector,
    };
    for (loc, mut node) in &mut hosts {
        visible(&mut node, selected(*loc).is_some());
    }
    for (caption, mut text) in &mut labels {
        let id = selected(caption.0).unwrap_or_default();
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
            && selected(place.0).is_some();
        visible(&mut node, open);
        if !open || !(expanded.is_changed() || catalog.is_changed() || place.is_added()) {
            continue;
        }
        let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
        commands
            .entity(entity)
            .despawn_related::<Children>()
            .with_children(|p| {
                for l in &catalog.layers {
                    let mut button = button(p, &font, &l.name, Choose(place.0, l.id));
                    button.insert(DismissMenu);
                }
                button(p, &font, "管理工程碰撞层…", OpenCollisionSettings).insert(DismissMenu);
            });
    }
}
