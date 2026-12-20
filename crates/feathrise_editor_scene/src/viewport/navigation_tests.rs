//! 使用真实视口输入系统验证四个入口的旋转、平移、缩放及模态隔离，不启动窗口或GPU。

use super::*;
use crate::types::SceneEditorViewSnapshot;
use bevy::{camera::Hdr, input::mouse::{MouseScrollUnit, MouseMotion, MouseWheel}, ui::ComputedNode, window::PrimaryWindow};
use crate::{authoring::WaterNetworkEditState, resources::SceneEditorNumericScrubMouseGuard};
use crate::viewport::{components::{ViewportCamera, ViewportCanvas, ViewportHost}, navigation::{control_editor_viewport, ViewportNavigationState}, instances::sync_viewport_cameras};
use super::super::camera_math::{MAX_EXTENT_METERS, PERSPECTIVE_FOV_RADIANS, perspective_transform};
use feathrise_editor_ui::UiInteraction;

fn viewport_state() -> SceneEditorViewportState {
    SceneEditorViewportState {
        _image: Handle::default(),
        camera: Entity::PLACEHOLDER,
        center: Vec3::new(10.0, 200.0, 30.0),
        scene_center: Vec3::new(-100.0, 20.0, 300.0),
        scene_half_extents: Vec3::new(500.0, 80.0, 200.0),
        extent: 120.0,
        yaw: 2.0,
        pitch: -0.5,
        framed_scene_id: None,
        render_size: UVec2::new(600, 400),
    } // 深度分量刻意不同，能检出导航意外重置焦点或缩放。
}

fn fixture(view: EditorView) -> App {
    let mut app = App::new();
    app.add_plugins(feathrise_editor_viewport::ViewportPlugin);
    let mut editor = SceneEditorState {
        open: true,
        ..default()
    };
    let mut viewport = viewport_state();
    set_editor_view(&mut editor, Some(&mut viewport), view);
    app.init_resource::<crate::resources::SceneCursorHit>()
        .insert_resource(editor)
        .insert_resource(viewport)
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<WaterNetworkEditState>()
        .init_resource::<EditorAuthoringSession>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<ViewportNavigationState>()
        .add_message::<MouseMotion>()
        .add_message::<MouseWheel>()
        .add_systems(Update, control_editor_viewport);
    app.world_mut().spawn((
        SceneEditorViewport,
        ViewportCanvas(ViewportHost::Scene),
        ComputedNode { size: Vec2::new(600.0, 400.0), ..default() },
        UiInteraction::Hovered,
        RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::ZERO),
        },
    ));
    app.world_mut().spawn((Window::default(), PrimaryWindow));
    app
}

fn snapshot(app: &App) -> SceneEditorViewSnapshot {
    let viewport = app.world().resource::<SceneEditorViewportState>();
    SceneEditorViewSnapshot {
        shading: app.world().resource::<SceneEditorState>().shading,
        view: app.world().resource::<SceneEditorState>().view,
        orthographic: app.world().resource::<SceneEditorState>().orthographic,
        center: viewport.center,
        extent: viewport.extent,
        yaw: viewport.yaw,
        pitch: viewport.pitch,
    }
}

fn wheel(app: &mut App, lines: f32) {
    let window = app.world_mut().query_filtered::<Entity, With<PrimaryWindow>>().single(app.world()).unwrap();
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line, x: 0.0, y: lines, window,
        phase: bevy::input::touch::TouchPhase::Moved,
    });
}

fn drag(app: &mut App, button: MouseButton, delta: Vec2) {
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(button);
    app.update(); // 按下帧只冻结归属，下一帧的鼠标位移才属于本笔拖动。
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.world_mut().write_message(MouseMotion { delta });
    app.update();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(button);
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .reset_all(); // 同步模拟松手；clear只清边沿，不能让上一笔右键串入下一笔中键平移。
}

#[test]
fn right_drag_from_every_view_orbits_without_dirtying_the_scene() {
    for view in [
        EditorView::Perspective,
        EditorView::Top,
        EditorView::Front,
        EditorView::Side,
    ] {
        let mut app = fixture(view);
        let before = snapshot(&app);
        let revision = app.world().resource::<EditorAuthoringSession>().revision;
        drag(&mut app, MouseButton::Right, Vec2::new(12.0, -8.0));
        let after = snapshot(&app);
        assert_eq!(after.view, EditorView::Perspective);
        assert_eq!(after.center, before.center); // 方向按钮已对准；起转不再重设焦点或把缩放换成另一套单位。
        assert_eq!(after.extent, before.extent);
        assert_eq!(after.orthographic, before.orthographic);
        assert!(
            (after.yaw - (before.yaw - 12.0 * 0.006).rem_euclid(std::f32::consts::TAU)).abs()
                < 0.001
        );
        assert!((after.pitch - before.pitch + 8.0 * 0.006).abs() < 0.001);
        assert!(!app.world().resource::<SceneEditorState>().dirty);
        assert_eq!(
            app.world().resource::<EditorAuthoringSession>().revision,
            revision
        ); // 旋转属于观察状态，不能制造未保存切换场景提示。
    }
}

#[test]
fn right_press_without_motion_keeps_fixed_direction() {
    for view in [EditorView::Top, EditorView::Front, EditorView::Side] {
        let mut app = fixture(view);
        let before = snapshot(&app);
        drag(&mut app, MouseButton::Right, Vec2::ZERO);
        assert_eq!(snapshot(&app), before); // 右键只有电平而没有拖动时不擅自换视图。
    }
}

#[test]
fn orthographic_navigation_keeps_projection_from_all_direction_shortcuts() {
    for view in [
        EditorView::Perspective,
        EditorView::Top,
        EditorView::Front,
        EditorView::Side,
    ] {
        let mut app = fixture(view);
        app.world_mut()
            .resource_mut::<SceneEditorState>()
            .orthographic = true;
        let before = snapshot(&app);
        drag(&mut app, MouseButton::Right, Vec2::new(12.0, -8.0));
        let after_orbit = snapshot(&app);
        assert_eq!(after_orbit.view, EditorView::Perspective);
        assert!(after_orbit.orthographic);
        assert_eq!(
            (after_orbit.center, after_orbit.extent),
            (before.center, before.extent)
        );
        drag(&mut app, MouseButton::Middle, Vec2::new(4.0, 6.0));
        let after_pan = snapshot(&app);
        assert!(after_pan.orthographic);
        assert_eq!(
            (after_pan.yaw, after_pan.pitch),
            (after_orbit.yaw, after_orbit.pitch)
        );
        assert!(after_pan.center.distance(after_orbit.center) > 1.0);
        wheel(&mut app, 1.0);
        app.update();
        let after_zoom = snapshot(&app);
        assert!(after_zoom.orthographic);
        assert!(after_zoom.extent < after_pan.extent);
        assert_eq!(after_zoom.center, after_pan.center);
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}

#[test]
fn actual_camera_projection_follows_only_the_independent_switch() {
    let mut app = fixture(EditorView::Perspective);
    app.init_resource::<super::super::vegetation_ground::VegetationGroundCursor>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<SparseTerrainAuthoringState>()
        .init_resource::<AssetPreviewState>()
        .init_resource::<PlacementTransformInputState>()
        .add_systems(
            Update,
            (sync_viewport_cameras, sync_editor_viewport_camera).chain().after(control_editor_viewport),
        );
    let camera = app
        .world_mut()
        .spawn((
            SceneEditorCamera,
            ViewportCamera(ViewportHost::Scene),
            Camera::default(),
            Projection::default(),
            Transform::default(),
            Hdr,
            DynamicClipmapAuthoringView {
                focus_xz: Vec2::ZERO,
                focus_y: 0.,
            },
        ))
        .id();
    app.world_mut()
        .resource_mut::<SceneEditorViewportState>()
        .camera = camera;
    for orthographic in [false, true, false] {
        app.world_mut()
            .resource_mut::<SceneEditorState>()
            .orthographic = orthographic;
        for view in [
            EditorView::Perspective,
            EditorView::Top,
            EditorView::Front,
            EditorView::Side,
        ] {
            app.world_mut()
                .resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                    let mut viewport = world.resource_mut::<SceneEditorViewportState>();
                    set_editor_view(&mut editor, Some(&mut viewport), view);
                });
            app.update();
            assert_eq!(
                matches!(
                    app.world().get::<Projection>(camera),
                    Some(Projection::Orthographic(_))
                ),
                orthographic
            );
            assert_eq!(
                matches!(
                    app.world().get::<Projection>(camera),
                    Some(Projection::Perspective(_))
                ),
                !orthographic
            );
            assert!(app.world().get::<Hdr>(camera).is_some()); // 对准顶/前/侧继续使用透视，颜色格式也不因方向改变。
            assert!(
                app.world()
                    .get::<Transform>(camera)
                    .unwrap()
                    .rotation
                    .is_finite()
            );
        }
    }
}

#[test]
fn top_view_can_start_vertical_orbit_in_either_direction() {
    for delta_y in [-8.0, 8.0] {
        let mut app = fixture(EditorView::Top);
        drag(&mut app, MouseButton::Right, Vec2::new(0.0, delta_y));
        let first = snapshot(&app);
        assert_eq!(first.view, EditorView::Perspective);
        assert!((first.pitch - std::f32::consts::FRAC_PI_2) * delta_y > 0.0);
        for _ in 0..80 {
            let before = snapshot(&app);
            drag(&mut app, MouseButton::Right, Vec2::new(0.0, delta_y));
            let after = snapshot(&app);
            let before_transform =
                perspective_transform(before.center, before.extent, before.yaw, before.pitch);
            let after_transform =
                perspective_transform(after.center, after.extent, after.yaw, after.pitch);
            assert!(after_transform.rotation.is_finite());
            let alignment = before_transform
                .rotation
                .dot(after_transform.rotation)
                .abs();
            assert!(alignment > 0.999 && alignment < 0.99999); // 每帧小幅连续变化，越过顶/底极点也不能卡住或翻转。
        }
    }
}

#[test]
fn stable_common_camera_keeps_change_ticks_and_recovers_content_overrides() {
    #[derive(Resource, Default)]
    struct Changes(usize);
    fn observe(cameras: Query<(Ref<Transform>, Ref<Projection>), With<ViewportCamera>>, mut changes: ResMut<Changes>) {
        changes.0 = cameras.iter().filter(|(pose, projection)| pose.is_changed() || projection.is_changed()).count();
    }
    let mut app = fixture(EditorView::Perspective);
    let camera = app.world_mut().spawn((ViewportCamera(ViewportHost::Scene), Transform::default(), Projection::default())).id();
    app.world_mut().resource_mut::<SceneEditorViewportState>().camera = camera;
    app.init_resource::<Changes>()
        .add_systems(Update, (sync_viewport_cameras, observe).chain().after(control_editor_viewport));
    app.update();
    let expected = *app.world().get::<Transform>(camera).unwrap();
    app.update();
    assert_eq!(app.world().resource::<Changes>().0, 0);
    // 镜头文档可临时覆盖相机；归还时同一同步器必须恢复观察状态，不能被静帧优化漏掉。
    *app.world_mut().get_mut::<Transform>(camera).unwrap() = Transform::from_xyz(1.0, 2.0, 3.0);
    *app.world_mut().get_mut::<Projection>(camera).unwrap() = Projection::Orthographic(OrthographicProjection::default_3d());
    app.update();
    assert_eq!(*app.world().get::<Transform>(camera).unwrap(), expected);
    assert!(matches!(app.world().get::<Projection>(camera), Some(Projection::Perspective(_))));
    app.update();
    assert_eq!(app.world().resource::<Changes>().0, 0);

    // 扩展内容深度只改变远裁剪面，反向 Z 投影矩阵保持相同。
    let projection = app.world().get::<Projection>(camera).unwrap();
    let (clip, far) = (projection.get_clip_from_view(), projection.far());
    app.world_mut().resource_mut::<SceneEditorViewportState>().scene_half_extents = Vec3::splat(20_000.0);
    app.update();
    let projection = app.world().get::<Projection>(camera).unwrap();
    assert_eq!(projection.get_clip_from_view(), clip);
    assert!(projection.far() > far);
    assert_eq!(app.world().resource::<Changes>().0, 1);
    app.update();
    assert_eq!(app.world().resource::<Changes>().0, 0);
}

#[test]
fn middle_drag_pans_all_views_and_keeps_the_selected_projection() {
    for view in [
        EditorView::Perspective,
        EditorView::Top,
        EditorView::Front,
        EditorView::Side,
    ] {
        let mut app = fixture(view);
        let before = snapshot(&app);
        drag(&mut app, MouseButton::Middle, Vec2::new(4.0, 6.0));
        let after = snapshot(&app);
        let delta = after.center - before.center;
        let scale = 2.0 * (PERSPECTIVE_FOV_RADIANS * 0.5).tan();
        match view {
            EditorView::Top => assert!(delta.distance(Vec3::new(-1.2, 0.0, -1.8) * scale) < 0.001),
            EditorView::Front => assert!(delta.distance(Vec3::new(-1.2, 1.8, 0.0) * scale) < 0.001),
            EditorView::Side => assert!(delta.distance(Vec3::new(0.0, 1.8, 1.2) * scale) < 0.001),
            EditorView::Perspective => assert!(delta.length() > 1.0),
        }
        assert_eq!(after.view, view);
        assert_eq!(after.orthographic, before.orthographic);
        assert_eq!(
            (after.yaw, after.pitch, after.extent),
            (before.yaw, before.pitch, before.extent)
        );
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}

#[test]
fn wheel_zooms_all_views_without_changing_projection_or_focus() {
    for view in [
        EditorView::Perspective,
        EditorView::Top,
        EditorView::Front,
        EditorView::Side,
    ] {
        let mut app = fixture(view);
        let before = snapshot(&app);
        wheel(&mut app, 1.0);
        app.update();
        let after = snapshot(&app);
        assert!(after.extent < before.extent);
        assert_eq!(
            (after.view, after.center, after.yaw, after.pitch),
            (before.view, before.center, before.yaw, before.pitch)
        );
    }
}

#[test]
fn wheel_follows_drag_owner_across_visible_scene_and_asset_canvases() {
    use crate::ui::{
        asset_preview::{AssetPreviewNavigation, types::{AssetPreviewContent, AssetPreviewModelBounds, AssetPreviewPhase}},
        numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    };
    use feathrise_editor_ui::ActiveNumericInputScrub;

    for guarded in [false, true] {
        for from_asset in [false, true] {
            for button in [MouseButton::Right, MouseButton::Middle] {
                let mut app = fixture(EditorView::Perspective);
                let scene = app.world_mut().query_filtered::<Entity, With<SceneEditorViewport>>().single(app.world()).unwrap();
                let asset = app.world_mut().spawn((
                    ViewportCanvas(ViewportHost::Asset),
                    ComputedNode { size: Vec2::splat(300.0), ..default() },
                    UiInteraction::Hovered,
                    RelativeCursorPosition { cursor_over: from_asset, normalized: Some(Vec2::ZERO) },
                )).id();
                app.world_mut().get_mut::<RelativeCursorPosition>(scene).unwrap().cursor_over = !from_asset;
                let path = "test.glb".to_owned();
                app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.clone());
                app.init_resource::<SceneEditorSidebarState>()
                    .insert_resource(AssetPreviewNavigation::default())
                    .insert_resource(AssetPreviewState {
                        render_visible: true,
                        selected_path: Some(path),
                        content: AssetPreviewContent::Model {
                            handle: Handle::default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Ready,
                        },
                        model_bounds: Some(AssetPreviewModelBounds { minimum: Vec3::NEG_ONE, maximum: Vec3::ONE }),
                        ..default()
                    });
                app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Assets;
                if guarded {
                    // 与正式调度相同；无守卫分支同时验证控制器自身的宿主独占。
                    app.init_resource::<ActiveNumericInputScrub>().add_systems(
                        Update, update_scene_editor_numeric_scrub_mouse_guard.after(control_editor_viewport),
                    );
                }

                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(button);
                app.update();
                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
                assert_eq!(app.world().resource::<ViewportNavigationState>().drag_target(),
                    Some((if from_asset { asset } else { scene }, button)));
                app.world_mut().get_mut::<RelativeCursorPosition>(scene).unwrap().cursor_over = from_asset;
                app.world_mut().get_mut::<RelativeCursorPosition>(asset).unwrap().cursor_over = !from_asset;

                for releasing in [false, true] {
                    let before_scene = snapshot(&app).extent;
                    let before_asset = app.world().resource::<AssetPreviewNavigation>().view.extent;
                    if releasing {
                        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(button);
                    }
                    wheel(&mut app, 1.0);
                    app.update();
                    let after_scene = snapshot(&app).extent;
                    let preview = app.world().resource::<AssetPreviewNavigation>();
                    if from_asset {
                        assert!(preview.view.extent < before_asset);
                        assert_eq!(after_scene, before_scene);
                        assert!(preview.owns_wheel());
                    } else {
                        assert!(after_scene < before_scene);
                        assert_eq!(preview.view.extent, before_asset);
                        assert!(!preview.wheel_captured);
                    }
                }
                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
                app.update(); // 同步释放帧后的鼠标所有权与通用守卫。
                wheel(&mut app, 1.0);
                let before_scene = snapshot(&app).extent;
                let before_asset = app.world().resource::<AssetPreviewNavigation>().view.extent;
                app.update();
                if from_asset {
                    assert!(snapshot(&app).extent < before_scene);
                    assert_eq!(app.world().resource::<AssetPreviewNavigation>().view.extent, before_asset);
                } else {
                    assert_eq!(snapshot(&app).extent, before_scene);
                    assert!(app.world().resource::<AssetPreviewNavigation>().view.extent < before_asset);
                }
            }
        }
    }
}

#[test]
fn scene_viewport_releases_drag_after_canvas_collapses() {
    let mut app = fixture(EditorView::Perspective);
    let canvas = app.world_mut().query_filtered::<Entity, With<SceneEditorViewport>>()
        .single(app.world()).unwrap();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Right);
    app.update();
    assert!(app.world().resource::<ViewportNavigationState>().owns_mouse());

    app.world_mut().get_mut::<ComputedNode>(canvas).unwrap().size = Vec2::ZERO;
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Right);
    app.update();
    assert!(app.world().resource::<ViewportNavigationState>().owns_mouse());
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.update();
    assert!(!app.world().resource::<ViewportNavigationState>().owns_mouse());
}

#[test]
fn scene_viewport_replacement_does_not_inherit_drag() {
    use crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard;
    use feathrise_editor_ui::ActiveNumericInputScrub;

    let mut app = fixture(EditorView::Perspective);
    app.init_resource::<ActiveNumericInputScrub>().add_systems(
        Update,
        update_scene_editor_numeric_scrub_mouse_guard.after(control_editor_viewport),
    );
    let canvas = app.world_mut().query_filtered::<Entity, With<SceneEditorViewport>>()
        .single(app.world()).unwrap();
    let before = snapshot(&app);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Right);
    app.update();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    assert!(app.world().resource::<ViewportNavigationState>().owns_mouse());

    app.world_mut().despawn(canvas);
    // 镜头文档与场景共用相机，切换后的画布属于另一个输入实例。
    app.world_mut().spawn((
        ViewportCanvas(ViewportHost::Scene),
        ComputedNode { size: Vec2::splat(300.0), ..default() },
        UiInteraction::Hovered,
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
    ));
    app.world_mut().write_message(MouseMotion { delta: Vec2::new(30.0, 15.0) });
    wheel(&mut app, 1.0);
    app.update();
    assert_eq!(snapshot(&app), before);

    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Right);
    wheel(&mut app, 1.0);
    app.update();
    assert_eq!(snapshot(&app), before);
    assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.update();
    wheel(&mut app, 1.0);
    app.update();
    assert!(snapshot(&app).extent < before.extent);
}

#[test]
fn wheel_after_large_scene_framing_can_zoom_beyond_the_whole_map_and_back() {
    let mut app = fixture(EditorView::Top);
    let framed_extent;
    {
        let mut viewport = app.world_mut().resource_mut::<SceneEditorViewportState>();
        viewport.scene_half_extents = Vec3::new(4096.0, 256.0, 4096.0);
        viewport.render_size = UVec2::new(320, 800);
        framed_extent = super::super::camera_math::framing_extent(
            viewport.scene_half_extents,
            viewport.yaw,
            viewport.pitch,
            viewport.render_size,
            false,
        );
        assert!(framed_extent > MAX_EXTENT_METERS);
        viewport.extent = framed_extent;
    }
    for lines in [1.0, -1.0, -10.0, -10.0, 10.0, 10.0] {
        let before = snapshot(&app);
        wheel(&mut app, lines);
        app.update();
        let after = snapshot(&app);
        assert!((after.extent / before.extent - (-0.11_f32 * lines).exp()).abs() < 0.0001);
        assert!(after.extent > MAX_EXTENT_METERS);
        assert_eq!(after.center, before.center);
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
    assert!((snapshot(&app).extent / framed_extent - 1.0).abs() < 1e-5);
}

#[test]
fn floating_menu_blocks_new_navigation_but_keeps_its_own_click_until_external_interruption() {
    use crate::viewport::navigation::NavigationGate;
    use bevy::ecs::system::RunSystemOnce;

    let mut app = fixture(EditorView::Perspective);
    let world = app.world_mut();
    let gates = |gate: NavigationGate| (gate.blocked(), gate.blocked_for(true));
    world.resource_mut::<SceneEditorNumericScrubMouseGuard>().floating_panel_hovered = true;
    assert_eq!(world.run_system_once(gates).unwrap(), (true, false));
    // 在浮层内按下，松开时公共鼠标门仍有效，选色菜单必须能完成自己的这次选择。
    let mut guard = world.resource_mut::<SceneEditorNumericScrubMouseGuard>();
    guard.advance(true, true, false);
    guard.advance(false, false, true);
    assert_eq!(world.run_system_once(gates).unwrap(), (true, false));
    world.resource_mut::<EditorAuthoringSession>().saving = true;
    assert_eq!(world.run_system_once(gates).unwrap(), (true, true));
}

#[test]
fn blocked_navigation_consumes_motion_without_replaying_it_afterwards() {
    for reason in 0..4 {
        let mut app = fixture(EditorView::Top);
        let before = snapshot(&app);
        {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            match reason {
                0 => editor.open = false,
                1 => editor.new_scene_dialog_open = true,
                2 => editor.scene_transition_in_progress = true,
                _ => {
                    editor.pending_scene_transition =
                        Some(feathrise_scene_content::SceneId("MAP-waiting".to_owned()))
                }
            }
        }
        drag(&mut app, MouseButton::Right, Vec2::new(12.0, 8.0));
        assert_eq!(snapshot(&app), before);
        {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.open = true;
            editor.new_scene_dialog_open = false;
            editor.scene_transition_in_progress = false;
            editor.pending_scene_transition = None;
        }
        app.update(); // 仍持续按右键；被挡住的旧Motion不能补做一次旋转或切换投影。
        assert_eq!(snapshot(&app), before);
    }
}

#[test]
fn native_text_focus_or_host_overlay_interrupts_viewport_until_a_new_press() {
    use bevy::{input_focus::{FocusCause, InputFocus}, text::EditableText};
    use feathrise_editor_core::EditorHostOverlay;
    use crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard;

    for overlay in [false, true] {
        let mut app = fixture(EditorView::Top);
        app.init_resource::<InputFocus>().init_resource::<EditorHostOverlay>()
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard.after(control_editor_viewport));
        let field = app.world_mut().spawn(EditableText::default()).id();
        let before = snapshot(&app);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Right);
        app.update();
        assert!(app.world().resource::<ViewportNavigationState>().drag_target().is_some());
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
        if overlay {
            app.world_mut().resource_mut::<EditorHostOverlay>().active = true;
        } else {
            app.world_mut().resource_mut::<InputFocus>().set(field, FocusCause::Navigated);
        }
        wheel(&mut app, 1.0);
        app.world_mut().write_message(MouseMotion { delta: Vec2::splat(18.0) });
        app.update();
        assert_eq!(snapshot(&app), before);
        assert!(app.world().resource::<ViewportNavigationState>().drag_target().is_none());
        app.world_mut().resource_mut::<InputFocus>().clear();
        app.world_mut().resource_mut::<EditorHostOverlay>().active = false;
        app.world_mut().write_message(MouseMotion { delta: Vec2::splat(12.0) });
        app.update();
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Right);
        wheel(&mut app, 1.0);
        app.update();
        assert_eq!(snapshot(&app), before, "焦点归还和松手帧均不得重启原手势");
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
        app.update();
        drag(&mut app, MouseButton::Right, Vec2::splat(18.0));
        assert_ne!(snapshot(&app), before);
    }
}

#[test]
fn wheel_moves_only_hovered_timeline_then_viewport_then_outer_panel() {
    use crate::{components::SceneEditorRightPanelScroll, ui::systems::scroll_editor_side_panels};
    use feathrise_editor_ui::animation_timeline::{TimelineDockInputPlugin, TimelineViewInput, TimelineViewInputSet, TimelineViewRoot};

    let mut app = fixture(EditorView::Top);
    app.add_plugins((MinimalPlugins, TimelineDockInputPlugin))
        .init_resource::<ButtonInput<KeyCode>>()
        .configure_sets(Update, TimelineViewInputSet::Input.before(control_editor_viewport))
        .add_systems(Update, scroll_editor_side_panels.after(control_editor_viewport));
    let cursor = || RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) };
    let node = || ComputedNode {
        size: Vec2::new(400., 80.), content_size: Vec2::new(400., 900.), inverse_scale_factor: 1., ..default()
    };
    let root = app.world_mut().spawn(TimelineViewRoot).id();
    let mut timeline = TimelineViewInput::default();
    timeline.available = true;
    timeline.can_start = true;
    timeline.rows = 80;
    let list = app.world_mut().spawn((timeline, ChildOf(root), InheritedVisibility::VISIBLE, cursor(), node())).id();
    let panel = app.world_mut().spawn((SceneEditorRightPanelScroll, node(), cursor(), ScrollPosition::default())).id();
    let canvas = app.world_mut().query_filtered::<Entity, With<ViewportCanvas>>().single(app.world()).unwrap();
    let before = snapshot(&app);
    wheel(&mut app, -1.);
    app.update();
    assert!(app.world().get::<TimelineViewInput>(list).unwrap().wheel_owned);
    assert_eq!(snapshot(&app), before);
    assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().y, 0.);
    app.world_mut().get_mut::<RelativeCursorPosition>(list).unwrap().cursor_over = false;
    wheel(&mut app, -1.);
    app.update();
    let zoomed = snapshot(&app);
    assert!(zoomed.extent > before.extent);
    assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().y, 0.);
    app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().cursor_over = false;
    wheel(&mut app, -1.);
    app.update();
    assert_eq!(snapshot(&app), zoomed);
    assert!(app.world().get::<ScrollPosition>(panel).unwrap().y > 0.);
}
