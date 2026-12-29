//! 碰撞配置、创建面板和检查器共用下拉交互。检查器的选择仍交回原摆放事务。
use super::{CollisionStage, OpenCollisionSettings, SceneEditorSystemSet, button, styled_button, visible};
use bevy::prelude::*;
use feathrise_editor_preset_workspace::collision::{
    Caption, Choices, Choose, LayerTargets, Location,
};
pub(super) use feathrise_editor_preset_workspace::collision::{DismissMenu, Menu, ToggleMenu};
use feathrise_editor_ui::{EditorButtonClick, localization::EditorLocale};
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId, NamedCollisionLayer};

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
    locale: Option<Res<EditorLocale>>,
    targets: Res<LayerTargets>,
    server: Res<AssetServer>,
    mut hosts: Query<(&Location, &mut Node), Without<Choices>>,
    mut roots: Query<(Entity, Ref<Choices>, &mut Node), Without<Location>>,
    mut labels: Query<(Ref<Caption>, &mut Text)>,
    mut previous: Local<[Option<CollisionLayerId>; 2]>,
) {
    let refresh = catalog.is_changed() || locale.as_ref().is_some_and(|locale| locale.is_changed());
    let locale = locale.as_deref().copied().unwrap_or_default();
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
        if *previous_id == Some(id) && !refresh && !caption.is_added() {
            continue;
        }
        *previous_id = Some(id);
        let name = catalog.layer(id).map_or_else(
            || locale.text("collision.layer.missing"),
            |layer| layer_name(layer, &catalog, locale),
        );
        let value = locale.format("collision.layer.selected", &[("name", name.into())]);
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
        if !open || !(expanded.is_changed() || refresh || place.is_added()) {
            continue;
        }
        let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
        commands
            .entity(entity)
            .despawn_related::<Children>()
            .with_children(|p| {
                for l in &catalog.layers {
                    let name = layer_name(l, &catalog, locale);
                    // 长层名可在展开项内折行，沿用公共按钮高度作为最小值。
                    let mut style = feathrise_editor_ui::dialog_button_style(false);
                    style.node.min_height = style.node.height;
                    style.node.height = Val::Auto;
                    styled_button(p, &font, name, Choose(place.0, l.id), style).insert(DismissMenu);
                }
                button(p, &font, locale.text("collision.layer.manage"), OpenCollisionSettings)
                    .insert(DismissMenu);
            });
    }
}

fn layer_name<'a>(
    layer: &'a NamedCollisionLayer,
    catalog: &CollisionCatalog,
    locale: EditorLocale,
) -> &'a str {
    // 仅翻译内置层原名。用户已改名或工程内另有同名译文时，保留磁盘名称以便区分。
    if layer.id.is_world() && layer.name == "默认环境" {
        let world = locale.text("collision.layer.world");
        if !catalog
            .layers
            .iter()
            .any(|l| !l.id.is_world() && l.name == world)
        {
            return world;
        }
    }
    &layer.name
}

#[test]
fn selector_follows_locale_without_translating_user_layer_names() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_resource::<CollisionCatalog>();
    install(&mut app);
    let world = CollisionLayerId::WORLD;
    app.insert_resource(LayerTargets {
        creation: Some(world),
        inspector: Some(CollisionLayerId(99)),
    });
    let creation = app
        .world_mut()
        .spawn((Caption(Location::Creation), Text::default()))
        .id();
    let inspector = app
        .world_mut()
        .spawn((Caption(Location::Inspector), Text::default()))
        .id();
    let check = |app: &mut App, selected: &str, other: &str| {
        app.update();
        assert_eq!(app.world().get::<Text>(creation).unwrap().0, selected);
        assert_eq!(app.world().get::<Text>(inspector).unwrap().0, other);
    };
    check(&mut app, "碰撞层　默认环境", "碰撞层　层已缺失");
    app.insert_resource(EditorLocale::English);
    check(&mut app, "Layer: World", "Layer: Missing");
    let mut catalog = app.world_mut().resource_mut::<CollisionCatalog>();
    let custom = catalog.add("World").unwrap();
    app.world_mut().resource_mut::<LayerTargets>().inspector = Some(custom);
    check(&mut app, "Layer: 默认环境", "Layer: World");
    let mut catalog = app.world_mut().resource_mut::<CollisionCatalog>();
    catalog.rename(world, "角色{name}").unwrap();
    catalog.rename(custom, "默认环境").unwrap();
    check(&mut app, "Layer: 角色{name}", "Layer: 默认环境");
    app.insert_resource(EditorLocale::Chinese);
    check(&mut app, "碰撞层　角色{name}", "碰撞层　默认环境");
}
