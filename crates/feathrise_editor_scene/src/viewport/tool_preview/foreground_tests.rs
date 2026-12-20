//! 用离屏作者相机回读立方体，验证前景工具及网格圆点的深度行为。

use super::{Foreground, MoveAxis, MoveCamera, TransformPreview, draw_move, install};
use crate::components::SceneEditorCamera;
use crate::viewport::{SCENE_EDITOR_BRUSH_RENDER_LAYER, SceneEditorBrushGizmos, configure_scene_editor_brush_gizmos};
use bevy::{
    camera::{Hdr, RenderTarget, visibility::RenderLayers},
    gizmos::config::GizmoConfigStore,
    prelude::*,
    render::{
        gpu_readback::{Readback, ReadbackComplete},
        pipelined_rendering::PipelinedRenderingPlugin,
        render_resource::{TextureFormat, TextureUsages},
    },
    window::ExitCondition,
    winit::WinitPlugin,
};
use std::{sync::mpsc, time::{Duration, Instant}};

const EDGE: u32 = 256; // BGRA 行宽已按 GPU 回读要求对齐。
const SIZE: Vec2 = Vec2::splat(EDGE as f32);

#[derive(Resource)]
struct MarkerCorner(Vec3);

fn draw_marker_edges(mut gizmos: Gizmos<SceneEditorBrushGizmos>, corner: Option<Res<MarkerCorner>>) {
    let Some(corner) = corner else { return; };
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        gizmos.line(corner.0, corner.0 - axis * 4., Color::srgb(0.88, 0.20, 0.88));
    }
}

impl Foreground {
    /// 按实际提交的三角形采样，允许交互夹具检验特定前景笔画是否出现。
    pub(crate) fn covers_white_at(&self, canvas_size: Vec2, point: Vec2) -> bool {
        let point = point / canvas_size * Vec2::new(2., -2.);
        self.vertices.chunks_exact(3).any(|triangle| {
            if triangle[0][5] <= 0. || triangle[0][2..5].iter().any(|&channel| channel < 0.75) {
                return false;
            }
            let [a, b, c] = [0, 1, 2].map(|index| Vec2::new(triangle[index][0], triangle[index][1]));
            let sides = [(a, b), (b, c), (c, a)].map(|(a, b)| (b - a).perp_dot(point - a));
            sides.iter().all(|&side| side >= 0.) || sides.iter().all(|&side| side <= 0.)
        })
    }
}

fn sampled_colors<const N: usize>(
    app: &mut App,
    target: &Handle<Image>,
    points: [Vec2; N],
    ready: impl Fn([[u8; 3]; N]) -> bool,
) -> [[u8; 3]; N] {
    let (send, receive) = mpsc::channel();
    let readback = app.world_mut().spawn(Readback::texture(target.clone()))
        .observe(move |event: On<ReadbackComplete>| { let _ = send.send(event.data.clone()); })
        .id();
    let started = Instant::now();
    let mut colors = [[0; 3]; N];
    loop {
        app.update();
        for bytes in receive.try_iter() {
            assert_eq!(bytes.len(), (EDGE * EDGE * 4) as usize);
            colors = points.map(|point| {
                let UVec2 { x, y } = (point + SIZE * 0.5).as_uvec2();
                let offset = ((y * EDGE + x) * 4) as usize;
                [bytes[offset + 2], bytes[offset + 1], bytes[offset]]
            });
            if ready(colors) {
                app.world_mut().despawn(readback);
                return colors;
            }
        }
        assert!(started.elapsed() < Duration::from_secs(15), "前景 GPU 回读未取得预期颜色 {colors:?}");
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[test]
#[cfg(feature = "validation")]
fn arrow_sample_counts_only_the_requested_items_complete_axes() {
    let camera = |pose: Transform| MoveCamera::from_projection(&Projection::default(),
        &GlobalTransform::from(pose), SIZE, 1.).unwrap();
    let diagonal = camera(Transform::from_xyz(3., 4., 5.).looking_at(Vec3::ZERO, Vec3::Y));
    let top = camera(Transform::from_xyz(0., 5., 0.).looking_at(Vec3::ZERO, Vec3::Z));
    let handle = TransformPreview::Move {
        spatial: false, origin: [0.; 3], length: 1.0, axes: 0b111, active_axes: 0,
        plane: true, plane_active: false, plane_cross: true, plane_color: [1.; 4],
        color_active: [1.; 4], axis_colors: [[1.; 4]; 3], anchor: None, marker_radius: None,
    };
    let mut frame = Foreground::default();
    frame.move_sample = Some((1, 0));
    draw_move(&mut frame, top, &handle, 1);
    assert!(frame.vertex_count() > 3 * 9, "平面和辅助线足以让前景总量误报三轴");
    assert_eq!(frame.move_sample, Some((1, 0b101)), "俯视时 Y 轴投影退化");
    draw_move(&mut frame, diagonal, &handle, 2);
    assert_eq!(frame.move_sample, Some((1, 0b101)), "另一个工具不能替当前条目补齐 Y 轴");
    frame.clear();
    assert_eq!(frame.move_sample, None);
    frame.move_sample = Some((0, 0));
    draw_move(&mut frame, diagonal, &handle, 0);
    assert_eq!(frame.move_sample, Some((0, 0b111)));
}

#[test]
fn constraint_guide_crosses_both_viewport_edges() {
    let pose = Transform::from_xyz(0., 2., 5.).looking_at(Vec3::ZERO, Vec3::Y);
    let camera = MoveCamera::from_projection(&Projection::default(), &GlobalTransform::from(pose), SIZE, 1.).unwrap();
    let mut frame = Foreground::default();
    // 约束起点偏向一边，短箭头仍应生成贯穿视口两端的 2px 直线。
    frame.canvas(SIZE).guide(camera, Vec3::X, Vec3::X, 0.5, Color::WHITE);
    assert_eq!(frame.vertex_count(), 6);
    assert!(frame.vertices.iter().any(|vertex| vertex[0] < -1.));
    assert!(frame.vertices.iter().any(|vertex| vertex[0] > 1.));
    assert!(frame.vertices.iter().all(|vertex| (vertex[1].abs() * SIZE.y * 0.5 - 1.).abs() < 0.001));
}

#[test]
fn radial_scale_guide_has_gaps_and_opposing_arrowheads() {
    let size = Vec2::new(360., 240.);
    let center = Vec2::new(-70., -80.);
    let direction = Vec2::new(0.6, 0.8);
    let pointer = center + direction * 120.;
    let radius = 12.;
    let mut frame = Foreground::default();
    frame.canvas(size).radial_scale_guide(center, pointer, radius);

    // 斜拖穿过非方形视口，交替采样虚线段和间隔，还要给中心圆留空。
    for (distance, covered) in [(radius + 1., false), (17., true), (22., false), (26., true), (31., false)] {
        assert_eq!(frame.covers_white_at(size, center + direction * distance), covered);
    }
    assert!(!frame.contains_viewport_guide());
    assert!(frame.covers_white_at(size, pointer));

    let across = direction.perp();
    for sign in [-1., 1.] {
        assert!(frame.covers_white_at(size, pointer + direction * (sign * 9.)));
        for side in [-1., 1.] {
            // 两个尖端都应有径向两侧的箭翼。只画一条短横线会漏掉这些采样点。
            let wing = pointer + direction * (sign * 7.) + across * (side * 2.5);
            assert!(frame.covers_white_at(size, wing), "缺少径向 {sign}、侧向 {side} 的箭翼");
        }
    }
}

fn opaque_cube(install_tools: fn(&mut App)) -> (App, Handle<Image>, Entity, MoveCamera, Transform) {
    let mut app = App::new();
    app.add_plugins(DefaultPlugins.build()
        .set(WindowPlugin { primary_window: None, exit_condition: ExitCondition::DontExit, ..default() })
        .disable::<WinitPlugin>()
        .disable::<PipelinedRenderingPlugin>()
        .disable::<bevy::log::LogPlugin>())
        .insert_resource(ClearColor(Color::BLACK))
        .init_gizmo_group::<SceneEditorBrushGizmos>()
        .add_systems(Startup, configure_scene_editor_brush_gizmos)
        .add_systems(Update, draw_marker_edges);
    install_tools(&mut app);
    app.finish();
    app.cleanup();

    let world = app.world_mut();
    let mut image = Image::new_target_texture(EDGE, EDGE, TextureFormat::Bgra8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let target = world.resource_mut::<Assets<Image>>().add(image);
    let projection = Projection::Perspective(PerspectiveProjection {
        fov: std::f32::consts::FRAC_PI_4,
        near: 0.004, // 复现实窗远处小立方体的约 0.001 反向深度。
        ..default()
    });
    let pose = Transform::from_xyz(3., 4., 5.).looking_at(Vec3::ZERO, Vec3::Y);
    let camera = MoveCamera::from_projection(&projection, &GlobalTransform::from(pose), SIZE, 1.).unwrap();
    let view = world.spawn((Camera3d::default(), SceneEditorCamera, Hdr, RenderTarget::from(target.clone()),
        projection, pose, Msaa::Sample4, RenderLayers::from_layers(&[0, SCENE_EDITOR_BRUSH_RENDER_LAYER]))).id();
    let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::new(4., 4., 4.));
    let material = world.resource_mut::<Assets<StandardMaterial>>()
        .add(StandardMaterial { base_color: Color::linear_rgb(0.25, 0.25, 0.25), unlit: true, ..default() });
    world.spawn((Mesh3d(mesh), MeshMaterial3d(material)));

    (app, target, view, camera, pose)
}

#[test]
#[ignore = "需要真实 GPU。通过正式作者工具调度检查动画共用的实心箭头、三个平面和侧视旋转环"]
fn gpu_pose_uses_shared_foreground_handles() {
    use crate::viewport::components::{DocumentCanvas, ViewportCamera, ViewportCanvas, ViewportHost};
    use feathrise_editor_animation_model::{
        gizmo::{MoveArrow, MovePlane, rotation_rings, scale::{ScaleGizmo, ScaleMode}, transform::move_plane_corners},
        media::AssetPreviewState,
        types::{PoseGizmo, PoseGizmoFrame, PoseTool},
    };

    // 只交给视口当前动画姿势的投影。前景选择、手柄发布和遮挡合成都走正式系统。
    let (mut app, target, view, camera, _) = opaque_cube(super::super::install);
    let world = app.world_mut();
    world.entity_mut(view).insert(ViewportCamera(ViewportHost::Asset));
    world.spawn((
        DocumentCanvas, ViewportCanvas(ViewportHost::Asset),
        ComputedNode { size: SIZE, inverse_scale_factor: 1., ..default() },
        bevy::ui::RelativeCursorPosition::default(), feathrise_editor_ui::UiInteraction::None,
    ));
    world.insert_resource(AssetPreviewState { camera: Some(view), render_visible: true, ..default() });
    let origin = Vec3::ZERO;
    let pose = |camera: MoveCamera, mode| PoseGizmo {
        frame: Some(PoseGizmoFrame {
            camera: *camera, origin, basis: Mat3::IDENTITY, mode, cursor: None, active: None, guide: None,
        }),
        submitted: false,
    };
    let colored = |pixel: [u8; 3], axis| {
        (0..3).filter(|&i| i != axis).all(|i| pixel[axis] > pixel[i].saturating_add(12))
    };
    let length = camera.handle_length(origin).unwrap();
    let samples = MovePlane::ALL.map(|plane| {
        let [start, tip, left, right] = MoveArrow::new(*camera, origin, plane.normal(), length).unwrap().screen;
        let base = (left + right) * 0.5;
        let center = camera.project_quad(move_plane_corners(origin, length, plane)).unwrap()
            .into_iter().sum::<Vec2>() * 0.25;
        // 箭头内侧两个采样点避开轴线和箭翼，空心箭头不能通过。
        let head = base.lerp(tip, 0.2);
        let side = (left - right) * 0.2;
        [start.lerp(base, 0.55), head + side, head - side, center]
    });
    let points: [Vec2; 12] = samples.as_flattened().try_into().unwrap();
    let baseline = sampled_colors(&mut app, &target, points, |pixels| {
        pixels.into_iter().all(|[r, g, b]| r > 48 && r.abs_diff(g) <= 4 && r.abs_diff(b) <= 4)
    });
    app.insert_resource(pose(camera, PoseTool::Move));
    sampled_colors(&mut app, &target, points, |pixels| {
        pixels.into_iter().enumerate().all(|(i, pixel)| colored(pixel, MovePlane::ALL[i / 4].normal().index()))
    });
    assert!(app.world().resource::<PoseGizmo>().submitted);
    app.world_mut().remove_resource::<PoseGizmo>();
    sampled_colors(&mut app, &target, points, |pixels| pixels == baseline);

    // 同一工具在近平行和完全侧视下都要保留可操作的绿色 Y 环。
    for tilt in [-0.03, 0., 0.03] {
        let transform = Transform::from_xyz(0., tilt, 6.).looking_at(origin, Vec3::Y);
        let projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical { viewport_height: 6. },
            ..OrthographicProjection::default_3d()
        });
        let camera = MoveCamera::from_projection(&projection, &GlobalTransform::from(transform), SIZE, 1.).unwrap();
        app.world_mut().entity_mut(view).insert((projection, transform));
        let ring = rotation_rings(*camera, origin)[1].take().unwrap();
        let points = [6, 9, 12, 20, 23, 26].map(|i| ring.screen[i]);
        app.insert_resource(pose(camera, PoseTool::Rotate));
        sampled_colors(&mut app, &target, points, |pixels| {
            pixels.into_iter().filter(|&pixel| colored(pixel, 1)).count() >= 4
        });
        app.world_mut().remove_resource::<PoseGizmo>();
        sampled_colors(&mut app, &target, points, |pixels| pixels.into_iter().all(|pixel| !colored(pixel, 1)));
        if tilt == 0. {
            // 组合变换必须在同一帧保留旋转环、移动箭头和外侧缩放方帽。
            let scale = ScaleGizmo::new(*camera, origin, Mat3::IDENTITY, ScaleMode::Combined).unwrap();
            let cap = scale.axes[MoveAxis::X.index()].as_ref().unwrap().screen_tip;
            let length = camera.handle_length(origin).unwrap();
            let [_, _, left, right] = MoveArrow::new(*camera, origin, MoveAxis::Y, length).unwrap().screen;
            let head = left.lerp(right, 0.2) - Vec2::Y * 3.;
            app.insert_resource(pose(camera, PoseTool::Transform));
            sampled_colors(&mut app, &target, [ring.screen[23], head, cap], |[ring, head, cap]| {
                colored(ring, 1) && colored(head, 1) && colored(cap, 0)
            });
        }
    }
}

#[test]
#[ignore = "需要真实 GPU。启动离屏作者相机，回读实体遮挡处的前景像素"]
fn gpu_move_foreground_fills_handles_over_opaque_mesh() {
    let (mut app, target, view, camera, pose) = opaque_cube(install);
    let origin = Vec3::ZERO;
    let length = camera.handle_length(origin).unwrap();
    assert!(length < 2., "箭杆、箭头与平面应完全位于立方体内部");
    let world_point = |point| camera.project(point).unwrap() * SIZE;
    let (shaft_start, tip) = camera.axis_segment(origin, MoveAxis::X, length).unwrap();
    let base = world_point(origin + Vec3::X * length * 0.8);
    let shaft = shaft_start.lerp(base, 0.55);
    // 两侧采样点都避开轴杆中线和锥头轮廓。只画箭翼时无法通过。
    let head = base.lerp(tip, 0.2);
    let side = (tip - base).perp().normalize() * 2.0;
    let plane = camera.plane_quad(origin, length).unwrap().into_iter().sum::<Vec2>() * 0.25;
    let quiet = world_point(-Vec3::X * 0.5);
    let points = [shaft, head + side, head - side, plane, quiet];
    let baseline = sampled_colors(&mut app, &target, points, |colors| {
        colors.into_iter().all(|[r, g, b]| r > 48 && r.abs_diff(g) <= 4 && r.abs_diff(b) <= 4)
    });

    draw_move(&mut app.world_mut().resource_mut::<Foreground>(), camera, &TransformPreview::Move {
        spatial: false, origin: origin.to_array(), length, axes: 1, active_axes: 1,
        plane: true, plane_active: false, plane_cross: false, plane_color: [0., 1., 0., 1.],
        color_active: [1., 0., 0., 0.75], axis_colors: [[0., 0., 1., 1.]; 3],
        anchor: None, marker_radius: None,
    }, 0);
    // 红色代表悬停高亮，半透明平面为绿色。保留部分底色才算实际混合。
    let blended = |pixel: [u8; 3], previous: [u8; 3], main: usize| {
        pixel[main] > previous[main].saturating_add(24)
            && (0..3).filter(|channel| *channel != main)
                .all(|channel| pixel[channel] > 12 && pixel[channel].saturating_add(8) < previous[channel])
    };
    let handles_visible = |colors: [[u8; 3]; 5]| {
        (0..3).all(|index| blended(colors[index], baseline[index], 0))
            && blended(colors[3], baseline[3], 1)
            && colors[4] == baseline[4]
    };
    sampled_colors(&mut app, &target, points, handles_visible);
    // 不改动顶点，只切换宿主。场景相机不能合成资产手柄，切回后同一份画面应再次可见。
    app.world_mut().resource_mut::<Foreground>().set_host(super::ViewportHost::Asset);
    sampled_colors(&mut app, &target, points, |colors| colors == baseline);
    app.world_mut().resource_mut::<Foreground>().set_host(super::ViewportHost::Scene);
    sampled_colors(&mut app, &target, points, handles_visible);
    app.world_mut().resource_mut::<Foreground>().clear();
    sampled_colors(&mut app, &target, points, |colors| colors == baseline);

    let radius = 8.0;
    let [a, b, _, d] = camera.screen_square(origin, radius).unwrap();
    let center = world_point(origin);
    let points = [
        center + Vec2::new(-7.5, 0.5), center + Vec2::splat(0.5), center + Vec2::new(13.5, 0.5),
        center + Vec2::new(18.5, 0.5), center + Vec2::new(60.5, 0.5),
    ];
    let baseline = sampled_colors(&mut app, &target, points, |colors| {
        colors.into_iter().all(|[r, g, b]| r > 48 && r.abs_diff(g) <= 4 && r.abs_diff(b) <= 4)
    });
    {
        let mut foreground = app.world_mut().resource_mut::<Foreground>();
        let pivot = center + Vec2::splat(0.5);
        foreground.canvas(SIZE).radial_scale_guide(pivot, pivot + Vec2::X * 60.0, radius);
        super::draw_scale_center(&mut foreground, camera, &TransformPreview::Scale {
            origin: origin.to_array(), right: (b - a).normalize().to_array(),
            up: (d - a).normalize().to_array(), half_size: (b - a).length() * 0.5,
            color: [1.; 4], cube: false,
        });
    }
    // 圆环、虚线实段和双箭头可见，环心和虚线间隔仍为原底色。
    sampled_colors(&mut app, &target, points, |colors| {
        [0, 2, 4].into_iter().all(|index| colors[index].into_iter().all(|channel| channel > 240))
            && colors[1] == baseline[1] && colors[3] == baseline[3]
    });
    app.world_mut().resource_mut::<Foreground>().clear();
    sampled_colors(&mut app, &target, points, |colors| colors == baseline);

    let hidden = Vec3::X * 0.55;
    let exposed = pose.translation.normalize() * 4.0 - Vec3::X * 0.6;
    let surface = Vec3::splat(2.0);
    app.world_mut().insert_resource(MarkerCorner(surface));
    let depth_bias = app.world().resource::<GizmoConfigStore>().config::<SceneEditorBrushGizmos>().0.depth_bias;
    let hidden_pixel = world_point(hidden);
    let surface_pixel = world_point(surface);
    let points = [hidden_pixel, world_point(exposed), surface_pixel,
        surface_pixel + Vec2::ONE, hidden_pixel + Vec2::ONE];
    for (msaa, accent) in [(Msaa::Sample4, 0), (Msaa::Off, 2)] {
        app.world_mut().entity_mut(view).insert(msaa);
        let baseline = sampled_colors(&mut app, &target, points, |colors| {
            // 回读实际线框着色再叠加标记，避免只检查着色器尚未就绪的立方体。
            let [r, g, b] = colors[2];
            let at_drawn_corner = r > g.saturating_add(20) && b > g.saturating_add(20);
            at_drawn_corner && [0, 4].into_iter().all(|index| {
                let [r, g, b] = colors[index];
                r > 48 && r.abs_diff(g) <= 4 && r.abs_diff(b) <= 4
            })
        });
        {
            let mut foreground = app.world_mut().resource_mut::<Foreground>();
            let mut canvas = foreground.canvas(SIZE);
            // 两种样本数使用不同颜色，避免把切换设置前的回读误认为新一帧。
            let tint = if accent == 0 { Color::srgb(1., 0.55, 0.10) } else { Color::srgb(0.10, 0.55, 1.) };
            for point in [hidden, exposed, surface] {
                canvas.point_marker(camera, point, 5., tint, 0.008, depth_bias);
            }
        }
        // 实体遮住内侧点；真实作者线框交会处保留完整圆心。
        sampled_colors(&mut app, &target, points, |colors| {
            colors[0] == baseline[0] && colors[4] == baseline[4]
                && [1, 2, 3].into_iter().all(|index| colors[index][accent] > 220 && colors[index][2 - accent] < 90)
        });
        app.world_mut().resource_mut::<Foreground>().clear();
        sampled_colors(&mut app, &target, points, |colors| {
            colors[0] == baseline[0] && colors[4] == baseline[4]
                && [1, 2, 3].into_iter().all(|index| colors[index][0].abs_diff(colors[index][2]) <= 4)
        });
    }
}
