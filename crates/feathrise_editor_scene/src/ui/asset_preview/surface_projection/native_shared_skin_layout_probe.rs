//! 原生 PBR 按实例切换蒙皮管线时，共用的 Mesh 保留所有顶点属性与形态数据。

use super::{camera, color_centroid, matrix_limits, read_rendered_image, start_app};
use bevy::{
    camera::visibility::{NoFrustumCulling, RenderLayers},
    core_pipeline::{core_3d::Opaque3d, prepass::Opaque3dPrepass},
    light::{DirectionalLightShadowMap, PointLightShadowMap},
    mesh::{VertexAttributeValues, morph::{MeshMorphWeights, MorphAttributes}, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    pbr::Shadow,
    prelude::*,
    render::{RenderApp, batching::NoAutomaticBatching,
        render_phase::{BinnedPhaseItem, CachedRenderPipelinePhaseItem, PhaseItemExtraIndex, ViewBinnedRenderPhases},
        render_resource::PipelineCache, settings::WgpuLimits, sync_world::MainEntity},
    shader::ShaderDefVal,
};
use std::time::{Duration, Instant};

fn native_skin_variant<P: BinnedPhaseItem + CachedRenderPipelinePhaseItem>(world: &World, target: Entity) -> Option<bool> {
    let main = MainEntity::from(target);
    let cache = world.resource::<PipelineCache>();
    let mut loaded = None;
    for phase in world.resource::<ViewBinnedRenderPhases<P>>().values() {
        for ((batch, bin), instances) in &phase.unbatchable_meshes {
            let Some(&entity) = instances.entities.get(&main) else { continue; };
            let id = P::new(batch.clone(), bin.clone(), (entity, main), 0..1, PhaseItemExtraIndex::None).cached_pipeline();
            cache.get_render_pipeline(id)?;
            let skinned = cache.get_render_pipeline_descriptor(id).vertex.shader_defs.iter().any(
                |definition| matches!(definition, ShaderDefVal::Bool(name, true) if name == "SKINNED"),
            );
            if let Some(previous) = loaded { assert_eq!(skinned, previous, "同一实例的原生视图错误地使用不同蒙皮布局"); }
            loaded = Some(skinned);
        }
    }
    loaded
}

fn native_variants(app: &App, target: Entity) -> [Option<bool>; 3] {
    let render = app.sub_app(RenderApp).world();
    [native_skin_variant::<Opaque3d>(render, target), native_skin_variant::<Opaque3dPrepass>(render, target),
        native_skin_variant::<Shadow>(render, target)]
}

fn toggle_shared_layout(limits: Option<WgpuLimits>) {
    let mut app = start_app(limits);
    let world = app.world_mut();
    world.insert_resource(PointLightShadowMap { size: 128 });
    world.insert_resource(DirectionalLightShadowMap { size: 128 });
    let mut mesh = Mesh::from(Rectangle::new(0.44, 0.44));
    let vertex_count = mesh.count_vertices();
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[0u16; 4]; vertex_count]));
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1.0, 0.0, 0.0, 0.0]; vertex_count]);
    mesh.set_morph_targets(vec![MorphAttributes::new(Vec3::Y * 0.4, Vec3::ZERO, Vec3::ZERO); vertex_count]);
    let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        base_color: Color::srgb(1.0, 0.0, 0.0), unlit: true, ..default()
    });
    let inverse = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY]));
    let first_joint = world.spawn(Transform::from_xyz(-0.65, 0.0, 0.0)).id();
    let next_joint = world.spawn(Transform::from_xyz(0.70, 0.0, 0.0)).id();
    let skin = SkinnedMesh { inverse_bindposes: inverse.clone(), joints: vec![first_joint] };
    let replacement = SkinnedMesh { inverse_bindposes: inverse, joints: vec![next_joint] };
    let a = RenderLayers::layer(24);
    let b = RenderLayers::layer(25);
    let target = camera(world, a.clone(), 0, 0.0, false);
    let control_target = camera(world, b.clone(), 1, 0.0, false);
    world.spawn((DirectionalLight { shadow_maps_enabled: true, ..default() }, RenderLayers::from_layers(&[24, 25]),
        Transform::from_xyz(2.0, 4.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y)));
    let actor = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(material.clone()), MeshMorphWeights::Value { weights: vec![0.75] },
        NoFrustumCulling, NoAutomaticBatching, Transform::from_xyz(0.05, 0.0, 0.0), a, skin.clone())).id();
    let control = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(material), MeshMorphWeights::Value { weights: vec![0.55] },
        NoFrustumCulling, NoAutomaticBatching, Transform::from_xyz(0.38, 0.0, 0.0), b)).id();

    // 两种变体均通过真实视图预热；之后每个断言只推进切换所在的一帧。
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        app.update();
        if native_variants(&app, actor) == [Some(true); 3] && native_variants(&app, control) == [Some(false); 3] { break; }
        assert!(Instant::now() < deadline, "原生主通道、前置与阴影必须同时拥有正确的共用布局变体：{:?}/{:?}",
            native_variants(&app, actor), native_variants(&app, control));
    }
    let marker = |app: &App, target: &Handle<Image>| color_centroid(&read_rendered_image(app, target), 2).expect("这一实际帧丢失实例");
    let original = marker(&app, &target);
    let steady = marker(&app, &control_target);
    app.world_mut().entity_mut(actor).remove::<SkinnedMesh>();
    app.update();
    assert_eq!(native_variants(&app, actor), [Some(false); 3]);
    let rigid = marker(&app, &target);
    assert!(rigid.x - original.x > 8.0 && (rigid.y - original.y).abs() < 1.0);
    assert_eq!(marker(&app, &control_target), steady);

    app.world_mut().entity_mut(actor).insert(skin);
    app.update();
    assert_eq!(native_variants(&app, actor), [Some(true); 3]);
    assert_eq!(marker(&app, &target), original);
    assert_eq!(marker(&app, &control_target), steady);

    app.world_mut().entity_mut(actor).remove::<SkinnedMesh>().insert(replacement);
    app.update();
    assert_eq!(native_variants(&app, actor), [Some(true); 3]);
    let rebound = marker(&app, &target);
    assert!(rebound.x - rigid.x > 8.0 && (rebound.y - rigid.y).abs() < 1.0);
    assert_eq!(marker(&app, &control_target), steady);
    assert_eq!(app.world().get::<Mesh3d>(actor).unwrap().id(), mesh.id());
    assert_eq!(app.world().get::<Mesh3d>(control).unwrap().id(), mesh.id());
    let asset = app.world().resource::<Assets<Mesh>>().get(mesh.id()).unwrap();
    assert!(asset.contains_attribute(Mesh::ATTRIBUTE_JOINT_INDEX) && asset.has_morph_targets());
}

#[test]
#[ignore = "真实 GPU，普通 storage 设备同一 Mesh 的蒙皮/刚性变体切换"]
fn native_storage_shared_skin_layout_changes_on_the_first_frame() {
    toggle_shared_layout(None);
}

#[test]
#[ignore = "真实 GPU，无 storage 设备同一 Mesh 的蒙皮/刚性变体切换"]
fn native_uniform_shared_skin_layout_changes_on_the_first_frame() {
    toggle_shared_layout(Some(matrix_limits()));
}
