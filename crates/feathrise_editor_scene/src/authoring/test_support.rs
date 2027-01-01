//! 仅测试特性开放的中性场景夹具与受限观测口；不把旧游戏测试或整个作者模块编入依赖。

use super::{EditorAuthoringSession, EditorCommand, EditorSceneDraft, HistoryStack};
use feathrise_scene_content::{
    SceneId, SceneManifestAsset, ScenePlacementsAsset, ScenePortalsAsset,
    SceneTerrainKind,
};
use feathrise_terrain::{TerrainMeshInput, build_terrain_editing_index};
use std::sync::Arc;

/// 只装作者系统的裸 App 不经过 GameScenePlugin，仍用同一生成器处理初次预览及之后的重建。
#[cfg(test)]
pub(crate) fn placement_app() -> bevy::prelude::App {
    let mut app = bevy::prelude::App::new();
    app.insert_resource(feathrise_scene::BuiltinMeshBuilder(feathrise_scene_facade::editable_mesh_mesh));
    app
}

/// 画布停放及编译回执回归共用同一张四乘四的地形植被作者图。
#[cfg(test)]
pub(crate) fn vegetation_fixture(
    draft: &crate::authoring::EditorSceneDraft,
) -> feathrise_scene_content::SceneVegetationAsset {
    use feathrise_scene_content::*;
    let folder = draft.terrain_folder();
    SceneVegetationAsset {
        schema_version: SCENE_SCHEMA_VERSION,
        scene_id: draft.scene_id.clone(),
        layers: vec![SceneVegetationLayer {
            id: "grass".into(),
            label: "草".into(),
            kind: SceneVegetationKind::Blade,
            runtime_profile: Some("ordinary_grass".into()),
            runtime_layer_id: Some(1),
            prototype_id: None,
            asset_path: "grass.glb".into(),
            density_source_path: format!("{folder}/vegetation/grass.r8"),
            density_texture_path: format!("{folder}/vegetation/grass.ktx2"),
            resolution: [4, 4],
            spacing_meters: 1.0,
            scale_range: [1.0, 1.0],
            max_instances: 16,
            seed: 1,
        }],
        authoring: Some(SceneVegetationAuthoring {
            groups: vec![SceneVegetationAuthorGroup {
                id: "base".into(),
                label: "基础组".into(),
                mode: SceneVegetationAuthorGroupMode::Additive,
                output_merge: SceneVegetationOutputMergeMode::Maximum,
                capacity: 1.0,
                claim_threshold: 0.0,
                selection_seed: 1,
                selection_cell_meters: 1.0,
                enabled: true,
            }],
            layers: vec![SceneVegetationAuthorLayer {
                id: "author".into(),
                label: "作者草".into(),
                group_id: "base".into(),
                output_layer_id: "grass".into(),
                density_source_path: format!("{folder}/vegetation/author.r8"),
                resolution: [4, 4],
                enabled: true,
                locked: false,
                opacity: 1.0,
                priority: 0,
                weight: 1.0,
            }],
        }),
    }
}

/// 共用正式 serde 清单的可选字段默认值，测试只补自己的地形规格。
pub(crate) fn test_gltf_scene_manifest(id: &SceneId, name: &str, terrain_path: &str) -> SceneManifestAsset {
    let mut manifest: SceneManifestAsset = serde_json::from_value(serde_json::json!({
        "schema_version": feathrise_scene_content::SCENE_SCHEMA_VERSION,
        "id": id,
        "display_name": name,
        "runtime_scene": "data_driven",
        "world_min": [0.0, 0.0],
        "world_max": [10.0, 10.0],
        "default_spawn": [5.0, 0.0, 5.0],
    })).expect("测试场景清单应符合公开格式");
    manifest.terrain.kind = SceneTerrainKind::Gltf;
    manifest.terrain.glb_path = terrain_path.to_owned();
    manifest.terrain.resolution = [11, 11];
    manifest
}

/// 其他作者域测试共用的11×11动态GLB草稿夹具。
pub fn test_heightfield_draft(heights: Arc<Vec<u16>>) -> EditorSceneDraft {
    assert_eq!(heights.len(), 121);
    let scene_id = SceneId("EDGE-TEST".to_owned());
    let positions = (0..11)
        .flat_map(|z| {
            let heights = Arc::clone(&heights);
            (0..11).map(move |x| [x as f32, heights[z * 11 + x] as f32, z as f32])
        })
        .collect::<Vec<_>>();
    let mut indices = Vec::with_capacity(600);
    for z in 0..10u32 {
        for x in 0..10u32 {
            let nw = z * 11 + x;
            indices.extend_from_slice(&[nw, nw + 11, nw + 1, nw + 1, nw + 11, nw + 12]);
        }
    }
    let mesh = TerrainMeshInput { positions, indices };
    let editing_index = build_terrain_editing_index(&mesh).expect("测试GLB必须建立拓扑索引");
    let mut manifest = test_gltf_scene_manifest(&scene_id, "边界笔刷测试", "scenes/EDGE-TEST/terrain/terrain.glb");
    manifest.terrain.height_scale = u16::MAX as f32;
    EditorSceneDraft {
        scene_id: scene_id.clone(),
        domain: None,
        motion: Default::default(),
        preserved_asset_paths: Default::default(),
        folder: "scenes/EDGE-TEST".to_owned(),
        placement_glb_hash: None,
        placement_json_hash: None,
        manifest_hash: None,
        recovered_placements: false,
        pruned_unrecoverable: false,
        scene_index_name: None,
        object_folders: Default::default(),
        source_glb_edits: Default::default(),
        glb_deletions: Default::default(),
        water_asset_path: "scenes/EDGE-TEST/water.scene_water.json".to_owned(),
        terrain_ground: None,
        terrain_documents: Default::default(),
        manifest,
        placements: ScenePlacementsAsset {
            scene_id: scene_id.clone(),
            ..Default::default()
        },
        portals: ScenePortalsAsset {
            scene_id,
            ..Default::default()
        },
        terrain_mesh: Some(Arc::new(mesh)),
        terrain_editing_index: Some(Arc::new(editing_index)),
        terrain_source_sha256: Some([7; 32]),
        terrain_overwrite_authorized_sha256: None,
        heights: Some(heights),
        surface: None,
        puddle_mask: None,    // 尚未加载或创建独立R8作者源。
        puddles_dirty: false, // 未编辑积水不增加额外保存责任。
        surface_weights: None,
        surface_indices: None,
        vegetation: None,
        vegetation_densities: Default::default(),
        vegetation_nonzero_layers: Default::default(),
        vegetation_density_stats: Default::default(),
        vegetation_author_densities: Default::default(),
        vegetation_conflicts: Default::default(),
        water: None,
        water_masks: Default::default(),
        boundaries: None,
        boundary_catalog_path: None,
        terrain_dirty: false,
        surface_dirty: false,
        vegetation_dirty_layers: Default::default(),
        vegetation_author_dirty_layers: Default::default(),
        water_dirty_layers: Default::default(),
        environment_dirty: false,
        water_catalog_registration_required: false,
        water_registration_source_hash: None, // GLB夹具没有旧Clipmap水域补登记责任。
        vegetation_registration_source_hash: None, // GLB夹具没有旧Clipmap补登记责任。
        boundary_catalog_registration_required: false,
        boundaries_dirty: false,
    }
}

/// 当前高度地形的已采用查询夹具；作者后端为Clipmap，承托仍由真实三角面查询。
/// 只验证通用交互的测试无需写稀疏页，不能把中性GLB夹具当成已就绪地形。
pub fn test_clipmap_draft(heights: Arc<Vec<u16>>, revision: u64) -> EditorSceneDraft {
    let mut draft = test_heightfield_draft(heights);
    draft.manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
    draft.manifest.terrain.height_path = Some("scenes/EDGE-TEST/terrain/height.sparse.json".into());
    draft.manifest.terrains = Some(draft.manifest.terrain_objects_for_edit());
    refresh_test_clipmap_ground(&mut draft, revision);
    draft
}

/// 模拟同代来源到达或缺失时同时更换真实查询；仅改旧heights不能撤销已采用快照。
pub fn refresh_test_clipmap_ground(draft: &mut EditorSceneDraft, revision: u64) {
    use bevy::prelude::Vec3;
    let Some(heights) = draft.heights.as_ref() else {
        draft.terrain_ground = None;
        return;
    };
    let source = draft.terrain_manifest();
    let [width, height] = source.terrain.resolution;
    assert_eq!(heights.len(), width as usize * height as usize);
    let mut mesh = TerrainMeshInput {
        positions: Vec::with_capacity(heights.len()),
        indices: Vec::with_capacity(((width - 1) * (height - 1) * 6) as usize),
    };
    for z in 0..height {
        for x in 0..width {
            let y = source.terrain.base_height
                + heights[(z * width + x) as usize] as f32 / u16::MAX as f32
                    * source.terrain.height_scale;
            mesh.positions.push([
                source.world_min[0] + (source.world_max[0] - source.world_min[0]) * x as f32 / (width - 1) as f32,
                y,
                source.world_min[1] + (source.world_max[1] - source.world_min[1]) * z as f32 / (height - 1) as f32,
            ]);
            if x + 1 < width && z + 1 < height {
                let nw = z * width + x;
                mesh.indices.extend_from_slice(&[nw, nw + width, nw + 1, nw + 1, nw + width, nw + width + 1]);
            }
        }
    }
    let collider = avian3d::prelude::Collider::trimesh(
        mesh.positions.iter().copied().map(Vec3::from_array).collect(),
        mesh.indices.chunks_exact(3).map(|triangle| [triangle[0], triangle[1], triangle[2]]).collect(),
    );
    let objects = draft.manifest.terrain_objects_for_edit();
    assert_eq!(objects.len(), 1, "规则高度夹具只支持一个独立地形");
    let mut ground = super::terrain_ground::TerrainGroundSnapshot::test_meshes(
        draft.scene_id.clone(), &objects, collider,
    );
    Arc::get_mut(&mut ground).unwrap().revision = revision;
    draft.terrain_ground = Some(ground);
    draft.terrain_editing_index = Some(Arc::new(build_terrain_editing_index(&mesh).unwrap()));
    draft.terrain_mesh = Some(Arc::new(mesh));
}

/// 只轮询正式贴地系统；后台批次完整返回前不预先标记完成或执行无关输入系统。
#[cfg(test)]
pub(crate) fn drive_test_follow_to_completion(
    app: &mut bevy::prelude::App,
) -> super::PlacementGroundingReadiness {
    use bevy::ecs::system::RunSystemOnce;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.world_mut().run_system_once(super::reconcile_following_placements).unwrap();
        let session = app.world().resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().unwrap();
        let readiness = app.world().resource::<super::PlacementTerrainFollowState>().readiness_for(
            &draft.scene_id, session.terrain_revision, session.placement_structure_revision,
            draft.placements.placements.len(),
        );
        if !matches!(readiness, super::PlacementGroundingReadiness::Waiting { .. }) {
            return readiness;
        }
        assert!(std::time::Instant::now() < deadline, "真实贴地worker未完整归还测试槽");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// 跨 crate 回归只设置历史前缀，不能直接访问或替换普通编辑器画布容器。
pub fn set_scoped_history(draft: &mut EditorSceneDraft, count: usize) {
    draft.terrain_documents.scoped_through = count;
}
pub fn scoped_history(draft: &EditorSceneDraft) -> usize {
    draft.terrain_documents.scoped_through
}

/// 运行停放前同一个文档转场门，供实际外部消费者检查当帧输入事实的发布顺序。
pub fn scene_document_gate_busy(world: &mut bevy::prelude::World) -> bool {
    use bevy::ecs::system::RunSystemOnce;
    world
        .run_system_once(
            |transition: crate::ui::scene_documents::SceneDocumentTransition| transition.busy(),
        )
        .unwrap()
}

/// 安装原主地形身份，使私有作者回归仍覆盖真实的画布历史包装。
pub fn activate_primary_terrain(
    draft: &mut EditorSceneDraft,
) -> feathrise_scene_content::TerrainId {
    let object = draft.manifest.terrain_objects_for_edit()[0].clone();
    let id = object.id.clone();
    draft.manifest.terrains = Some(Arc::from([object.clone()]));
    draft.terrain_documents.active = Some(super::terrain_documents::TerrainDocumentIdentity {
        manifest: object.source_manifest(&draft.manifest),
        definition: Arc::new(object),
        folder: draft.folder.clone(),
    });
    id
}
pub fn scope_terrain_history(session: &mut EditorAuthoringSession) {
    super::terrain_documents::scope_history(session);
}

/// 使用真正的保存门和场景入口；测试接口不公开它们内部的全部任务和环境资源。
pub fn needs_save_before_scene_switch(
    session: &EditorAuthoringSession,
    editor: &crate::resources::SceneEditorState,
) -> bool {
    session.needs_save_before_scene_switch(editor, &super::GlobalEnvironmentAuthoringState::default())
}
pub fn request_selected_scene_entry(
    editor: &mut crate::resources::SceneEditorState,
    catalog: &feathrise_scene_content::SceneCatalogAsset,
    session: &EditorAuthoringSession,
) {
    crate::ui::rows::request_selected_scene_entry(
        editor,
        &crate::resources::SceneDeletionTask::default(),
        Some(catalog),
        session,
        &super::GlobalEnvironmentAuthoringState::default(),
        false,
    );
}

/// 与插件使用同一退役系统，私有UI回归不再维持一份角色专属后台析构器。
pub fn poll_authoring_retirement(retirement: bevy::prelude::ResMut<super::AuthoringRetirement>) {
    super::retirement::poll(retirement);
}

/// 只排入真实碰撞查询，不制造命中值；冻结与普通点击相同的场景、相机和作者身份。
pub fn queue_ground_click(
    world: &mut bevy::prelude::World,
    origin: bevy::prelude::Vec3,
    direction: bevy::prelude::Vec3,
) {
    use super::terrain_ground::{
        CursorGroundSnapshot, CursorIdentity, CursorRay, TerrainGroundCursor,
    };
    use bevy::prelude::*;
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().expect("点击夹具须先装载场景");
    let editor = world.resource::<crate::resources::SceneEditorState>();
    let identity = CursorIdentity {
        wall_epoch: None,
        scene_id: draft.scene_id.clone(),
        revision: session.revision,
        tool: editor.tool,
        asset: None,
        terrain_revision: session.terrain_revision,
        ground_snapshot: draft
            .terrain_ground
            .as_ref()
            .map(CursorGroundSnapshot::capture),
        asset_target: None,
        portal: None,
        camera: Mat4::IDENTITY,
        camera_entity: Entity::PLACEHOLDER,
        projection: Mat4::IDENTITY,
        view: editor.view,
        orthographic: false,
        extent: 40.0_f32.to_bits(),
        size: UVec2::new(600, 400),
        visibility: Arc::as_ptr(&editor.terrain_hidden) as usize,
        relocation: None,
        translation_snap: None,
    };
    let ray = CursorRay {
        origin,
        direction,
        epoch: 1,
    };
    world.init_resource::<TerrainGroundCursor>();
    let mut ground = world.resource_mut::<TerrainGroundCursor>();
    ground.ray = Some(ray);
    ground.identity = Some(identity.clone());
    ground.capture_click(identity, ray, None);
}
pub fn poll_ground_cursor(world: &mut bevy::prelude::World) {
    super::terrain_ground::cursor_for_tests(world);
}
pub fn ground_click_ready(world: &bevy::prelude::World) -> bool {
    world
        .resource::<super::terrain_ground::TerrainGroundCursor>()
        .click_terrain
        .is_some()
}

/// 私有作者回归安装真实导航消费者，仍由普通场景读取统一鼠标所有权事实。
pub fn install_viewport_navigation(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    app.init_resource::<super::WaterNetworkEditState>()
        .init_resource::<crate::viewport::navigation::ViewportNavigationState>()
        .add_systems(
            Update,
            crate::viewport::control_editor_viewport
                .after(crate::game_authoring::scene_interaction::SceneInteractionAdoption),
        );
}

/// 给无窗口测试安装与实际文档画布相同的渲染层、UI 栈和按下位置换算。
#[cfg(test)]
pub(crate) fn pointer_canvas(app: &mut bevy::prelude::App, canvas: bevy::prelude::Entity) -> bevy::prelude::Entity {
    use bevy::{
        app::{HierarchyPropagatePlugin, PropagateSet}, camera::RenderTarget, prelude::*,
        ui::{UiStack, update::propagate_ui_target_cameras}, window::{PrimaryWindow, WindowRef},
    };
    use crate::viewport::components::{ViewportHost, ViewportSurface};
    app.init_resource::<UiScale>()
        .add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate))
        .configure_sets(PostUpdate, PropagateSet::<ComputedUiTargetCamera>::default().after(propagate_ui_target_cameras))
        .add_systems(PostUpdate, propagate_ui_target_cameras);
    let world = app.world_mut();
    let window = world.spawn((Window::default(), PrimaryWindow)).id();
    let target = RenderTarget::Window(WindowRef::Entity(window));
    let camera = world.spawn((Camera::default(), target)).id();
    let layout = || (Node::default(), UiTargetCamera(camera), UiGlobalTransform::from_xy(400.0, 300.0),
        ComputedNode { size: Vec2::new(800.0, 600.0), ..default() }, InheritedVisibility::VISIBLE);
    world.entity_mut(canvas).insert(layout());
    let host = world.get::<crate::viewport::components::ViewportCanvas>(canvas).map_or(ViewportHost::Scene, |v| v.0);
    let surface = world.spawn((layout(), ChildOf(canvas), ViewportSurface(host))).id();
    world.insert_resource(UiStack { partition: vec![0..2], uinodes: vec![canvas, surface] });
    app.update();
    surface
}

/// 骨架与权重输入都在同一资产画布上测试，窗口、遮挡和相机布局与场景测试共用。
#[cfg(test)]
pub(crate) fn asset_pointer_canvas(app: &mut bevy::prelude::App, center: bevy::prelude::Vec3) -> bevy::prelude::Entity {
    use bevy::{prelude::*, ui::RelativeCursorPosition};
    use crate::{ui::asset_preview::AssetPreviewState,
        viewport::components::{DocumentCanvas, ViewportCamera, ViewportCanvas, ViewportHost}};

    app.init_resource::<ButtonInput<MouseButton>>();
    let host = ViewportHost::Asset;
    let canvas = app.world_mut().spawn((DocumentCanvas, ViewportCanvas(host),
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
        feathrise_editor_ui::UiInteraction::Hovered)).id();
    let pose = Transform::from_translation(center + Vec3::Z * 5.);
    let camera = app.world_mut().spawn((ViewportCamera(host), Projection::default(), GlobalTransform::from(pose), pose)).id();
    app.world_mut().resource_mut::<AssetPreviewState>().camera = Some(camera);
    pointer_canvas(app, canvas);
    canvas
}

/// 同一渲染帧内完成按下和松开，光标的帧末位置由调用方另外提供。
#[cfg(test)]
pub(crate) fn quick_drag(app: &mut bevy::prelude::App, start: bevy::prelude::Vec2, end: bevy::prelude::Vec2) {
    use bevy::{camera::RenderTarget, prelude::*, window::{PrimaryWindow, WindowRef},
        picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput}};
    let world = app.world_mut();
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).unwrap();
    let target = RenderTarget::Window(WindowRef::Entity(window)).normalize(Some(window)).unwrap();
    world.init_resource::<bevy::ecs::message::Messages<PointerInput>>();
    for (point, action) in [(start, PointerAction::Press(PointerButton::Primary)), (end, PointerAction::Release(PointerButton::Primary))] {
        let location = Location { target: target.clone(), position: (point + 0.5) * Vec2::new(800., 600.) };
        world.write_message(PointerInput::new(PointerId::Mouse, location, action));
    }
    let mut mouse = world.resource_mut::<ButtonInput<MouseButton>>();
    mouse.press(MouseButton::Left);
    mouse.release(MouseButton::Left);
}

/// 给已有的场景测试节点装配正式画布和相机身份；测试自行提供唯一主窗口及输入事件。
pub fn attach_scene_viewport_navigation(app: &mut bevy::prelude::App, node: bevy::prelude::Entity) {
    use bevy::prelude::*;
    use crate::viewport::components::{DocumentCanvas, ViewportCamera, ViewportCanvas, ViewportHost};
    let size = app.world().resource::<crate::resources::SceneEditorViewportState>().render_size.as_vec2();
    let camera = app.world_mut().spawn((crate::components::SceneEditorCamera, ViewportCamera(ViewportHost::Scene),
        Camera::default(), Projection::default(), Transform::default())).id();
    app.world_mut().resource_mut::<crate::resources::SceneEditorViewportState>().camera = camera;
    app.world_mut().entity_mut(node).insert((DocumentCanvas, ViewportCanvas(ViewportHost::Scene),
        ComputedNode { size, ..default() }, feathrise_editor_ui::UiInteraction::Hovered));
}

/// 画刷回归共用真实相机姿态系统；无渲染器时补上计算后的初始视口尺寸与投影。
#[cfg(test)]
pub(crate) fn install_top_down_cursor_viewport(app: &mut bevy::prelude::App) {
    use crate::{
        components::SceneEditorViewport,
        resources::SceneEditorViewportState,
        viewport::{instances::sync_viewport_cameras, sync_editor_viewport_camera},
    };
    use bevy::{
        camera::{ComputedCameraValues, RenderTargetInfo},
        prelude::*,
        ui::RelativeCursorPosition,
    };

    let size = UVec2::splat(128);
    let center = Vec3::Y * 2.0;
    let mut viewport = viewport_state(Vec3::ZERO, Vec3::splat(32.0));
    viewport.center = center;
    viewport.extent = 16.0;
    viewport.pitch = std::f32::consts::FRAC_PI_2;
    viewport.render_size = size;
    app.add_plugins(feathrise_editor_viewport::ViewportPlugin)
        .init_resource::<crate::resources::SceneCursorHit>()
        .insert_resource(viewport).add_systems(
        Update,
        sync_viewport_cameras.before(sync_editor_viewport_camera),
    );
    let canvas = app.world_mut().spawn((
        SceneEditorViewport,
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
    )).id();
    attach_scene_viewport_navigation(app, canvas);
    let viewport = app.world().resource::<SceneEditorViewportState>();
    let camera = viewport.camera;
    let (projection, _) = crate::viewport::editor_camera_pose(false, viewport);
    app.world_mut().entity_mut(camera).insert((
        Camera {
            computed: ComputedCameraValues {
                target_info: Some(RenderTargetInfo { physical_size: size, scale_factor: 1.0 }),
                clip_from_view: projection.get_clip_from_view(),
                ..default()
            },
            ..default()
        },
        feathrise_scene::DynamicClipmapAuthoringView { focus_xz: Vec2::ZERO, focus_y: center.y },
    ));
}

pub fn set_editor_view(
    editor: &mut crate::resources::SceneEditorState,
    viewport: Option<&mut crate::resources::SceneEditorViewportState>,
    view: crate::types::EditorView,
) {
    crate::viewport::set_editor_view(editor, viewport, view);
}

/// 只提供真实数值拖动门的推进；不开放内部blocked字段或复制状态机。
pub fn advance_numeric_mouse_guard(
    guard: &mut crate::resources::SceneEditorNumericScrubMouseGuard,
    active: bool,
    pressed: bool,
    released: bool,
) {
    guard.advance(active, pressed, released);
}

/// 无窗口回归只构造正式视口元数据；纹理与驻留场景身份仍留在普通编辑器内部。
pub fn viewport_state(
    scene_center: bevy::prelude::Vec3,
    scene_half_extents: bevy::prelude::Vec3,
) -> crate::resources::SceneEditorViewportState {
    use bevy::prelude::*;
    crate::resources::SceneEditorViewportState {
        _image: Handle::default(),
        camera: Entity::PLACEHOLDER,
        center: Vec3::ZERO,
        scene_center,
        scene_half_extents,
        extent: 50.0,
        yaw: 0.0,
        pitch: -0.6,
        framed_scene_id: None,
        render_size: UVec2::new(600, 400),
    }
}

// 仅验收夹具可构造跨域历史，正式领域命令必须走场景的预览、提交与回执校验。
impl EditorAuthoringSession {
    pub fn test_draft_slot(&mut self) -> &mut Option<EditorSceneDraft> { &mut self.draft }
    pub fn test_advance_terrain(&mut self) { self.terrain_revision += 1; }
    pub fn test_revision(&mut self, revision: u64) { self.revision = revision; }
    pub fn test_saving(&mut self, saving: bool) { self.saving = saving; }
    pub fn test_undo(&self) -> &HistoryStack { &self.undo }
    pub fn test_redo(&self) -> &HistoryStack { &self.redo }
    pub fn test_push_undo(&mut self, command: EditorCommand) { self.undo.push(command); }
    pub fn test_push_redo(&mut self, command: EditorCommand) { self.redo.push(command); }
    pub fn test_migration(&self) -> Option<u64> { self.loaded_migration_revision }
    pub fn test_require_water_registration(&mut self) {
        self.draft.as_mut().expect("迁移夹具需要活动场景").water_catalog_registration_required = true;
        self.loaded_migration_revision = Some(self.revision);
    }
}
