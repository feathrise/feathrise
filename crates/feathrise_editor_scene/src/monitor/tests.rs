//! 通过正式 F4 报告请求和 F3/F4 调度链，核对场景会话身份、解绑、热更新和旧目标恢复。

use super::*;
use feathrise_editor_monitor::{EditorMonitorPlugin, EditorSceneMonitorPage, report_request};
use feathrise_environment::vegetation::blade::{
    GpuBladeConfig, GpuBladeLodDebugDisabled, GpuBladePatch, GpuBladeProfileSlot,
};
use feathrise_environment::vegetation::{
    VegetationBladeLayer, VegetationLayerId, VegetationMeshInstance, VegetationMeshLodLevel,
    VegetationMeshLodNode, VegetationPrototypeId,
};
use feathrise_fps_display::{LodControlContent, LodControlState};
use feathrise_scene_content::{EnvironmentAppearance, SceneEnvironmentSource, SceneSkyMode, WorldEnvironmentProfile};

fn custom_session() -> crate::authoring::EditorAuthoringSession {
    use feathrise_scene_content::*;
    let mut draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
    let layers = [("project_meadow", SceneVegetationKind::Blade, 11, None),
        ("project_crystal", SceneVegetationKind::Mesh, 42, Some(52))].into_iter().map(|(id, kind, layer, prototype)| SceneVegetationLayer {
        id: id.into(), label: id.into(), kind, runtime_profile: Some(id.into()), runtime_layer_id: Some(layer), prototype_id: prototype,
        asset_path: "sample.glb".into(), density_source_path: format!("{id}.r8"), density_texture_path: format!("{id}.ktx2"),
        resolution: [2; 2], spacing_meters: 1.0, scale_range: [1.0; 2], max_instances: 4, seed: 1,
    }).collect::<Vec<_>>();
    let authoring: SceneVegetationAuthoring = serde_json::from_value(serde_json::json!({
        "groups": [{"id":"base", "label":"测试组", "mode":"additive", "output_merge":"maximum"}],
        "layers": layers.iter().map(|layer| serde_json::json!({
            "id": format!("author-{}", layer.id), "label": layer.label, "group_id":"base", "output_layer_id":layer.id,
            "density_source_path": format!("author-{}.r8",layer.id), "resolution":[2,2]
        })).collect::<Vec<_>>()
    })).unwrap();
    authoring.validate(&layers).unwrap();
    draft.vegetation = Some(SceneVegetationAsset { schema_version: feathrise_scene_content::SCENE_SCHEMA_VERSION, scene_id: draft.scene_id.clone(), layers, authoring: Some(authoring) });
    crate::authoring::EditorAuthoringSession { draft: Some(draft), ..Default::default() }
}

fn report_app(session: EditorAuthoringSession) -> App {
    let mut app = App::new();
    app.insert_resource(session)
        .init_resource::<SceneEditorState>()
        .init_resource::<VegetationPreviewState>()
        .init_resource::<WaterPreviewState>()
        .init_resource::<WeatherState>()
        .init_resource::<WeatherDebugOverride>()
        .add_observer(refresh_report);
    app
}

fn render_report(app: &mut App, page: EditorSceneMonitorPage) -> String {
    let world = app.world_mut();
    let text = world.spawn(Text::default()).id();
    world.trigger(report_request(text, page));
    world.get::<Text>(text).unwrap().as_str().to_owned()
}

#[test]
fn custom_selected_blade_and_mesh_have_real_reports_without_game_bindings() {
    let mut session = custom_session();
    session.draft.as_mut().unwrap().vegetation.as_mut().unwrap().authoring.as_mut().unwrap().layers[1].label = "洞穴水晶·手绘层".into();
    let mut app = report_app(session);
    for (index, page, id, label) in [
        (0, EditorSceneMonitorPage::OrdinaryGrass, "project_meadow", "叶片植被"),
        (1, EditorSceneMonitorPage::Trees, "project_crystal", "网格植被"),
    ] {
        app.world_mut().resource_mut::<SceneEditorState>().selected_vegetation_layer = index;
        let report = render_report(&mut app, page);
        assert!(report.contains(id));
        assert!(report.contains("当前选中预设"));
        assert!(report.starts_with(label));
        if index == 1 { assert!(report.contains("洞穴水晶·手绘层 [author-project_crystal]")); }
    }
    assert!(!render_report(&mut app, EditorSceneMonitorPage::Shrubs).contains("project_crystal"));
}

#[test]
fn explicit_project_page_binding_takes_precedence_over_current_selection() {
    let mut app = report_app(custom_session());
    let mut bindings = LodControlPresetBindings::default();
    bindings.bind(LodControlContent::Wheat, "project_meadow");
    app.insert_resource(bindings);
    app.world_mut().resource_mut::<SceneEditorState>().selected_vegetation_layer = 1;
    assert!(render_report(&mut app, EditorSceneMonitorPage::Wheat).contains("project_meadow"));
    app.world_mut().resource_mut::<SceneEditorState>().selected_vegetation_layer = 0;
    assert!(!render_report(&mut app, EditorSceneMonitorPage::OrdinaryGrass).contains("project_meadow"));
    assert!(render_report(&mut app, EditorSceneMonitorPage::Wheat).contains("project_meadow"));
}

#[test]
fn environment_report_reads_shared_appearance_from_the_authoring_library() {
    let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    draft.manifest.environment.source = SceneEnvironmentSource::Shared("rain".into());
    draft.manifest.environment.skybox_path = Some("skyboxes/old.ktx2".into());
    let weather = draft.manifest.environment.weather;
    let session = EditorAuthoringSession { draft: Some(draft), ..Default::default() };
    let mut global = GlobalEnvironmentAuthoringState::default();
    global.draft.library.default_profile_id = "rain".into();
    global.draft.library.profiles_mut().insert("rain".into(), WorldEnvironmentProfile {
        name: "雨天外观".into(),
        appearance: EnvironmentAppearance {
            sky_mode: SceneSkyMode::Skybox,
            skybox_path: Some("skyboxes/rain.ktx2".into()),
            environment_diffuse_intensity: 42.0,
            ..Default::default()
        },
    });
    let mut app = report_app(session);
    app.insert_resource(global);
    let report = render_report(&mut app, EditorSceneMonitorPage::Environment);
    assert!(report.contains("共享方案 · 雨天外观"));
    assert!(report.contains("skyboxes/rain.ktx2"));
    assert!(!report.contains("skyboxes/old.ktx2"));
    assert!(report.contains("漫反射补光 42.0"));
    assert!(report.contains(weather.region.display_name()));
    assert!(report.contains(weather.climate.display_name()));
}

/// 构造一个指定profile槽和档位的最小真实GPU叶片窗口。
fn blade_patch(slot: GpuBladeProfileSlot, level: u32) -> GpuBladePatch {
    GpuBladePatch::square(Vec3::ZERO, 16.0, 4, level + 1)
        .with_lod_level(level)
        .with_vegetation_config(GpuBladeConfig::new(slot, 1.0, 0.5, 0.8, 0.03)) // 包围值不参与逐档判断，但通过正式公开配置接口写入槽号。
} // 完成测试草窗构造器。

#[test]
fn custom_selected_layers_obey_lod_and_switching_restores_the_previous_layer() {
    let mut app = App::new();
    app.init_resource::<SceneEditorState>()
        .init_resource::<LodControlState>()
        .insert_resource(custom_session())
        .add_plugins(EditorMonitorPlugin);
    install(&mut app);
    let blade = app.world_mut().spawn((blade_patch(GpuBladeProfileSlot::SLOT_0, 2), VegetationBladeLayer(VegetationLayerId(11)))).id();
    let root = app.world_mut().spawn(VegetationMeshInstance { layer: VegetationLayerId(42), prototype: VegetationPrototypeId(52), instance_id: 1 }).id();
    let mesh = app.world_mut().spawn((VegetationMeshLodNode { level: VegetationMeshLodLevel(2), part_id: 0, billboard: false }, Visibility::Inherited, ChildOf(root))).id();
    app.world_mut().resource_mut::<LodControlState>().solo(LodControlContent::OrdinaryGrass, 0);
    app.world_mut().resource_mut::<LodControlState>().solo(LodControlContent::Trees, 0);
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_some());
    assert_eq!(app.world().get::<Visibility>(mesh), Some(&Visibility::Inherited));
    app.world_mut().resource_mut::<SceneEditorState>().selected_vegetation_layer = 1;
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_none());
    assert_eq!(app.world().get::<Visibility>(mesh), Some(&Visibility::Hidden));
    app.world_mut().resource_mut::<SceneEditorState>().selected_vegetation_layer = 0;
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_some());
    assert_eq!(app.world().get::<Visibility>(mesh), Some(&Visibility::Inherited));
}

fn diagnostic_registry(prototype: u64) -> feathrise_scene_content::VegetationPresetRegistry {
    use feathrise_scene_content::*;
    let catalog: VegetationPresetCatalogAsset = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/vegetation_presets.vegetation_presets.json"))).unwrap();
    let mut blade = catalog.presets.iter().find(|preset| preset.kind() == SceneVegetationKind::Blade).unwrap().clone();
    blade.id = "project_meadow".into(); blade.aliases.clear(); blade.runtime_layer_id = Some(11);
    let mut mesh = catalog.presets.iter().find(|preset| preset.kind() == SceneVegetationKind::Mesh).unwrap().clone();
    mesh.id = "project_crystal".into(); mesh.aliases.clear(); mesh.runtime_layer_id = Some(42); mesh.prototype_id = Some(prototype);
    let mut other = mesh.clone(); other.id = "project_other".into(); other.output_id = "other_output".into();
    other.runtime_layer_id = Some(43); other.prototype_id = Some(53);
    let presets = if prototype == 53 { vec![blade, mesh] } else { vec![blade, mesh, other] };
    VegetationPresetRegistry { catalog: Default::default(), revision: prototype,
        resolved: ResolvedVegetationPresetCatalog::build(&VegetationPresetCatalogAsset {
            schema_version: VEGETATION_PRESET_SCHEMA_VERSION, presets }).unwrap(), last_error: None }
}

fn diagnostic_mesh(world: &mut World, layer: u64, prototype: u64) -> Entity {
    use feathrise_environment::vegetation::VegetationMeshRenderIdentity;
    let root = world.spawn(VegetationMeshInstance { layer: VegetationLayerId(layer),
        prototype: VegetationPrototypeId(prototype), instance_id: 1 }).id();
    world.spawn((VegetationMeshLodNode { level: VegetationMeshLodLevel(2), part_id: 0, billboard: false },
        VegetationMeshRenderIdentity { layer: VegetationLayerId(layer), prototype: VegetationPrototypeId(prototype),
            level: VegetationMeshLodLevel(2), part_id: 0, billboard: false }, Visibility::Inherited, ChildOf(root))).id()
}

fn diagnostic_app() -> App {
    let mut app = App::new();
    app.add_plugins(feathrise_fps_display::FpsDisplayPlugin)
        .insert_resource(SceneEditorState { selected_vegetation_layer: 1, ..Default::default() })
        .insert_resource(custom_session())
        .insert_resource(diagnostic_registry(52));
    // 安装真正的SDK与作者PostUpdate链，只跑该调度，不创建窗口或启动无关资源采样。
    app.add_plugins(EditorMonitorPlugin);
    install(&mut app);
    for content in [LodControlContent::OrdinaryGrass, LodControlContent::Trees, LodControlContent::Shrubs] {
        app.world_mut().resource_mut::<LodControlState>().solo(content, 0);
    }
    app
}

#[test]
fn binding_redirect_and_removal_restore_old_targets_before_current_author_lod() {
    let mut app = diagnostic_app();
    let mut bindings = LodControlPresetBindings::default();
    bindings.bind(LodControlContent::OrdinaryGrass, "project_meadow");
    bindings.bind(LodControlContent::Shrubs, "project_crystal");
    app.insert_resource(bindings);
    let blade = app.world_mut().spawn((blade_patch(GpuBladeProfileSlot::SLOT_0, 2), VegetationBladeLayer(VegetationLayerId(11)))).id();
    let current = diagnostic_mesh(app.world_mut(), 42, 52);
    let other = diagnostic_mesh(app.world_mut(), 43, 53);
    let unrelated = diagnostic_mesh(app.world_mut(), 44, 54);
    *app.world_mut().get_mut::<Visibility>(unrelated).unwrap() = Visibility::Hidden;
    let extended = diagnostic_mesh(app.world_mut(), 42, 52);
    app.world_mut().get_mut::<feathrise_environment::vegetation::VegetationMeshRenderIdentity>(extended).unwrap().level = VegetationMeshLodLevel(4);
    app.world_mut().get_mut::<VegetationMeshLodNode>(extended).unwrap().level = VegetationMeshLodLevel(4);
    *app.world_mut().get_mut::<Visibility>(extended).unwrap() = Visibility::Hidden;
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_some());
    assert_eq!(app.world().get::<Visibility>(current), Some(&Visibility::Hidden));
    assert_eq!(app.world().get::<Visibility>(other), Some(&Visibility::Inherited));
    app.world_mut().resource_mut::<LodControlPresetBindings>().bind(LodControlContent::Shrubs, "project_other");
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(app.world().get::<Visibility>(current), Some(&Visibility::Hidden)); // 已转成通用选中层，不能被SDK晚到归还覆盖。
    assert_eq!(app.world().get::<Visibility>(other), Some(&Visibility::Hidden));
    app.world_mut().remove_resource::<LodControlPresetBindings>();
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_none());
    assert_eq!(app.world().get::<Visibility>(current), Some(&Visibility::Hidden));
    assert_eq!(app.world().get::<Visibility>(other), Some(&Visibility::Inherited));
    assert_eq!(app.world().get::<Visibility>(unrelated), Some(&Visibility::Hidden));
    assert_eq!(app.world().get::<Visibility>(extended), Some(&Visibility::Hidden)); // 四档控件不接管扩展档，包括解绑恢复。
    app.world_mut().resource_mut::<SceneEditorState>().selected_vegetation_layer = 0;
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_some());
    assert_eq!(app.world().get::<Visibility>(current), Some(&Visibility::Inherited));
}

#[test]
fn catalog_hot_reload_does_not_reveal_previous_author_preview() {
    let mut app = diagnostic_app();
    let mut bindings = LodControlPresetBindings::default();
    bindings.bind(LodControlContent::Trees, "project_crystal");
    app.insert_resource(bindings);
    let current = diagnostic_mesh(app.world_mut(), 42, 52);
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(app.world().get::<Visibility>(current), Some(&Visibility::Hidden));
    app.insert_resource(diagnostic_registry(53)); // 新原型就绪前，作者保留原正式预览与原逐档设置。
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(app.world().get::<Visibility>(current), Some(&Visibility::Hidden));
    app.world_mut().remove_resource::<feathrise_scene_content::VegetationPresetRegistry>();
    app.world_mut().run_schedule(PostUpdate);
    assert_eq!(app.world().get::<Visibility>(current), Some(&Visibility::Hidden));
}

#[test]
fn f3_only_binding_takes_over_generic_author_target_without_being_restored() {
    let mut app = diagnostic_app();
    app.world_mut().resource_mut::<SceneEditorState>().selected_vegetation_layer = 0;
    let blade = app.world_mut().spawn((blade_patch(GpuBladeProfileSlot::SLOT_0, 2), VegetationBladeLayer(VegetationLayerId(11)))).id();
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_some());

    let mut bindings = LodControlPresetBindings::default();
    bindings.bind(LodControlContent::WetlandGrass, "project_meadow");
    app.insert_resource(bindings);
    app.world_mut().resource_mut::<LodControlState>().solo(LodControlContent::WetlandGrass, 1);
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_some()); // F4退出旧目标不能覆盖F3专用页的本帧结果。
    app.world_mut().resource_mut::<LodControlState>().enable_all(LodControlContent::WetlandGrass);
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_none()); // F4旧通用掩码不能重新关闭F3接管的目标。
    app.world_mut().remove_resource::<LodControlPresetBindings>();
    app.world_mut().run_schedule(PostUpdate);
    assert!(app.world().get::<GpuBladeLodDebugDisabled>(blade).is_some()); // 解绑后重新由当前通用作者页接管。
}
