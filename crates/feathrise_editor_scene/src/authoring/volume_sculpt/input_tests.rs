//! 体积笔触的地形局部焦点与首次落点锁高。
use super::*;

#[test]
fn volume_brush_converts_physics_focus_once_for_the_active_terrain() {
    use crate::authoring::test_support::test_clipmap_draft;
    use crate::viewport::vegetation_ground::test_support::seeded_click;
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_scene::{
        DynamicClipmapGroundSurface, TerrainVolumeStreamControl, runtime_test_support,
    };
    use std::{cell::Cell, sync::Arc};

    // 旧单地形使用 seeded_click 已完成的点击，地表和高度修订须与它一致。
    let revision = 11;
    let mut draft = test_clipmap_draft(Arc::new(vec![0; 121]), revision);
    let scene = draft.scene_id.clone();
    let mut snapshot = runtime_test_support::clipmap_height_query_fixture(scene.clone(), revision);
    snapshot.revision = [1; 3];
    let mut surface = DynamicClipmapGroundSurface::default();
    surface.snapshot = Some(snapshot);
    let terrain = &mut Arc::make_mut(draft.manifest.terrains.as_mut().unwrap())[0];
    terrain.transform.translation = [17., -11., 29.];
    terrain.transform.yaw_degrees = 50.;
    terrain.transform.pitch_degrees = 20.;
    terrain.transform.roll_degrees = 10.;
    terrain.transform.scale = [2., 0.5, 3.];
    let pose = terrain.transform.as_transform();
    let id = terrain.id.clone();
    super::super::test_terrain_canvas(&mut draft, 0);

    // 只截取真实按下形成的段，区分未派发与已派发的空焦点，不启动后台雕刻。
    thread_local! {
        static FOCUS: Cell<Option<Option<Vec3>>> = const { Cell::new(None) };
    }
    let mut tools = feathrise_editor_volume_sculpt::VOLUME_SCULPT_TOOLS;
    tools.start_segment = |state, input, _| {
        assert!(state.stroke.as_ref().unwrap().tail.is_some());
        assert!(FOCUS.replace(Some(input.physics)).is_none());
        Ok(())
    };
    let mut world = World::new();
    world.insert_resource(tools);
    world.insert_resource(surface);
    world.init_resource::<Time<Real>>();
    world.init_resource::<ButtonInput<KeyCode>>();
    world.init_resource::<WaterFileHandoff>();
    world.init_resource::<ViewportModeState>();
    world.resource_mut::<ViewportModeState>().mode = ViewportMode::Edit;
    world.init_resource::<VegetationGroundCursor>();
    let local = Vec3::new(3., 5., 7.);
    let focus = pose.transform_point(local);
    for (active, player, expected) in [
        (true, Some(focus), Some(local)),
        (true, None, None),
        (false, Some(focus), Some(focus)),
    ] {
        let mut session = EditorAuthoringSession::default();
        session.terrain_revision = revision;
        let mut canvas = draft.clone();
        let mut editor = SceneEditorState::default();
        editor.open = true;
        editor.tool = EditorTool::VolumeDig;
        let mut hit = SceneCursorHit::default();
        if active {
            editor.terrain_canvas_target = Some(id.clone());
            hit.brush_terrain_id = Some(id.clone());
            hit.brush_cursor_world = Some(pose.transform_point(Vec3::new(4., 0., 6.)));
        } else {
            canvas.manifest.terrains = None;
            canvas.terrain_documents.active = None;
            let target = GroundCursorTarget::VolumeSculpt(editor.tool);
            world.insert_resource(seeded_click(scene.clone(), target, session.revision, 2));
        }
        session.draft = Some(canvas);
        let mut state = VolumeAuthoringState::default();
        state.index.ready = true;
        let mut mouse = ButtonInput::<MouseButton>::default();
        mouse.press(MouseButton::Left);
        world.insert_resource(mouse);
        world.insert_resource(editor);
        world.insert_resource(hit);
        world.insert_resource(state);
        world.insert_resource(session);
        world.insert_resource(TerrainVolumeStreamControl {
            physics_focus: player,
            focus_override: Some(Vec3::X),
            focus_anchor: Some(Vec3::Z),
            ..default()
        });
        world.run_system_once(brush).unwrap();
        let stream = world.resource::<TerrainVolumeStreamControl>();
        assert_eq!(stream.physics_focus, player);
        assert_eq!(stream.focus_override, Some(Vec3::X));
        assert_eq!(stream.focus_anchor, Some(Vec3::Z));
        let actual = FOCUS.take().expect("按下后必须派发笔触");
        match expected {
            Some(point) => assert!(actual.unwrap().abs_diff_eq(point, 1e-4)),
            None => assert_eq!(actual, None),
        }
    }
}

#[test]
fn flatten_anchor_survives_pending_segments_and_new_strokes_resample_height() {
    let mut stroke = Stroke {
        spatial: None,
        shape: feathrise_terrain::volume::VolumeBrushShape::Box,
        half_height: 1.,
        lock_height: false,
        flatten_height: None,
        field: None,
        tool: EditorTool::VolumeFlatten,
        revision: 0,
        before: None,
        index: 0,
        released: false,
        last: None,
        tail: None,
        first_click_done: false,
        seed: None,
        new_region: false,
        history_slot: None,
        started: 0.,
    };
    let mut first = Vec3::new(1., 17.37, 2.);
    lock_flatten_height(&mut stroke, &mut first);
    for y in [4., -12., 28.] {
        let mut later = Vec3::new(8., y, 9.);
        lock_flatten_height(&mut stroke, &mut later);
        assert_eq!(later, Vec3::new(8., 17.37, 9.));
        assert_eq!(stroke.flatten_height, Some(17.37));
    }
    stroke.flatten_height = None; // 新按压建立新Stroke，不能沿用上一笔高度。
    let mut next = Vec3::new(8., 4.5, 9.);
    lock_flatten_height(&mut stroke, &mut next);
    assert_eq!(stroke.flatten_height, Some(4.5));
    stroke.tool = EditorTool::VolumeDig;
    let mut dig = Vec3::new(8., -3., 9.);
    lock_flatten_height(&mut stroke, &mut dig);
    assert_eq!(dig.y, -3., "挖掘必须仍能向内深入");
    stroke.lock_height = true;
    stroke.flatten_height = None;
    lock_flatten_height(&mut stroke, &mut dig);
    let mut later = Vec3::new(12., -8., 15.);
    lock_flatten_height(&mut stroke, &mut later);
    assert_eq!(
        later,
        Vec3::new(12., -3., 15.),
        "固定高度开挖不跟随新洞底下沉"
    );
}
