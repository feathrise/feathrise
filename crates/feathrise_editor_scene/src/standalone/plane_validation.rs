//! 独占工程的平面创建与建模验收；原工具执行细分、撤销重做，原保存链负责落盘与重开。

use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::{MeshEditAction, MeshEditState, MeshElementKind, MeshSurfaceAction, UvCheck}},
    components::SceneEditorActionButton, resources::SceneEditorViewportState, types::EditorAction,
};
use bevy::{prelude::*, render::view::screenshot::{Screenshot, ScreenshotCaptured}, tasks::{IoTaskPool, Task, futures::check_ready}};
use feathrise_scene_content::{EditableMeshGeometry, ScenePlacementAssetTarget, ScenePlacementRecord};

#[cfg(feature = "validation")]
#[path = "plane_validation/modeling.rs"]
mod modeling;

#[cfg(feature = "validation")]
#[path = "plane_validation/precision.rs"]
mod precision;

pub(super) fn enabled() -> bool { matches!(std::env::var("FEATHRISE_PLANE_VALIDATION").as_deref(), Ok("1" | "surface")) }

pub(super) fn target() -> ScenePlacementAssetTarget {
    ScenePlacementAssetTarget::EditableMesh {
        geometry: EditableMeshGeometry::from_plane_size_mm([6000; 2]).expect("固定平面规格合法"),
        color_srgb: [180, 120, 60], roughness_milli: 700, collision: true,
    }
}

/// 原场景重开后从平面四个象限向下探测。短射线不会碰到下方地形。
pub(super) fn collision(world: &mut World, record: &ScenePlacementRecord) -> Option<serde_json::Value> {
    use avian3d::prelude::{SpatialQuery, SpatialQueryFilter};
    use bevy::ecs::system::RunSystemOnce;
    let center = Vec3::from_array(record.translation);
    let distances = world.run_system_once(move |physics: SpatialQuery, ground: feathrise_grounding::GroundSurfaceFilter| {
        [[-1.5, -1.5], [-1.5, 1.5], [1.5, -1.5], [1.5, 1.5]].map(|[x, z]| {
            physics.cast_ray_predicate(center + Vec3::new(x, 0.125, z), Dir3::NEG_Y, 0.25, true,
                &SpatialQueryFilter::default(), &|entity| ground.is_active(entity)).map(|hit| hit.distance)
        })
    }).ok()?;
    distances.iter().all(|d| d.is_some_and(|v| (v - 0.125).abs() < 0.001))
        .then(|| serde_json::json!({"id":record.id,"distances":distances}))
}

#[derive(Resource)]
struct PlaneFixture {
    before: ScenePlacementRecord, after: Option<ScenePlacementRecord>, phase: u8,
    pulse: Option<Entity>, ticks: u8, started: std::time::Instant,
    surface_attempt: u8, surface_proof: Option<serde_json::Value>,
    converted: Option<ScenePlacementRecord>,
    #[cfg(feature = "validation")]
    brush: Option<(bevy::math::DVec2, u8)>,
    #[cfg(feature = "validation")]
    uv_click: Option<(Entity, bool)>,
    #[cfg(feature = "validation")]
    uv_step: Option<(u8, u64, usize, usize, usize, usize)>,
    modeling: Option<serde_json::Value>,
    #[cfg(feature = "validation")]
    precision_before: Option<crate::authoring::mesh_edit::ValidationMesh>,
    paint_revision: u64,
    uv_revision: u64,
}
#[derive(Resource)]
struct Capture(Task<Result<(), String>>);
#[derive(Resource)]
struct SurfaceCapture(Task<Result<(bool, serde_json::Value), String>>);

pub(super) fn begin(world: &mut World, before: ScenePlacementRecord) {
    let mut view = world.resource_mut::<SceneEditorViewportState>();
    view.center = Vec3::from_array(before.translation);
    view.extent = 10.0; view.pitch = 0.7; view.yaw = 0.7;
    world.insert_resource(PlaneFixture {
        before, after: None, phase: 0, pulse: None, ticks: 0, started: std::time::Instant::now(),
        surface_attempt: 0, surface_proof: None, converted: None,
        #[cfg(feature = "validation")]
        brush: None,
        #[cfg(feature = "validation")]
        uv_click: None,
        #[cfg(feature = "validation")]
        uv_step: None,
        modeling: None,
        #[cfg(feature = "validation")]
        precision_before: None,
        paint_revision: 0, uv_revision: 0,
    });
}

fn action(world: &mut World, action: MeshEditAction) { world.resource_mut::<MeshEditState>().request = Some(action); }

fn enter(world: &mut World, record: &ScenePlacementRecord) {
    // 首次进入原生图元可能要等待草稿投影。重复发 Tab 会取消刚启动的进入请求。
    if world.resource::<MeshEditState>().pending_scene_entry().is_some() { return; }
    let revision = world.resource::<EditorAuthoringSession>().placement_structure_revision;
    let mut browser = world.resource_mut::<crate::ui::gltf_browser::EditorGltfBrowserState>();
    if browser.placement_record_index(&record.id, revision).is_some() {
        browser.select_primitive_placement_from_viewport(record.id.clone());
        action(world, MeshEditAction::Toggle);
    }
}

fn proof(world: &World, state: &PlaneFixture, record: &ScenePlacementRecord) -> serde_json::Value {
    serde_json::json!({"complete":true,"vertices":9,"faces":4,"triangles":8,
        "undo_exact":true,"redo_exact":true,"saved_record":record,
        "object_surface":state.surface_proof,"surface_edit":state.converted.is_some(),
        "rgb_input":state.converted.is_some().then_some("plane-rgb.png"),
        "uv_editor":state.converted.is_some().then_some("plane-uv-editor.png"),
        "mesh_tools":state.converted.is_some().then_some(["plane-mesh-check.png", "plane-modifier.png"]),
        "modeling":state.modeling,
        "placements_path":world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements_path(),
        "screenshot":"plane-created-subdivided.png","edit_screenshot":"plane-subdivided-edit.png","os_input_verified":false})
}

/// 首笔细分已转换为原生图元。UV 撤销与重做还须核对真正采用的草稿版本。
fn surface_edit(world: &mut World, state: &mut PlaneFixture, record: ScenePlacementRecord) -> Result<Option<serde_json::Value>, String> {
    use MeshSurfaceAction as Op;
    let edit = world.resource::<MeshEditState>();
    if state.started.elapsed().as_secs() > 90 {
        #[cfg(feature = "validation")]
        let projection = world.get_resource::<crate::ui::scene_source_glb::SceneProjection>()
            .map(|p| p.validation_status(world)).unwrap_or_default();
        #[cfg(not(feature = "validation"))]
        let projection = String::new();
        #[cfg(feature = "validation")]
        let projection = format!("{projection}，UV {:?}，展开 {}，数值焦点 {:?}，拖动 {:?}",
            edit.validation_uv(), edit.uv_expanded(), world.resource::<feathrise_editor_ui::ActiveNumericInput>().entity,
            world.resource::<feathrise_editor_ui::ActiveNumericInputScrub>().entity);
        return Err(format!("平面 UV 验收超时，阶段 {}，就绪 {}，面板 {}，选中 {}，记录 {:?}，投影 {projection}，{}",
            state.phase, edit.input_ready(), edit.surface_open(), edit.selected_count(), record.asset_target,
            world.resource::<crate::resources::SceneEditorState>().status));
    }
    if matches!(state.phase, 0..=15 | 33..=38) && state.after.as_ref() != Some(&record) {
        return Err("检查 UV 或取色提前修改了网格".into());
    }
    let ready = edit.input_ready() && edit.surface_open();
    let surface = |world: &mut World, op| action(world, MeshEditAction::Surface(op));
    match state.phase {
        11 | 20 | 70 if !edit.active() => enter(world, &record),
        #[cfg(feature = "validation")]
        70..=83 => modeling_tools(world, state, &record)?,
        #[cfg(feature = "validation")]
        94..=109 => precision::advance(world, state, &record)?,
        #[cfg(feature = "validation")]
        84..=93 | 110..=119 => modeling::advance(world, state, &record)?,
        11 | 20 if edit.input_ready() && !edit.surface_active() => surface(world, Op::Toggle),
        11 | 20 if ready => {
            if edit.mesh_counts() != Some([9, 12, 4]) { return Err("表面面板的建模边界不匹配".into()); }
            if edit.selected_count() != 4 { action(world, MeshEditAction::SelectAll); }
            state.phase += 1;
        }
        12 if ready && edit.selected_count() == 4 => { surface(world, Op::Check(UvCheck::Toggle)); state.phase = 13; }
        13 if ready && edit.checking_uv() => { surface(world, Op::Check(UvCheck::Toggle)); state.phase = 14; }
        14 if ready && !edit.checking_uv() => { surface(world, Op::Color(2)); state.phase = 15; }
        15 if ready && edit.surface_color() == [182, 66, 56] => { surface(world, Op::Palette); state.phase = 33; }
        #[cfg(feature = "validation")]
        33..=37 => {
            use crate::ui::file_manager_validation::{pointer_click, visible};
            use crate::viewport::modes::SurfaceColorChannel;
            if !edit.surface_active() || edit.selected_count() != 4 {
                return Err(format!("场景 RGB 输入阶段 {} 丢失面板或选面，模式 {:?}，选中 {}，{}",
                    state.phase, edit.kind, edit.selected_count(), world.resource::<crate::resources::SceneEditorState>().status));
            }
            let color = edit.surface_color();
            // 展开调色板后的布局与数值输入启用分属不同系统，待字段实际可编辑再按下。
            let field = visible(world, |c: &SurfaceColorChannel| c.0 == 1)
                .filter(|&entity| world.get::<feathrise_editor_ui::NumericInputDisabled>(entity).is_none());
            let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
            match state.phase {
                33 => {
                    // 调色板展开时滚动条会移动字段。按下后固定物理坐标，避免把点击变成数值拖动。
                    let cursor = state.brush.map(|(position, _)| position)
                        .or_else(|| hovered_center(world, window, field?));
                    if let Some(cursor) = cursor
                        && pointer_click(world, &mut state.brush, window, cursor, MouseButton::Left) {
                        state.phase = 34;
                    }
                }
                34 if crate::standalone::validation_fixture::type_numeric(world, field, "72")? => state.phase = 35,
                35 if color == [182, 72, 56] => { capture(world, "plane-rgb.png")?; state.phase = 36; }
                36 => {
                    let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(None); };
                    let Some(result) = check_ready(&mut capture.0) else { return Ok(None); };
                    result?;
                    world.remove_resource::<Capture>();
                    state.phase = 37;
                }
                37 => mesh_click(world, state, window, Some(MeshEditAction::Surface(Op::Palette)))?,
                _ => {}
            }
        }
        38 if ready && !edit.surface_selected(Op::Palette) => {
            state.uv_revision = world.resource::<EditorAuthoringSession>().revision;
            surface(world, Op::Unwrap); state.phase = 16;
        }
        16 if ready && !record.asset_target.is_builtin_mesh() && world.resource::<EditorAuthoringSession>().revision == state.uv_revision + 1 => {
            let mut expected = state.after.clone().unwrap();
            expected.asset_path = record.asset_path.clone();
            expected.asset_target = record.asset_target.clone();
            if expected != record || edit.mesh_counts() != Some([9, 12, 4]) { return Err("首次展开更改了对象属性或拓扑".into()); }
            state.converted = Some(record);
            state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Undo), feathrise_editor_ui::EditorButtonClick::triggered())).id());
            state.phase = 17;
        }
        17 if state.after.as_ref() == Some(&record) && ready && !edit.releasing_mouse()
            && world.resource::<EditorAuthoringSession>().revision == state.uv_revision + 2
            && !world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() => {
            state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Redo), feathrise_editor_ui::EditorButtonClick::triggered())).id());
            state.phase = 18;
        }
        18 if state.converted.as_ref() == Some(&record) && ready && world.resource::<EditorAuthoringSession>().revision == state.uv_revision + 3 => state.phase = 20,
        #[cfg(feature = "validation")]
        21 if ready && edit.selected_count() == 4 => { state.phase = 40; state.ticks = 0; }
        #[cfg(feature = "validation")]
        40.. if ready => uv_editor(world, state)?,
        32 if ready && edit.selected_count() == 4 => { surface(world, Op::Color(2)); state.phase = 22; }
        22 if ready && edit.surface_color() == [182, 66, 56] => { surface(world, Op::NewMaterial); state.phase = 23; }
        23 if ready && state.converted.as_ref() != Some(&record) => {
            if edit.selected_count() != 4 { return Err("新建材质后丢失了原四边面选区".into()); }
            state.ticks = 0;
            state.phase = 24;
        }
        24 | 29 if ready => {
            state.ticks += 1;
            if state.ticks < 12 { return Ok(None); }
            capture(world, if state.phase == 24 { "plane-uv-material.png" } else { "plane-texture.png" })?;
            state.phase += 1;
        }
        25 | 30 => {
            let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(None); };
            let Some(result) = check_ready(&mut capture.0) else { return Ok(None); };
            result?;
            world.remove_resource::<Capture>();
            if state.phase == 25 {
                surface(world, Op::Paint(crate::authoring::mesh_edit::PaintAction::Toggle));
                state.phase = 26;
            } else {
                action(world, MeshEditAction::Toggle);
                state.phase = if state.modeling.is_some() { 110 } else { 31 };
            }
        }
        26 if edit.paint_open() => { surface(world, Op::Color(5)); state.phase = 27; }
        #[cfg(feature = "validation")]
        27 if state.brush.is_some() || (edit.paint_open() && !edit.releasing_mouse()
            && edit.surface_color() == [68, 125, 199]) => {
            // 点击面内部，保留其余红色作为落盘纹理的对照。按下、松开均走窗口输入。
            if state.brush.is_none() { state.paint_revision = world.resource::<EditorAuthoringSession>().revision; }
            let point = Vec3::from_array(record.translation) + Vec3::new(-1.8, 0., 0.9);
            let (window, cursor) = super::scene_tree::viewport_point(world, point)?;
            if crate::ui::file_manager_validation::pointer_click(world, &mut state.brush, window, cursor, MouseButton::Left) {
                state.phase = 28;
            }
        }
        28 if ready && edit.paint_open() && world.resource::<EditorAuthoringSession>().revision != state.paint_revision => {
            state.ticks = 0;
            state.phase = 29;
        }
        31 if !edit.active() => return Ok(Some(proof(world, state, &record))),
        _ => {}
    }
    Ok(None)
}

/// 四个共面四边面原为一座岛。框选中央十字的四条边，验证标记、清除与重标，再按缝展开。
#[cfg(feature = "validation")]
fn uv_editor(world: &mut World, state: &mut PlaneFixture) -> Result<(), String> {
    use crate::authoring::mesh_edit::{MeshUvPreview, UvAction as U, UvMode};
    use crate::ui::file_manager_validation::{pointer_click, pointer_drag};
    let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    let edit = world.resource::<MeshEditState>();
    let Some((mode, islands, edges, seams)) = edit.validation_uv() else { return Ok(()); };
    let faces = edit.selected_count();
    let revision = world.resource::<EditorAuthoringSession>().revision;
    let changed = revision != state.paint_revision;
    let progress = (state.phase, revision, islands, faces, edges, seams);
    if state.uv_step != Some(progress) {
        state.uv_step = Some(progress);
        eprintln!("UV 窗口验收 · 阶段/修订/岛/面/边/有向缝 {progress:?} · {mode:?} · {}",
            world.resource::<crate::resources::SceneEditorState>().status);
    }
    if matches!(state.phase, 43 | 45 | 47 | 56) && state.ticks == 0 {
        // 松开画布后先核对当次完成的画面，再把指针移到另一控件，避免串用上一次按下。
        capture(world, match state.phase {
            43 => "plane-uv-selection.png",
            45 => "plane-uv-marked.png",
            47 => "plane-uv-cleared.png",
            _ => "plane-uv-moved.png",
        })?;
        state.ticks = 1;
        return Ok(());
    }
    if matches!(state.phase, 43 | 45 | 47 | 56) && state.ticks == 1 {
        let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(()); };
        let Some(result) = check_ready(&mut capture.0) else { return Ok(()); };
        result?;
        world.remove_resource::<Capture>();
        state.ticks = 2;
        return Ok(());
    }
    let uv = |command| MeshEditAction::Surface(MeshSurfaceAction::Uv(command));
    let command = match state.phase {
        40 if islands == 1 => uv(U::Expand),
        41 if edit.uv_expanded() => uv(U::Mode(UvMode::Edge)),
        42 | 44 | 46 | 49 | 55 => {
            if !match state.phase {
                42 => mode == UvMode::Edge,
                44 => changed && seams == 8 && islands == 4,
                46 => changed && seams == 0 && islands == 1,
                49 => mode == UvMode::Island,
                _ => mode == UvMode::Move,
            } { return Ok(()); }
            let Some((node, transform, _, _)) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform,
                &InheritedVisibility, &ImageNode), (With<MeshUvPreview>, With<crate::viewport::components::ViewportHost>)>().iter(world)
                .find(|(n, _, visible, image)| visible.get() && n.size().min_element() > 0. && image.image != Handle::default())
                else { return Ok(()); };
            let center = transform.translation.as_dvec2();
            let size = node.size().as_dvec2();
            let at = |x, y| center + size * bevy::math::DVec2::new(x, y);
            let done = match state.phase {
                49 => pointer_click(world, &mut state.brush, window, at(-0.23, -0.19), MouseButton::Left),
                // 第二次框边和移动整岛都在一帧内完成，另外两次仍覆盖逐帧拖动。
                44 | 55 => {
                    let (from, to) = if state.phase == 44 { (at(-0.03, -0.26), at(0.03, 0.26)) }
                        else { (center, at(0.08, 0.05)) };
                    crate::ui::asset_preview::rigging_validation::drag_window_in_one_batch(world, window, from, to);
                    true
                }
                _ => pointer_drag(world, window, at(-0.03, -0.26), at(0.03, 0.26), &mut state.ticks),
            };
            // 拖动松开后后台任务可能先于下一次采样完成，仍比较按下之前的版本。
            if done { state.phase += 1; state.ticks = 0; }
            return Ok(());
        }
        43 | 45 | 47 if edges == 4 => uv(U::Mark(state.phase != 45)),
        48 if changed && islands == 4 && seams == 8 => uv(U::Mode(UvMode::Island)),
        50 if faces == 1 => {
            state.ticks += 1;
            if state.ticks >= 8 { capture(world, "plane-uv-editor.png")?; state.phase += 1; }
            return Ok(());
        }
        51 => {
            let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(()); };
            let Some(result) = check_ready(&mut capture.0) else { return Ok(()); };
            result?;
            world.remove_resource::<Capture>();
            state.phase += 1;
            return Ok(());
        }
        52 => MeshEditAction::SelectAll,
        53 if faces == 4 => uv(U::UnwrapSeams),
        54 if changed && islands == 4 && seams == 8 => uv(U::Mode(UvMode::Move)),
        56 if changed && faces == 4 => uv(U::Pack),
        57 if changed && islands == 4 && seams == 8 => uv(U::Expand),
        58 if !edit.uv_expanded() && faces == 4 => { state.phase = 32; return Ok(()); }
        _ => return Ok(()),
    };
    mesh_click(world, state, window, Some(command))
}

/// 先验证四边形平面的开放边界和并排边，再用修改器求值，撤销一笔必须恢复原作者配方。
#[cfg(feature = "validation")]
fn modeling_tools(world: &mut World, state: &mut PlaneFixture, record: &ScenePlacementRecord) -> Result<(), String> {
    use crate::authoring::mesh_edit::{MeshIssue, ModifierAction};
    let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    let edit = world.resource::<MeshEditState>();
    if state.phase == 83 {
        if state.after.as_ref() == Some(record) && edit.input_ready() && edit.modifiers().is_none()
            && edit.mesh_counts() == Some([9, 12, 4]) {
            state.phase = if std::env::var("FEATHRISE_MESH_MODELING_VALIDATION").as_deref() == Ok("1") { 84 } else { 11 };
        }
        return Ok(());
    }
    if !edit.input_ready() || edit.releasing_mouse() { return Ok(()); }
    if state.phase < 79 && state.after.as_ref() != Some(record) { return Err("拓扑检查或选择修改了作者配方".into()); }
    let command = match state.phase {
        70 | 75 => None,
        71 => Some(MeshEditAction::Inspect),
        72 if edit.inspecting() => {
            if edit.issue_count(MeshIssue::Boundary) != 8 || MeshIssue::ALL.into_iter()
                .any(|issue| issue != MeshIssue::Boundary && edit.issue_count(issue) != 0) {
                return Err("四边形平面应只检出八条开放边".into());
            }
            Some(MeshEditAction::SelectIssue(MeshIssue::Boundary))
        }
        73 if edit.kind == MeshElementKind::Edge && edit.selected_count() == 8 => {
            capture(world, "plane-mesh-check.png")?;
            state.phase += 1;
            return Ok(());
        }
        74 | 81 => {
            let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(()); };
            let Some(result) = check_ready(&mut capture.0) else { return Ok(()); };
            result?;
            world.remove_resource::<Capture>();
            state.phase += 1;
            return Ok(());
        }
        76 => Some(MeshEditAction::SelectLoop { ring: true }),
        77 if edit.selected_count() == 12 => None,
        78 => Some(MeshEditAction::Modifier(ModifierAction::Subdivision(1))),
        79 if !record.asset_target.is_builtin_mesh() && edit.modifiers().is_some_and(|m| m.subdivisions == 1 && !m.show_base) => {
            if edit.mesh_counts() != Some([25, 40, 16]) { return Err(format!("一级平面细分结果异常 {:?}", edit.mesh_counts())); }
            Some(MeshEditAction::SelectAll)
        }
        80 if edit.kind == MeshElementKind::Edge && edit.selected_count() == 40 => {
            // 选中全部求值边，截图同时证明显示的是编辑四边面边界，内部三角线不进入选区。
            capture(world, "plane-modifier.png")?;
            state.phase += 1;
            return Ok(());
        }
        82 => {
            state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Undo), feathrise_editor_ui::EditorButtonClick::triggered())).id());
            state.phase += 1;
            return Ok(());
        }
        _ => return Ok(()),
    };
    mesh_click(world, state, window, command)
}
#[cfg(feature = "validation")]
fn hovered_center(world: &mut World, window: Entity, target: Entity) -> Option<bevy::math::DVec2> {
    if world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() { return None; }
    let position = world.get::<UiGlobalTransform>(target)?.translation.as_dvec2();
    if world.get::<feathrise_editor_ui::UiInteraction>(target) != Some(&feathrise_editor_ui::UiInteraction::Hovered) {
        crate::ui::file_manager_validation::move_cursor(world, window, position);
        return None;
    }
    Some(position)
}


#[cfg(feature = "validation")]
fn mesh_click(world: &mut World, state: &mut PlaneFixture, window: Entity, command: Option<MeshEditAction>) -> Result<(), String> {
    use crate::ui::file_manager_validation::click;
    let revision = world.resource::<EditorAuthoringSession>().revision;
    let Some(target) = crate::viewport::modes::validation_mesh_button(world, command) else { return Ok(()); };
    if state.uv_click.is_none() && hovered_center(world, window, target).is_none() { return Ok(()); }
    if click(world, &mut state.uv_click, window, Some(target)) {
        state.phase += 1;
        state.paint_revision = revision;
        state.ticks = 0;
    }
    Ok(())
}

/// 实际主窗口完成渲染后异步写图，不能用作者几何或内部状态代替画面证据。
fn capture(world: &mut World, filename: &'static str) -> Result<(), String> {
    let directory = std::path::PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("平面截图目录未隔离")?);
    world.spawn(Screenshot::primary_window()).observe(move |captured: On<ScreenshotCaptured>, mut commands: Commands| {
        let image = captured.image.clone(); let directory = directory.clone();
        commands.insert_resource(Capture(IoTaskPool::get().spawn(async move {
            image.try_into_dynamic().map_err(|e| e.to_string())?.save(directory.join(filename)).map_err(|e| e.to_string())
        })));
    });
    Ok(())
}

/// ECS就绪不能证明异步材质管线已出图；从实际作者目标回读四个面内部的颜色。
fn capture_surface(world: &mut World, record: &ScenePlacementRecord, attempt: u8) -> Result<(), String> {
    let view = world.resource::<SceneEditorViewportState>();
    let image = view._image.clone();
    let size = view.render_size;
    let camera = world.get::<Camera>(view.camera).ok_or("平面作者相机失效")?;
    let pose = world.get::<GlobalTransform>(view.camera).ok_or("平面作者相机没有姿态")?;
    let logical_size = camera.logical_viewport_size().ok_or("平面作者相机没有视口")?;
    let center = Vec3::from_array(record.translation);
    let probes = [[-1.5, -1.5], [-1.5, 1.5], [1.5, -1.5], [1.5, 1.5]].map(|[x, z]| {
        camera.world_to_viewport(pose, center + Vec3::new(x, 0.0, z))
            .map(|point| point * size.as_vec2() / logical_size).map_err(|error| error.to_string())
    }).into_iter().collect::<Result<Vec<_>, _>>()?;
    let directory = std::path::PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("平面截图目录未隔离")?);
    world.spawn(Screenshot::image(image)).observe(move |captured: On<ScreenshotCaptured>, mut commands: Commands| {
        let image = captured.image.clone(); let probes = probes.clone(); let directory = directory.clone();
        commands.insert_resource(SurfaceCapture(IoTaskPool::get().spawn(async move {
            let image = image.try_into_dynamic().map_err(|e| e.to_string())?.to_rgb8();
            let counts = probes.iter().map(|point| {
                (-4..=4).flat_map(|dy| (-4..=4).map(move |dx| (point.x.round() as i32 + dx, point.y.round() as i32 + dy)))
                    .filter(|&(x, y)| x >= 0 && y >= 0 && x < image.width() as i32 && y < image.height() as i32)
                    .filter(|&(x, y)| {
                        let [r, g, b] = image.get_pixel(x as u32, y as u32).0.map(u16::from);
                        r > 90 && g > 40 && b > 15 && r * 100 > g * 115 && g * 100 > b * 115
                    }).count()
            }).collect::<Vec<_>>();
            let accepted = counts.iter().filter(|&&count| count >= 20).count() >= 3;
            let filename = if accepted { "plane-surface-visible.png".into() } else { format!("plane-surface-attempt-{attempt}.png") };
            image.save(directory.join(&filename)).map_err(|e| e.to_string())?;
            Ok((accepted, serde_json::json!({"visible":accepted,"brown_pixels":counts,"size":size.to_array(),"screenshot":filename})))
        })));
    });
    Ok(())
}

pub(super) fn advance(world: &mut World) -> Option<Result<serde_json::Value, String>> {
    let result = world.resource_scope(|world, mut state: Mut<PlaneFixture>| -> Result<Option<serde_json::Value>, String> {
        if let Some(entity) = state.pulse.take() { let _ = world.despawn(entity); }
        let session = world.resource::<EditorAuthoringSession>();
        let current = session.draft.as_ref().and_then(|draft| draft.placements.placements.iter().find(|r| r.id == state.before.id))
            .cloned().ok_or("平面验收对象已经失效")?;
        // 细分画面已通过并完成截图后，表面阶段同时覆盖内置配方和转换后的原生图元。
        if state.surface_proof.is_some() && state.phase != 10 { return surface_edit(world, &mut state, current); }
        let edit = world.resource::<MeshEditState>();
        if state.started.elapsed().as_secs() > 90 {
            return Err(format!("平面验收超时：phase={}，edit={}，moving={}，selected={}，mesh={:?}，guard={}，{}",
                state.phase, edit.active(), edit.moving(), edit.selected_count(), edit.mesh_counts(),
                world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked(),
                world.resource::<crate::resources::SceneEditorState>().status));
        }
        match state.phase {
            0 if edit.input_ready() => {
                if edit.mesh_counts() != Some([4, 4, 1]) || !current.asset_target.is_builtin_mesh() {
                    return Err("首次选面前应保留参数平面和一个四边面".into());
                }
                state.phase = 1;
            }
            0 if !edit.active() => enter(world, &current),
            1 if edit.active() => { action(world, MeshEditAction::Kind(MeshElementKind::Face)); state.phase = 2; }
            2 => { action(world, MeshEditAction::SelectAll); state.phase = 3; }
            3 if edit.selected_count() == 1 => { action(world, MeshEditAction::Subdivide); state.phase = 4; }
            4 => {
                let Some((_, mesh, true)) = edit.subdivision_preview_for_validation() else { return Ok(None); };
                if mesh.counts() != [9, 12, 4] || mesh.triangles() != 8 {
                    return Err(format!("平面细分候选异常，点边面 {:?}，三角形 {}", mesh.counts(), mesh.triangles()));
                }
                action(world, MeshEditAction::Confirm); state.phase = 5;
            }
            5 if edit.input_ready() && edit.mesh_counts() == Some([9, 12, 4]) && !current.asset_target.is_builtin_mesh() => {
                state.after = Some(current);
                state.ticks = 0;
                state.phase = 50;
            }
            50 if edit.active() && !edit.moving() => {
                // 保留建模态的真实面边，使截图能直接看到一切产生的2×2四边面。
                state.ticks += 1;
                if state.ticks < 12 { return Ok(None); }
                capture(world, "plane-subdivided-edit.png")?;
                state.phase = 51;
            }
            51 => {
                let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(None); };
                let Some(result) = check_ready(&mut capture.0) else { return Ok(None); };
                result?;
                world.remove_resource::<Capture>();
                state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Undo), feathrise_editor_ui::EditorButtonClick::triggered())).id());
                state.phase = 6;
            }
            6 if current == state.before => { state.phase = 60; }
            60 if edit.input_ready() && edit.mesh_counts() == Some([4,4,1]) && !edit.releasing_mouse()
                && !world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() => {
                state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Redo), feathrise_editor_ui::EditorButtonClick::triggered())).id());
                state.phase = 7;
            }
            7 if state.after.as_ref() == Some(&current) && edit.input_ready() && edit.mesh_counts() == Some([9,12,4]) => {
                if edit.active() { action(world, MeshEditAction::Toggle); }
                state.ticks = 0;
                state.phase = 8;
            }
            8 if !edit.owns_mouse()
                && !world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() => {
                // 重新展示原创建面板，截图同时记录平面入口和已细分的真实对象。
                world.resource_mut::<crate::ui::sidebars::SceneEditorSidebarState>().right = crate::ui::sidebars::EditorRightSidebarTab::Tools;
                state.ticks += 1;
                if state.ticks < 12 { return Ok(None); }
                state.surface_attempt += 1;
                capture_surface(world, &current, state.surface_attempt)?;
                state.phase = 9;
            }
            9 => {
                if let Some(mut pending) = world.get_resource_mut::<SurfaceCapture>() && let Some(result) = check_ready(&mut pending.0) {
                    let (accepted, proof) = result?;
                    world.remove_resource::<SurfaceCapture>();
                    if !accepted {
                        if state.surface_attempt >= 16 { return Err(format!("重做后正式平面仍未出图：{proof}")); }
                        state.ticks = 0;
                        state.phase = 8;
                    } else {
                        state.surface_proof = Some(proof);
                        capture(world, "plane-created-subdivided.png")?;
                        state.phase = 10;
                    }
                }
            }
            10 => {
                if let Some(mut capture) = world.get_resource_mut::<Capture>() && let Some(result) = check_ready(&mut capture.0) {
                    result?;
                    world.remove_resource::<Capture>();
                    if std::env::var("FEATHRISE_PLANE_VALIDATION").as_deref() != Ok("surface") {
                        return Ok(Some(proof(world, &state, &current)));
                    }
                    state.started = std::time::Instant::now();
                    state.phase = if cfg!(feature = "validation") { 70 } else { 11 };
                }
            }
            _ => {}
        }
        Ok(None)
    });
    match result { Ok(Some(proof)) => Some(Ok(proof)), Ok(None) => None, Err(error) => Some(Err(error)) }
}
