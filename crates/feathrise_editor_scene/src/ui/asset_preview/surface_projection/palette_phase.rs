//! 蒙皮分片的排序与可见性探针；生产接入前必须证明原生各渲染通道保持一致。

#[cfg(test)]
mod tests {
    use bevy::{
        camera::{Camera, primitives::Frustum, visibility::{check_visibility_cpu_culling,
            InheritedVisibility, NoFrustumCulling, RenderLayers, ViewVisibility, VisibilityClass, VisibleEntities,
            VisibleMeshEntities}},
        core_pipeline::core_3d::{Transparent3d, TransparentSortingInfo3d},
        ecs::system::RunSystemOnce,
        light::{SpotLight, check_point_light_mesh_visibility, cluster::ClusterVisibilityClass},
        mesh::Mesh3d,
        pbr::{DrawMaterial, Transmissive3d},
        prelude::*,
        render::{render_phase::{Draw, DrawFunctionId, DrawFunctions, PhaseItemExtraIndex, RenderCommandState, SortedRenderPhase},
            render_resource::CachedRenderPipelineId, sync_world::MainEntity},
    };
    use std::any::TypeId;

    /// 辅助分片仍是 Mesh3d，单独分类只阻止它作为相机主通道的独立透明排序项。
    #[derive(Component)]
    struct PaletteAuxiliary;

    fn auxiliary_class() -> VisibilityClass {
        let mut class = VisibilityClass::default();
        class.push(TypeId::of::<PaletteAuxiliary>());
        class
    }

    #[test]
    fn camera_auxiliary_class_keeps_mesh_visible_and_light_shadow_candidates() {
        let mut app = App::new();
        app.add_plugins(bevy::app::TaskPoolPlugin::default());
        let world = app.world_mut();
        let camera = world.spawn((Camera::default(), Frustum::default(), VisibleEntities::default(),
            RenderLayers::layer(0))).id();
        let other_camera = world.spawn((Camera::default(), Frustum::default(), VisibleEntities::default(),
            RenderLayers::layer(1))).id();
        let auxiliary = world.spawn((Mesh3d::default(), GlobalTransform::IDENTITY,
            InheritedVisibility::VISIBLE, ViewVisibility::HIDDEN, auxiliary_class(), NoFrustumCulling,
            RenderLayers::layer(0))).id();
        let mut normal_class = VisibilityClass::default();
        normal_class.push(TypeId::of::<Mesh3d>());
        let representative = world.spawn((Mesh3d::default(), GlobalTransform::IDENTITY,
            InheritedVisibility::VISIBLE, ViewVisibility::HIDDEN, normal_class, NoFrustumCulling,
            RenderLayers::layer(0))).id();
        world.run_system_once(check_visibility_cpu_culling).unwrap();
        let main = world.get::<VisibleEntities>(camera).unwrap();
        assert!(main.get(TypeId::of::<PaletteAuxiliary>()).contains(&auxiliary));
        assert!(!main.get(TypeId::of::<Mesh3d>()).contains(&auxiliary));
        assert!(main.get(TypeId::of::<Mesh3d>()).contains(&representative));
        assert!(world.get::<ViewVisibility>(auxiliary).unwrap().get(), "原生蒙皮与网格提取依赖 ViewVisibility");
        assert!(!world.get::<VisibleEntities>(other_camera).unwrap().get(TypeId::of::<PaletteAuxiliary>()).contains(&auxiliary));

        let spot = world.spawn((SpotLight { shadow_maps_enabled: true, ..default() },
            GlobalTransform::IDENTITY, Frustum::default(), VisibleMeshEntities::default(), RenderLayers::layer(0))).id();
        world.get_mut::<VisibleEntities>(camera).unwrap().entities
            .entry(TypeId::of::<ClusterVisibilityClass>()).or_default().push(spot);
        world.run_system_once(check_point_light_mesh_visibility).unwrap();
        let shadow = &world.get::<VisibleMeshEntities>(spot).unwrap().entities;
        assert!(shadow.contains(&representative));
        assert!(shadow.contains(&auxiliary), "光源阴影仍应看到辅助 Mesh3d");
    }

    fn transparent(entity: Entity, distance: f32) -> Transparent3d {
        Transparent3d { sorting_info: TransparentSortingInfo3d::AlwaysOnTop, distance,
            pipeline: CachedRenderPipelineId::INVALID, entity: (Entity::PLACEHOLDER, MainEntity::from(entity)),
            draw_function: DrawFunctionId(1), batch_range: 0..1, extra_index: PhaseItemExtraIndex::None, indexed: true }
    }

    #[test]
    fn replacing_only_the_representative_draw_preserves_equal_depth_order() {
        let mut world = World::new();
        let a = world.spawn_empty().id();
        let original = world.spawn_empty().id();
        let b = world.spawn_empty().id();
        let mut phase = SortedRenderPhase::<Transparent3d>::default();
        for entity in [a, original, b] { phase.add_retained(transparent(entity, 1.)); }
        phase.sort();
        let key = (Entity::PLACEHOLDER, MainEntity::from(original));
        let before: Vec<_> = phase.items.keys().copied().collect();
        // 在原实体的现有 phase 项上换 draw，不移除其他实体，也不增加透射步骤。
        let item = phase.items.get_mut(&key).unwrap();
        let native = item.draw_function;
        item.draw_function = DrawFunctionId(2);
        assert_eq!(phase.items.keys().copied().collect::<Vec<_>>(), before);
        phase.items.get_mut(&key).unwrap().draw_function = native;
        phase.sort();
        assert_eq!(phase.items.keys().copied().collect::<Vec<_>>(), before);
    }

    #[test]
    fn transmissive_phase_counts_only_the_original_sorting_item() {
        let mut phase = SortedRenderPhase::<Transmissive3d>::default();
        let main = MainEntity::from(Entity::from_raw_u32(1).unwrap());
        phase.add_retained(Transmissive3d { sorting_info: TransparentSortingInfo3d::AlwaysOnTop,
            distance: 0., pipeline: CachedRenderPipelineId::INVALID, entity: (Entity::PLACEHOLDER, main),
            draw_function: DrawFunctionId(1), batch_range: 0..1, extra_index: PhaseItemExtraIndex::None,
            indexed: true });
        assert_eq!(phase.items.len(), 1, "内部绘制分片不能成为额外折射步骤");
    }

    #[test]
    fn native_command_state_prepares_without_relocking_the_phase_registry() {
        let mut world = World::new();
        world.init_resource::<DrawFunctions<Transparent3d>>();
        let mut native = RenderCommandState::<Transparent3d, DrawMaterial>::new(&mut world);
        // Bevy 调用 Draw 时已持有注册表写锁；独立命令状态不能再取该锁。
        let _phase_registry = world.resource::<DrawFunctions<Transparent3d>>().write();
        native.prepare(&world);
    }
}
