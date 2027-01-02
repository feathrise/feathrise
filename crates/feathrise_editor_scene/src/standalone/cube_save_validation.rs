//! 普通立方体保存验收只观察原草稿、正式接管实体和实际视口，不改任何落盘或热载结果。

use super::{action_button, require_owned, tree_branch_arrow, tree_icon_offset, tree_row_glyph, ui_visible, visible_placement_row};
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState, placement_participation},
    components::{EditorPlacedAsset, SceneEditorViewport},
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState, SceneEditorViewportState},
    types::EditorAction,
    ui::{
        asset_preview::{validation_item_fields, validation_object_info_toggle},
        gltf_browser::{EditorGltfBrowserState, PlacementTreeToggle, SceneEditorGltfBrowserRow, SceneEditorGltfBrowserRowText},
        scene_inspector::InspectorSection,
        placement_transform::PlacementTransformField,
        scene_sidebar::TreeRowToggle,
    },
    viewport::shading,
};
use bevy::{camera::primitives::Aabb, prelude::*};
use feathrise_scene::{ScenePlacementInstance, ScenePlacementRuntimePhase, ScenePlacementRuntimeStatus};
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use serde_json::{Value, json};

pub fn draft_record(world: &World, scene: &SceneId) -> Option<ScenePlacementRecord> {
    let draft = world.get_resource::<EditorAuthoringSession>()?.draft.as_ref()?;
    (draft.scene_id == *scene && draft.placements.placements.len() == 1)
        .then(|| draft.placements.placements[0].clone())
}

pub struct CubeTreeView {
    pub controls: [Option<Entity>; 3],
    pub object_arrow: Entity,
    pub mesh: Option<Entity>,
    pub mesh_arrow: Option<Entity>,
    pub primitive: Option<Entity>,
    pub selected_primitive: bool,
    pub published: bool,
    pub labels: Option<[String; 3]>,
}

/// 核对本轮摆放在正式树行池中的绑定和布局，宿主仍从原箭头和名称投递窗口事件。
pub fn tree_view(world: &mut World, scene: &SceneId, placement: &str) -> Result<Option<CubeTreeView>, String> {
    require_owned(world)?;
    let Some((object, tree)) = visible_placement_row(world, scene, placement) else { return Ok(None); };
    let Some(object_arrow) = tree_branch_arrow(world, object) else { return Ok(None); };
    let mut rows = world.query::<(Entity, &SceneEditorGltfBrowserRow)>();
    let browser = world.resource::<EditorGltfBrowserState>();
    let mut mesh = None;
    let mut primitive = None;
    for (entity, row) in rows.iter(world) {
        let Some(kind) = row.builtin_geometry(browser, placement) else { continue; };
        if !ui_visible(world, entity) || !super::ui_ancestors(world, entity).any(|parent| parent == tree) { continue; }
        match kind {
            "mesh" => mesh = Some(entity),
            "primitive" => primitive = Some(entity),
            _ => {}
        }
    }
    let labels = match (mesh, primitive) {
        (Some(mesh), Some(primitive)) => tree_labels(world, [object, mesh, primitive])?,
        _ => None,
    };
    let controls = row_controls(world, object);
    Ok(Some(CubeTreeView {
        controls, object_arrow, mesh, primitive, mesh_arrow: mesh.and_then(|row| tree_branch_arrow(world, row)),
        selected_primitive: browser.builtin_geometry_selected(placement) == Some("primitive"),
        published: browser.builtin_geometry_published(placement), labels,
    }))
}

fn tree_labels(world: &World, rows: [Entity; 3]) -> Result<Option<[String; 3]>, String> {
    let [Some(object), Some(mesh), Some(primitive)] = rows.map(|row| tree_row_glyph(world, row)) else { return Ok(None); };
    let icons = [object, mesh, primitive];
    let [Some(mesh_depth), Some(primitive_depth)] = [tree_icon_offset(world, object, mesh), tree_icon_offset(world, mesh, primitive)]
        else { return Ok(None); };
    let [Some(object_y), Some(mesh_y), Some(primitive_y)] = icons.map(|entity|
        world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.y)) else { return Ok(None); };
    let indent = crate::ui::scene_sidebar::TREE_INDENT;
    if !(object_y < mesh_y && mesh_y < primitive_y)
        || [mesh_depth, primitive_depth].into_iter().any(|offset| (offset - indent).abs() > 1.0)
    {
        return Err("立方体的对象、网格和图元应逐级缩进".into());
    }
    let expected_icons = ["tree_object.png", "tree_mesh.png", "tree_primitive.png"];
    for (entity, expected) in icons.into_iter().zip(expected_icons) {
        let Some(path) = world.get::<ImageNode>(entity).and_then(|image| image.image.path()) else { return Ok(None); };
        if path.path().file_name().and_then(|name| name.to_str()) != Some(expected) {
            return Err(format!("立方体树的类型图标应是 {expected}，实际为 {}", path.path().display()));
        }
    }
    let [Some(object), Some(mesh), Some(primitive)] = icons.map(|icon| {
        let caption = world.get::<ChildOf>(icon)?.parent();
        let label = world.get::<Children>(caption)?.iter().find(|&entity|
            world.get::<SceneEditorGltfBrowserRowText>(entity).is_some())?;
        Some(world.get::<Text>(label)?.0.clone())
    }) else { return Ok(None); };
    if !mesh.starts_with("网格") || !mesh.contains("1 图元") || primitive != "图元 0" {
        return Err(format!("普通立方体应有一个网格与一个图元，实际为 {mesh} / {primitive}"));
    }
    Ok(Some([object, mesh, primitive]))
}

pub(crate) fn row_controls(world: &World, object: Entity) -> [Option<Entity>; 3] {
    TreeRowToggle::ALL.map(|kind| {
        world.get::<Children>(object)?.iter().find(|&entity| {
            world.get::<PlacementTreeToggle>(entity).is_some_and(|toggle| toggle.kind == kind)
                && world.get::<bevy::ui::InteractionDisabled>(entity).is_none()
                && ui_visible(world, entity)
        })
    })
}

pub fn placement_flags(record: &ScenePlacementRecord) -> [bool; 3] {
    [placement_participation::participates(&record.editor), !record.editor.hidden, record.editor.locked]
}

pub fn object_transform_fields(world: &mut World, check_top: bool) -> Result<Option<(Entity, Vec<String>)>, String> {
    require_owned(world)?;
    let Some(toggle) = validation_object_info_toggle(world) else { return Ok(None); };
    let fields = validation_item_fields(world);
    if check_top {
        // 先核对首屏名称和位置，随后滚到来源分组。窄窗不要求首尾控件同时处于可点范围内。
        let name_visible = world.query::<(Entity, &InspectorSection)>().iter(world)
            .any(|(entity, section)| *section == InspectorSection::ObjectName && ui_visible(world, entity));
        let Some(transform) = world.query::<(Entity, &PlacementTransformField, &UiGlobalTransform)>().iter(world)
            .find_map(|(entity, field, position)| (*field == PlacementTransformField::TranslationX && ui_visible(world, entity))
                .then_some(position.translation.y)) else { return Ok(None); };
        if !name_visible || !world.query::<(Entity, &Text)>().iter(world)
            .any(|(entity, text)| text.as_str() == "仅此摆放" && ui_visible(world, entity)) { return Ok(None); }
        if world.get::<UiGlobalTransform>(toggle).is_none_or(|position| position.translation.y <= transform) {
            return Err("来源信息应排在变换输入框之后".into());
        }
    } else if !ui_visible(world, toggle) {
        super::super::validation_fixture::reveal_property_control(world, toggle)?;
        return Ok(None);
    }
    if fields.iter().any(|text| matches!(text.as_str(), "位置" | "旋转 XYZW" | "缩放") || text.starts_with("局部变换")) {
        return Err("已有可用变换编辑区，来源信息仍显示重复局部变换".into());
    }
    Ok(Some((toggle, fields)))
}

pub fn press_save(world: &mut World) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    if world.get_resource::<SceneEditorNumericScrubMouseGuard>().is_some_and(|guard| guard.blocked()) {
        return Ok(None);
    }
    let Some(entity) = action_button(world, EditorAction::Save) else {
        return Ok(None);
    };
    world.entity_mut(entity).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    Ok(Some(entity))
}

pub fn frame_cube(world: &mut World, record: &ScenePlacementRecord, after_save: bool) -> Result<(), String> {
    require_owned(world)?;
    if world.get_resource::<MeshEditState>().is_some_and(|state| state.active()) {
        return Err("验收只接受未进入编辑模式的普通立方体".into());
    }
    let orthographic = world.resource::<SceneEditorState>().orthographic;
    let mut viewport = world.resource_mut::<SceneEditorViewportState>();
    viewport.extent = 8.0;
    (viewport.yaw, viewport.pitch) = if after_save { (0.92, 0.58) } else { (0.72, 0.48) };
    let (_, pose) = crate::viewport::editor_camera_pose(orthographic, &viewport);
    // 保存后另换已知取景，新探针按实际投影采样，避免旧离屏纹理被误判为新帧。
    viewport.center = Vec3::from_array(record.translation) + pose.back().as_vec3() * (4.8 - 8.0);
    Ok(())
}

pub fn press_wireframe(world: &mut World) -> Result<Entity, String> {
    require_owned(world)?;
    shading::validation_press_mode(world, 0)
}

pub struct CubeCapture {
    pub edge_samples: Vec<(Vec2, Vec2)>,
    pub bounds: Rect,
    pub viewport: [u32; 4],
    pub camera_current: bool,
}

pub fn wireframe_capture(world: &mut World, record: &ScenePlacementRecord) -> Option<CubeCapture> {
    let camera = world.get_resource::<SceneEditorViewportState>()?.camera;
    if world.get::<feathrise_scene::author_view::ShadingView>(camera)?.options.x != 0.0 {
        return None;
    }
    cube_projection(world, record)
}

/// 实心续作和线框回归按同一相机和立方体配方取样，着色方式只影响像素判据。
pub fn cube_projection(world: &mut World, record: &ScenePlacementRecord) -> Option<CubeCapture> {
    let (size, center) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform, &InheritedVisibility), With<SceneEditorViewport>>()
        .iter(world).find_map(|(node, transform, visible)| {
            (visible.get() && node.size().min_element() > 128.0).then_some((node.size(), transform.translation))
        })?;
    let viewport = world.get_resource::<SceneEditorViewportState>()?;
    let target_size = viewport.render_size;
    if target_size.min_element() < 128 {
        return None;
    }
    let camera = world.get::<Camera>(viewport.camera)?;
    let pose = world.get::<GlobalTransform>(viewport.camera)?;
    let orthographic = world.resource::<SceneEditorState>().orthographic;
    let (_, expected) = crate::viewport::editor_camera_pose(orthographic, viewport);
    let camera_current = camera.is_active
        && pose.translation().distance_squared(expected.translation) < 0.0001
        && pose.rotation().dot(expected.rotation).abs() > 0.99999;
    let logical = camera.logical_viewport_size()?;
    let geometry = record.asset_target.editable_geometry()?;
    let transform = Transform::from_translation(Vec3::from_array(record.translation))
        .with_rotation(Quat::from_rotation_y(record.yaw_degrees.to_radians()))
        .with_scale(Vec3::from_array(record.scale));
    // 从保存的立方体配方计算像素坐标。正式实体全丢时依然能捕获同一块失败现场。
    let expected = GlobalTransform::from(expected);
    let origin = center - size * 0.5;
    let points: Vec<_> = geometry.vertices().iter().map(|point| {
        let local = Vec3::from_array(point.map(|axis| axis as f32 * 0.0005));
        let pixel = camera.world_to_viewport(&expected, transform.transform_point(local)).ok()? * size / logical;
        (pixel.cmpge(Vec2::splat(6.0)).all() && pixel.cmple(size - 6.0).all())
            .then_some(origin + pixel)
    }).collect::<Option<_>>()?;
    let mut edge_samples = Vec::with_capacity(36);
    for &[a, b] in geometry.edges() {
        let (a, b) = (points[a], points[b]);
        let normal = (b - a).perp().try_normalize()? * 4.0;
        edge_samples.extend([0.23, 0.50, 0.77].map(|t| (a.lerp(b, t), normal)));
    }
    let [x, y] = origin.ceil().as_uvec2().to_array();
    let [end_x, end_y] = (origin + size).floor().as_uvec2().to_array();
    let bounds = points.iter().fold(Rect::EMPTY, |area, &point| area.union_point(point));
    Some(CubeCapture { viewport: [x, y, end_x, end_y], camera_current, edge_samples, bounds })
}

#[derive(Default)]
pub struct CubeState {
    pub runtime_revision: u64,
    pub runtime_ready: bool,
    pub visible_formal: bool,
    pub visible_preview: bool,
    pub placement_count: usize,
    pub details: Value,
}

pub fn cube_state(world: &mut World, scene: &SceneId, record: &ScenePlacementRecord) -> CubeState {
    let target = &record.asset_target;
    let mut roots = Vec::new();
    let mut visible_formal = false;
    let mut visible_preview = false;
    for (root, instance, editor_preview) in world.query::<(Entity, &ScenePlacementInstance, Has<EditorPlacedAsset>)>()
        .iter(world)
        .filter(|(_, instance, _)| instance.scene_id() == scene && instance.id() == record.id)
        .take(8)
    {
        let components = |entity: Entity| {
            let handle = world.get::<Mesh3d>(entity).map(|mesh| &mesh.0);
            let vertex_count = handle.and_then(|handle| world.resource::<Assets<Mesh>>().get(handle)).map(Mesh::count_vertices);
            json!({
                "entity": format!("{entity:?}"),
                "parent": world.get::<ChildOf>(entity).map(|parent| format!("{:?}", parent.parent())),
                "visibility": world.get::<Visibility>(entity).map(|state| format!("{state:?}")),
                "inherited_visibility": world.get::<InheritedVisibility>(entity).map(|visible| visible.get()),
                "view_visibility": world.get::<ViewVisibility>(entity).map(|visible| visible.get()),
                "mesh3d": handle.is_some(), "mesh_vertices": vertex_count,
                "aabb": world.get::<Aabb>(entity).is_some(),
            })
        };
        let mut visible_visual = |entity: Entity| {
            world.get::<InheritedVisibility>(entity).is_some_and(|visibility| visibility.get())
                && world.get::<Aabb>(entity).is_some()
                && world.get::<Mesh3d>(entity).and_then(|mesh| world.resource::<Assets<Mesh>>().get(&mesh.0))
                    .is_some_and(|mesh| mesh.count_vertices() == 36)
        };
        let children: Vec<_> = world.get::<Children>(root).into_iter().flatten().copied().take(8).collect();
        let ready = feathrise_scene::builtin_placement_visual_ready(world, root);
        let visible = instance.is_active() && &instance.asset_target() == target && ready
            && (visible_visual(root) || children.iter().copied().any(&mut visible_visual));
        if visible {
            if editor_preview { visible_preview = true; } else { visible_formal = true; }
        }
        roots.push(json!({
            "owner": if editor_preview { "author-preview" } else { "formal" },
            "active": instance.is_active(), "pending": instance.is_pending(), "source_matches": &instance.asset_target() == target,
            "builtin_visual_ready": ready, "visible_exact_visual": visible,
            "has_preview_suppression": world.get::<crate::authoring::placement_preview_ownership::components::PlacementPreviewSuppression>(root).is_some(),
            "root": components(root), "children": children.into_iter().map(components).collect::<Vec<_>>(),
        }));
    }
    let session = world.resource::<EditorAuthoringSession>();
    let runtime = world.resource::<ScenePlacementRuntimeStatus>();
    let editor = world.resource::<SceneEditorState>();
    let viewport = world.get_resource::<SceneEditorViewportState>();
    let camera_active = viewport.and_then(|view| world.get::<Camera>(view.camera)).map(|camera| camera.is_active);
    CubeState {
        runtime_revision: runtime.revision,
        runtime_ready: runtime.scene_id.as_ref() == Some(scene) && runtime.phase == ScenePlacementRuntimePhase::Ready,
        placement_count: runtime.placement_count,
        visible_formal,
        visible_preview,
        details: json!({
            "scene_id": scene, "placement_id": record.id,
            "draft_record": draft_record(world, scene), "save_sequence": session.successful_save_sequence,
            "dirty": editor.dirty, "saving": session.saving, "status": editor.status,
            "camera_active": camera_active, "view": viewport.map(|view| [view.yaw, view.pitch, view.extent]),
            "runtime": {"scene_id": runtime.scene_id, "phase": format!("{:?}", runtime.phase), "revision": runtime.revision,
                "attempt_revision": runtime.attempt_revision, "placement_count": runtime.placement_count, "detail": runtime.detail},
            "roots": roots, "visible_formal": visible_formal, "visible_preview": visible_preview,
        }),
    }
}
