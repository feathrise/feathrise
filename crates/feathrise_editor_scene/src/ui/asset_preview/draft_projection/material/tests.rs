//! 使用真实 Bevy 资源和公共图元入口，分开覆盖展示球、迟到结果与尚无磁盘标签的草稿。

use super::*;
use super::super::tests::projection_app;
use bevy::{asset::AssetApp, ecs::system::RunSystemOnce, mesh::VertexAttributeValues};
use feathrise_editor_animation_model::resources::Session;
use feathrise_editor_asset_preview::testing::reveal_asset_preview;

#[test]
fn material_sphere_has_both_uv_sets_and_finite_normal_map_basis() {
    let mesh = sphere().unwrap();
    let Some(VertexAttributeValues::Float32x2(uv)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!() };
    let Some(VertexAttributeValues::Float32x2(uv1)) = mesh.attribute(Mesh::ATTRIBUTE_UV_1) else { panic!() };
    let Some(VertexAttributeValues::Float32x3(normals)) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!() };
    let Some(VertexAttributeValues::Float32x4(tangents)) = mesh.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
    assert_eq!(uv, uv1);
    for i in mesh.indices().unwrap().iter() {
        let n = Vec3::from_array(normals[i]);
        let t = Vec4::from_array(tangents[i]);
        assert!(n.is_normalized() && t.is_finite() && t.truncate().is_normalized());
        assert!(n.dot(t.truncate()).abs() < 1e-4 && t.w.abs() == 1.0);
    }
}

fn publish(world: &mut World, index: usize, mut mesh: Option<Mesh>) -> Result<(), String> {
    world.run_system_once(move |mut context: Context, mut commands: Commands, mut preview: ResMut<AssetPreviewState>,
        primitives: Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>| {
        context.publish(&mut commands, &mut preview, &primitives, index, StandardMaterial::default(), &mut mesh)
    }).unwrap()?;
    world.run_system_once(reveal_asset_preview).unwrap();
    Ok(())
}

fn preview_app(primitive: bool) -> (App, Arc<AnimationDocument>) {
    let (mut app, document) = projection_app(true);
    app.init_asset::<Mesh>().init_asset::<StandardMaterial>().init_resource::<AssetPreviewNavigation>();
    let world = app.world_mut();
    world.resource_mut::<AssetPreviewNavigation>().framed = true;
    let mut preview = world.resource_mut::<AssetPreviewState>();
    preview.model_bounds = Some(AssetPreviewModelBounds { minimum: -Vec3::ONE, maximum: Vec3::ONE });
    preview.status = "原始画面".into();
    if primitive {
        let scene = preview.scene_root().unwrap();
        world.entity_mut(scene).insert(Visibility::Hidden);
        let id = AssetPreviewPrimitiveId { mesh: 1, primitive: 0 };
        let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::new(2., 2., 2.));
        let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
        let entity = world.spawn(subassets::single_preview(Some(id), mesh, material,
            Aabb::from_min_max(-Vec3::ONE, Vec3::ONE))).id();
        let mut preview = world.resource_mut::<AssetPreviewState>();
        let model = preview.model.as_mut().unwrap();
        model.target = AssetPreviewModelTarget::Primitive(id);
        model.primitive_root = Some(entity);
        model.selected_primitive = Some(AssetPreviewPrimitiveChoice { id, material: Some(7), requires_skinning: false });
    }
    app.add_systems(Update, super::super::prepare).add_systems(PostUpdate, reveal_asset_preview);
    (app, document)
}

fn pair(world: &World, root: Entity) -> (AssetId<Mesh>, AssetId<StandardMaterial>) {
    (world.get::<Mesh3d>(root).unwrap().0.id(), world.get::<MeshMaterial3d<StandardMaterial>>(root).unwrap().0.id())
}

fn select_model(world: &mut World, primitive: bool, reparent: bool) {
    let scene = world.resource::<AssetPreviewState>().scene_root().unwrap();
    world.entity_mut(scene).insert(AssetPreviewModelRoot);
    world.run_system_once(move |mut commands: Commands, mut preview: ResMut<AssetPreviewState>,
        mut nav: ResMut<AssetPreviewNavigation>, server: Res<AssetServer>,
        mut roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>| {
        if reparent {
            // 同帧更早的挂载命令尚未执行，提交回收命令时仍会看到旧的独立根。
            let parent = commands.spawn_empty().id();
            commands.entity(preview.current_model_root().unwrap()).insert(ChildOf(parent));
        }
        if primitive {
            let id = AssetPreviewPrimitiveId { mesh: 0, primitive: 0 };
            let catalog = &mut preview.model.as_mut().unwrap().catalog;
            catalog.phase = AssetPreviewCatalogPhase::Ready;
            catalog.choices.push(AssetPreviewPrimitiveChoice { id, material: None, requires_skinning: false });
            subassets::show_primitive(id, &mut commands, &server, &mut preview, &mut nav, &mut roots)
        } else {
            subassets::show_scene0(&mut commands, &mut preview, &mut nav, &mut roots)
        }
    }).unwrap().unwrap();
}

#[test]
fn material_sphere_reuses_the_view_and_restores_the_exact_scene_or_primitive() {
    for primitive in [true, false] {
        let (mut app, document) = preview_app(primitive);
        let world = app.world_mut();
        let scene = world.resource::<AssetPreviewState>().scene_root().unwrap();
        let previous = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        let base = primitive.then(|| pair(world, previous));
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        let preview = world.resource::<AssetPreviewState>();
        let root = preview.current_model_root().unwrap();
        if primitive { assert_eq!(root, previous); }
        assert_eq!(world.get::<Visibility>(scene), Some(&Visibility::Hidden));
        assert!(preview.placement_target_for("model.glb").is_err());
        let first = pair(world, root);
        publish(world, 1, None).unwrap();
        assert_eq!(world.resource::<AssetPreviewState>().current_model_root(), Some(root));
        assert_eq!(first.0, world.get::<Mesh3d>(root).unwrap().0.id());
        assert_ne!(first.1, world.get::<MeshMaterial3d<StandardMaterial>>(root).unwrap().0.id());
        app.update(); // 没有材质行时由公共投影系统收回球体。
        let world = app.world();
        let preview = world.resource::<AssetPreviewState>();
        assert_eq!(preview.current_model_root(), Some(previous));
        assert_eq!(preview.status, "原始画面");
        assert_eq!(world.get::<Visibility>(previous), Some(&Visibility::Inherited));
        assert!(world.resource::<AssetPreviewNavigation>().framed);
        let session = world.resource::<AnimationEditorState>().current().unwrap();
        assert!(Arc::ptr_eq(&document, &session.document) && !session.dirty() && session.history.is_empty());
        if let Some(base) = base {
            assert_eq!(pair(world, previous), base);
        } else {
            assert!(world.get_entity(root).is_err());
            assert_eq!(world.get::<Visibility>(scene), Some(&Visibility::Inherited));
        }
    }
}

#[test]
fn material_sphere_neither_recolors_nor_restores_over_a_replaced_primitive_pair() {
    for change_mesh in [false, true] {
        let (mut app, _) = preview_app(true);
        let world = app.world_mut();
        let root = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        // 新材质请求开始前就已有其他写入，单查这笔请求的起止句柄无法发现它。
        if change_mesh {
            let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
            world.entity_mut(root).insert(Mesh3d(mesh));
        } else {
            let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
            world.entity_mut(root).insert(MeshMaterial3d(material));
        }
        let changed = pair(world, root);
        let error = publish(world, 1, None).unwrap_err();
        assert_eq!(pair(world, root), changed);
        if change_mesh {
            // 发布失败和普通撤选都不能抢回被接管的图元，重选提示优先于材质加载错误。
            world.run_system_once(move |mut context: Context, mut commands: Commands, mut preview: ResMut<AssetPreviewState>,
                primitives: Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>| {
                context.failed(&mut commands, &mut preview, &primitives, &error);
            }).unwrap();
        }
        app.update();
        let preview = app.world().resource::<AssetPreviewState>();
        assert_eq!(preview.status, "原图元预览已变化，请重新选择图元或完整场景");
        assert_eq!(pair(app.world(), root), changed);
        assert!(preview.model.as_ref().unwrap().material_return.is_none());
        assert!(matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }));
        assert!(preview.model_bounds.is_none() && preview.placement_target_for("model.glb").is_err());
        select_model(app.world_mut(), false, false);
        assert_eq!(pair(app.world(), root), changed, "退出失败后再选 Scene0 仍需保留接管者");
    }
}

#[test]
fn material_sphere_cannot_reclaim_the_same_entity_after_a_new_mount_or_selection() {
    for change in ["tab", "generation", "choice", "material"] {
        let (mut app, _) = preview_app(true);
        let world = app.world_mut();
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        let entity = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        let installed = pair(world, entity);
        // 保留同一实体和两个句柄，只替换挂载身份或所选行。退出时也不能写回旧视角。
        let mut preview = world.resource_mut::<AssetPreviewState>();
        preview.status = "新目标".into();
        if change == "tab" { preview.selected_tab = Some(2); }
        let model = preview.model.as_mut().unwrap();
        if change == "generation" { model.generation += 1; }
        if change == "material" { model.target = AssetPreviewModelTarget::Material(3); }
        if change == "choice" {
            let id = AssetPreviewPrimitiveId { mesh: 0, primitive: 1 };
            model.target = AssetPreviewModelTarget::Primitive(id);
            model.selected_primitive = Some(AssetPreviewPrimitiveChoice { id, material: Some(2), requires_skinning: false });
        }
        let selected = (model.target, model.selected_primitive);
        world.resource_mut::<AssetPreviewNavigation>().view.extent = 11.0;
        assert!(publish(world, 1, None).is_err(), "{change}");
        app.update();
        let world = app.world();
        let preview = world.resource::<AssetPreviewState>();
        let model = preview.model.as_ref().unwrap();
        assert!(model.material_return.is_none());
        assert_eq!((model.target, model.selected_primitive), selected);
        assert_eq!(preview.status, "新目标");
        assert_eq!(world.resource::<AssetPreviewNavigation>().view.extent, 11.0);
        assert_eq!(pair(world, entity), installed);
    }
}

#[test]
fn material_sphere_leaves_a_reparented_or_replaced_temporary_entity_to_its_owner() {
    for reparent in [true, false] {
        let (mut app, _) = preview_app(false);
        let world = app.world_mut();
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        let entity = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        if reparent {
            let parent = world.spawn_empty().id();
            world.entity_mut(entity).insert(ChildOf(parent));
        } else {
            let handle = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
            world.entity_mut(entity).insert(MeshMaterial3d(handle));
        }
        let changed = pair(world, entity);
        assert!(publish(world, 1, None).is_err());
        app.update();
        assert_eq!(pair(app.world(), entity), changed);
        assert!(app.world().resource::<AssetPreviewState>().model.as_ref().unwrap().primitive_root.is_none());
    }
}

#[test]
fn material_sphere_explicit_target_changes_only_remove_the_installed_root() {
    for primitive in [false, true] {
        for change in ["parent", "material", "marker", "none"] {
            let (mut app, _) = preview_app(false);
            let world = app.world_mut();
            publish(world, 0, Some(sphere().unwrap())).unwrap();
            let ball = world.resource::<AssetPreviewState>().current_model_root().unwrap();
            if change == "material" {
                let handle = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
                world.entity_mut(ball).insert(MeshMaterial3d(handle));
            } else if change == "marker" {
                world.entity_mut(ball).remove::<AssetPreviewPrimitiveRoot>();
            }
            let before = pair(world, ball);
            select_model(world, primitive, change == "parent");
            let model = world.resource::<AssetPreviewState>().model.as_ref().unwrap();
            assert!(model.material_return.is_none() && model.primitive_root.is_none());
            assert_eq!(model.primitive_load.is_some(), primitive);
            if change == "none" { assert!(world.get_entity(ball).is_err()); }
            else { assert_eq!(pair(world, ball), before, "{change}"); }
        }
    }
}

#[test]
fn material_sphere_reload_and_repeated_world_ready_respect_a_new_parent() {
    use feathrise_editor_asset_preview::testing::{invalidate_model_hot_reload, observe_asset_preview_world_ready};

    for reload in [true, false] {
        let (mut app, _) = preview_app(false);
        app.add_message::<AssetEvent<bevy::gltf::GltfMesh>>();
        let world = app.world_mut();
        let scene = world.resource::<AssetPreviewState>().scene_root().unwrap();
        world.entity_mut(scene).insert(AssetPreviewModelRoot);
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        let ball = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        let parent = world.spawn_empty().id();
        world.entity_mut(ball).insert(ChildOf(parent));
        if reload {
            let mut state = world.resource_mut::<AssetPreviewState>();
            let model = state.model.as_mut().unwrap();
            model.hot_reload_armed = true;
            let id = model.catalog.gltf.id();
            world.write_message(AssetEvent::<Gltf>::Modified { id });
            world.run_system_once(invalidate_model_hot_reload).unwrap();
        } else {
            world.add_observer(observe_asset_preview_world_ready);
            let instance_id = **world.get::<WorldInstance>(scene).unwrap();
            world.trigger(WorldInstanceReady { entity: scene, instance_id });
            world.flush();
        }
        let model = world.resource::<AssetPreviewState>().model.as_ref().unwrap();
        assert_eq!(model.target, AssetPreviewModelTarget::Scene0);
        assert!(model.primitive_root.is_none() && model.material_return.is_none());
        assert_eq!(world.get::<ChildOf>(ball).unwrap().parent(), parent);
    }
}

#[test]
fn material_sphere_restores_the_model_view_on_return_to_the_sidebar() {
    use crate::{resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
        ui::{asset_preview::{AssetPreviewFocus, components::AssetPreviewWorkspaceAction, loading, workspace},
            sidebars::SceneEditorSidebarState}};
    use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};

    for action in [AssetPreviewWorkspaceAction::RestoreSidebar, AssetPreviewWorkspaceAction::CloseTab(1)] {
        let (mut app, _) = preview_app(false);
        app.insert_resource(feathrise_editor_asset_preview::START_PREVIEW)
            .init_resource::<SceneEditorState>().init_resource::<SceneEditorSidebarState>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>().init_resource::<AssetPreviewFocus>()
            .init_resource::<crate::game_authoring::ExternalAssetPreviewRequest>()
            .insert_resource(PresetWorkspaceState { active_tab: PresetWorkspaceTab::AssetPreview, ..default() });
        let world = app.world_mut();
        world.resource_mut::<SceneEditorState>().open = true;
        world.resource_mut::<AssetPreviewNavigation>().view.extent = 7.0;
        let before = *world.resource::<AssetPreviewNavigation>();
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        let ball = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        let reparent = matches!(action, AssetPreviewWorkspaceAction::CloseTab(_));
        if reparent {
            let parent = world.spawn_empty().id();
            world.entity_mut(ball).insert(ChildOf(parent));
        }
        world.resource_mut::<AssetPreviewNavigation>().view.extent = 1.5;
        world.spawn((feathrise_editor_ui::EditorButtonClick::triggered(), action));
        world.run_system_once(workspace::actions).unwrap();
        world.run_system_once(loading::sync_asset_preview_selection).unwrap();
        let preview = world.resource::<AssetPreviewState>();
        assert_eq!(preview.selected_path.as_deref(), Some("model.glb"));
        assert!(preview.selected_tab.is_none());
        assert_eq!(world.get_entity(ball).is_ok(), reparent);
        assert_eq!(*world.resource::<AssetPreviewNavigation>(), before);
    }
}

fn mount_library(world: &mut World) -> Entity {
    // 纯库的预览根只是目录挂载点，没有 WorldAssetRoot 或 Scene0。
    let root = world.spawn((AssetPreviewModelRoot, Visibility::Hidden)).id();
    let mut model = AssetPreviewModelSession::new(2, default());
    model.catalog.phase = AssetPreviewCatalogPhase::Ready;
    let mut preview = world.resource_mut::<AssetPreviewState>();
    preview.model = Some(model);
    preview.content = AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready };
    preview.model_bounds = None;
    preview.displayed_document = None;
    preview.status = "材质库目录".into();
    root
}

#[test]
fn material_sphere_revalidation_leaves_the_return_target_intact_after_mesh_takeover() {
    for origin in ["scene", "library", "primitive"] {
        let (mut app, _) = preview_app(origin == "primitive");
        // 真实网格复验先于 Update 中的材质撤选。两者都不能覆盖换走球体的外部网格。
        app.add_systems(PreUpdate, feathrise_editor_asset_preview::testing::revalidate_primitive_mesh);
        let world = app.world_mut();
        if origin == "library" { mount_library(world); }
        let root = world.resource::<AssetPreviewState>().scene_root().unwrap();
        let visibility = *world.get::<Visibility>(root).unwrap();
        world.resource_mut::<AssetPreviewNavigation>().view.extent = 7.0;
        let before = *world.resource::<AssetPreviewNavigation>();
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        let ball = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let mut mesh = Mesh::from(Cuboid::default());
        let replacement = if origin == "library" {
            let count = mesh.count_vertices();
            mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[0; 4]; count]));
            mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1_f32, 0., 0., 0.]; count]);
            meshes.add(mesh)
        } else {
            let missing = meshes.add(mesh);
            meshes.remove(missing.id()).unwrap();
            missing
        };
        world.entity_mut(ball).insert(Mesh3d(replacement));
        let changed = pair(world, ball);
        app.update();
        let world = app.world_mut();
        let preview = world.resource::<AssetPreviewState>();
        let model = preview.model.as_ref().unwrap();
        assert!(model.primitive_root.is_none() && model.material_return.is_none(), "{origin}");
        assert_eq!(*world.resource::<AssetPreviewNavigation>(), before, "{origin}");
        assert_eq!(world.get::<Visibility>(root), Some(&visibility));
        assert_eq!(pair(world, ball), changed);
        if origin == "primitive" {
            assert!(matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }));
            assert!(preview.placement_target_for("model.glb").is_err());
        } else {
            assert_eq!(model.target, AssetPreviewModelTarget::Scene0);
            assert!(matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }));
            publish(world, 0, Some(sphere().unwrap())).unwrap();
            assert_ne!(world.resource::<AssetPreviewState>().current_model_root(), Some(ball));
        }
    }
}

#[test]
fn material_sphere_returns_to_a_hidden_library_root_without_granting_scene_placement() {
    let (mut app, _) = preview_app(false);
    let world = app.world_mut();
    let root = mount_library(world);
    publish(world, 0, Some(sphere().unwrap())).unwrap();
    let ball = world.resource::<AssetPreviewState>().current_model_root().unwrap();
    app.update();
    let world = app.world();
    let preview = world.resource::<AssetPreviewState>();
    assert!(world.get_entity(ball).is_err() && world.get::<WorldAssetRoot>(root).is_none());
    assert_eq!(world.get::<Visibility>(root), Some(&Visibility::Hidden));
    assert!(preview.model_bounds.is_none() && !preview.model.as_ref().unwrap().scene_ready);
    assert_eq!(preview.status, "材质库目录");
    assert!(preview.placement_target_for("model.glb").unwrap_err().contains("Scene0"));
    assert!(preview.placement_target_for("other.glb").is_ok());
}

fn selected(session: &Session, id: usize) -> Selection {
    Selection { item: ContentItem { kind: ContentKind::Material, id }, revision: 42, project: Some(1),
        catalog: Handle::<Gltf>::default().id(), origin: None, version: AnimationDocumentVersion::capture(session) }
}

fn select_material(world: &mut World, index: Arc<feathrise_editor_scene_model::tree::content::Index>, material: usize) {
    use crate::{resources::SceneEditorState, ui::{asset_preview::gltf_tree::TreeInput, sidebars::SceneEditorSidebarState}};
    use feathrise_editor_animation_model::data::GlbResourceId;
    use feathrise_editor_scene_model::tree::{asset::Source, content::Tree};

    let raw = index.resource_row(GlbResourceId { kind: "materials", index: material }).unwrap();
    let generation = world.resource::<AssetPreviewState>().model.as_ref().unwrap().generation;
    let file = Source::new(world.resource::<DocumentState>().asset_root(), "model.glb", generation, Some(&index));
    let rows = Tree::new(index, &AtomicBool::new(false)).unwrap();
    let session = world.resource::<AnimationEditorState>().current().unwrap();
    let mut tree = TreeState { last_central_glb: Some(1), selected: Some(file.clone()),
        selection_document: Some(Arc::downgrade(&session.document)), complete: Some((file, Ok(rows))), ..default() };
    let visible = tree.reveal_raw(tree.revision, raw).unwrap();
    let revision = tree.revision;
    world.insert_resource(tree);
    world.run_system_once(move |mut input: TreeInput| {
        let mut editor = SceneEditorState::default();
        editor.open = true;
        assert!(input.select_row(revision, raw, visible, &mut editor, &mut SceneEditorSidebarState::default(), default()));
    }).unwrap();
}

fn material_tree_app(library: bool) -> App {
    use feathrise_editor_animation_model::host::AnimationProjectIdentity;
    use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};

    let (mut app, _) = projection_app(true);
    let documents = DocumentState::default();
    let root = documents.asset_root().to_owned();
    let path = "model.glb";
    let mut json = serde_json::json!({"asset":{"version":"2.0"},"materials":[{"name":"青瓦"},{"name":"石砖"}]});
    if !library {
        json["scenes"] = serde_json::json!([{"nodes":[0]}]);
        json["nodes"] = serde_json::json!([{}]);
    }
    let model = Session::new(AnimationDocument::from_glb_bytes(&root.join(path),
        feathrise_editor_mesh_projection::test_glb::glb(json.clone())).unwrap());
    let mut browser = EditorGltfBrowserState::default();
    let index = browser.load_test_directory(&root, path, json, Some(&model.document));
    let tab = PresetWorkspaceTab::AssetPreview;
    let host = AnimationHost { tab, open: true, asset_root: root.clone(),
        project_identity: Some(AnimationProjectIdentity { asset_root: root.clone(), context: Some(1) }), ..default() };
    let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
    preview.model.as_mut().unwrap().catalog.phase = AssetPreviewCatalogPhase::Ready;
    preview.displayed_document.as_mut().unwrap().document = model.document.clone();
    let mut editor = AnimationEditorState { active: Some(root.join(path)), ..default() };
    editor.sessions.insert(root.join(path), model);
    app.insert_resource(editor).insert_resource(host).insert_resource(documents).init_resource::<GlbTreeSelection>()
        .insert_resource(browser).insert_resource(PresetWorkspaceState { active_tab: tab, ..default() });
    if library { mount_library(app.world_mut()); }
    select_material(app.world_mut(), index, 0);
    app
}

fn tree_target(world: &mut World) -> Version {
    world.run_system_once(|rows: Rows, preview: Res<AssetPreviewState>,
        media: Res<AssetPreviewWorkspace>, editor: Res<AnimationEditorState>, host: Res<AnimationHost>| {
        let row = rows.selected(&preview, &media, &editor, &host);
        wanted(&preview, &media, &editor, &host, None, row).unwrap()
    }).unwrap()
}

#[test]
fn material_sphere_waits_for_both_draft_directory_and_tree_before_accepting_a_new_row() {
    use feathrise_editor_animation_model::resources::{Edit, StructureOrigin};

    let mut app = material_tree_app(false);
    let world = app.world_mut();
    let before = tree_target(world);
    let Target::Material(row) = &before.target else { panic!() };
    let root = world.resource::<DocumentState>().asset_root().to_owned();
    let draft = Arc::new(before.document.edit_structure(|s| {
        s.copy_resource_from(before.document.source_structure(), row.item, &root, &AtomicBool::new(false)).map(|_| ())
    }).unwrap());
    let mut editor = world.resource_mut::<AnimationEditorState>();
    let session = editor.current_mut().unwrap();
    session.history.push(Edit::Structure { before: before.document.clone(), after: draft.clone(), origin: StructureOrigin::General });
    session.cursor += 1;
    session.document = draft.clone();
    let version = AnimationDocumentVersion::capture(session);

    // 文件、选区和材质 0 都未变。旧目录仍可展示，但不能把旧树上的点击投影到新草稿。
    assert!(matches!(tree_target(world).target, Target::Scene));
    let index = world.resource_mut::<EditorGltfBrowserState>().load_test_directory(&root, "model.glb",
        draft.source_structure().json().clone(), Some(&draft));
    assert!(matches!(tree_target(world).target, Target::Scene));
    // 目录和树已更新，旧选区仍指向同路径、同编号的上一稿。复核主行后才能显示新球。
    let old_pick = world.remove_resource::<GlbTreeSelection>().unwrap();
    world.init_resource::<GlbTreeSelection>();
    select_material(world, index.clone(), row.item.id);
    world.insert_resource(old_pick);
    assert!(matches!(tree_target(world).target, Target::Scene), "新目录不能授权旧稿同号材质");
    assert!(world.resource_mut::<GlbTreeSelection>().retain_verified_primary(Some(Arc::downgrade(&draft))));
    assert!(matches!(tree_target(world).target, Target::Material(s) if s.item == row.item && s.version == version));

    let appended = before.document.material_count();
    select_material(world, index, appended);
    let current = tree_target(world);
    assert!(matches!(&current.target, Target::Material(row) if row.item.id == appended && row.version == version));
    reject_late_sphere(&mut app, before);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert!(version.matches(session) && session.history.len() == 1 && session.dirty());
}

#[test]
fn material_sphere_failure_releases_the_previous_row_and_preserves_the_diagnostic() {
    for library in [true, false] {
        let mut app = material_tree_app(library);
        app.init_asset::<Mesh>().init_asset::<StandardMaterial>().init_resource::<AssetPreviewNavigation>()
            .add_systems(Update, super::super::prepare);
        let world = app.world_mut();
        let root = world.resource::<AssetPreviewState>().scene_root().unwrap();
        let first = tree_target(world);
        let index = world.resource::<EditorGltfBrowserState>().ready_index("model.glb", Some(&first.document)).unwrap().clone();
        publish(world, 0, Some(sphere().unwrap())).unwrap();
        let ball = world.resource::<AssetPreviewState>().current_model_root().unwrap();
        select_material(world, index, 1);
        let next = tree_target(world);
        assert!(matches!(&next.target, Target::Material(row) if row.item.id == 1));
        let mut projection = world.resource_mut::<DraftProjection>();
        projection.visible_material = Some(File { version: first, asset: None, mesh: None });
        if library {
            // 该最小应用没有 GltfMaterial 资源服务，候选在挂载阶段失败。
            projection.pending_material = Some(File { version: next.clone(), asset: None, mesh: None });
        } else {
            projection.task = Some((next.clone(), AsyncComputeTaskPool::get().spawn(async { Err("编码失败".into()) })));
        }
        let start = std::time::Instant::now();
        loop {
            app.update();
            if app.world().resource::<DraftProjection>().failed.is_some() { break; }
            assert!(start.elapsed().as_secs() < 5, "没有接到当前材质的失败结果");
        }
        app.update(); // 失败的候选与之前的显示资源分别进入公共回收槽。
        let world = app.world();
        let preview = world.resource::<AssetPreviewState>();
        assert!(preview.mounted_material().is_none() && world.get_entity(ball).is_err());
        assert_eq!(world.get::<Visibility>(root), Some(&if library { Visibility::Hidden } else { Visibility::Inherited }));
        assert_eq!(preview.status, if library { "材质球未更新：材质资源尚未注册" } else { "材质球未更新：编码失败" });
        let projection = world.resource::<DraftProjection>();
        assert!(projection.visible_material.is_none() && projection.failed.as_ref().unwrap().matches(&next));
    }
}

#[test]
fn material_sphere_yields_the_same_row_to_in_place_rig_preview() {
    use feathrise_editor_animation_model::{data::tests::test_document, request::{PreviewRigAnimation, RigPreviewRequest}};
    let mut app = material_tree_app(false);
    let root = app.world().resource::<DocumentState>().asset_root().to_owned();
    let source = root.join("motion.glb");
    let path = "model.glb";
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(source.clone(), Session::new(test_document()));
    // 同一真实目录行在试播前后都能请求球体。试播中仍要保留宿主整根的草稿投影。
    let before = tree_target(app.world_mut());
    assert!(matches!(&before.target, Target::Material(_)));
    app.world_mut().resource_mut::<AnimationEditorState>().rig_preview = Some(RigPreviewRequest {
        ticket: 1, source, ready: true, failed: false,
        request: PreviewRigAnimation { model_path: path.into(), animation_path: "motion.glb".into(), clip_index: 0,
            host_path: path.into(), host_generation: 1, host_tab: 1, asset_root: root, recheck_source: false },
    });
    let during = tree_target(app.world_mut());
    assert!(matches!(during.target, Target::Scene));
    assert!(Arc::ptr_eq(&during.document, &before.document) && during.root == before.root);
    app.world_mut().resource_mut::<AnimationEditorState>().stop_rig_preview();
    assert!(tree_target(app.world_mut()).matches(&before));
}

#[test]
fn material_sphere_obsolete_row_can_neither_publish_nor_hide_the_scene() {
    let (mut app, _) = projection_app(true);
    let row = selected(app.world().resource::<AnimationEditorState>().current().unwrap(), 0);
    let mut version = wanted(app.world().resource(), app.world().resource(), app.world().resource(),
        app.world().resource(), None, Some(row.clone())).unwrap();
    let old = version.clone();
    version.target = Target::Material(Selection { revision: row.revision + 1, ..row });
    assert!(!version.matches(&old));
    // 真实准备系统不再收到材质行。即使内存球体构造完毕也只能交还退休槽。
    reject_late_sphere(&mut app, old);
}

fn reject_late_sphere(app: &mut App, old: Version) {
    let root = old.root;
    app.world_mut().resource_mut::<DraftProjection>().pending_material =
        Some(File { version: old, asset: None, mesh: Some(sphere().unwrap()) });
    app.add_systems(Update, super::super::prepare);
    app.update();
    let projection = app.world().resource::<DraftProjection>();
    assert!(projection.visible_material.is_none() && projection.pending_material.is_none() && projection.failed.is_none());
    assert!(projection.retired.as_ref().is_some_and(|r| r.unused.is_some()));
    assert_eq!(app.world().resource::<AssetPreviewState>().current_model_root(), Some(root));
    assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Inherited));
}

#[test]
fn material_sphere_projects_an_unsaved_material_without_source_geometry_and_honors_cancel() {
    use gltf::binary::{Glb, Header};
    let (app, document) = projection_app(true);
    let inputs = Glb {
        header: Header { magic: *b"glTF", version: 2, length: 0 },
        json: std::borrow::Cow::Borrowed(br#"{"asset":{"version":"2.0"},"materials":[{},{"name":"Tile","doubleSided":true}]}"#),
        bin: None,
    }.to_vec().unwrap();
    let source = AnimationDocument::from_glb_bytes("library.glb".as_ref(), inputs).unwrap();
    let root = std::path::Path::new(".");
    let item = ContentItem { kind: ContentKind::Material, id: 1 };
    let draft = document.edit_structure(|structure| {
        structure.copy_resource_from(source.source_structure(), item, root, &AtomicBool::new(false)).map(|_| ())
    }).unwrap();
    assert!(draft.has_structure_draft() && document.material_count() == 0);
    let session = Session::new(draft);
    let row = selected(&session, 0);
    let project = |canceled| bevy::tasks::block_on(row.prepare(app.world().resource(), &session.document, root,
        Arc::new(AtomicBool::new(canceled))));
    assert!(project(true).is_err());
    let super::super::Prepared::Material(output) = project(false).unwrap() else { panic!() };
    let isolated = gltf::Gltf::from_slice(&output.bytes.unwrap()).unwrap();
    assert_eq!(isolated.nodes().count() + isolated.meshes().count() + isolated.scenes().count(), 0);
    assert_eq!(isolated.materials().count(), 1);
    assert!(isolated.materials().next().unwrap().double_sided());
    assert!(output.mesh.is_some());
}
