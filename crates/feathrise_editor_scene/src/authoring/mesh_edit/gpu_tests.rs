//! 使用正式PBR网格、元素Gizmo和中文视口工具栏验收点边面编辑，不启动原生窗口或读写作者场景。

use feathrise_editor_mesh_session::test_support::SelectElements;
use feathrise_editor_ui::InteractionButton;
use super::{mesh_geometry::{native_edit_mesh, record_parts}, resources::MeshEditState, selection::MeshSelection, types::*};
use crate::{
    components::{SceneEditorRoot, SceneEditorViewport},
    resources::{SceneEditorState, SceneEditorViewportState},
    viewport::{
        components::{DocumentCanvas, ViewportCamera, ViewportCanvas, ViewportHost},
        modes::{MeshEditToolbarRoot, ViewportMode, ViewportModeState, install_snapshot_controls},
        placement_move::scene_move_camera,
    },
};
use bevy::{
    camera::visibility::RenderLayers,
    prelude::*,
    render::{
        gpu_readback::{Readback, ReadbackComplete},
        render_resource::{TextureFormat, TextureUsages},
    },
    window::ExitCondition,
    winit::WinitPlugin,
};
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget, ScenePlacementRecord};

const WIDTH: u32 = 1_280; // BGRA行宽保持256字节对齐，回读无额外行填充。
const HEIGHT: u32 = 720;

fn frames(app: &mut App, count: usize) {
    for _ in 0..count {
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}

fn snapshot(app: &mut App, target: Handle<Image>, name: &str) -> Vec<u8> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.world_mut().spawn(Readback::texture(target)).observe(
        move |event: On<ReadbackComplete>, mut commands: Commands| {
            let _ = sender.send(event.data.clone());
            commands.entity(event.entity).try_despawn();
        },
    );
    let started = std::time::Instant::now();
    let mut bytes = loop {
        app.update();
        if let Ok(bytes) = receiver.try_recv() {
            break bytes;
        }
        assert!(started.elapsed().as_secs() < 15, "点边面GPU快照回读超时");
        std::thread::sleep(std::time::Duration::from_millis(16));
    };
    assert_eq!(bytes.len(), (WIDTH * HEIGHT * 4) as usize);
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/mesh-edit-validation");
    std::fs::create_dir_all(&directory).unwrap();
    image::RgbaImage::from_raw(WIDTH, HEIGHT, bytes.clone())
        .unwrap()
        .save(directory.join(name))
        .unwrap();
    bytes
}

fn assert_toolbar(app: &mut App, kind: MeshElementKind) {
    let world = app.world_mut();
    let root = world
        .query_filtered::<Entity, With<MeshEditToolbarRoot>>()
        .single(world)
        .unwrap();
    let root_rect = Rect::from_center_size(
        world.get::<UiGlobalTransform>(root).unwrap().translation,
        world.get::<ComputedNode>(root).unwrap().size(),
    );
    assert!(root_rect.min.x >= 0.0 && root_rect.max.x <= WIDTH as f32);
    assert!(root_rect.min.y >= 0.0 && root_rect.max.y <= HEIGHT as f32);
    let mut labels = Vec::new();
    let mut selection_caption = false;
    for button in world.get::<Children>(root).unwrap().iter()
        .flat_map(|row| world.get::<Children>(row).unwrap().iter())
    {
        let node = world.get::<ComputedNode>(button).unwrap();
        if node.size().min_element() <= 0.0 {
            continue;
        }
        let rect = Rect::from_center_size(
            world.get::<UiGlobalTransform>(button).unwrap().translation,
            node.size(),
        );
        assert!(rect.min.x >= root_rect.min.x - 1.0 && rect.max.x <= root_rect.max.x + 1.0);
        assert!(rect.min.y >= root_rect.min.y - 1.0 && rect.max.y <= root_rect.max.y + 1.0);
        if world.get::<InteractionButton>(button).is_none() {
            // 正式只读计数与按钮并列；需要检查其字形和真实回显，不能假设它也有按钮子树。
            let text = world.get::<Text>(button).unwrap();
            assert_eq!(text.as_str(), format!("已选 1 {}", kind.label()));
            assert!(
                !world
                    .get::<bevy::text::TextLayoutInfo>(button)
                    .unwrap()
                    .glyphs
                    .is_empty()
            );
            selection_caption = true;
            continue;
        }
        let text_entity = world
            .get::<Children>(button)
            .unwrap()
            .iter()
            .find(|child| world.get::<Text>(*child).is_some())
            .unwrap();
        let text = world.get::<Text>(text_entity).unwrap();
        let layout = world
            .get::<bevy::text::TextLayoutInfo>(text_entity)
            .unwrap();
        assert!(
            !layout.glyphs.is_empty(),
            "正式中文工具栏必须加载并绘制字形"
        );
        assert!(layout.size.x * layout.scale_factor <= node.size().x + 1.1);
        if text.as_str() == "返回对象 Tab" {
            assert_ne!(world.get::<BackgroundColor>(button).unwrap().0, crate::ui::theme::SELECT_BG);
        } else if text.as_str()
            == format!(
                "{} {}",
                kind.label(),
                match kind {
                    MeshElementKind::Vertex => 1,
                    MeshElementKind::Edge => 2,
                    MeshElementKind::Face => 3,
                }
            )
        {
            assert_eq!(world.get::<BorderColor>(button).unwrap().bottom, crate::ui::theme::TAB_ACTIVE_BORDER);
            assert_eq!(
                world.get::<BackgroundColor>(button).unwrap().0,
                crate::ui::theme::SELECT_BG,
                "真实工具栏必须回显当前点边面状态"
            );
        }
        labels.push(text.as_str().to_owned());
    }
    assert!(selection_caption, "正式工具栏必须回显实际元素选择计数");
    let mut expected = vec!["返回对象 Tab", "点 1", "边 2", "面 3", "全选 A", "框选 B", "精确建模"];
    if kind == MeshElementKind::Face { expected.push("挤出 E"); }
    expected.extend(["UV 与材质", "更多"]);
    assert_eq!(labels, expected);
}

fn orange_pixels_near(bytes: &[u8], point: Vec2, radius: i32) -> usize {
    pixels_near(bytes, point, radius, |p| p[0] > 150 && p[1] > 55 && p[1] < 220 && p[2] < 110)
}

fn pixels_near(bytes: &[u8], point: Vec2, radius: i32, matches: impl Fn(&[u8]) -> bool) -> usize {
    let mut count = 0;
    for y in (point.y as i32 - radius).max(0)..=(point.y as i32 + radius).min(HEIGHT as i32 - 1) {
        for x in (point.x as i32 - radius).max(0)..=(point.x as i32 + radius).min(WIDTH as i32 - 1)
        {
            let offset = ((y as u32 * WIDTH + x as u32) * 4) as usize;
            let pixel = &bytes[offset..offset + 3];
            if matches(pixel) {
                count += 1;
            }
        }
    }
    count
}

#[test]
#[ignore = "需要真实GPU；点边面中文工具栏、变形PBR网格和正式选择覆盖离屏验收"]
fn mesh_element_vertex_edge_face_gpu_snapshots() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets").into(),
                watch_for_changes_override: Some(false),
                ..default()
            })
            .disable::<WinitPlugin>()
            .disable::<bevy::log::LogPlugin>(),
    )
    .add_plugins(feathrise_editor_viewport::ViewportPlugin)
    .add_plugins(feathrise_editor_ui::EditorThemePlugin)
    .insert_resource(ClearColor(Color::srgb(0.075, 0.09, 0.11)))
    .insert_resource(SceneEditorState {
        open: true,
        ..default()
    })
    .init_resource::<ViewportModeState>()
    .init_resource::<MeshEditState>();
    super::render::install(&mut app);
    crate::viewport::tool_preview::install(&mut app);
    install_snapshot_controls(&mut app);
    crate::ui::theme::install(&mut app);
    app.finish();
    app.cleanup();

    let target = app.world_mut().resource_mut::<Assets<Image>>().add({
        let mut image =
            Image::new_target_texture(WIDTH, HEIGHT, TextureFormat::Bgra8UnormSrgb, None);
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        image
    });
    let camera = app
        .world_mut()
        .spawn((
            Camera3d::default(),
            crate::components::SceneEditorCamera,
            ViewportCamera(ViewportHost::Scene),
            bevy::camera::RenderTarget::from(target.clone()),
            RenderLayers::from_layers(&[0, crate::viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER]),
            AmbientLight {
                brightness: 180.0,
                ..default()
            },
            Msaa::Sample4,
        ))
        .id();
    let map = SceneId::parse("MAP-mesh-edit-gpu").unwrap();
    let viewport = SceneEditorViewportState {
        _image: target.clone(),
        camera,
        center: Vec3::new(0.0, 1.2, 0.0),
        scene_center: Vec3::Y,
        scene_half_extents: Vec3::new(3.0, 3.0, 3.0),
        extent: 8.0,
        yaw: 0.65,
        pitch: 0.42,
        framed_scene_id: Some(map.clone()),
        render_size: UVec2::new(WIDTH, HEIGHT),
    };
    // 与正式MoveCamera共享pose，覆盖和PBR绝不能分别使用一组看似接近的测试矩阵。
    let (projection, transform) = crate::viewport::editor_camera_pose(false, &viewport);
    app.world_mut()
        .entity_mut(camera)
        .insert((projection, transform));
    app.insert_resource(viewport);
    app.world_mut().spawn((
        SceneEditorRoot,
        SceneEditorViewport,
        DocumentCanvas,
        ViewportCanvas(ViewportHost::Scene),
        bevy::ui::RelativeCursorPosition::default(),
        feathrise_editor_ui::UiInteraction::None,
        bevy::ui::UiTargetCamera(camera),
        Node {
            width: px(WIDTH as f32),
            height: px(HEIGHT as f32),
            ..default()
        },
    ));

    let mut asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID
        .into_editable()
        .unwrap();
    let ScenePlacementAssetTarget::EditableCuboid {
        ref mut vertices_half_mm,
        ..
    } = asset_target
    else {
        unreachable!()
    };
    vertices_half_mm[7][1] += 1_600; // 把一个共享角点上移0.8m，三角形法线必须真实反映非平面顶面。
    assert!(asset_target.validate().is_ok());
    let record: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
        "id":"mesh-edit-gpu", "asset_path":"", "asset_target":asset_target,
        "translation":[0,1,0], "yaw_degrees":0, "scale":[1,1,1],
    }))
    .unwrap();
    // 和实际编辑一样，在建立会话时冻结有效几何。投影只读工作网格，不能从摆放记录临时重算。
    let (parts, editing) = record_parts(&record).unwrap();
    let work = std::sync::Arc::new(native_edit_mesh(&parts, None, Mat4::from_translation(Vec3::Y), editing).unwrap());
    let vertices = &work.vertices;
    let edge = work.edges().iter().position(|&pair| matches!(pair, [6, 7] | [7, 6])).unwrap();
    let face = work.faces().iter().position(|face| [4, 5, 6, 7].iter().all(|i| face.indices().contains(i))).unwrap();
    let mesh = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(feathrise_scene_facade::editable_cuboid_mesh(
            asset_target.editable_vertices_half_mm().unwrap(),
        ));
    let material = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::srgb(0.55, 0.61, 0.69),
            perceptual_roughness: 0.7,
            ..default()
        });
    app.world_mut().spawn((
        Mesh3d(mesh),
        MeshMaterial3d(material),
        Transform::from_xyz(0.0, 1.0, 0.0),
    ));
    let ground = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Plane3d::default().mesh().size(20.0, 20.0));
    let ground_material = app
        .world_mut()
        .resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial {
            base_color: Color::srgb(0.18, 0.21, 0.25),
            perceptual_roughness: 1.0,
            ..default()
        });
    app.world_mut().spawn((
        Mesh3d(ground),
        MeshMaterial3d(ground_material),
        Transform::from_xyz(0.0, -0.005, 0.0),
    ));
    app.world_mut().spawn((
        DirectionalLight {
            illuminance: 8_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 5.0).looking_at(Vec3::Y, Vec3::Y),
    ));
    app.world_mut().resource_mut::<MeshEditState>().world_mesh = Some(work.clone());
    app.world_mut().resource_mut::<MeshEditState>().target = Some(EditTarget::Scene(SceneTarget {
        scene_id: map,
        index: 0,
        author_revision: 0,
        structure_revision: 0,
        record,
        binding: SceneBinding::Builtin(None), source: None,
    }));
    // 离屏夹具没有独立编辑器的资源绑定；控件展开后使用同一份 SDK 内嵌中文字体。
    app.update();
    let world = app.world_mut();
    let font = world.resource_mut::<Assets<Font>>().add(Font::from_bytes(
        feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec(),
    ));
    for mut text in world.query::<&mut TextFont>().iter_mut(world) {
        text.font = font.clone().into();
    }
    frames(&mut app, 45);
    let mut snapshots = Vec::new();
    for (kind, element, name, point) in [
        (
            MeshElementKind::Vertex,
            7,
            "mesh-edit-vertex.png",
            vertices[7],
        ),
        (
            MeshElementKind::Edge,
            edge,
            "mesh-edit-edge.png",
            (vertices[6] + vertices[7]) * 0.5,
        ),
        (
            MeshElementKind::Face,
            face,
            "mesh-edit-face.png",
            (vertices[4] + vertices[5] + vertices[7]) / 3.0,
        ),
    ] {
        {
            let mut state = app.world_mut().resource_mut::<MeshEditState>();
            state.kind = kind;
            state.selected = MeshSelection::single(element);
            state.selection_origin(&work).unwrap();
            state.hover = None;
        }
        frames(&mut app, 5);
        assert_toolbar(&mut app, kind);
        let pixel = {
            let editor = app.world().resource::<SceneEditorState>();
            let viewport = app.world().resource::<SceneEditorViewportState>();
            let camera = scene_move_camera(editor, viewport, 1.0).unwrap();
            (camera.project(point).unwrap() + Vec2::splat(0.5))
                * Vec2::new(WIDTH as f32, HEIGHT as f32)
        };
        let bytes = snapshot(&mut app, target.clone(), name);
        if kind == MeshElementKind::Face {
            assert_eq!(orange_pixels_near(&bytes, pixel, 6), 0, "面中心不绘制选择标记");
            let boundary = {
                let editor = app.world().resource::<SceneEditorState>();
                let viewport = app.world().resource::<SceneEditorViewportState>();
                let camera = scene_move_camera(editor, viewport, 1.0).unwrap();
                (camera.project((vertices[6] + vertices[7]) * 0.5).unwrap() + Vec2::splat(0.5))
                    * Vec2::new(WIDTH as f32, HEIGHT as f32)
            };
            assert!(
                orange_pixels_near(&bytes, boundary, 8) > 5,
                "面选择必须显示橙色真实边界"
            );
        } else {
            let sample_radius = if kind == MeshElementKind::Vertex { 2 } else { 12 };
            assert!(
                orange_pixels_near(&bytes, pixel, sample_radius) > 5,
                "{}选择必须在真实几何投影处显示，点标记的中心必须实心",
                kind.label()
            );
        }
        snapshots.push(bytes);
    }
    for pair in snapshots.windows(2) {
        let changed = pair[0]
            .chunks_exact(4)
            .zip(pair[1].chunks_exact(4))
            .enumerate()
            .filter(|(index, (a, b))| *index >= (WIDTH * 100) as usize && a[..3] != b[..3])
            .count();
        assert!(
            changed > 60,
            "点边面切换必须实际改变三维覆盖，不能只更换中文按钮填色"
        );
    }
    // 公共三轴使用对象模式的颜色和实心几何，选中一个点时手柄锚在实际点。
    use crate::viewport::placement_move::{MoveAxis, MoveHandle};
    for (tool, kind, element, handle, name) in [
        (ViewportMode::Transform, MeshElementKind::Vertex, 7, MoveHandle::Axis(MoveAxis::X), "mesh-edit-tool-move.png"),
        (ViewportMode::Scale, MeshElementKind::Face, face, MoveHandle::AxisScale(MoveAxis::X), "mesh-edit-tool-scale.png"),
    ] {
        let point = {
            let mut state = app.world_mut().resource_mut::<MeshEditState>();
            state.kind = kind;
            state.selected = MeshSelection::single(element);
            state.tool = tool;
            state.handle_hover = Some(handle);
            state.selection_origin(&work).unwrap()
        };
        frames(&mut app, 5);
        let camera = scene_move_camera(
            app.world().resource::<SceneEditorState>(),
            app.world().resource::<SceneEditorViewportState>(),
            1.0,
        ).unwrap();
        let sample = if tool == ViewportMode::Transform {
            let arrow = feathrise_editor_animation_model::gizmo::move_arrows(*camera, point)[0].take().unwrap();
            arrow.world[0].lerp(arrow.world[1], 0.65)
        } else {
            let scale = feathrise_editor_animation_model::gizmo::scale::ScaleGizmo::new(
                *camera, point, Mat3::IDENTITY, feathrise_editor_animation_model::gizmo::scale::ScaleMode::Full,
            ).unwrap();
            let mut sample = None;
            scale.shapes(|target, shape| {
                use feathrise_editor_animation_model::gizmo::scale::{ScaleShape, ScaleTarget};
                if target == ScaleTarget::Axis(MoveAxis::X) && let ScaleShape::Quad(corners) = shape {
                    sample = Some(corners[0].lerp(corners[2], 0.5));
                }
            });
            sample.unwrap()
        };
        let pixel = (camera.project(sample).unwrap() + Vec2::splat(0.5)) * Vec2::new(WIDTH as f32, HEIGHT as f32);
        let bytes = snapshot(&mut app, target.clone(), name);
        assert!(pixels_near(&bytes, pixel, 9, |p| p[0] > 140 && p[0].saturating_sub(p[1]) > 75) > 5,
            "{tool:?} 必须在真实选区中心绘制公共 X 轴");
    }
    assert!(
        !app.world().resource::<SceneEditorState>().dirty,
        "离屏验收不生成任何作者事务"
    );
}
