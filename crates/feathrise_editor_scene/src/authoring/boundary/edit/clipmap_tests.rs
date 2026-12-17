//! 边界真实输入门、缺页拖动和单墙撤销回归；不安装渲染或访问场景文件。
use crate::resources::SceneCursorHit;
use super::*;
use crate::viewport::modes::ViewportModeState;
use crate::authoring::boundary::placement::{BoundarySketch, BoundaryView, cancel_sketch};
use crate::{resources::SceneEditorViewportState, types::EditorTool};
use crate::resources::SceneEditorNumericScrubMouseGuard;
use feathrise_scene_content::{SceneBoundariesAsset, SceneBoundaryPath, SceneBoundaryRole, SceneTerrainKind};
use std::sync::Arc;

fn app(clipmap: bool) -> App {
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    if clipmap {
        draft.manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
    }
    let mut doc =
        SceneBoundariesAsset::rectangular_default(&draft.scene_id, [0.; 2], [10.; 2], -70., 190.)
            .unwrap();
    doc.paths[0].role = SceneBoundaryRole::Internal;
    doc.paths[0].bottom_y = -70.;
    doc.paths[0].top_y = 190.; // 独立世界高度故意不同于地表，验证落点不会改写墙高。
    doc.paths[0].closed = false;
    doc.paths[0].points = vec![[2., 2.], [8., 2.]];
    let mut other = doc.paths[0].clone();
    other.id = "other-wall".into();
    doc.paths.push(other);
    let map = draft.scene_id.clone();
    let id = doc.paths[0].id.clone();
    draft.boundaries = Some(doc);
    let mut app = App::new();
    let camera = app.world_mut().spawn_empty().id();
    app.init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<BoundaryEditState>()
        .init_resource::<VegetationGroundCursor>()
        .init_resource::<DynamicClipmapGroundSurface>()
        .init_resource::<ViewportModeState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .insert_resource(EditorAuthoringSession {
            draft: Some(draft),
            selected_boundary_path: Some((map.clone(), id)),
            ..default()
        })
        .insert_resource(SceneCursorHit { cursor_world: Some(Vec3::new(4., 400., 3.)), ..Default::default() })
        .insert_resource(SceneEditorState {
            open: true,
            tool: EditorTool::Boundary,
            selected_scene_id: Some(map),
            ..default()
        })
        .insert_resource(SceneEditorViewportState {
            _image: default(),
            camera,
            center: Vec3::ZERO,
            scene_center: Vec3::ZERO,
            scene_half_extents: Vec3::splat(5.),
            extent: 10.,
            yaw: 0.,
            pitch: 0.,
            framed_scene_id: None,
            render_size: UVec2::splat(1000),
        })
        .add_systems(Update, edit_boundary_from_viewport);
    app.world_mut().resource_mut::<ViewportModeState>().mode = crate::viewport::modes::ViewportMode::Edit;
    app.world_mut().spawn((
        SceneEditorViewport,
        RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::ZERO),
        },
    ));
    app
}

fn path(app: &App) -> SceneBoundaryPath {
    app.world()
        .resource::<EditorAuthoringSession>()
        .draft
        .as_ref()
        .unwrap()
        .boundaries
        .as_ref()
        .unwrap()
        .paths[0]
        .clone()
}

fn begin(app: &mut App, role: SceneBoundaryRole) {
    let mut wall = path(app);
    wall.role = role;
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().boundaries = None;
    let sketch = BoundarySketch::new(&session, wall, false);
    app.world_mut().resource_mut::<BoundaryEditState>().sketch = Some(sketch);
    app.add_systems(Update, cancel_sketch.before(edit_boundary_from_viewport));
}

fn click(app: &mut App, at: Vec3) {
    app.world_mut().resource_mut::<SceneCursorHit>().cursor_world = Some(at);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    app.update();
    let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    mouse.release(MouseButton::Left);
    mouse.clear();
}

fn first(app: &App) -> Option<[f32; 2]> {
    app.world().resource::<BoundaryEditState>().sketch.as_ref()?.path.points.first().copied()
}

fn assert_unwritten(app: &App) {
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    assert!(draft.boundaries.is_none() && !draft.boundary_catalog_registration_required);
    assert!(session.undo.is_empty());
}

#[test]
fn boundary_keeps_all_bends_until_finish() {
    use bevy::ecs::system::RunSystemOnce;

    let mut app = app(false);
    begin(&mut app, SceneBoundaryRole::Internal);
    click(&mut app, Vec3::new(7., 10., 8.));
    assert_eq!(first(&app), Some([7., 8.]));
    click(&mut app, Vec3::new(7., 25., 8.)); // 同一 XZ 不能创建零长度段。
    click(&mut app, Vec3::new(7., 25., 2.));
    click(&mut app, Vec3::new(1., 25., 2.));
    assert_unwritten(&app);
    app.world_mut().run_system_once(
        |mut view: BoundaryView, mut edit: ResMut<BoundaryEditState>,
         mut session: ResMut<EditorAuthoringSession>, mut editor: ResMut<SceneEditorState>| {
            view.finish(&mut edit, &mut session, &mut editor);
        },
    ).unwrap();
    assert!(first(&app).is_none());
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let doc = draft.boundaries.as_ref().unwrap();
    assert!(draft.boundary_catalog_registration_required);
    assert_eq!(doc.paths[0].points, [[7., 8.], [7., 2.], [1., 2.]]);
    assert_eq!((doc.paths[0].bottom_y, doc.paths[0].top_y), (9.5, 13.));
    doc.validate(&draft.scene_id, draft.manifest.world_bounds().unwrap()).unwrap();
    assert_eq!(session.undo.len(), 1);
}

#[test]
fn boundary_escape_after_the_first_point_creates_no_record() {
    let mut app = app(false);
    begin(&mut app, SceneBoundaryRole::Internal);
    click(&mut app, Vec3::new(2., 3., 4.));
    assert!(first(&app).is_some());
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    app.update();
    assert!(app.world().resource::<BoundaryEditState>().sketch.is_none());
    assert_unwritten(&app);
}

#[test]
fn clipmap_boundary_waits_for_authoritative_click() {
    let mut app = app(true);
    begin(&mut app, SceneBoundaryRole::Internal);
    click(&mut app, Vec3::new(4., 400., 3.)); // 当前只有粗显示光标，不充当落点。
    assert!(first(&app).is_none());
    assert_unwritten(&app);
}

#[test]
fn boundary_overlay_and_save_do_not_leak_placement_input() {
    let mut app = app(false);
    begin(&mut app, SceneBoundaryRole::Internal);
    app.world_mut().resource_mut::<ViewportModeState>().pointer_over_controls = true;
    click(&mut app, Vec3::new(1., 2., 3.));
    assert!(first(&app).is_none());
    app.world_mut().resource_mut::<ViewportModeState>().pointer_over_controls = false;
    app.world_mut().resource_mut::<SceneEditorState>().save_requested = true;
    click(&mut app, Vec3::new(1., 2., 3.));
    assert!(first(&app).is_none());
    assert_unwritten(&app);
}
