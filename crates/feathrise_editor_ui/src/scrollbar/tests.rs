//! 使用实际 Bevy 布局和原生指针事件验证作者滑动区域。

use super::*;
use bevy::{
    app::{HierarchyPropagatePlugin, PropagateSet},
    camera::{ComputedCameraValues, RenderTarget, RenderTargetInfo},
    picking::{backend::HitData, events::{Pointer, PointerDrag, PointerDragStart}, pointer::{Location, PointerButton, PointerId}},
    text::{FontCx, RemSize, ScaleCx},
    ui::{ComputedUiRenderTargetInfo, ComputedUiTargetCamera, UiTargetCamera, ui_layout_system,
        ui_surface::UiSurface, update::propagate_ui_target_cameras},
    ui_widgets::ScrollbarPlugin,
};

fn layout_fixture() -> (App, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins((
        EditorScrollbarPlugin, ScrollbarPlugin,
        HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate),
        HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate),
    ));
    app.init_resource::<UiSurface>().init_resource::<FontCx>().init_resource::<ScaleCx>()
        .init_resource::<RemSize>().insert_resource(UiScale(2.0));
    app.add_systems(PostUpdate, (
        propagate_ui_target_cameras.in_set(UiSystems::Prepare),
        ui_layout_system.in_set(UiSystems::Layout).after(UiSystems::Prepare),
    ));
    app.configure_sets(PostUpdate, (
        PropagateSet::<ComputedUiTargetCamera>::default().after(UiSystems::Prepare).before(UiSystems::Layout),
        PropagateSet::<ComputedUiRenderTargetInfo>::default().after(UiSystems::Prepare).before(UiSystems::Layout),
    ));
    let world = app.world_mut();
    let window = world.spawn((PrimaryWindow, Window { focused: true, ..default() })).id();
    let camera = world.spawn(Camera {
        computed: ComputedCameraValues {
            target_info: Some(RenderTargetInfo { physical_size: UVec2::splat(640), scale_factor: 1.0 }),
            ..default()
        },
        ..default()
    }).id();
    (app, window, camera)
}

fn fixture() -> (App, Entity, Entity, Entity, Entity) {
    let (mut app, window, camera) = layout_fixture();
    let world = app.world_mut();
    let node = Node { width: px(120), height: px(100), overflow: Overflow::scroll(), ..default() };
    let viewport = world.spawn((node.clone(), UiTargetCamera(camera), EditorScrollArea, InheritedVisibility::VISIBLE)).id();
    world.spawn((node, UiTargetCamera(camera))); // 同一世界中未标记的游戏面板维持原样。
    let content = world.spawn((ChildOf(viewport), Node { width: px(500), height: px(550), flex_shrink: 0.0, ..default() })).id();
    settle(&mut app);
    (app, window, camera, viewport, content)
}

fn settle(app: &mut App) {
    for _ in 0..4 { app.update(); }
}

fn rails(world: &mut World, target: Entity) -> (Entity, Entity) {
    let mut query = world.query::<(Entity, &Scrollbar)>();
    let mut rails = query.iter(world);
    let mut next = || {
        let (entity, bar) = rails.next().unwrap();
        assert_eq!(bar.target, target);
        (entity, bar.orientation)
    };
    let (a, axis) = next();
    let (b, other) = next();
    assert_ne!(axis, other);
    assert!(rails.next().is_none());
    if axis == ControlOrientation::Horizontal { (a, b) } else { (b, a) }
}

#[test]
fn dual_axis_tracks_use_the_same_gutter_and_disappear_when_content_fits() {
    let (mut app, _, _, viewport, content) = fixture();
    let (horizontal, vertical) = rails(app.world_mut(), viewport);
    let world = app.world();
    let size = |entity| world.get::<ComputedNode>(entity).unwrap().size();
    let center = |entity| world.get::<UiGlobalTransform>(entity).unwrap().translation;
    assert_eq!(size(viewport), Vec2::new(240.0, 200.0));
    assert_eq!(size(horizontal), Vec2::new(226.0, 14.0));
    assert_eq!(size(vertical), Vec2::new(14.0, 186.0));
    assert_eq!(center(horizontal) - center(viewport), Vec2::new(-7.0, 93.0));
    assert_eq!(center(vertical) - center(viewport), Vec2::new(113.0, -7.0));

    let world = app.world_mut();
    let mut content = world.get_mut::<Node>(content).unwrap();
    content.width = px(120);
    content.height = px(100);
    settle(&mut app);
    for track in [horizontal, vertical] {
        assert_eq!(app.world().get::<Node>(track).unwrap().display, Display::None);
    }
    assert_eq!(app.world().get::<Node>(viewport).unwrap().scrollbar_width, 0.0);

    // 重建列表中的内容会同时回收旧轨道。下次布局为原视口重新生成唯一的两根轨道。
    let world = app.world_mut();
    world.entity_mut(viewport).despawn_related::<Children>();
    world.spawn((ChildOf(viewport), Node { width: px(400), height: px(400), flex_shrink: 0.0, ..default() }));
    settle(&mut app);
    let (new_horizontal, new_vertical) = rails(app.world_mut(), viewport);
    assert_ne!((new_horizontal, new_vertical), (horizontal, vertical));
    assert_eq!(app.world().get::<Node>(new_vertical).unwrap().display, Display::Flex);
}

#[test]
fn native_drag_changes_scroll_position_and_focus_loss_releases_the_thumb() {
    let (mut app, window, camera, viewport, _) = fixture();
    #[derive(Resource, Default)]
    struct Presses(Vec<Entity>);
    app.init_resource::<Presses>().add_observer(|press: On<EditorScrollbarPress>, mut seen: ResMut<Presses>| {
        seen.0.push(press.entity);
    });
    let (horizontal, vertical) = rails(app.world_mut(), viewport);
    let world = app.world_mut();
    let thumb = world.get::<Children>(vertical).unwrap()[0];
    let fixed = world.get::<UiGlobalTransform>(vertical).unwrap().translation;
    assert_eq!(world.get::<ScrollbarThumb>(thumb).unwrap().border_radius, BorderRadius::all(px(3.0)));
    assert!(world.get::<Node>(thumb).is_none());
    assert_eq!(world.get::<BackgroundColor>(thumb).unwrap().0, NORMAL);
    world.entity_mut(vertical).insert(Hovered(true));
    app.update();
    assert_eq!(app.world().get::<BackgroundColor>(thumb).unwrap().0, HOVERED);

    let world = app.world_mut();
    let location = Location {
        target: RenderTarget::Window(bevy::window::WindowRef::Entity(window)).normalize(Some(window)).unwrap(),
        position: Vec2::ZERO,
    };
    world.trigger(PointerPress { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location.clone()),
        button: PointerButton::Primary, hit: HitData::new(camera, 0.0, None, None), count: 1 });
    world.trigger(PointerDragStart { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location.clone()),
        button: PointerButton::Primary, hit: HitData::new(camera, 0.0, None, None) });
    world.entity_mut(vertical).insert(Hovered(false));
    let distance = Vec2::new(0.0, 30.0);
    world.trigger(PointerDrag { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location),
        button: PointerButton::Primary, distance, delta: distance });
    app.update();
    let world = app.world_mut();
    assert!(world.get::<ScrollPosition>(viewport).unwrap().y > 0.0);
    assert_eq!(world.resource::<Presses>().0, [viewport]);
    assert_eq!(world.get::<UiGlobalTransform>(vertical).unwrap().translation, fixed);
    assert_eq!(world.get::<BackgroundColor>(thumb).unwrap().0, DRAGGING);
    world.get_mut::<Window>(window).unwrap().focused = false;
    world.get_mut::<Node>(viewport).unwrap().overflow.x = OverflowAxis::Hidden;
    app.update();
    let world = app.world();
    assert_eq!(world.get::<BackgroundColor>(thumb).unwrap().0, NORMAL);
    assert!(!world.get::<ScrollbarDragState>(thumb).unwrap().dragging);
    assert_eq!(world.get::<Node>(horizontal).unwrap().display, Display::None);
}

#[test]
fn multiline_drag_and_caret_share_the_native_position_at_scaled_layout() {
    use bevy::{
        image::TextureAtlasLayout,
        text::{EditableText, EditableTextSystems, LineHeight, TextEdit, TextLayoutInfo, TextPlugin},
        ui::widget::{EditableTextContentSizeState, sync_editable_text_viewports,
            update_editable_text_content_size, update_editable_text_layout, update_editable_text_styles},
    };
    let (mut app, window, camera) = layout_fixture();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TextPlugin))
        .init_asset::<Image>()
        .init_asset::<TextureAtlasLayout>()
        .register_required_components::<EditableText, EditableTextContentSizeState>()
        .add_systems(PostUpdate, (
            (update_editable_text_content_size, update_editable_text_styles).chain()
                .after(UiSystems::Prepare).after(bevy::text::load_font_assets_into_font_collection)
                .after(PropagateSet::<ComputedUiRenderTargetInfo>::default())
                .before(UiSystems::Layout),
            sync_editable_text_viewports.after(UiSystems::Layout).before(EditableTextSystems),
            update_editable_text_layout.after(EditableTextSystems),
        ));
    let world = app.world_mut();
    // 布局夹具没有相机可见性传播，直接标明活动外壳已可见。
    let viewport = world.spawn((UiTargetCamera(camera), EditorTextScrollArea::default(), InheritedVisibility::VISIBLE, Node {
        width: px(150), overflow: Overflow::scroll_y(), border: px(1).into(),
        padding: UiRect::axes(px(5), px(3)), ..default()
    })).id();
    let mut input = EditableText {
        visible_lines: Some(3.0), allow_newlines: true, ..EditableText::new("Test\n".repeat(12))
    };
    input.queue_edit(TextEdit::TextStart(false));
    let text = world.spawn((ChildOf(viewport), Node { width: percent(100), ..default() }, input,
        TextFont::from_font_size(12.0), LineHeight::Px(16.0),
    )).id();
    settle(&mut app);
    let world = app.world_mut();
    let scrollbar = world.query_filtered::<Entity, With<Scrollbar>>().single(world).unwrap();
    let thumb = world.get::<Children>(scrollbar).unwrap()[0];
    assert_eq!(world.get::<Node>(scrollbar).unwrap().display, Display::Flex);
    assert_eq!(world.get::<ScrollPosition>(viewport).unwrap().y, 0.0);
    let initial_transform = world.get::<UiGlobalTransform>(text).unwrap().translation;
    let maximum = world.get::<TextLayoutInfo>(text).unwrap().size.y
        - world.get::<EditableText>(text).unwrap().viewport.size.y;
    assert!(maximum > 0.0);
    let location = Location {
        target: RenderTarget::Window(bevy::window::WindowRef::Entity(window)).normalize(Some(window)).unwrap(),
        position: Vec2::ZERO,
    };
    world.trigger(PointerDragStart { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location.clone()),
        button: PointerButton::Primary, hit: HitData::new(camera, 0.0, None, None) });
    let distance = Vec2::new(0.0, 1000.0);
    world.trigger(PointerDrag { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location),
        button: PointerButton::Primary, distance, delta: distance });
    app.update();
    let world = app.world_mut();
    assert_eq!(world.get::<EditableText>(text).unwrap().viewport.offset.y, maximum);
    assert_eq!(world.get::<ScrollPosition>(viewport).unwrap().y, maximum / 2.0);
    assert_eq!(world.get::<UiGlobalTransform>(text).unwrap().translation, initial_transform);

    world.get_mut::<EditableText>(text).unwrap().queue_edit(TextEdit::TextStart(false));
    settle(&mut app);
    let world = app.world_mut();
    assert_eq!(world.get::<ScrollPosition>(viewport).unwrap().y, 0.0);
    world.get_mut::<EditableText>(text).unwrap().editor.set_text("Short");
    settle(&mut app);
    assert_eq!(app.world().get::<Node>(scrollbar).unwrap().display, Display::None);
    assert_eq!(app.world().get::<ComputedNode>(viewport).unwrap().size().y, 112.0);
}
