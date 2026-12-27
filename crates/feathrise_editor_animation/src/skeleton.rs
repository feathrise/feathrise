//! 用与蒙皮权重相同的轮廓显示已发布的动作姿态，并复用轮廓完成选骨。

use super::preview::{OnionSkin, Pose, SkeletonFrame, SkeletonView, sampled_local};
use super::data::{AnimationDocument, world_matrices_under};
use bevy::{ecs::system::SystemParam, prelude::*};
#[cfg(any(test, feature = "validation"))]
use bevy::camera::visibility::RenderLayers;
use feathrise_editor_animation_model::{
    gizmo::GizmoCamera,
    host::AnimationHost,
    media::{
        AssetPreviewCamera, AssetPreviewCanvas, AssetPreviewModelTarget, AssetPreviewState,
    },
    skeleton::{
        BONE_COLOR, JOINT_COLOR, JointGlyph, PICK_PADDING_PX, SELECTED_COLOR, SkeletonBuffers,
        bone_color, fit_connected_joints, has_lines, triangle_distance_squared,
    },
};
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ANIMATION_SKELETON_LAYERS;
use std::collections::VecDeque;

// 沿用权重骨架一帧的关节量级；每关节至多两条闭合轮廓，上传约 77 KiB/批。
pub(super) const JOINTS_PER_BATCH: usize = 256;

// 蓝色为过去，橙红色为未来。重影始终走普通线宽，当前帧的选中高亮保留在前景。
const ONION_COLORS: [Color; 2] = [Color::srgba(0.12, 0.30, 1.0, 0.60), Color::srgba(1.0, 0.20, 0.04, 0.60)];

#[derive(Component, Default)]
struct AnimationSkeleton;

#[derive(Default)]
struct Display {
    buffers: SkeletonBuffers,
    view: Option<SkeletonView>,
    path: super::motion_path::Display,
}

#[derive(SystemParam)]
pub(super) struct SkeletonPresentation<'w, 's> {
    host: Option<Res<'w, AnimationHost>>,
    canvases: Query<'w, 's, &'static ComputedNode, With<AssetPreviewCanvas>>,
    cameras: Query<
        'w,
        's,
        (Entity, &'static Projection, &'static GlobalTransform),
        With<AssetPreviewCamera>,
    >,
    assets: Option<ResMut<'w, Assets<GizmoAsset>>>,
    display: Local<'s, Display>,
}

impl SkeletonPresentation<'_, '_> {
    pub(super) fn motion_path(&mut self, commands: &mut Commands, state: &super::resources::AnimationEditorState,
        runtime: &super::preview::PreviewRuntime, view: Option<SkeletonView>, root: Mat4,
        motion: Option<&crate::root_motion::PreparedMotion>,
    ) {
        if let Some(assets) = self.assets.as_deref_mut() {
            self.display.path.update(commands, assets, state, runtime, view, root, motion);
        }
    }

    pub(super) fn view(
        &self,
        preview: &AssetPreviewState,
        selected: Option<usize>,
        onion: Option<OnionSkin>,
    ) -> Option<SkeletonView> {
        if preview.model.as_ref()?.target != AssetPreviewModelTarget::Scene0
            || self
                .host
                .as_ref()
                .is_some_and(|host| host.weights_own_viewport)
            || self.assets.is_none()
        {
            return None;
        }
        if let Some(view) = self.host.as_ref().and_then(|host| host.scene_view) {
            return Some(SkeletonView { camera: view.camera, selected, onion });
        }
        if !preview.render_visible { return None; }
        let canvas = self.canvases.single().ok()?;
        let (camera, projection, view) = self.cameras.single().ok()?;
        if preview.camera != Some(camera) {
            return None;
        }
        Some(SkeletonView {
            camera: GizmoCamera::from_projection(
                projection,
                view,
                canvas.size(),
                canvas.inverse_scale_factor(),
            )?,
            selected,
            onion,
        })
    }

    fn camera(&self) -> Option<Entity> {
        self.host.as_ref().and_then(|host| host.scene_view.map(|view| view.entity))
            .or_else(|| self.cameras.single().ok().map(|(entity, _, _)| entity))
    }

    pub(super) fn needs_view(&self, view: SkeletonView) -> bool {
        self.display.view != Some(view) || self.camera() != self.display.buffers.camera()
    }

    /// 清理不再显示的槽位，退出或频繁换源也只回收一批。
    pub(super) fn maintain(&mut self, commands: &mut Commands) {
        self.display.buffers.maintain(commands);
    }

    pub(super) fn discard_candidate(&mut self) {
        self.display.buffers.discard_candidate();
    }

    pub(super) fn clear(&mut self, commands: &mut Commands) {
        self.display.view = None;
        self.display.buffers.clear(commands, SCENE_EDITOR_ANIMATION_SKELETON_LAYERS);
    }

    /// 每个 Update 只登记一批待上传的轮廓。相机仍使用旧层，直到隐藏层完整就绪。
    pub(super) fn stage(&mut self, commands: &mut Commands, frame: &mut SkeletonFrame) -> bool {
        let Some(assets) = &mut self.assets else {
            return false;
        };
        self.display.buffers.stage::<AnimationSkeleton>(
            commands, assets, &mut frame.batches, SCENE_EDITOR_ANIMATION_SKELETON_LAYERS,
        )
    }

    /// 只在最后一批准备完成后调用。保留另一层的槽位供下一帧复用。
    pub(super) fn publish(&mut self, commands: &mut Commands, view: SkeletonView) {
        let Some(camera) = self.camera() else {
            self.clear(commands);
            return;
        };
        self.display.view = Some(view);
        self.display.buffers.publish(commands, camera, SCENE_EDITOR_ANIMATION_SKELETON_LAYERS);
    }
}

fn glyphs(pose: &Pose, document: Option<&AnimationDocument>, world: &[Mat4], view: SkeletonView, shift: Vec3) -> Vec<Option<JointGlyph>> {
    let mut selected = None;
    let mut glyphs: Vec<_> = pose
        .skeleton
        .iter()
        .enumerate()
        .map(|(index, joint)| {
            let active = Some(joint.node) == view.selected;
            if active {
                selected = Some(index);
            }
            let mut glyph = JointGlyph::project_bone(document, joint.node, view.camera,
                world[joint.node].transform_point3(Vec3::ZERO) + shift, active)?;
            if pose.rig.controllers.contains(&joint.node) { glyph.radius *= 1.8; }
            else if joint.socket { glyph.radius *= 1.5; }
            Some(glyph)
        })
        .collect();
    for (index, joint) in pose.skeleton.iter().enumerate() {
        if let Some(parent) = joint.parent {
            fit_connected_joints(&mut glyphs, parent, index, selected);
        }
    }
    glyphs
}

/// 各层复用同一套关节轮廓、跨批骨段连接及线宽。重影不复制关节拓扑，也不注册拾取对象。
fn append_layer(
    batches: &mut VecDeque<[GizmoAsset; 2]>, pose: &Pose, world: &[Mat4], view: SkeletonView,
    batch_size: usize, document: Option<&AnimationDocument>, tint: Option<Color>, shift: Vec3,
) {
    let glyphs = glyphs(pose, document, world, view, shift);
    // 当前姿势使用集合色，选中和前后帧继续用原高亮色区分。
    let shade = |node, fallback| tint.unwrap_or_else(|| bone_color(document, node, fallback));
    for (batch, joints) in pose.skeleton.chunks(batch_size).enumerate() {
        if batch == batches.len() { batches.push_back(Default::default()); }
        let lines = &mut batches[batch];
        for (joint, glyph) in joints.iter().zip(&glyphs[batch * batch_size..]) {
            let Some(glyph) = *glyph else { continue };
            let active = Some(joint.node) == view.selected;
            // 控制器用方框，与原菱形关节共用同一套世界投影、双缓冲和拾取半径。
            let controller = pose.rig.controllers.contains(&joint.node);
            let outline = if controller {
                [Vec2::NEG_ONE, Vec2::new(1., -1.), Vec2::ONE, Vec2::new(-1., 1.), Vec2::NEG_ONE]
                    .map(|corner| glyph.offset(corner * glyph.radius))
            } else { glyph.diamond() };
            let color = if controller { Color::srgb(1., 0.68, 0.14) }
                else if joint.socket { Color::srgb(0.14, 0.96, 0.86) } else { JOINT_COLOR };
            let color = if pose.rig.missed.contains(&joint.node) { Color::srgb(1., 0.08, 0.03) }
                else if active { SELECTED_COLOR } else { shade(joint.node, color) };
            lines[usize::from(active)].linestrip(outline, color);
            if let Some(parent) = joint.parent
                && let Some(outline) = glyphs[parent].and_then(|head| head.bone_to(glyph))
            {
                let node = pose.skeleton[parent].node;
                let active = Some(node) == view.selected;
                lines[usize::from(active)]
                    .linestrip(outline, if active { SELECTED_COLOR } else { shade(node, BONE_COLOR) });
            }
        }
    }
}

/// 与当前姿态共用唯一后台任务。相邻帧按已插帧动画独立采样，不套用播放头上的临时姿势。
/// 片段边界只显示存在的一侧，不把循环播放设置当作首尾帧必然连续。
pub(super) fn build(pose: &Pose, view: SkeletonView) -> SkeletonFrame {
    let mut batches = VecDeque::new();
    let mut batch_size = JOINTS_PER_BATCH;
    let document = pose.document.upgrade();
    if let Some((reference, shift)) = pose.reference_layer(view.camera) {
        batch_size /= 2;
        append_layer(&mut batches, reference, &reference.world, SkeletonView { selected: None, ..view },
            batch_size, reference.document.upgrade().as_deref(), Some(Color::srgb(0.25, 0.65, 1.)), shift);
    } else if let Some(onion) = view.onion
        && let Some(document) = document.as_deref()
        && let Some(clip) = document.clips.get(pose.clip)
    {
        let end = document.clip_duration(clip);
        let times = [pose.time - onion.seconds, pose.time + onion.seconds].map(|time| {
            // 帧号换秒后再加减，有可能比整段边界多一个浮点舍入误差。
            let clamped = time.clamp(0., end);
            let epsilon = f32::EPSILON * (pose.time.abs() + onion.seconds);
            ((time - clamped).abs() <= epsilon && clamped != pose.time).then_some(clamped)
        });
        // 所有可见层共同分摊原每批上传预算，关节总数不设上限。
        batch_size /= 1 + times.iter().flatten().count();
        for (time, color) in times.into_iter().zip(ONION_COLORS) {
            let Some(time) = time else { continue; };
            let mut local = sampled_local(&document.nodes, &clip.channels, time);
            if !document.rig_is_baked(pose.clip) && !document.rig().constraints.is_empty()
                && feathrise_editor_animation_model::rig::solve(document, &document.rig().constraints,
                    &mut local, &mut Default::default(), 0.).is_err() { continue; }
            let world = world_matrices_under(&document.nodes, &local, onion.root);
            append_layer(&mut batches, pose, &world, SkeletonView { selected: None, ..view },
                batch_size, Some(document), Some(color), Vec3::ZERO);
        }
    }
    append_layer(&mut batches, pose, &pose.world, view, batch_size, document.as_deref(), None, Vec3::ZERO);
    // 借现有后台空批过滤记录当前骨骼的投影，主线程只看本次发布的回执。
    let mut highlighted = None;
    batches.retain(|lines| {
        if !has_lines(&lines[1]) { return has_lines(&lines[0]); }
        highlighted = view.selected;
        true
    });
    SkeletonFrame { view, batches, highlighted }
}

pub(super) fn pick(pose: &Pose, view: SkeletonView, at: Vec2) -> Option<usize> {
    let point = at * view.camera.size * view.camera.inverse_scale;
    // 选骨只投影当前已发布姿势，绝不把前后帧轮廓当作可命中的关节。
    let glyphs = glyphs(pose, pose.document.upgrade().as_deref(), &pose.world, view, Vec3::ZERO);
    let joint = glyphs
        .iter()
        .enumerate()
        .filter_map(|(i, glyph)| {
            let glyph = (*glyph)?;
            let distance = glyph.screen.distance(point);
            (distance <= glyph.radius + PICK_PADDING_PX)
                .then_some((pose.skeleton[i], distance))
        })
        // 新建挂点与父骨骼同心时，优先拾取控制器、挂点，仍可从树独立选取父骨骼。
        .min_by(|a, b| a.1.total_cmp(&b.1).then_with(||
            pose.rig.controllers.contains(&b.0.node).cmp(&pose.rig.controllers.contains(&a.0.node)))
            .then_with(|| b.0.socket.cmp(&a.0.socket)));
    joint.map(|(joint, _)| joint.node).or_else(|| {
        pose.skeleton
            .iter()
            .enumerate()
            .filter_map(|(i, joint)| {
                let parent = joint.parent?;
                let head = glyphs[parent]?;
                let distance = triangle_distance_squared(point, head.screen_bone_to(glyphs[i]?)?);
                // 宽端属于起点骨骼，关节点始终优先，和权重工具的选择规则一致。
                (distance <= PICK_PADDING_PX.powi(2))
                    .then_some((pose.skeleton[parent].node, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(node, _)| node)
    })
}

#[cfg(any(test, feature = "validation"))]
pub(super) fn visible_lines<T: Component>(world: &World) -> impl Iterator<Item = (&T, &GizmoAsset)> {
    let assets = world.get_resource::<Assets<GizmoAsset>>();
    let camera = world.get_resource::<AnimationHost>().and_then(|host| host.scene_view.map(|v| v.entity))
        .or_else(|| world.get_resource::<AssetPreviewState>()?.camera);
    let layers = camera.and_then(|camera| world.get::<RenderLayers>(camera));
    world.iter_entities().filter_map(move |entity| {
        let marker = entity.get::<T>()?;
        if !layers?.intersects(entity.get::<RenderLayers>()?) {
            return None;
        }
        Some((marker, assets?.get(&entity.get::<Gizmo>()?.handle)?))
    })
}

#[cfg(any(test, feature = "validation"))]
pub(super) fn submitted(world: &World) -> bool {
    visible_lines::<AnimationSkeleton>(world).any(|(_, lines)| has_lines(lines))
}

#[cfg(any(test, feature = "validation"))]
pub(super) fn onion_skin(world: &World) -> Option<[usize; 2]> {
    // 只数已切到相机当前渲染层的真实顶点，跳过线带分隔符、隐藏层和独立运动轨迹。
    let colors = ONION_COLORS.map(LinearRgba::from);
    let mut counts = [0; 2];
    for (_, color) in vertices(world) {
        if let Some(side) = colors.iter().position(|c| *c == color) { counts[side] += 1; }
    }
    (counts != [0; 2]).then_some(counts)
}

#[cfg(any(test, feature = "validation"))]
pub(super) fn vertices(world: &World) -> impl Iterator<Item = (Vec3, LinearRgba)> {
    visible_lines::<AnimationSkeleton>(world).flat_map(|(_, lines)| {
        let data = lines.buffer().buffer();
        data.strip_positions.iter().zip(data.strip_colors)
            .filter_map(|(point, color)| point.is_finite().then_some((*point, *color)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data::tests::test_scene, preview::for_input_tests_at};
    use bevy::ecs::system::SystemState;
    use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER;
    use serde_json::json;
    use std::sync::Arc;

    fn renderer() -> (World, Entity, SkeletonView, RenderLayers) {
        let mut world = World::new();
        world.init_resource::<Assets<GizmoAsset>>();
        let projection = Projection::Perspective(PerspectiveProjection::default());
        let transform = GlobalTransform::IDENTITY;
        let view = SkeletonView {
            camera: GizmoCamera::from_projection(&projection, &transform, Vec2::splat(400.0), 1.0)
                .unwrap(),
            selected: None,
            onion: None,
        };
        let model_layers = RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER);
        let camera = world
            .spawn((
                AssetPreviewCamera,
                projection,
                transform,
                model_layers.clone(),
            ))
            .id();
        world.insert_resource(AssetPreviewState {
            camera: Some(camera),
            ..default()
        });
        (world, camera, view, model_layers)
    }

    fn moving_joints(count: usize) -> Arc<AnimationDocument> {
        // 独立根节点没有骨段，每关节恰好贡献一个五点闭合菱形。
        let nodes: Vec<_> = (0..count).map(|i| json!({
            "name":format!("Joint{i}"), "translation":[0.,0.,-5.]
        })).collect();
        let mut document = test_scene(&json!({
            "asset":{"version":"2.0"}, "scene":0,
            "scenes":[{"nodes":(0..count).collect::<Vec<_>>()}], "nodes":nodes
        }));
        let mut clip = document.create_clip().unwrap();
        let motion = clip.channels.iter_mut().find(|c| c.node == 0 && c.path == "translation").unwrap();
        motion.insert_key(0., vec![-1., 0., -5.]).unwrap();
        motion.insert_key(1., vec![1., 0., -5.]).unwrap();
        document.clips.push(clip);
        Arc::new(document)
    }

    #[test]
    fn newly_created_control_wins_a_pick_at_the_driven_joint() {
        use crate::data::RigEdit;
        let joint = Vec3::new(0., 0., -5.);
        let doc = test_scene(&json!({
            "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
            "nodes":[{"name":"Wrist","translation":joint.to_array(),"extras":{"feathrise_joint":true}}]
        })).edit_structure(|draft| draft.edit_rig(RigEdit::AddController {
            name:"WristTarget".into(), translation:joint,
        }).map(drop)).unwrap();
        let pose = for_input_tests_at(Arc::new(doc), 0, 0., None).published_pose.unwrap();
        let (_, _, view, _) = renderer();
        assert_eq!(pose.skeleton.len(), 2);
        assert!(pose.world[0].abs_diff_eq(pose.world[1], 1e-6));
        assert_eq!(pick(&pose, view, view.camera.project(joint).unwrap()), Some(1));
    }

    #[test]
    fn socket_follows_animated_parent_and_is_pickable_without_skin_or_own_tracks() {
        for joint in [true, false] {
            let mut doc = test_scene(&json!({
                "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
                "nodes":[{"name":"Wrist","children":[1],"translation":[0.,0.,-5.],
                    "extras":{"feathrise_joint":joint}}, {"name":"Socket_RightHand"}]
            }));
            let mut clip = doc.create_clip().unwrap();
            clip.channels.retain(|channel| channel.node == 0);
            let motion = clip.channels.iter_mut().find(|channel| channel.path == "translation").unwrap();
            motion.insert_key(0., vec![-1., 0., -5.]).unwrap();
            motion.insert_key(1., vec![1., 0., -5.]).unwrap();
            doc.clips.push(clip);
            assert!(doc.joint_slot(1).is_none());
            let pose = for_input_tests_at(Arc::new(doc), 0, 0.75, None).published_pose.unwrap();
            let (_, _, view, _) = renderer();
            let point = Vec3::new(0.5, 0., -5.);
            assert!(pose.world[1].transform_point3(Vec3::ZERO).abs_diff_eq(point, 1e-5));
            assert_eq!(pick(&pose, view, view.camera.project(point).unwrap()), Some(1));
        }
    }

    #[test]
    fn bone_collection_filters_joint_both_segment_ends_and_onion_without_changing_pose() {
        for visible in [0, 1] {
            let mut doc = test_scene(&json!({
                "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
                "nodes":[
                    {"name":"Upper", "children":[1], "translation":[-0.5,0.,-5.], "extras":{"feathrise_joint":true}},
                    {"name":"Lower", "translation":[1.,0.,0.], "extras":{"feathrise_joint":true}}
                ],
                "extras":{"feathriseBoneCollections":{"solo":0, "groups":[
                    {"name":"Solo", "nodes":[visible], "color":[35,140,90], "visible":true, "locked":true}
                ]}}
            }));
            doc.clips.push(doc.create_clip().unwrap());
            let document = Arc::new(doc);
            let pose = for_input_tests_at(document.clone(), 0, 0.5, None).published_pose.unwrap();
            let (_, _, mut view, _) = renderer();
            view.onion = Some(OnionSkin { seconds: 0.25, root: Mat4::IDENTITY });
            view.selected = Some(1 - visible);
            let frame = build(&pose, view);
            assert_eq!(pose.skeleton.len(), 2);
            // 隐藏目标不能借可见邻骨或重影取得修复回执。锁定但可见的成员仍有选中高亮。
            assert_eq!(frame.highlighted, None);
            assert_eq!(build(&pose, SkeletonView { selected: Some(visible), ..view }).highlighted, Some(visible));
            assert_eq!(frame.batches.len(), 1);
            assert!(!has_lines(&frame.batches[0][1]));
            let data = frame.batches[0][0].buffer().buffer();
            let points: Vec<_> = data.strip_positions.iter().zip(data.strip_colors)
                .filter_map(|(p, c)| p.is_finite().then_some(*c)).collect();
            // 每层只剩一个五点关节，没有伸向隐藏父骨或子骨的骨段。
            assert_eq!(points.len(), 15);
            for color in [ONION_COLORS[0], ONION_COLORS[1], Color::srgb_u8(35, 140, 90)] {
                assert_eq!(points.iter().filter(|&&c| c == LinearRgba::from(color)).count(), 5);
            }
            for (node, x) in [-0.5, 0.5].into_iter().enumerate() {
                let point = Vec3::new(x, 0., -5.);
                assert!(pose.world[node].transform_point3(Vec3::ZERO).abs_diff_eq(point, 1e-6));
                assert_eq!(pick(&pose, view, view.camera.project(point).unwrap()), (node == visible).then_some(node));
            }
            assert_eq!(pick(&pose, view, Vec2::ZERO), None);
        }
    }

    #[test]
    fn contact_layers_share_the_budget_but_only_target_is_pickable() {
        let count = JOINTS_PER_BATCH + 1;
        let document = moving_joints(count);
        let at = || Arc::into_inner(for_input_tests_at(document.clone(), 0, 0.5, None).published_pose.unwrap()).unwrap();
        let mut pose = at();
        pose.rig.reference = Some(Box::new(at()));
        pose.rig.reference_spacing = 2.;
        pose.rig.missed.push(0);
        let (_, _, view, _) = renderer();
        let frame = build(&pose, view);
        assert_eq!(frame.batches.len(), count.div_ceil(JOINTS_PER_BATCH / 2));
        let data = frame.batches[0][0].buffer().buffer();
        let blue = LinearRgba::from(Color::srgb(0.25, 0.65, 1.));
        let red = LinearRgba::from(Color::srgb(1., 0.08, 0.03));
        assert!(data.strip_colors.contains(&blue) && data.strip_colors.contains(&red));
        let center = view.camera.project(Vec3::new(0., 0., -5.)).unwrap();
        assert!(pick(&pose, view, center).is_some());
        let left = view.camera.project(Vec3::new(-2., 0., -5.)).unwrap();
        assert!(pick(&pose, view, left).is_none());
    }

    #[test]
    fn contact_layers_use_their_own_bone_collections() {
        let mut doc = test_scene(&json!({
            "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
            "nodes":[{"name":"Joint0","translation":[0.,0.,-5.],"extras":{"feathrise_joint":true}}],
            "extras":{"feathriseBoneCollections":{"groups":[
                {"name":"隐藏","nodes":[0],"color":[35,140,90],"visible":false,"locked":true}
            ]}}
        }));
        doc.clips.push(doc.create_clip().unwrap());
        let (hidden, shown) = (Arc::new(doc), moving_joints(1));
        let at = |doc: &Arc<AnimationDocument>| Arc::into_inner(
            for_input_tests_at(doc.clone(), 0, 0.5, None).published_pose.unwrap()).unwrap();
        let (_, _, view, _) = renderer();
        let center = view.camera.project(Vec3::new(0., 0., -5.)).unwrap();
        let blue = LinearRgba::from(Color::srgb(0.25, 0.65, 1.));
        for (source, target) in [(&hidden, &shown), (&shown, &hidden)] {
            let mut pose = at(target);
            pose.rig.reference = Some(Box::new(at(source)));
            let frame = build(&pose, view);
            let data = frame.batches[0][0].buffer().buffer();
            assert_eq!(data.strip_colors.contains(&blue), source.bone_visible(0));
            assert_eq!(pick(&pose, view, center), target.bone_visible(0).then_some(0));
        }
    }

    #[test]
    fn onion_skin_samples_both_sides_without_moving_the_pick_target() {
        let document = moving_joints(1);
        let pose = for_input_tests_at(document.clone(), 0, 0.5, None).published_pose.unwrap();
        let (_, _, mut view, _) = renderer();
        view.selected = Some(0);
        view.onion = Some(OnionSkin { seconds: 0.25, root: Mat4::IDENTITY });
        let frame = build(&pose, view);
        assert_eq!(frame.highlighted, Some(0));
        let absent = build(&pose, SkeletonView { selected: Some(1), ..view });
        assert!(!absent.batches.is_empty() && absent.highlighted.is_none());
        let data = frame.batches[0][0].buffer().buffer();
        for (color, x) in ONION_COLORS.into_iter().zip([-0.5, 0.5]) {
            let color = LinearRgba::from(color);
            assert!(color.alpha > 0. && color.alpha < 1.);
            let points: Vec<_> = data.strip_positions.iter().zip(data.strip_colors)
                .filter_map(|(p, c)| (*c == color && p.is_finite()).then_some(*p)).collect();
            assert_eq!(points.len(), 5);
            let expected = Vec3::new(x, 0., -5.);
            assert!(((points[0] + points[2]) * 0.5).abs_diff_eq(expected, 1e-5));
            assert_eq!(pick(&pose, view, view.camera.project(expected).unwrap()), None);
        }
        let current = view.camera.project(Vec3::new(0., 0., -5.)).unwrap();
        assert_eq!(pick(&pose, view, current), Some(0));
        assert!(!view.same_overlay(SkeletonView { onion: None, ..view }));
    }

    #[test]
    fn onion_skin_shares_the_upload_budget_and_skips_missing_frames() {
        let count = JOINTS_PER_BATCH + 1;
        let document = moving_joints(count);
        let (mut world, _, mut view, _) = renderer();
        let mut state = SystemState::<(Commands, SkeletonPresentation)>::new(&mut world);
        let points = 5 * count;
        for (time, expected) in [
            (0., Some([0, points])), (0.5, Some([points, points])), (1., Some([points, 0])), (0.5, None),
        ] {
            view.onion = expected.map(|_| OnionSkin { seconds: 0.25, root: Mat4::IDENTITY });
            let pose = for_input_tests_at(document.clone(), 0, time, None).published_pose.unwrap();
            let mut frame = build(&pose, view);
            let layers = 1 + expected.unwrap_or_default().into_iter().filter(|&n| n > 0).count();
            assert_eq!(frame.batches.len(), count.div_ceil(JOINTS_PER_BATCH / layers));
            let old = onion_skin(&world);
            loop {
                let (mut commands, mut skeleton) = state.get_mut(&mut world).unwrap();
                let ready = skeleton.stage(&mut commands, &mut frame);
                if ready { skeleton.publish(&mut commands, frame.view); }
                state.apply(&mut world);
                if ready { break; }
                assert_eq!(onion_skin(&world), old);
            }
            assert_eq!(onion_skin(&world), expected);
        }
    }

    #[test]
    fn skeleton_layer_switches_only_after_all_batches_are_staged() {
        let (mut world, camera, view, model_layers) = renderer();

        let batch = || {
            let mut normal = GizmoAsset::default();
            normal.linestrip([Vec3::ZERO, Vec3::X], JOINT_COLOR);
            [normal, GizmoAsset::default()]
        };
        let count_on_layer = |world: &World, layer| {
            let filter = RenderLayers::layer(layer);
            world
                .iter_entities()
                .filter(|entity| {
                    entity.contains::<AnimationSkeleton>()
                        && entity
                            .get::<RenderLayers>()
                            .is_some_and(|layers| layers.intersects(&filter))
                })
                .count()
        };
        let mut state = SystemState::<(Commands, SkeletonPresentation)>::new(&mut world);
        let mut stage_frame = |world: &mut World, frame: &mut SkeletonFrame| {
            let (mut commands, mut skeleton) = state.get_mut(world).unwrap();
            let ready = skeleton.stage(&mut commands, frame);
            if ready {
                skeleton.publish(&mut commands, frame.view);
            }
            state.apply(world);
            ready
        };

        let [candidate_layer, previous_layer] = SCENE_EDITOR_ANIMATION_SKELETON_LAYERS;
        let mut previous = SkeletonFrame {
            highlighted: None,
            view,
            batches: [batch()].into(),
        };
        assert!(stage_frame(&mut world, &mut previous));
        assert!(submitted(&world));

        // 完整的旧骨架仍可见，刚登记的一批只进入另一层。
        let mut frame = SkeletonFrame {
            highlighted: None,
            view,
            batches: [batch(), batch()].into(),
        };
        assert!(!stage_frame(&mut world, &mut frame));
        assert_eq!(count_on_layer(&world, candidate_layer), 1);
        assert_eq!(
            world.get::<RenderLayers>(camera),
            Some(&model_layers.clone().with(previous_layer))
        );

        assert!(stage_frame(&mut world, &mut frame));
        assert_eq!(count_on_layer(&world, candidate_layer), 2);
        assert_eq!(
            world.get::<RenderLayers>(camera),
            Some(&model_layers.clone().with(candidate_layer))
        );
        assert!(submitted(&world));

        let (mut commands, mut skeleton) = state.get_mut(&mut world).unwrap();
        skeleton.clear(&mut commands);
        state.apply(&mut world);
        assert_eq!(world.get::<RenderLayers>(camera), Some(&model_layers));
        assert!(!submitted(&world));
        assert_eq!(
            count_on_layer(&world, candidate_layer),
            2,
            "立即撤下显示，分批回收实体"
        );
    }
}
