//! 非模态浮层只按实际布局留孔；通过正式投影核对同一游戏表面的其余区域保持可见。

use super::*;
use feathrise_editor_scene_model::viewport::{DocumentCanvas, ViewportCanvas, ViewportHost};
use feathrise_editor_embedded_preview::{install_play, viewport_projection::ViewportHostProjection};

#[test]
fn host_floating_panels_only_reserve_visible_intersections_with_the_child() {
    use crate::workbench::WorkbenchFloatingPanel;

    let mut app = App::new();
    app.insert_resource(SceneEditorState { open: true, ..default() });
    install(&mut app);
    install_play(&mut app);
    app.world_mut().spawn((DocumentCanvas, ViewportCanvas(ViewportHost::Scene), Node::default(),
        ComputedNode { size: Vec2::new(800., 600.), ..default() },
        UiGlobalTransform::from_xy(500., 350.), InheritedVisibility::VISIBLE));
    for (display, center) in [(Display::Flex, 850.), (Display::None, 450.)] {
        app.world_mut().spawn((WorkbenchFloatingPanel, Node { display, ..default() },
            ComputedNode { size: Vec2::new(400., 260.), ..default() },
            UiGlobalTransform::from_xy(center, 530.), InheritedVisibility::VISIBLE));
    }
    app.update();
    let projection = app.world().resource::<ViewportHostProjection>();
    assert!(!projection.obscured && projection.error.is_none());
    assert_eq!(projection.layout, Some((Vec2::new(800., 600.), Vec2::new(500., 350.))));
    assert_eq!(projection.excluded_rects, vec![Rect::new(650., 400., 900., 650.)]);
}

#[test]
fn tooltip_only_reserves_its_own_pixels_without_hiding_the_child_surface() {
    let mut app = App::new();
    app.insert_resource(SceneEditorState { open: true, ..default() });
    install(&mut app);
    install_play(&mut app);
    app.world_mut().spawn((DocumentCanvas, ViewportCanvas(ViewportHost::Scene), Node::default(),
        ComputedNode { size: Vec2::new(800., 600.), ..default() },
        UiGlobalTransform::from_xy(500., 350.), InheritedVisibility::VISIBLE));
    let tooltip = app.world_mut().spawn((feathrise_editor_scene_model::workbench::TooltipPopup,
        Node { display: Display::None, ..default() },
        ComputedNode { size: Vec2::new(280., 80.), ..default() },
        UiGlobalTransform::from_xy(300., 120.), InheritedVisibility::VISIBLE)).id();
    app.update();
    let layout = app.world().resource::<ViewportHostProjection>().layout;
    for shown in [true, false, true] {
        app.world_mut().get_mut::<Node>(tooltip).unwrap().display = if shown { Display::Flex } else { Display::None };
        // 单帧拾取门属于原输入流程，不能成为切换到父编辑器World的视觉开关。
        app.world_mut().resource_mut::<SceneEditorState>().suppress_world_pick_this_frame = true;
        app.update();
        let projection = app.world().resource::<ViewportHostProjection>();
        assert!(!projection.obscured && projection.error.is_none(), "提示显隐不应隐藏整个游戏child");
        assert_eq!(projection.layout, layout, "不缩小中央视口或改变相机投影");
        assert_eq!(projection.excluded_rects, if shown { vec![Rect::new(160., 80., 440., 160.)] } else { vec![] });
        assert!(!projection.excluded_rects.iter().any(|rect| rect.contains(Vec2::new(500., 400.))),
            "提示外的天空和场景仍来自原游戏画面");
        assert!(app.world().resource::<SceneEditorState>().suppress_world_pick_this_frame,
            "视觉投影不得解除原输入门");
    }
}

#[test]
fn embedded_render_controls_keep_xyz_transparent_and_restore_other_panel_backgrounds() {
    use crate::viewport::snapping::{SnapAction, SnapButton};
    use crate::components::SceneEditorOrientationAxisRoot;
    use feathrise_editor_scene_model::{water::SceneEditorSelectedWaterBadge, embedded::EmbeddedSnapshotState};
    let mut app = App::new();
    app.init_resource::<EmbeddedSnapshotState>();
    feathrise_editor_embedded_preview::install_play(&mut app);
    let grid = app.world_mut().spawn(SnapButton(SnapAction::Grid)).id();
    let axis = app.world_mut().spawn(SceneEditorOrientationAxisRoot).id();
    let original = Color::srgba(0.1, 0.2, 0.3, 0.4);
    let badge = app.world_mut().spawn((SceneEditorSelectedWaterBadge, BackgroundColor(original))).id();
    app.world_mut()
        .resource_mut::<EmbeddedSnapshotState>()
        .enabled = true;
    app.update();
    assert!(
        app.world()
            .get::<bevy::ui::InteractionDisabled>(grid)
            .is_none()
    );
    assert!(app.world().get::<BackgroundColor>(axis).is_none());
    // 轴不应被接管。关闭预览不能恢复旧底色并覆盖作者后续修改。
    app.world_mut().entity_mut(axis).insert(BackgroundColor(original));
    assert_eq!(app.world().get::<BackgroundColor>(badge).unwrap().0, crate::ui::theme::PANEL_BG_STRONG);
    app.world_mut()
        .resource_mut::<EmbeddedSnapshotState>()
        .enabled = false;
    app.update();
    assert_eq!(app.world().get::<BackgroundColor>(axis).unwrap().0, original);
    assert_eq!(app.world().get::<BackgroundColor>(badge).unwrap().0, original);
}
