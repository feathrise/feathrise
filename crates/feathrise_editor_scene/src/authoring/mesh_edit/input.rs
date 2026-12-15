//! 唯一编辑状态机：元素/框选、G/R/S与拓扑预览，完整身份核对后每笔只提交一次。

use super::{
    geometry::*,
    jobs::{IMMEDIATE_VERTICES, JobKind, Prepared, prepare_world_mesh, prepare_world_mesh_in},
    native_source::{NativeOrigin, main_scene_source},
    preview::{EditWorld, make_preview_mesh},
    resources::MeshEditState,
    selection::{MeshSelection, SelectionTransfer},
    topology_ops::{
        MAX_SUBDIVISION_CUTS, SubdivisionCorner, SubdivisionOptions, subdivide_record_with_options,
    },
    types::*,
};
use crate::{
    authoring::{EditorAuthoringSession, is_builtin_mesh},
    resources::{SceneEditorState, SceneEditorViewportState},
    types::EditorTool,
    viewport::{
        context::ViewportPointer,
        modes::{ViewportMode, ViewportModeState},
        placement_move::{MoveInputContext, SourceNodeLookup, pick_placement_handle, selected_record},
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use crate::ui::file_manager::{BLENDER_FILE_BLOCKER, FileWriteReservations};

#[cfg(test)]
use super::native_source::direct_scene_content_hash;

/// 公共外部所有者不包含三维预览本身，允许它持续接收已经捕获的拖动。
#[derive(SystemParam)]
pub(crate) struct SharedExternalOwners<'w> {
    menus: (
        Option<Res<'w, crate::ui::asset_context_menu::AssetContextMenuState>>,
        Option<Res<'w, crate::ui::scene_context_menu::SceneContextMenuState>>,
        Option<Res<'w, crate::ui::scene_sidebar::SceneDirectoryMenuState>>,
        Option<Res<'w, crate::ui::asset_preview::AssetTabMenuState>>,
    ),
    previews: (
        Option<Res<'w, crate::ui::asset_preview::AudioPreviewState>>,
        Option<Res<'w, crate::ui::asset_preview::DocumentMinimapState>>,
        Option<Res<'w, crate::ui::asset_preview::AnimationEditorState>>,
    ),
    authoring: (
        Option<Res<'w, crate::ui::status_bar::EditorStatusBarState>>,
        Option<Res<'w, crate::ui::scene_objects::SceneObjectState>>,
        Option<Res<'w, crate::ui::terrain_objects::TerrainObjectsEditorState>>,
        Option<Res<'w, crate::ui::context_help::EditorContextHelpState>>,
        Option<Res<'w, crate::authoring::basic_shapes::BasicShapeState>>,
        Option<Res<'w, crate::viewport::spatial_brush::SpatialBrushState>>,
        Option<Res<'w, crate::viewport::subscenes::SubsceneTransformState>>,
        Option<Res<'w, crate::viewport::placement_move::PlacementMoveState>>,
        Option<Res<'w, crate::viewport::multi_select::PlacementSelectionSet>>,
    ),
}

#[cfg(test)]
#[path = "input_waiting_tests.rs"]
mod waiting_tests;

#[cfg(test)]
mod native_save_tests {
    use super::*;
    use crate::{authoring::source_glbs::{self, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, SourceNodeAddress},
        ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};

    #[test]
    fn direct_scene_ticket_includes_frozen_external_resources_and_prefers_draft() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                    let _ = std::fs::remove_dir_all(&self.0); // 只回收本测试成功创建的临时目录。
                }
            }
        }
        let suffix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("feathrise-direct-scene-ticket-{}-{suffix}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let fixture = Fixture(path);
        let source = fixture.0.join("source.glb");
        let image = fixture.0.join("surface.png");
        let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"name":"Original"}],"images":[{"uri":"surface.png"}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend((20 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        std::fs::write(&source, &bytes).unwrap();
        std::fs::write(&image, b"original image").unwrap();
        let file_hash = feathrise_scene_content::authoring_io::bytes_hash(&bytes);
        let (_, frozen, external) = source_glbs::freeze_source(&fixture.0, &SourceGlbEdits::default(), "source.glb").unwrap();
        let scene = SourceGlbEdits::for_scene("source.glb".into(), file_hash.clone(), external);
        assert_ne!(frozen, file_hash);
        assert_eq!(direct_scene_content_hash(&scene, "source.glb"), Some(frozen.clone()));
        assert_eq!(direct_scene_content_hash(&scene, "other.glb"), None);
        assert_eq!(direct_scene_content_hash(&SourceGlbEdits::default(), "source.glb"), None);

        // 外链在磁盘换代时交互票据仍固定，后台冻结必须拒绝新旧版本混用。
        std::fs::write(&image, b"changed image").unwrap();
        assert_eq!(direct_scene_content_hash(&scene, "source.glb"), Some(frozen.clone()));
        assert!(source_glbs::freeze_source(&fixture.0, &scene, "source.glb").is_err());
        std::fs::write(&image, b"original image").unwrap();
        let target = SourceGlbTarget {
            path: "source.glb".into(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 0, path: vec!["Original".into()].into(), mesh: None }),
        };
        let (draft, _) = source_glbs::edit(&fixture.0, &scene, target,
            SourceGlbOperation::Rename { name: "Changed".into(), expected_hash: Some(frozen.clone()) }).unwrap().unwrap();
        let (_, draft_hash, _) = source_glbs::freeze_source(&fixture.0, &draft, "source.glb").unwrap();
        assert_ne!(draft_hash, frozen);
        assert_eq!(direct_scene_content_hash(&draft, "source.glb"), Some(draft_hash));
    }

    #[test]
    fn direct_source_requires_the_selected_scene_instance_and_parent() {
        let scene = feathrise_scene_content::SceneId::parse("TEST").unwrap();
        let record: feathrise_scene_content::ScenePlacementRecord = serde_json::from_value(serde_json::json!({
            "id":"mesh", "asset_path":"scene.glb",
            "asset_target":{"kind":"primitive","mesh":0,"primitive":0},
            "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
        })).unwrap();
        let instance = feathrise_scene::ScenePlacementInstance::new(&scene, &record);
        let root = Entity::from_raw_u32(1).unwrap();
        let other = Entity::from_raw_u32(2).unwrap();
        assert!(direct_identity_matches(&scene, &record, root, &instance, root));
        assert!(!direct_identity_matches(&scene, &record, root, &instance, other));
        assert!(!direct_identity_matches(&feathrise_scene_content::SceneId::parse("OTHER").unwrap(),
            &record, root, &instance, root));
        let mut replaced = record.clone();
        replaced.asset_path = "different.glb".into();
        assert!(!direct_identity_matches(&scene, &replaced, root, &instance, root));
        replaced = record.clone();
        replaced.id = "other".into();
        assert!(!direct_identity_matches(&scene, &replaced, root, &instance, root));
    }

    #[test]
    fn scene_save_requires_the_frozen_node_entity_world_and_source_version() {
        let origin = NativeOrigin::Scene {
            object: SceneObjectTarget {
                scene_id: feathrise_scene_content::SceneId::parse("MAP-native-save").unwrap(),
                revision: 1, key: SceneObjectKey::Placement { index: 0, id: "a".into(), mesh: None },
                name: "对象".into(), hidden: false, locked: false, copyable: true,
            },
            source: SourceGlbTarget { path: "gltf/a.glb".into(), node: None, world: Mat4::IDENTITY },
            edits: SourceGlbEdits::default(), hash: "version-a".into(),
        };
        let entity = Entity::from_raw_u32(1).unwrap();
        let target = NativeTarget { origin: origin.clone(), root: entity, node: 2, entity, world: Mat4::IDENTITY,
            source: None, author: None, pending_commit: None, pending_selection: None };
        let mut frame = NativeFrame { origin, root: entity, node: 2, entity, world: Mat4::IDENTITY,
            busy: false, ready: true, base_ready: true, waiting_for_assets: false, base_error: None };
        assert!(frame.matches_scene_target(&target));
        frame.root = Entity::from_raw_u32(2).unwrap();
        assert!(!frame.matches_scene_target(&target));
        frame.root = entity;
        frame.node = 3;
        assert!(!frame.matches_scene_target(&target));
        frame.node = 2;
        frame.entity = Entity::from_raw_u32(2).unwrap();
        assert!(!frame.matches_scene_target(&target));
        frame.entity = entity;
        frame.world = Mat4::from_translation(Vec3::X);
        assert!(!frame.matches_scene_target(&target));
        frame.world = Mat4::IDENTITY;
        if let NativeOrigin::Scene { hash, .. } = &mut frame.origin { *hash = "version-b".into(); }
        assert!(!frame.matches_scene_target(&target));
    }

    #[test]
    fn scene_entry_and_save_reject_a_changed_source_node_address() {
        let origin = NativeOrigin::Scene {
            object: SceneObjectTarget {
                scene_id: feathrise_scene_content::SceneId::parse("MAP-native-entry").unwrap(),
                revision: 1, key: SceneObjectKey::Placement { index: 0, id: "a".into(), mesh: None },
                name: "对象".into(), hidden: false, locked: false, copyable: true,
            },
            source: SourceGlbTarget { path: "gltf/a.glb".into(), world: Mat4::IDENTITY,
                node: Some(SourceNodeAddress { scene: 1, index: 2, path: vec!["Body".into()].into(), mesh: Some(3) }) },
            edits: SourceGlbEdits::default(), hash: "same-version".into(),
        };
        let entity = Entity::from_raw_u32(1).unwrap();
        let target = NativeTarget { origin: origin.clone(), root: entity, node: 2, entity, world: Mat4::IDENTITY,
            source: None, author: None, pending_commit: None, pending_selection: None };
        let mut frame = NativeFrame { origin, root: entity, node: 2, entity, world: Mat4::IDENTITY,
            busy: false, ready: true, base_ready: true, waiting_for_assets: false, base_error: None };
        let entry = frame.scene_entry().unwrap();
        assert!(frame.matches_scene_entry(&entry) && frame.matches_scene_target(&target));

        // 节点地址变化时，即使文件摘要、根实体及世界矩阵未变，也不能认领旧输入或保存。
        for change in 0..6 {
            let NativeOrigin::Scene { source, .. } = &mut frame.origin else { unreachable!() };
            *source = entry.source.clone();
            match change {
                0 => source.node.as_mut().unwrap().scene += 1,
                1 => source.node.as_mut().unwrap().index += 1,
                2 => source.node.as_mut().unwrap().path = vec!["Other".into()].into(),
                3 => source.node.as_mut().unwrap().mesh = Some(4),
                4 => source.node = None,
                _ => source.world = Mat4::from_translation(Vec3::X),
            }
            assert!(!frame.matches_scene_entry(&entry));
            assert!(!frame.matches_scene_target(&target));
        }
    }

    #[test]
    fn pending_scene_assets_preserve_confirmation_until_escape_focus_or_source_change() {
        use crate::viewport::placement_move::interaction_tests as fixture;
        use super::super::tests;

        for cancel in 0..3 {
            let (mut app, root, node) = tests::app();
            let window = app.world_mut().spawn((Window { focused: true, ..default() },
                bevy::window::PrimaryWindow)).id();
            tests::enter(&mut app, node);
            app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Move);
            fixture::step(&mut app, node, Vec2::ZERO);
            assert!(app.world().resource::<MeshEditState>().movement.is_some());

            let record = tests::current(&app).clone();
            let session = app.world().resource::<EditorAuthoringSession>();
            let draft = session.draft.as_ref().unwrap();
            let origin = NativeOrigin::Scene {
                object: SceneObjectTarget { scene_id: draft.scene_id.clone(), revision: session.revision,
                    key: SceneObjectKey::Placement { index: 0, id: record.id.clone(), mesh: None },
                    name: "来源".into(), hidden: false, locked: false, copyable: true },
                source: SourceGlbTarget { path: "gltf/source.glb".into(), node: None, world: Mat4::IDENTITY },
                edits: draft.source_glb_edits.clone(), hash: "frozen".into(),
            };
            let frame = NativeFrame { origin: origin.clone(), root, node: 0, entity: root, world: Mat4::IDENTITY,
                busy: false, ready: false, base_ready: false, waiting_for_assets: true, base_error: None };
            app.world_mut().resource_mut::<MeshEditState>().target = Some(EditTarget::Native(NativeTarget {
                origin, root, node: 0, entity: root, world: Mat4::IDENTITY, source: None,
                author: Some(record.clone()), pending_commit: None, pending_selection: None,
            }));
            app.insert_resource(TestSceneFrame(frame));
            app.world_mut().resource_mut::<MeshEditState>().request = Some(MeshEditAction::Confirm);
            let confirmed = Vec2::new(0.04, 0.01);
            fixture::step(&mut app, node, confirmed);
            let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
            assert!(movement.confirm_pending, "收口前的确认必须排队");
            assert_eq!(movement.last_input.map(|input| input.0), Some(confirmed));
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());

            fixture::step(&mut app, node, Vec2::new(0.08, 0.03));
            let movement = app.world().resource::<MeshEditState>().movement.as_ref().unwrap();
            assert_eq!(movement.last_input.map(|input| input.0), Some(confirmed), "确认后不能采用更晚的落点");
            match cancel {
                0 => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
                1 => app.world_mut().resource_mut::<TestSceneFrame>().0.waiting_for_assets = false,
                _ => app.world_mut().get_mut::<Window>(window).unwrap().focused = false,
            }
            fixture::step(&mut app, node, confirmed);
            assert!(!app.world().resource::<MeshEditState>().moving());
            assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
            assert_eq!(tests::current(&app), &record);
        }
    }
}

impl SharedExternalOwners<'_> {
    pub(crate) fn owns_mouse(&self) -> bool {
        self.menus
            .0
            .as_ref()
            .is_some_and(|state| state.owns_mouse())
            || self
                .menus
                .1
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .menus
                .2
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .menus
                .3
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .previews
                .0
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .previews
                .1
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .previews
                .2
                .as_ref()
                .is_some_and(|state| state.owns_mouse()) // 场景页和右侧动画可同时可见；时间轴及释放帧也必须封锁建模快捷键。
            || self
                .authoring
                .0
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self.authoring.1.as_ref().is_some_and(|state| state.busy())
            || self
                .authoring
                .2
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .3
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .4
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .5
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .6
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .7
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
            || self
                .authoring
                .8
                .as_ref()
                .is_some_and(|state| state.owns_mouse())
    }
}

/// 元素编辑还要让位于资产预览本身；该额外资源不能放进预览自己的控制器。
#[derive(SystemParam)]
pub(crate) struct MeshEditExternalOwners<'w> {
    shared: SharedExternalOwners<'w>,
    preview: Option<Res<'w, crate::ui::asset_preview::AssetPreviewNavigation>>,
}

impl MeshEditExternalOwners<'_> {
    pub(crate) fn owns_mouse(&self) -> bool {
        self.shared.owns_mouse() || self.preview.as_ref().is_some_and(|preview| preview.dragging())
    }
}

/// 文件入口只提供画布、文件和节点身份；元素选择与手势仍由下方同一个状态机处理。
#[derive(SystemParam)]
pub(super) struct NativeContext<'w, 's> {
    pointer: ViewportPointer<'w, 's>,
    tree: ParamSet<'w, 's, (
        crate::ui::asset_preview::gltf_tree::TreeView<'w>,
        Option<ResMut<'w, crate::ui::asset_preview::AnimationEditorState>>,
    )>,
    preview: Option<Res<'w, crate::ui::asset_preview::AssetPreviewState>>,
    documents: Option<Res<'w, crate::ui::asset_preview::DocumentState>>,
    animation_host: Option<Res<'w, feathrise_editor_animation_model::host::AnimationHost>>,
    scene_projection: Option<Res<'w, crate::ui::scene_source_glb::SceneProjection>>,
    #[cfg(test)]
    test_scene_frame: Option<Res<'w, TestSceneFrame>>,
    globals: Query<'w, 's, &'static GlobalTransform>,
    scene: SourceNodeLookup<'w, 's>,
    selected: Option<Res<'w, crate::SelectedPlacementViewportState>>,
    root_index: Option<Res<'w, crate::ui::placement_water::PlacementInstanceIndex>>,
    roots: Query<'w, 's, (Entity, &'static feathrise_scene::ScenePlacementInstance)>,
    direct: Query<'w, 's, (&'static ChildOf, &'static Mesh3d), With<feathrise_scene::ScenePlacementPrimitiveVisual>>,
    surface_groups: Query<'w, 's, (&'static crate::ui::asset_preview::surface_projection::NodeSurfaceGroup, Option<&'static ChildOf>)>,
    requests: Option<ResMut<'w, Messages<crate::ui::scene_source_glb::SourceGlbRequest>>>,
    source_mesh: Option<ResMut<'w, Messages<crate::ui::asset_preview::animation::OpenSourceMesh>>>,
    files: Option<ResMut<'w, crate::ui::file_manager::FileManagerState>>,
    textures: Option<MessageReader<'w, 's, crate::ui::file_manager::PickedMeshTexture>>,
    receipts: Option<MessageReader<'w, 's, crate::ui::scene_source_glb::SourceGlbReceipt>>,
}

#[derive(Clone)]
struct NativeFrame {
    origin: NativeOrigin,
    root: Entity,
    node: usize,
    entity: Entity,
    world: Mat4,
    busy: bool,
    ready: bool,
    base_ready: bool,
    waiting_for_assets: bool,
    base_error: Option<String>,
}

/// 输入状态机测试可注入来源帧；资源收口和真实来源失效由投影调度回归单独验证。
#[cfg(test)]
#[derive(Resource)]
struct TestSceneFrame(NativeFrame);

fn direct_identity_matches(scene: &feathrise_scene_content::SceneId,
    record: &feathrise_scene_content::ScenePlacementRecord, root: Entity,
    instance: &feathrise_scene::ScenePlacementInstance, source_node: Entity) -> bool
{
    instance.is_active() && instance.scene_id() == scene && instance.id() == record.id
        && instance.asset_path() == record.asset_path && instance.asset_target() == record.asset_target
        && source_node == root
}

impl NativeFrame {
    fn scene_entry(&self) -> Option<super::native_source::SceneNativeEntry> {
        let NativeOrigin::Scene { object, source, edits, hash } = &self.origin else { return None; };
        Some(super::native_source::SceneNativeEntry {
            object: object.clone(), source: source.clone(), edits: edits.clone(), hash: hash.clone(),
            root: self.root, node: self.node, entity: self.entity, world: self.world,
        })
    }

    fn matches_scene_entry(&self, entry: &super::native_source::SceneNativeEntry) -> bool {
        self.matches_scene_entry_source(entry) && self.world == entry.world
    }

    /// 等待动画归还时只刷新同一实例的显示姿态；文件、草稿及节点地址仍必须完全一致。
    fn matches_scene_entry_source(&self, entry: &super::native_source::SceneNativeEntry) -> bool {
        let NativeOrigin::Scene { object, source, edits, hash } = &self.origin else { return false; };
        object == &entry.object && source.same_address(&entry.source)
            && edits.verify_current(&entry.edits).is_ok() && hash == &entry.hash
            && self.root == entry.root && self.node == entry.node
            && self.entity == entry.entity
    }

    /// 保存只能接管与当前场景、来源版本及实际节点都一致的手势。
    fn matches_scene_target(&self, target: &NativeTarget) -> bool {
        matches!(&target.origin, NativeOrigin::Scene { .. })
            && target.origin.same_version(&self.origin)
            && target.root == self.root && target.node == self.node
            && target.entity == self.entity && target.world == self.world
    }
}

impl NativeContext<'_, '_> {
    fn sample(&mut self, editor: &SceneEditorState, editing: bool) -> (bool, Option<NativeFrame>) {
        use crate::ui::asset_preview::{gltf_tree::FocusTarget, types::AssetPreviewModelTarget};
        let (host, selection) = {
            let tree = self.tree.p0();
            // 源工具和文件标签都由模型文档接管；节点目录重建时也不能回落到场景静态网格。
            let host = tree.model_path().is_some();
            let selection = (|| {
                if !host || !tree.menu_active(editor) { return None; }
                let binding = tree.freeze_file()?;
                let FocusTarget::Node(node) = tree.state()?.focus_target(
                    &binding.asset_root, &binding.path, binding.generation, binding.tab,
                )? else { return None; };
                let preview = self.preview.as_ref().filter(|preview| preview.selected_tab == Some(binding.tab))?;
                let (model, root) = preview.modeling_base()?;
                if model.target != AssetPreviewModelTarget::Scene0 { return None; }
                let entity = model.scene_nodes.get(&node)?.entity;
                let world = self.globals.get(entity).ok()?.to_matrix();
                if !world.is_finite() || !world.inverse().is_finite() { return None; }
                Some((binding, root, node, entity, world))
            })();
            (host, selection)
        };
        let frame = selection.and_then(|(binding, root, node, entity, world)| {
            let animation = self.tree.p1();
            let animation = animation.as_deref()?;
            let source = binding.asset_root.join(&binding.path);
            if animation.active.as_deref() != Some(source.as_path()) { return None; }
            let session = animation.sessions.get(&source)?;
            if session.source_changed { return None; }
            let document = session.document.clone();
            // 模型根、节点表和草稿须在同一代完整画面中，不能靠脏位推断显示版本。
            let ready = self.preview.as_ref().is_some_and(|preview|
                preview.modeling_base_document(&document).is_some());
            let base_ready = !editing || self.preview.as_ref().is_some_and(|preview|
                preview.modeling_base_mesh_ready(&document, node, entity, world));
            let base_error = editing.then(|| self.preview.as_ref().and_then(|preview|
                preview.modeling_base_mesh_error(&document, node, entity, world)).map(str::to_owned)).flatten();
            let viewport = self.pointer.document_host()?;
            Some(NativeFrame { origin: NativeOrigin::Asset { binding, document, viewport }, root, node, entity, world,
                busy: animation.busy(), ready, base_ready, waiting_for_assets: false, base_error })
        });
        (host, frame)
    }

    fn scene_frame(&self, browser: &crate::ui::gltf_browser::EditorGltfBrowserState,
        editor: &SceneEditorState, session: &EditorAuthoringSession,
        viewport: Option<&SceneEditorViewportState>,
        placement: Option<(usize, &feathrise_scene_content::ScenePlacementRecord)>) -> Option<NativeFrame>
    {
        #[cfg(test)]
        if let Some(frame) = self.test_scene_frame.as_deref() { return Some(frame.0.clone()); }
        let viewport = viewport?;
        let draft = session.draft.as_ref()?;
        let (object, source, hash, root, node, entity, world) = if let Some(selected) = self.scene.current(browser, editor, session, viewport) {
            let source = crate::ui::scene_source_glb::resolve_source_target(selected.target, draft, false).ok()?;
            (selected.target.clone(), source, selected.source_hash.to_owned(), selected.root,
                selected.node_index, selected.entity, selected.world_from_node)
        } else {
            // 主场景直接图元没有 Scene0 子节点：沿用选中实例的分帧解析和唯一活动根。
            let (index, record) = placement?;
            if record.asset_path != draft.placements_path() { return None; }
            let selected = self.selected.as_ref()?;
            let (root, primitive) = match &record.asset_target {
                feathrise_scene_content::ScenePlacementAssetTarget::Primitive { .. } =>
                    selected.exact_direct_primitive(&draft.scene_id, &record.id)?,
                // 多图元只借一个见证确认活动根，投影必须再分帧认领完整图元及来源。
                feathrise_scene_content::ScenePlacementAssetTarget::Mesh { .. } =>
                    selected.direct_mesh_witness(&draft.scene_id, &record.id)?,
                _ => return None,
            };
            let (active, _) = crate::viewport::resolve_active_root(&draft.scene_id, &record.id, session,
                self.root_index.as_deref()?, &self.roots).ok()??;
            let (_, instance) = self.roots.get(root).ok()?;
            let (parent, _) = self.direct.get(primitive).ok()?;
            let node = crate::viewport::primitive_source_node(parent.parent(), &self.surface_groups)?;
            if active != root || !direct_identity_matches(&draft.scene_id, record, root, instance, node) {
                return None;
            }
            let world = self.globals.get(root).ok()?.to_matrix();
            if !world.is_finite() || !world.inverse().is_finite() { return None; }
            let (object, source, hash) = main_scene_source(session, index)?;
            let node = source.node.as_ref()?.index;
            (object, source, hash, root, node, root, world)
        };
        let entry = super::native_source::SceneNativeEntry {
            object: object.clone(), source: source.clone(), edits: draft.source_glb_edits.clone(),
            hash: hash.clone(), root, node, entity, world,
        };
        // 只在当前实例的实际表面与场景草稿取得同版交接票据后开放公共建模状态机。
        let ready = self.scene_projection.as_deref().is_some_and(|projection| projection.ready(&entry));
        let waiting_for_assets = self.scene_projection.as_deref()
            .is_some_and(|projection| projection.waiting_for_assets(&entry));
        let base_error = self.scene_projection.as_deref().and_then(|projection| projection.error(&entry)).map(str::to_owned);
        Some(NativeFrame {
            origin: NativeOrigin::Scene { object, source, edits: draft.source_glb_edits.clone(), hash },
            root, node, entity, world,
            busy: session.source_glb_busy, ready, base_ready: ready, waiting_for_assets, base_error,
        })
    }
}

fn target_is_current(
    target: &SceneTarget,
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
    selected: Option<&(usize, feathrise_scene_content::ScenePlacementRecord)>,
    wall: Option<(usize, &feathrise_scene_content::SceneBoundaryPath)>,
) -> bool {
    session.revision == target.author_revision
        && session.placement_structure_revision == target.structure_revision
        && editor.tool == EditorTool::Inspect
        && if target.boundary.is_some() {
            wall.is_some_and(|(index, current)| index == target.index && current.id == target.record.id)
        } else {
            selected.is_some_and(|(index, current)| *index == target.index && current == &target.record)
        }
        && session
            .draft
            .as_ref()
            .is_some_and(|draft| draft.scene_id == target.scene_id)
}

fn exit(state: &mut MeshEditState, world: &mut EditWorld, session: &EditorAuthoringSession) {
    world.restore(state, session);
    state.surface = default();
    state.inspection = None;
    state.sculpt = default();
    state.sculpt_pending = None;
    state.symmetry_x = false; // 对称只属于当前建模会话，不传播给下一个对象或标签。
    state.proportional = default();
    state.scene_entry = None;
    state.target = None;
    state.jobs.cancel();
    state.world_mesh = None;
    state.pivot = None;
    state.movement = None;
    state.waiting_pick = None;
    state.box_selection = None;
    state.hover = None;
    state.handle_hover = None;
    state.selected = MeshSelection::default();
    state.release_capture = true; // 返回对象模式的这次鼠标释放仍属于元素编辑。
}

fn cancel_move(state: &mut MeshEditState, world: &mut EditWorld, session: &EditorAuthoringSession) {
    world.restore(state, session);
    state.jobs.cancel();
    state.movement = None;
    state.release_capture = true;
}

fn apply_preview(
    result: Result<Prepared, String>,
    movement: &mut ElementMove,
    state: &mut MeshEditState,
    world: &mut EditWorld,
    session: &EditorAuthoringSession,
) -> Result<(), String> {
    movement.valid = false;
    let (draft, mesh, visual, selected, origin) = match result? {
        Prepared::Topology { draft, selected, mesh, visual, join } => {
            if let (Some(TopologyOperation::JoinTriangles(preview)), Some(counts)) = (&mut movement.topology, join) {
                preview.counts = Some(counts);
                if counts.quads == 0 {
                    // 降低夹角后可能没有可合并的面；还原原画面，保留参数面板，不能提交上一角度的结果。
                    world.restore(state, session);
                    movement.preview = draft;
                    movement.visual_mesh = None;
                    movement.result_selection = None;
                    movement.surface_ticket = 0;
                    return Ok(());
                }
            }
            (draft, mesh, visual, Some(selected), None)
        }
        Prepared::Motion { draft, mesh, visual, origin, selected } => (draft, mesh, visual, selected, origin),
        Prepared::Source { .. } | Prepared::NativeSource { .. } | Prepared::AuthorSource { .. }
            | Prepared::Selection { .. } | Prepared::Texture(_) | Prepared::PaintSample(..)
            | Prepared::SurfaceLoaded(..) | Prepared::Checked(_) | Prepared::LoopSelection(..) | Prepared::SurfaceChanged(..) | Prepared::MaterialNodes(..) => unreachable!("只有网格候选进入预览"),
    };
    if let MeshDraft::Scene(record) = &draft {
        if !mesh.matches_record_in(record, movement.author_world) {
            return Err("候选网格和编辑快照的身份不一致".into());
        }
        if matches!(state.target, Some(EditTarget::Scene(_))) {
            world.show_prepared(state, session, record, visual)?;
        } // 文件标签使用同一作者几何，表面交由 GLB 原节点的候选票据显示。
    } else if let MeshDraft::Scene(record) = &movement.before && matches!(state.target, Some(EditTarget::Scene(_))) {
        world.show_prepared(state, session, record, visual)?;
    }
    movement.preview = draft;
    movement.visual_mesh = Some(mesh);
    movement.visual_origin = origin;
    movement.result_selection = selected;
    movement.surface_ticket = state.jobs.ticket();
    movement.valid = true;
    Ok(())
}

fn refresh_topology(
    movement: &mut ElementMove,
    operation: TopologyOperation,
    mesh: &WorldMesh,
    state: &mut MeshEditState,
    world: &mut EditWorld,
    session: &EditorAuthoringSession,
) -> String {
    // 冻结源和选择随任务共享；大操作等待结果时保留上一有效画面，旧票据不可采用。
    movement.valid = false;
    movement.topology = Some(operation);
    let (before, kind, selected) = (movement.before.clone(), state.kind, movement.selected_elements.clone());
    let native = matches!(state.target, Some(EditTarget::Native(_)));
    let author_world = movement.author_world;
    let source_mesh = state.world_mesh.clone().expect("拓扑操作需要已准备的工作网格");
    let work = move |cancel: &AtomicBool| {
        let pairs = if let TopologyOperation::JoinTriangles(preview) = operation {
            let plan = super::topology_ops::join_triangles::JoinPlan::build(
                &source_mesh, &selected, preview.degrees, cancel)?;
            if plan.counts.quads == 0 {
                return Ok(Prepared::Topology { draft: before, selected, mesh: source_mesh,
                    visual: None, join: Some(plan.counts) });
            }
            Some(plan)
        } else { None };
        let join = pairs.as_ref().map(|plan| plan.counts);
        match before {
            MeshDraft::Scene(record) => {
                let result = match (operation, pairs) {
                    (_, Some(plan)) => plan.record(&record, author_world)?,
                    (TopologyOperation::Subdivide(options), _) => subdivide_record_with_options(&record, kind, &selected, options)?,
                    _ => unreachable!("只处理参数面板操作"),
                };
                let (mesh, visual) = if native { (prepare_world_mesh_in(&result.record, author_world)?, None) }
                    else { prepare_preview(&result.record)? };
                Ok(Prepared::Topology { draft: MeshDraft::Scene(result.record), selected: result.selected, mesh, visual, join })
            }
            MeshDraft::Native { source, .. } => {
                if selected.is_empty() { return Err("请先选择需要细分的元素".into()); }
                let result = match (operation, pairs) {
                    (_, Some(plan)) => plan.native(&source_mesh, &source.primitives)?,
                    (TopologyOperation::Subdivide(options), _) => super::topology_ops::subdivide_native(
                        &source.primitives, &source_mesh, source.world, kind, &selected, options,
                        source.morph_offsets.as_deref().map(Vec::as_slice))?,
                    _ => unreachable!("只处理参数面板操作"),
                };
                let scene_topology_edits = source.scene_topology_edits(&result.primitives)?;
                Ok(Prepared::Topology { draft: MeshDraft::Native { source, positions: None, transforms: None,
                    scene_edits: None, topology: Some(result.primitives), scene_topology_edits },
                    selected: result.selected, mesh: result.mesh, visual: None, join })
            }
        }
    };
    let TopologyOperation::Subdivide(options) = operation else {
        // 共边配对包含排序，始终使用原有单任务槽，连续滑动只等待最新角度。
        state.jobs.submit_async_cancellable(JobKind::Motion, move |cancel| async move { work(&cancel) });
        return "正在匹配选中的三角面，Esc 取消".into();
    };
    // 保守估计整网的最多新增点；小网格沿用原即时预览，超过旧同步预算走后台。
    let cuts = usize::from(options.cuts);
    let estimate = mesh.vertices.len().saturating_add(mesh.edges().len().saturating_mul(cuts))
        .saturating_add(mesh.faces().len().saturating_mul(cuts).saturating_mul(cuts));
    if native || estimate > IMMEDIATE_VERTICES {
        state.jobs.submit(JobKind::Subdivide, move || work(&AtomicBool::new(false)));
        return format!("正在计算细分 · {} 切，Esc 取消", options.cuts);
    }
    state.jobs.cancel();
    match apply_preview(work(&AtomicBool::new(false)), movement, state, world, session) {
        Ok(()) => subdivision_status(options),
        Err(error) => format!("细分预览无效：{error}"),
    }
}

fn prepare_preview(record: &feathrise_scene_content::ScenePlacementRecord) -> Result<(Arc<WorldMesh>, Option<Mesh>), String> {
    Ok((prepare_world_mesh(record)?, Some(make_preview_mesh(record)?)))
}

fn prepare_draft(draft: &MeshDraft) -> Result<(Arc<WorldMesh>, Option<Mesh>), String> {
    match draft {
        MeshDraft::Scene(record) => prepare_preview(record),
        MeshDraft::Native { source, positions, transforms, .. } => {
            Ok((Arc::new(source.preview_mesh(positions.as_deref().map(Vec::as_slice),
                transforms.as_deref().map(Vec::as_slice))?), None))
        }
    }
}

async fn native_entry(frame: NativeFrame, previous: Option<SelectionTransfer>,
    cancel: Arc<AtomicBool>) -> Result<Prepared, String> {
    if cancel.load(Ordering::Acquire) { return Err("网格读取已取消".into()); }
    let restore = |mesh: &WorldMesh, source| previous.map_or_else(MeshSelection::default,
        |transfer| transfer.restore(mesh, source));
    if let NativeOrigin::Asset { document, .. } = &frame.origin
        && let Some(record) = document.scene_author_mesh_node(frame.node)?
    {
        let mesh = prepare_world_mesh_in(&record, Some(frame.world))?;
        return Ok(Prepared::AuthorSource { record, selected: restore(&mesh, None), mesh });
    }
    let (source, mesh) = super::native_source::NativeSource::load(frame.origin, frame.node, frame.world, cancel).await?;
    Ok(Prepared::NativeSource { selected: restore(&mesh, Some(&source)), source: Arc::new(source), mesh })
}

fn subdivision_status(options: SubdivisionOptions) -> String {
    format!("细分预览 · {} 切，Enter 确认，Esc 取消", options.cuts)
}

fn native_write_blocker(writes: Option<&FileWriteReservations>, origin: &NativeOrigin) -> Option<&'static str> {
    let writes = writes?;
    if writes.is_empty() && writes.blender_paths().next().is_none() { return None; }
    writes.write_blocker(&origin.file_path())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_input(
    mut inputs: ParamSet<(MoveInputContext, ResMut<MeshEditState>)>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    uv_pointer: super::uv_input::Pointer,
    viewport: Option<Res<SceneEditorViewportState>>,
    mode: Res<ViewportModeState>,
    mut owners: ParamSet<(MeshEditExternalOwners, NativeContext)>,
    batch: Option<Res<crate::authoring::placement_batch::PlacementBatchState>>,
    selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    guard: Res<crate::resources::SceneEditorNumericScrubMouseGuard>,
    mut world: EditWorld,
    writes: Option<Res<FileWriteReservations>>,
) {
    // 公共对象上下文也只读编辑模式状态；先提取常量大小的身份/门，再取得状态写权，避免读写冲突。
    let external_owns_mouse = owners.p0().owns_mouse();
    let (asset_host, asset_frame, view, asset_target_current) = {
        let state = inputs.p1();
        let editing = matches!(state.target.as_ref(), Some(EditTarget::Native(target))
            if matches!(&target.origin, NativeOrigin::Asset { .. }));
        let mut native = owners.p1();
        let (host, frame) = native.sample(&editor, editing);
        let current = match state.target.as_ref() {
            Some(EditTarget::Native(target)) => match &target.origin {
                NativeOrigin::Asset { binding, .. } => native.tree.p0().owns_mesh_node(&editor, binding, target.node),
                _ => false,
            },
            _ => false,
        };
        // 文档决定写入目标，唯一活动画布决定相机、鼠标坐标和叠加层。
        let view = native.pointer.document_host().and_then(|viewport| native.pointer.document_input(viewport));
        (host, frame, view, current)
    };
    let entering_mesh = keyboard.just_pressed(KeyCode::Tab) || inputs.p1().request == Some(MeshEditAction::Toggle);
    let (
        scene_context_ready,
        asset_context_ready,
        field_owns_input,
        layout_owns_mouse,
        window_focused,
        pointer_over_ui,
        snapping,
        selected,
        wall,
        scene_frame,
        dynamic_source,
        scene_selection,
        scene_placement,
        save_pressed,
        save_key,
        history_pressed,
    ) = {
        let context = inputs.p0();
        let placement = viewport
            .as_deref()
            .and_then(|viewport| {
                selected_record(
                    &editor,
                    &session,
                    &context.browser,
                    &context.candidates,
                    viewport,
                )
            });
        let wall = crate::authoring::boundary::confirmed_path(&editor, &session, &context.candidates)
            .filter(|(_, wall)| wall.visible && (wall.surface.is_some() || wall.points.len() >= 2)
                && viewport.as_ref().is_some_and(|view| view.framed_scene_id == editor.selected_scene_id));
        let scene_frame = (!asset_host).then(|| owners.p1().scene_frame(
            &context.browser, &editor, &session, viewport.as_deref(), placement)).flatten();
        // 静态表面的命中和属性快照可能尚在恢复。蒙皮、形态网格由已核对的树选区直接交给源文档。
        let dynamic_source = (!asset_host && entering_mesh).then(|| {
            let target = crate::ui::scene_source_glb::selected_source_object(&context.browser, &editor, &session)?;
            let node = context.browser.transform_source_node()?.node_index?;
            let index = context.browser.file_index(target.source_animation_path(&session)?)?.ok()?;
            index.needs_source_model(node).then_some(target)
        }).flatten();
        let selected = placement.filter(|(_, record)| is_builtin_mesh(&record.asset_target))
            .map(|(index, record)| (index, record.clone()));
        let scene_selection = context.browser.selection.clone();
        let scene_placement = context.browser.transform_placement_id().map(str::to_owned);
        let (save_pressed, save_key, history_pressed) = context.preferences.as_ref().map_or_else(
            || {
                let bindings = feathrise_editor_core::EditorKeyBindings::default();
                (
                    bindings.pressed(feathrise_editor_core::EditorShortcutAction::Save, &keyboard),
                    bindings
                        .get(feathrise_editor_core::EditorShortcutAction::Save)
                        .map(|binding| binding.key),
                    [
                        feathrise_editor_core::EditorShortcutAction::Undo,
                        feathrise_editor_core::EditorShortcutAction::Redo,
                    ]
                    .into_iter()
                    .any(|action| bindings.pressed(action, &keyboard)),
                )
            },
            |settings| {
                (
                    settings
                        .editor_keybindings
                        .pressed(feathrise_editor_core::EditorShortcutAction::Save, &keyboard),
                    settings
                        .editor_keybindings
                        .get(feathrise_editor_core::EditorShortcutAction::Save)
                        .map(|binding| binding.key),
                    [
                        feathrise_editor_core::EditorShortcutAction::Undo,
                        feathrise_editor_core::EditorShortcutAction::Redo,
                    ]
                    .into_iter()
                    .any(|action| settings.editor_keybindings.pressed(action, &keyboard)),
                )
            },
        );
        (
            context.scene_commands_ready(&editor) && !external_owns_mouse,
            context.asset_document_ready(&editor) && !external_owns_mouse,
            context.field_owns_input(),
            context.layout_owns_mouse(),
            context.window_focused(),
            context.pointer_over_ui(),
            context.snap_settings(),
            selected,
            wall,
            scene_frame,
            dynamic_source,
            scene_selection,
            scene_placement,
            save_pressed,
            save_key,
            history_pressed,
        )
    };
    let context_ready = if asset_host { asset_context_ready } else { scene_context_ready };
    let mut state = inputs.p1();
    #[cfg(feature = "validation")]
    let validation_move_key = keyboard.just_pressed(KeyCode::KeyG);
    #[cfg(feature = "validation")]
    if validation_move_key {
        state.validation_move_key_serial = state.validation_move_key_serial.wrapping_add(1);
        state.validation_move_key_context = "输入系统在可用性检查前返回".into();
    }
    #[cfg(feature = "validation")]
    let validation_pick_press = state.active() && mouse.just_pressed(MouseButton::Left);
    #[cfg(feature = "validation")]
    if validation_pick_press {
        state.validation_pick_press_serial = state.validation_pick_press_serial.wrapping_add(1);
        state.validation_pick_press_context = "输入系统在可用性检查前返回".into();
    }
    if !state.active() {
        state.jobs.poll();
    }
    let release_was_captured = state.release_capture;
    if !mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
        && !mouse.any_just_released([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
    {
        state.release_capture = false;
    }
    let mut request = state.request.take();
    state.hover = None;
    state.handle_hover = None;
    // F12 必须先收回未确认的幽灵，再进入现有关闭保护；输入所有权不能让编辑器无法关闭。
    if window_focused && state.active() && keyboard.just_pressed(KeyCode::F12) {
        exit(&mut state, &mut world, &session);
        if context_ready {
            editor.toggle_close_request();
        }
        keyboard.clear_just_pressed(KeyCode::F12);
        return;
    }
    if window_focused && state.scene_entry.is_some() && keyboard.just_pressed(KeyCode::F12) {
        state.scene_entry = None; // 关闭键仍留给编辑器，不让稍后重开时自动进入旧目标。
        return;
    }
    let main_scene_locked = writes.as_deref().zip(session.draft.as_ref()).is_some_and(|(writes, draft)|
        writes.blocks_main_scene(draft));
    let active_blocker = state.target.as_ref().and_then(|target| match target {
        EditTarget::Native(target) => native_write_blocker(writes.as_deref(), &target.origin),
        EditTarget::Scene(target) => (main_scene_locked && target.boundary.is_none()).then_some(BLENDER_FILE_BLOCKER),
    }).or_else(|| {
        let entry = state.pending_scene_entry()?;
        writes.as_deref()?.write_blocker(&feathrise_editor_core::workspace_asset_root().join(&entry.source.path))
    });
    if let Some(reason) = active_blocker {
        // 等待资源或后台手势期间也可能取得外部租约；统一恢复对象姿态并取消旧候选。
        exit(&mut state, &mut world, &session);
        keyboard.clear_just_pressed(KeyCode::Tab);
        editor.status = reason.into();
        return;
    }
    if window_focused && asset_host && state.moving() && save_pressed && context_ready {
        cancel_move(&mut state, &mut world, &session);
        editor.status = "已取消未确认的元素变换，继续保存此前确认的 GLB 修改".into();
        return; // 保存键留给文件工作区，不将临时候选写入草稿。
    }
    if window_focused
        && state.moving()
        && save_pressed
        && context_ready
        && !session.saving
        && !editor.save_requested
        && batch.as_ref().is_none_or(|batch| !batch.busy())
        && !asset_host
        && state.target.as_ref().is_some_and(|target| match target {
            EditTarget::Scene(target) => target_is_current(target, &editor, &session, selected.as_ref(), wall),
            EditTarget::Native(target) => scene_frame.as_ref().is_some_and(|frame| frame.matches_scene_target(target)),
        })
    {
        exit(&mut state, &mut world, &session);
        editor.save_requested = true;
        if let Some(key) = save_key {
            keyboard.clear_just_pressed(key);
        }
        editor.status = "已取消未确认的元素变换，正在保存此前确认的场景修改".into();
        return; // 复用已有保存请求，不把临时幽灵写入磁盘；释放帧的鼠标门不能吞掉已配置的保存键。
    }
    if window_focused && !asset_host && state.moving() && save_pressed
        && matches!(state.target.as_ref(), Some(EditTarget::Native(target))
            if matches!(&target.origin, NativeOrigin::Scene { .. }))
    {
        // 来源失效或保存暂不可用时也先撤掉候选；按键交回原保存系统处理。
        exit(&mut state, &mut world, &session);
        editor.status = "已取消未确认的元素变换".into();
        return;
    }
    if !state.active() && guard.blocked() {
        return; // 数字捕获在松键帧已清空，公共门仍持有该次释放；只拦新会话，不能用自身预览的门取消自己。
    }
    let camera = view.map(|view| view.camera);
    let view_size = camera.map(|camera| camera.size);
    let cursor = view.and_then(|view| view.cursor);
    let pointer_over_viewport = view.is_some_and(|view| view.hovered) && !pointer_over_ui;
    let document_available = context_ready
        && !session.saving
        && !editor.save_requested
        && (asset_host || batch.as_ref().is_none_or(|batch| !batch.busy()))
        && (asset_host || selection
            .as_ref()
            .is_none_or(|selection| selection.members.len() <= 1));
    let available = document_available && camera.is_some() && (asset_host || viewport.is_some());
    let native_frame = if asset_host { asset_frame.as_ref() } else { scene_frame.as_ref() };
    #[cfg(feature = "validation")]
    if validation_move_key {
        let frame = native_frame.map(|frame| (frame.ready, frame.base_ready, frame.waiting_for_assets,
            frame.busy, frame.base_error.as_deref()));
        let same_target = match (&state.target, native_frame) {
            (Some(EditTarget::Native(target)), Some(frame)) if !asset_host => Some(frame.matches_scene_target(target)),
            _ => None,
        };
        state.validation_move_key_context = format!(
            "焦点 {window_focused}，上下文 {context_ready}，交互可用 {available}，编辑 {}，选区 {}，来源帧(就绪,基础,等待资产,忙,错误) {frame:?}，目标同版 {same_target:?}",
            state.active(), state.selected_count());
    }
    #[cfg(feature = "validation")]
    if validation_pick_press {
        let frame = native_frame.map(|frame| (frame.ready, frame.base_ready, frame.waiting_for_assets,
            frame.busy, frame.base_error.as_deref()));
        let same_target = match (&state.target, native_frame) {
            (Some(EditTarget::Native(target)), Some(frame)) if !asset_host => Some(frame.matches_scene_target(target)),
            _ => None,
        };
        state.validation_pick_press_context = format!(
            "焦点 {window_focused}，上下文 {context_ready}，可用 {available}，画布 {pointer_over_viewport}，界面遮挡 {pointer_over_ui}，光标 {cursor:?}，释放占用 {release_was_captured}，类型 {:?}，选区 {}，来源帧(就绪,基础,等待资产,忙,错误) {frame:?}，目标同版 {same_target:?}",
            state.kind, state.selected_count());
    }
    let scene_selection_current = |target: &NativeTarget| match &target.origin {
        NativeOrigin::Scene { object, .. } => match &object.key {
            crate::ui::scene_context_menu::SceneObjectKey::Placement { mesh: Some(mesh), .. } =>
                scene_selection.as_ref() == Some(mesh),
            crate::ui::scene_context_menu::SceneObjectKey::Placement { id, mesh: None, .. } =>
                scene_placement.as_ref() == Some(id),
            _ => false,
        },
        _ => false,
    };
    // 收放右栏或拖动分隔条只暂时占用鼠标。保留空闲网格的选区，仍核对文档、目标和模式。
    let pause_for_layout = layout_owns_mouse && !state.moving() && !state.surface.paint.drawing();
    if state.active()
        && ((!available && !pause_for_layout)
            || mode.mode != ViewportMode::Select
            || !state.target.as_ref().is_some_and(|target| match target {
                EditTarget::Scene(target) => !asset_host && target_is_current(target, &editor, &session, selected.as_ref(), wall),
                EditTarget::Native(target) => if asset_host { asset_target_current } else {
                    native_frame.is_some_and(|frame| frame.node == target.node && target.origin.same_target(&frame.origin))
                        // 撤销首次表面修改后已是内置对象，同名选择不能再替代原生来源票据。
                        || selected.is_none() && scene_selection_current(target)
                },
            }))
    {
        exit(&mut state, &mut world, &session);
        editor.status = "点边面编辑已结束；未确认的元素变换已取消".into();
        return;
    }
    // 布局调整和属性数值输入期间，键鼠不能穿透到网格工具。
    if !window_focused || pause_for_layout || field_owns_input || save_pressed || history_pressed {
        state.cancel_uv_drag();
    }
    if pause_for_layout || (asset_host && field_owns_input && !state.moving()) { return; }
    if !window_focused {
        state.surface.paint.cancel();
        if state.waiting_pick.take().is_some() {
            state.release_capture = true;
            editor.status = "窗口失焦，已取消等待中的元素选择".into();
        }
        // 系统切窗只暂停网格输入，保留编辑目标、元素模式和已确认选区。
        // 先撤销预览，再丢掉失焦时产生的释放和确认，避免回到窗口后采用旧手势。
        keyboard.clear_just_pressed(KeyCode::Tab);
        if state.movement.is_some() {
            cancel_move(&mut state, &mut world, &session);
            editor.status = "窗口失焦，已取消未确认的元素变换".into();
        } else if state.boxing() || state.jobs.waiting() == Some(JobKind::BoxSelection) {
            if let Some(selection) = state.box_selection.take() {
                state.selected = selection.before;
            }
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "已取消框选，保留原选择".into();
        }
        return;
    }
    let modified_for_toggle = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight,
        KeyCode::AltLeft, KeyCode::AltRight, KeyCode::SuperLeft, KeyCode::SuperRight]);
    let mut resume_scene_entry = false;
    if let Some((entry, _)) = state.scene_entry.as_mut()
        && let Some(frame) = native_frame.filter(|frame| frame.matches_scene_entry_source(entry))
    {
        // 场景时间轴归还姿态会改变世界矩阵；旧投影由原版本门淘汰，再准备当前实例的静置画面。
        entry.world = frame.world;
    }
    if let Some((entry, requested_mode)) = state.scene_entry.as_ref() {
        let selected = match &entry.object.key {
            crate::ui::scene_context_menu::SceneObjectKey::Placement { mesh: Some(mesh), .. } =>
                scene_selection.as_ref() == Some(mesh),
            crate::ui::scene_context_menu::SceneObjectKey::Placement { id, mesh: None, .. } =>
                scene_placement.as_ref() == Some(id),
            _ => false,
        };
        // 保留发起进入时的工具；等待期间主动切换工具仍会撤销旧意图。
        let current = !asset_host && selected && mode.mode == *requested_mode
            && editor.selected_scene_id.as_ref() == Some(&entry.object.scene_id)
            && session.draft.as_ref().is_some_and(|draft| draft.scene_id == entry.object.scene_id)
            && native_frame.is_none_or(|frame| frame.matches_scene_entry(entry));
        let cancel = request == Some(MeshEditAction::Toggle)
            || keyboard.just_pressed(KeyCode::Tab) && !modified_for_toggle
            || keyboard.just_pressed(KeyCode::Escape);
        if !current || cancel {
            state.scene_entry = None;
            if cancel {
                keyboard.clear_just_pressed(KeyCode::Tab);
                keyboard.clear_just_pressed(KeyCode::Escape);
                editor.status = "已取消进入网格编辑".into();
                return;
            }
        } else {
            resume_scene_entry = available && native_frame.is_some_and(|frame| frame.ready && !frame.busy);
            if !resume_scene_entry {
                // 失败票据绑定冻结的实例和草稿，不能被后续准备状态覆盖。
                editor.status = owners.p1().scene_projection.as_deref()
                    .and_then(|projection| projection.error(entry)).map_or_else(
                        || "正在准备场景 GLB 的基础网格，Tab 或 Esc 取消".into(),
                        |error| format!("{error}，Tab 或 Esc 取消"),
                    );
                return;
            }
        }
    }
    if !available {
        state.waiting_pick = None; // 视口或作者上下文消失后不能复活旧点击。
        return;
    }
    if state.active() && (request == Some(MeshEditAction::Toggle)
        || keyboard.just_pressed(KeyCode::Tab) && !modified_for_toggle)
    {
        keyboard.clear_just_pressed(KeyCode::Tab);
        exit(&mut state, &mut world, &session);
        editor.status = "对象模式：已保留确认的网格编辑".into();
        return;
    }
    if state.active() && !state.moving() && (save_pressed || history_pressed) { return; }
    let receipt = {
        let mut native = owners.p1();
        let pending = match state.target.as_ref() {
            Some(EditTarget::Native(target)) => target.pending_commit.filter(|id| *id != 0),
            _ => None,
        };
        native.receipts.as_mut().and_then(|receipts| receipts.read()
            .find(|receipt| Some(receipt.id) == pending).map(|receipt| receipt.result.clone()))
    };
    if let Some(result) = receipt {
        if let Some(EditTarget::Native(target)) = state.target.as_mut() {
            target.pending_commit = None;
            if !matches!(&result, Ok(true)) { target.pending_selection = None; }
        }
        if let Err(error) = result { editor.status = format!("未采用元素变换：{error}"); }
    }
    let requested_transform = matches!(request, Some(MeshEditAction::Move | MeshEditAction::Rotate | MeshEditAction::Scale))
        || !modified_for_toggle && [KeyCode::KeyG, KeyCode::KeyR, KeyCode::KeyS]
            .into_iter().any(|key| keyboard.just_pressed(key));
    if let Some(pick) = state.waiting_pick.take() {
        let current = native_frame.is_some_and(|frame| frame.matches_scene_entry(&pick.entry))
            && matches!((&state.target, native_frame),
                (Some(EditTarget::Native(target)), Some(frame)) if frame.matches_scene_target(target))
            && state.kind == pick.kind && state.tool == pick.tool && state.selected.same_snapshot(&pick.original)
            && state.world_mesh.as_ref().is_some_and(|mesh| Arc::ptr_eq(mesh, &pick.mesh))
            && camera == Some(pick.camera) && view_size == Some(pick.viewport_size);
        let cancel = keyboard.just_pressed(KeyCode::Escape) || request == Some(MeshEditAction::Cancel)
            || mouse.just_pressed(MouseButton::Right) || mouse.just_pressed(MouseButton::Middle);
        let kind = match request {
            Some(MeshEditAction::Kind(kind)) => Some(kind),
            _ if !modified_for_toggle && keyboard.just_pressed(KeyCode::Digit1) => Some(MeshElementKind::Vertex),
            _ if !modified_for_toggle && keyboard.just_pressed(KeyCode::Digit2) => Some(MeshElementKind::Edge),
            _ if !modified_for_toggle && keyboard.just_pressed(KeyCode::Digit3) => Some(MeshElementKind::Face),
            _ => None,
        };
        let select_all = request == Some(MeshEditAction::SelectAll)
            || !modified_for_toggle && keyboard.just_pressed(KeyCode::KeyA);
        let tool = match request { Some(MeshEditAction::Tool(tool)) => Some(tool), _ => None };
        if current && cancel {
            keyboard.clear_just_pressed(KeyCode::Escape);
            state.release_capture = true;
            editor.status = "已取消等待中的元素选择".into();
            return;
        }
        if current && (kind.is_some() || select_all || tool.is_some()) {
            // 新工具/模式是新的明确输入；撤销旧拾取后沿用正常选区转换。
            if let Some(kind) = kind {
                state.selected = pick.mesh.convert_selection(state.kind, kind, &state.selected);
                state.kind = kind;
                if !state.supports_tool(state.tool) { state.tool = ViewportMode::Move; }
            }
            if select_all { state.selected = pick.mesh.all(state.kind); }
            if let Some(tool) = tool.filter(|tool| state.supports_tool(*tool)) { state.tool = tool; }
            state.release_capture = true;
            editor.status = "已取消等待中的元素选择并切换工具或选区".into();
            return;
        }
        if current && !requested_transform {
            if native_frame.is_some_and(|frame| frame.ready && frame.base_ready && !frame.busy) {
                state.selected = pick.proposed;
                state.pivot = None;
                #[cfg(feature = "validation")]
                {
                    state.validation_pick_press_handled = pick.serial;
                    state.validation_pick_press_context.push_str("；来源收口后已处理等待中的选择");
                }
            } else if native_frame.is_some_and(|frame| frame.waiting_for_assets && !frame.busy) {
                state.waiting_pick = Some(pick);
            }
        }
    }
    let mut starting_while_waiting = false;
    let mut pointer_while_waiting = false;
    if let (Some(EditTarget::Native(target)), Some(frame)) = (&state.target, native_frame) {
        if target.pending_commit.is_some_and(|id| id != 0) || target.pending_commit == Some(0) && frame.busy {
            if keyboard.just_pressed(KeyCode::Escape) && let Some(cancel) = state.surface.file_cancel.upgrade() {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                keyboard.clear_just_pressed(KeyCode::Escape);
                editor.status = "正在取消表面编辑".into();
            }
            return; // 等待与本次事务匹配的真实回执，不能使用旧来源继续编辑。
        }
        let changed = !target.origin.same_version(&frame.origin)
            || target.root != frame.root || target.entity != frame.entity || target.world != frame.world;
        // 场景投影以目标草稿驱动画面准备：先更新该身份，仍由 ready 阻止用户操作。
        // 文件标签继续等待画布就绪，避免用旧节点身份进入新文档。
        if changed && (frame.ready || matches!(&frame.origin, NativeOrigin::Scene { .. })) {
            let pending = target.pending_selection.clone();
            if state.moving() { cancel_move(&mut state, &mut world, &session); }
            state.cancel_uv_drag();
            state.surface.entry = None;
            let previous = pending.or(state.world_mesh.take().map(|mesh|
                SelectionTransfer::Reload(mesh, state.kind, state.selected.clone())));
            let target = match state.target.as_mut() {
                Some(EditTarget::Native(target)) => target,
                _ => unreachable!(),
            };
            target.origin = frame.origin.clone();
            target.root = frame.root;
            target.entity = frame.entity;
            target.world = frame.world;
            target.pending_commit = None;
            target.source = None;
            target.author = None;
            let frame = frame.clone();
            state.jobs.submit_async_cancellable(JobKind::Enter, move |cancel| native_entry(frame, previous, cancel));
            editor.status = "正在同步 GLB 草稿和网格选择".into();
            return;
        }
        // 同版来源仅等待事件冲刷时保留真实按键和指针起点；确认前不发布未核验的结果。
        let requested_pointer = request.is_none() && pointer_over_viewport && cursor.is_some()
            && !release_was_captured && mouse.just_pressed(MouseButton::Left)
            && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle]);
        starting_while_waiting = !frame.ready && frame.waiting_for_assets && !frame.busy
            && frame.matches_scene_target(target) && state.world_mesh.is_some()
            && state.movement.is_none() && !state.boxing() && (requested_transform || requested_pointer)
            && !keyboard.just_pressed(KeyCode::Escape) && request != Some(MeshEditAction::Cancel)
            && !mouse.just_pressed(MouseButton::Right) && !mouse.just_pressed(MouseButton::Middle);
        pointer_while_waiting = starting_while_waiting && requested_pointer && !requested_transform;
        let waiting_gesture = frame.waiting_for_assets && (state.movement.is_some() || starting_while_waiting);
        if !frame.ready && !waiting_gesture {
            if state.movement.is_some() { cancel_move(&mut state, &mut world, &session); }
            if let Some(selection) = state.box_selection.take() { state.selected = selection.before; }
            if state.jobs.waiting() == Some(JobKind::BoxSelection) { state.jobs.cancel(); }
            editor.status = "正在等待 GLB 画布与草稿同步".into();
            return;
        }
        if !frame.base_ready && !waiting_gesture {
            // 进入阶段的后台网格读取不能被就绪门取消；换代后先认领新目标，再等待显示票据。
            if state.movement.is_some() { cancel_move(&mut state, &mut world, &session); }
            if let Some(selection) = state.box_selection.take() { state.selected = selection.before; }
            if state.jobs.waiting() == Some(JobKind::BoxSelection) { state.jobs.cancel(); }
            editor.status = frame.base_error.clone().unwrap_or_else(|| "正在准备 GLB 基础网格显示".into());
            return;
        }
        if target.pending_commit.is_some() {
            if let Some(EditTarget::Native(target)) = state.target.as_mut() {
                target.pending_commit = None;
                target.pending_selection = None;
            }
            // 队列未产生新草稿说明已拒绝，原工作网格和原选区保持不变。
        }
    }
    if matches!(state.target, Some(EditTarget::Native(_))) && native_frame.is_none() {
        if state.moving() { cancel_move(&mut state, &mut world, &session); }
        if request == Some(MeshEditAction::Toggle) || keyboard.just_pressed(KeyCode::Tab) {
            keyboard.clear_just_pressed(KeyCode::Tab);
            exit(&mut state, &mut world, &session);
            editor.status = "已返回对象模式，保留已确认的表面编辑".into();
            return;
        }
        editor.status = "正在等待选中节点与 GLB 草稿同步".into();
        return;
    }
    let camera = camera.expect("已检查相机");
    let modified = keyboard.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ]);
    let keyboard_toggle = keyboard.just_pressed(KeyCode::Tab) && !modified;
    if request == Some(MeshEditAction::Toggle) || keyboard_toggle || resume_scene_entry {
        keyboard.clear_just_pressed(KeyCode::Tab);
        if state.active() {
            exit(&mut state, &mut world, &session);
            editor.status = "对象模式：已保留确认的网格编辑".into();
            return;
        }
        if release_was_captured || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]) {
            return;
        }
        if selected.is_none() && wall.is_none() && let Some(target) = dynamic_source {
            state.scene_entry = None;
            if target.hidden || target.locked || !target.current(&editor, &session) {
                editor.status = "GLB 目标已变化、隐藏或锁定".into();
            } else if let Some(messages) = owners.p1().source_mesh.as_mut() {
                messages.write(crate::ui::asset_preview::animation::OpenSourceMesh(target));
            }
            return;
        }
        if asset_host || (selected.is_none() && wall.is_none() && scene_frame.is_some()) {
            let Some(frame) = native_frame.cloned() else {
                editor.status = "请先在 GLB 场景树或画布中选择网格节点，并等待文件加载".into();
                return;
            };
            if let Some(reason) = native_write_blocker(writes.as_deref(), &frame.origin) {
                editor.status = reason.into();
                return;
            }
            if frame.busy || matches!(&frame.origin, NativeOrigin::Asset { document, .. } if document.read_only) {
                editor.status = "GLB 正在处理其他操作或为只读状态，暂不能编辑网格".into();
                return;
            }
            if !frame.ready {
                if !asset_host {
                    state.scene_entry = frame.scene_entry().map(|entry| (entry, mode.mode));
                    editor.status = "正在准备场景 GLB 的基础网格，Tab 或 Esc 取消".into();
                } else {
                    editor.status = "GLB 画布尚未与当前草稿同步，请等待模型加载".into();
                }
                return;
            }
            if asset_host && let Some(animation) = owners.p1().tree.p1().as_deref_mut() {
                animation.stop_rig_preview();
                animation.playing = false;
            }
            state.scene_entry = None;
            state.target = Some(EditTarget::Native(NativeTarget {
                origin: frame.origin.clone(), root: frame.root, node: frame.node, entity: frame.entity,
                world: frame.world, source: None, author: None, pending_commit: None, pending_selection: None,
            }));
            state.selected = MeshSelection::default();
            state.kind = MeshElementKind::Vertex;
            if !state.supports_tool(state.tool) { state.tool = ViewportMode::Move; }
            let previous = state.begin_surface_entry(&frame.origin, frame.node)
                .map(|mesh| SelectionTransfer::Reload(mesh, state.kind, state.selected.clone()));
            state.jobs.submit_async_cancellable(JobKind::Enter, move |cancel| native_entry(frame, previous, cancel));
            state.release_capture = true;
            editor.tool = EditorTool::Inspect;
            editor.placement_transform_enabled = false;
            world.commands.queue(|world: &mut World| {
                if let Some(mut mode) = world.get_resource_mut::<ViewportModeState>() { mode.mode = ViewportMode::Select; }
            });
            editor.status = "正在准备 GLB 网格选区，Tab 返回对象模式".into();
            return;
        }
        let (index, record, boundary, count) = if let Some((index, path)) = wall {
            let count = path.surface.as_ref().map_or(path.points.len() * 2, |surface| surface.geometry.vertex_count());
            let record = crate::authoring::boundary::mesh_record(path, path.surface.clone());
            (index, record, Some(Arc::new(path.clone())), count)
        } else if let Some((index, record)) = selected {
            if main_scene_locked {
                editor.status = BLENDER_FILE_BLOCKER.into();
                return;
            }
            let Some(geometry) = record.asset_target.editable_geometry() else {
                editor.status = "所选对象没有可编辑的网格".into();
                return;
            };
            if record.terrain_patch.is_some() || record.building_preset_id.is_some() {
                editor.status = "该对象使用独立的作者工具".into();
                return;
            }
            if let Err(error) = record.asset_target.validate() {
                editor.status = format!("无法进入网格编辑：{error}");
                return;
            }
            (index, record, None, geometry.vertex_count())
        } else {
            editor.status = "请先选择支持点边面编辑的对象".into();
            return;
        };
        let entry = {
            let mut record = record.clone();
            let boundary = boundary.clone();
            move || {
                if let Some(path) = &boundary && path.surface.is_none() {
                    // 历史折线仅在入口转换，后续操作持有与普通网格一致的冻结配方。
                    record = crate::authoring::boundary::mesh_record(path, Some(path.editable_surface()?));
                }
                let mesh = prepare_world_mesh(&record)?;
                Ok(Prepared::Source { record, mesh })
            }
        };
        state.target = Some(EditTarget::Scene(SceneTarget {
            scene_id: session.draft.as_ref().expect("选择来自当前草稿").scene_id.clone(),
            index,
            author_revision: session.revision,
            structure_revision: session.placement_structure_revision,
            record,
            boundary,
        }));
        // 进入编辑时由用户选取元素，避免给空白中心显示一个像顶点的手柄。
        state.selected = MeshSelection::default();
        state.kind = MeshElementKind::Vertex;
        if !state.supports_tool(state.tool) {
            state.tool = ViewportMode::Move;
        }
        if count <= IMMEDIATE_VERTICES {
            match entry() {
                Ok(Prepared::Source { record, mesh }) => {
                    state.target.as_mut().and_then(EditTarget::scene_mut).expect("已有场景编辑目标").record = record;
                    state.world_mesh = Some(mesh);
                }
                Err(error) => {
                    exit(&mut state, &mut world, &session);
                    editor.status = format!("无法进入网格编辑：{error}");
                    return;
                }
                _ => unreachable!("入口只准备网格来源"),
            }
        } else {
            state.jobs.submit(JobKind::Enter, entry);
        }
        state.release_capture = true;
        editor.tool = EditorTool::Inspect;
        editor.placement_transform_enabled = false;
        world.commands.queue(|world: &mut World| {
            if let Some(mut mode) = world.get_resource_mut::<ViewportModeState>() {
                mode.mode = ViewportMode::Select;
            }
        }); // MoveInputContext 只读同一模式资源，延迟原子切换避免系统参数读写冲突。
        editor.status = if state.world_mesh.is_some() {
            "编辑模式 · 1 点 / 2 边 / 3 面 · A 全选 · Tab 返回对象"
        } else {
            "正在准备网格选区，Tab 返回对象模式"
        }.into();
        return;
    }
    if !state.active() {
        return;
    }
    if let Some(textures) = &mut owners.p1().textures {
        for picked in textures.read() {
            if let Err(reason) = state.receive_texture(picked) { editor.status = reason; }
        }
    }
    let ready = state.jobs.poll();
    if state.world_mesh.is_none() {
        match ready {
            Some((JobKind::Enter, Ok(Prepared::Source { record, mesh }))) => {
                // JobKind::Enter 由会话票据筛选，函数开头已复核场景、对象及作者修订。
                state.target.as_mut().and_then(EditTarget::scene_mut).expect("活动场景来源").record = record;
                state.world_mesh = Some(mesh);
                editor.status = "编辑模式 · 1 点 / 2 边 / 3 面 · A 全选 · Tab 返回对象".into();
            }
            Some((JobKind::Enter, Ok(loaded @ (Prepared::NativeSource { .. } | Prepared::AuthorSource { .. })))) => {
                let Some(EditTarget::Native(target)) = state.target.as_mut() else { return; };
                let (mesh, selected, stale_topology) = match loaded {
                    Prepared::NativeSource { source, mesh, selected } => {
                        if !source.origin.same_version(&target.origin) || source.world != target.world { return; }
                        let stale = source.editing.stale;
                        target.source = Some(source);
                        (mesh, selected, stale)
                    }
                    Prepared::AuthorSource { record, mesh, selected } => {
                        target.author = Some(record);
                        (mesh, selected, false)
                    }
                    _ => unreachable!(),
                };
                if let Some(SelectionTransfer::Elements(kind, _)) = target.pending_selection.take() {
                    state.kind = kind;
                }
                state.selected = selected;
                state.world_mesh = Some(mesh);
                state.pivot = None;
                editor.status = if state.stale_modifiers() { "修改器配方与几何不符，已保留当前网格，可用「保留结果」清除失效配方" }
                    else if state.evaluated() { "当前显示修改器结果，点「编辑基础」继续改形" }
                    else if stale_topology { "部分多边面或 UV 接缝与模型不符，已忽略失效记录" }
                    else { "编辑模式 · 1 点 / 2 边 / 3 面 · A 全选 · Tab 返回对象" }.into();
            }
            Some((JobKind::Enter, Err(error))) => {
                exit(&mut state, &mut world, &session);
                editor.status = format!("无法进入网格编辑：{error}");
            }
            _ => {}
        }
        if state.world_mesh.is_some() && let Some(action) = state.surface.pending_modifier.take() {
            // 外链静态 GLB 切到同一模型文档后再派发，仍走原节点与版本校验。
            state.request = Some(MeshEditAction::Modifier(action));
        } else if state.world_mesh.is_some() && state.surface.open && !state.surface_open() {
            if let Err(reason) = state.start_surface_entry(&session, None) {
                state.surface.open = false;
                editor.status = reason;
            }
        }
        return;
    }
    let mesh = Arc::clone(state.world_mesh.as_ref().expect("网格已准备"));
    let escape = keyboard.just_pressed(KeyCode::Escape)
        || (state.moving() && mouse.just_pressed(MouseButton::Right))
        || request == Some(MeshEditAction::Cancel);
    if state.jobs.waiting() == Some(JobKind::Analyze) || matches!(ready, Some((JobKind::Analyze, _))) {
        if escape {
            state.jobs.cancel();
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消网格分析，保留原选择".into();
        } else if let Some((_, result)) = ready {
            editor.status = result.and_then(|r| state.accept_analysis(r)).unwrap_or_else(|e| e);
        }
        return;
    }
    if state.jobs.waiting() == Some(JobKind::Texture) || matches!(ready, Some((JobKind::Texture, _))) {
        if escape {
            state.jobs.cancel();
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消材质任务".into();
        } else if let Some((_, result)) = ready {
            let mut native = owners.p1();
            editor.status = result.and_then(|prepared| {
                if let Prepared::SurfaceLoaded(entry, resume) = prepared {
                    state.accept_surface_entry(&session, entry)?;
                    if let Some(MeshEditAction::Shape(ShapeEdit::Bridge)) = resume {
                        state.request = resume;
                        return Ok("正在准备桥接预览".into());
                    }
                    if let Some(MeshEditAction::Modifier(action)) = resume {
                        return state.modifier_action(action, &session, native.documents.as_deref(), native.tree.p1().as_deref_mut());
                    }
                    if state.surface.open { return Ok("已更新 UV 与材质".into()); }
                    return state.surface_action(MeshSurfaceAction::Toggle, None, &session,
                        native.documents.as_deref(), native.tree.p1().as_deref_mut(), None).map(String::from);
                }
                if let Prepared::SurfaceChanged(change, transfer) = prepared {
                    let Some(change) = change else { return Ok("表面未变化".into()); };
                    let index = world.commit_surface(&mut session, &mut editor, *change)?;
                    let Some((object, source, hash)) = main_scene_source(&session, index) else {
                        exit(&mut state, &mut world, &session);
                        return Ok("表面已更新，等待场景预览".into());
                    };
                    let node = source.node.as_ref().ok_or("场景节点已失效")?.index;
                    let edits = session.draft.as_ref().expect("已采用场景表面").source_glb_edits.clone();
                    let pending_selection = Some(transfer);
                    state.target = Some(EditTarget::Native(NativeTarget {
                        world: source.world, node, origin: NativeOrigin::Scene { object, source, edits, hash },
                        root: Entity::PLACEHOLDER, entity: Entity::PLACEHOLDER, source: None, author: None,
                        pending_commit: None, pending_selection,
                    }));
                    state.surface.entry = None;
                    state.world_mesh = None;
                    state.pivot = None;
                    return Ok("已更新场景表面，正在同步网格".into());
                }
                if let Prepared::MaterialNodes(source, draft) = prepared {
                    if !state.nodes_open() || state.surface_source().is_none_or(|s| !Arc::ptr_eq(s, &source)) {
                        return Err("材质节点来源已变化".into());
                    }
                    state.surface.nodes = draft;
                    return Ok("已更新节点草稿，烘焙后应用到选面".into());
                }
                if let Prepared::PaintSample(source, color) = prepared { return state.accept_sample(&source, color); }
                let Prepared::Texture(bytes) = prepared else { return Err("贴图任务已失效".into()); };
                state.surface_action(MeshSurfaceAction::Texture, Some(bytes), &session, native.documents.as_deref(),
                    native.tree.p1().as_deref_mut(), None).map(String::from)
            }).unwrap_or_else(|reason| reason);
        }
        return;
    }
    if matches!(state.jobs.waiting(), Some(JobKind::BoxSelection))
        || matches!(ready, Some((JobKind::BoxSelection, _)))
    {
        if escape {
            state.jobs.cancel();
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消框选，保留原选择".into();
        } else if let Some((_, Ok(Prepared::Selection {
            selected, camera: frozen_camera, viewport_size,
        }))) = ready {
            if camera == frozen_camera && view_size == Some(viewport_size) {
                state.selected = selected;
                editor.status = format!("框选完成，已选 {} {}", state.selected_count(), state.kind.label());
            } else {
                editor.status = "视口已变化，已保留原选择".into();
            }
        }
        return;
    }
    if let Some(mut selection) = state.box_selection.take() {
        if escape
            || camera != selection.camera
            || view_size != Some(selection.viewport_size)
        {
            state.selected = selection.before;
            state.release_capture = true;
            keyboard.clear_just_pressed(KeyCode::Escape);
            editor.status = "已取消框选，保留原选择".into();
            return;
        }
        if pointer_over_viewport && let Some(cursor) = cursor {
            if selection.start.is_none() && mouse.just_pressed(MouseButton::Left) {
                selection.start = Some(cursor);
                selection.add = keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
                selection.subtract =
                    keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
            }
            selection.current = Some(cursor);
        }
        let confirm =
            request == Some(MeshEditAction::Confirm) || keyboard.just_pressed(KeyCode::Enter);
        keyboard.clear_just_pressed(KeyCode::Enter);
        if confirm || (selection.start.is_some() && mouse.just_released(MouseButton::Left)) {
            // 按钮/Enter采用最后冻结的框；尚未画框时明确退出并保留选择，不留无效确认入口。
            if (confirm || pointer_over_viewport)
                && let (Some(start), Some(end)) = (selection.start, selection.current)
            {
                let source = Arc::clone(&mesh);
                let kind = state.kind;
                let viewport_size = selection.viewport_size;
                let work = move || {
                    let selected = source.in_box(kind, camera, start, end);
                    let mut result = selection.before;
                    if selection.subtract {
                        result.subtract(&selected);
                    } else if selection.add {
                        result.union_with(&selected);
                    } else {
                        result = selected;
                    }
                    result
                };
                if mesh.vertices.len() > IMMEDIATE_VERTICES {
                    state.jobs.submit(JobKind::BoxSelection, move || Ok(Prepared::Selection {
                        selected: work(), camera, viewport_size,
                    }));
                    editor.status = "正在计算框选，Esc 取消".into();
                } else {
                    state.selected = work();
                    editor.status = format!("框选完成：已选{}{}", state.selected_count(), state.kind.label());
                }
            } else {
                state.selected = selection.before;
                editor.status = if confirm {
                    "框选已结束，保留原选择"
                } else {
                    "框选在视口外释放，保留原选择"
                }
                .into();
            }
            state.release_capture = true;
        } else if selection.start.is_some() && !mouse.pressed(MouseButton::Left) {
            state.selected = selection.before;
            state.release_capture = true;
        } else {
            state.box_selection = Some(selection);
        }
        keyboard.clear_just_pressed(KeyCode::KeyB);
        return;
    }
    if state.movement.is_some() {
        if escape || keyboard.just_pressed(KeyCode::Tab) {
            cancel_move(&mut state, &mut world, &session);
            keyboard.clear_just_pressed(KeyCode::Escape);
            keyboard.clear_just_pressed(KeyCode::Tab);
            editor.status = "已取消元素变换，恢复原网格".into();
            return;
        }
        let mut movement = state.movement.take().expect("移动状态已检查");
        let current_camera = movement.camera == camera && view_size == Some(movement.viewport_size);
        if !current_camera || mouse.pressed(MouseButton::Middle) {
            world.restore(&mut state, &session);
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "视口或导航状态变化，已取消元素变换".into();
            return;
        }
        let waiting_release = movement.waiting_source.as_ref().is_some_and(|waiting| waiting.confirmation.is_some());
        if movement.dragging && !movement.confirm_pending && !waiting_release
            && ((!mouse.pressed(MouseButton::Left) && !mouse.just_released(MouseButton::Left))
                || (mouse.just_released(MouseButton::Left) && !pointer_over_viewport))
        {
            world.restore(&mut state, &session);
            state.jobs.cancel();
            state.release_capture = true;
            editor.status = "手柄在视口外释放，已取消元素变换".into();
            return;
        }
        let deferred_confirmation = if let Some(mut waiting) = movement.waiting_source.take() {
            let same_target = matches!((&state.target, native_frame),
                (Some(EditTarget::Native(target)), Some(frame)) if frame.matches_scene_target(target));
            let selection_changed = state.kind != waiting.kind || state.tool != waiting.tool || !state.selected.same_snapshot(&movement.selected_elements)
                || !Arc::ptr_eq(&mesh, &waiting.mesh);
            let requested_kind = match request {
                Some(MeshEditAction::Kind(kind)) => Some(kind),
                _ if !modified && keyboard.just_pressed(KeyCode::Digit1) => Some(MeshElementKind::Vertex),
                _ if !modified && keyboard.just_pressed(KeyCode::Digit2) => Some(MeshElementKind::Edge),
                _ if !modified && keyboard.just_pressed(KeyCode::Digit3) => Some(MeshElementKind::Face),
                _ => None,
            };
            let select_all = request == Some(MeshEditAction::SelectAll)
                || !modified && keyboard.just_pressed(KeyCode::KeyA);
            let requested_tool = match request { Some(MeshEditAction::Tool(tool)) => Some(tool), _ => None };
            if !same_target || selection_changed || requested_kind.is_some() || select_all || requested_tool.is_some() {
                world.restore(&mut state, &session);
                state.jobs.cancel();
                // 切换是新的用户请求：取消旧意图后仍沿用公共选区转换和工具能力。
                if same_target {
                    if let Some(kind) = requested_kind {
                        state.selected = mesh.convert_selection(state.kind, kind, &state.selected);
                        state.kind = kind;
                        if !state.supports_tool(state.tool) { state.tool = ViewportMode::Move; }
                    }
                    if select_all { state.selected = mesh.all(state.kind); }
                    if let Some(tool) = requested_tool.filter(|tool| state.supports_tool(*tool)) { state.tool = tool; }
                }
                state.release_capture = true;
                editor.status = "来源、选区或工具已变化，已取消等待中的元素变换".into();
                return;
            }
            if native_frame.is_some_and(|frame| frame.waiting_for_assets) {
                for (key, constraint) in [(KeyCode::KeyX, MoveConstraint::X),
                    (KeyCode::KeyY, MoveConstraint::Y), (KeyCode::KeyZ, MoveConstraint::Z)] {
                    if waiting.confirmation.is_none() && keyboard.just_pressed(key) {
                        movement.constraint = if movement.constraint == constraint { MoveConstraint::View } else { constraint };
                    }
                    keyboard.clear_just_pressed(key);
                }
                let confirm = keyboard.just_pressed(KeyCode::Enter) || request == Some(MeshEditAction::Confirm)
                    || pointer_over_viewport && if movement.dragging {
                        mouse.just_released(MouseButton::Left)
                    } else { mouse.just_pressed(MouseButton::Left) };
                if confirm && waiting.confirmation.is_none() {
                    waiting.confirmation = Some(WaitingSourceConfirmation {
                        cursor: pointer_over_viewport.then_some(cursor).flatten(),
                        control: keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
                    });
                }
                keyboard.clear_just_pressed(KeyCode::Enter);
                movement.waiting_source = Some(waiting);
                state.movement = Some(movement);
                editor.status = "正在等待网格资源校验，再开始元素变换，Esc 取消".into();
                return;
            }
            waiting.confirmation
        } else { None };
        for (key, constraint) in [
            (KeyCode::KeyX, MoveConstraint::X),
            (KeyCode::KeyY, MoveConstraint::Y),
            (KeyCode::KeyZ, MoveConstraint::Z),
        ] {
            if deferred_confirmation.is_none() && !movement.confirm_pending
                && movement.topology.is_none()
                && keyboard.just_pressed(key)
            {
                movement.constraint = if movement.constraint == constraint {
                    MoveConstraint::View
                } else {
                    constraint
                };
            }
            keyboard.clear_just_pressed(key);
        }
        let parameter_preview = matches!(movement.topology, Some(TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_)));
        let sculpting = matches!(movement.topology, Some(TopologyOperation::Sculpt(_)));
        let fixed_shape = matches!(movement.topology, Some(TopologyOperation::Shape(edit)) if edit != ShapeEdit::MergeByDistance);
        if let Some((_, result)) = ready {
            match apply_preview(result, &mut movement, &mut state, &mut world, &session) {
                Ok(()) => {
                    if let Some(TopologyOperation::Subdivide(options)) = movement.topology {
                        editor.status = subdivision_status(options);
                    } else if let Some(TopologyOperation::JoinTriangles(preview)) = movement.topology {
                        editor.status = if movement.valid {
                            format!("三角面转四边面 · 最大面夹角 {}°，Enter 确认，Esc 取消", preview.degrees)
                        } else {
                            "没有可合并的相邻三角面，请调整夹角或按 Esc 重新选面".into()
                        };
                    }
                }
                Err(error) if fixed_shape => {
                    // 没有可调参数的操作失败后，立即允许用户补选或改选，不需要先取消空预览。
                    world.restore(&mut state, &session);
                    state.release_capture = true;
                    editor.status = format!("{}未执行，{error}", super::operation_preview::operation_label(&movement));
                    return;
                }
                Err(error) => {
                    if matches!(movement.topology, Some(TopologyOperation::Slide | TopologyOperation::Shape(ShapeEdit::MergeByDistance))) {
                        // 微调失败时旧结果已不对应当前参数，退回初态再允许作者继续调节。
                        world.restore(&mut state, &session);
                        movement.preview = movement.before.clone();
                        movement.visual_mesh = None;
                        movement.result_selection = None;
                        movement.surface_ticket = 0;
                    }
                    editor.status = format!("{}预览无效：{error}", super::operation_preview::operation_label(&movement));
                }
            }
        }
        // 无拖动参数的拓扑命令只计算一次。即使指针仍在工具栏上，也可直接预览并用 Enter 确认。
        movement.adjust_parameter(request);
        let mut pointer_input = if fixed_shape || movement.parameter.is_some() {
            Some((Vec2::ZERO, false))
        } else if let Some(confirmation) = deferred_confirmation {
            confirmation.cursor.map(|cursor| (cursor, confirmation.control))
        } else if pointer_over_viewport {
            cursor.map(|cursor| (cursor, keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])))
        } else { None };
        if sculpting {
            // 一笔内串行采用增量，以队尾最新指针覆盖中间采样。松开时冻结终点，等最后一段完成才提交。
            if !movement.confirm_pending && let Some((point, _)) = pointer_input {
                state.sculpt_pending = Some(point);
            }
            pointer_input = if state.jobs.waiting().is_none() {
                state.sculpt_pending.take().map(|point| (point, false))
            } else { None };
        }
        if let Some(TopologyOperation::Subdivide(options)) = movement.topology && !movement.confirm_pending {
            let mut next = options;
            match request {
                Some(MeshEditAction::SubdivisionCutsDelta(delta)) => {
                    next.cuts = options
                        .cuts
                        .saturating_add_signed(delta)
                        .clamp(1, MAX_SUBDIVISION_CUTS);
                }
                Some(MeshEditAction::SubdivisionCorner(corner)) => next.corner = corner,
                Some(MeshEditAction::ToggleSubdivisionNgons) => {
                    next.create_ngons = !options.create_ngons;
                }
                _ => {}
            }
            if !next.create_ngons && next.corner == SubdivisionCorner::StraightCut {
                next.corner = SubdivisionCorner::InnerVertex;
            }
            if next != options {
                editor.status = refresh_topology(&mut movement, TopologyOperation::Subdivide(next), &mesh, &mut state, &mut world, &session);
            }
        } else if let Some(TopologyOperation::JoinTriangles(preview)) = movement.topology {
            if !movement.confirm_pending && let Some(MeshEditAction::JoinAngle(degrees)) = request
                && degrees <= 180 && degrees != preview.degrees
            {
                let operation = TopologyOperation::JoinTriangles(QuadPreview { degrees, counts: None });
                editor.status = refresh_topology(&mut movement, operation, &mesh, &mut state, &mut world, &session);
            }
        } else if (!movement.confirm_pending || sculpting) && let Some((cursor, control)) = pointer_input {
            let start = *movement.start_cursor.get_or_insert(cursor);
            if !movement.dragging && movement.topology.is_none() && movement.tool == MeshEditTool::Rotate
                && rotation_delta(camera, start, start, movement.origin, movement.constraint).is_err()
            {
                // R 可从轴心启动，等待首个能确定旋转方向的指针。
                movement.start_cursor = rotation_delta(camera, cursor, cursor, movement.origin, movement.constraint)
                    .ok().map(|_| cursor);
                movement.last_input = None;
            }
            let input = (cursor, control, movement.constraint);
            if movement.last_input != Some(input) {
                let accumulate = sculpting && !matches!(movement.topology,
                    Some(TopologyOperation::Sculpt(SculptBrush { active: Some(SculptTip::Grab), .. })));
                if accumulate && let Some((previous, _, _)) = movement.last_input {
                    movement.start_cursor = Some(previous);
                }
                movement.last_input = movement.start_cursor.map(|_| input);
                let mut frozen = movement.clone();
                // 连续笔触只读取最近已采用的候选。抓取和其他手势始终相对最初的冻结网格。
                let source = if accumulate {
                    frozen.visual_mesh.clone().unwrap_or_else(|| mesh.clone())
                } else {
                    frozen.preview = frozen.before.clone();
                    mesh.clone()
                };
                frozen.visual_mesh = None;
                frozen.result_selection = None;
                let kind = state.kind;
                let file_source = matches!(state.target, Some(EditTarget::Native(_)));
                let sliding = matches!(frozen.topology, Some(TopologyOperation::Slide));
                let bridge = if matches!(frozen.topology, Some(TopologyOperation::Shape(ShapeEdit::Bridge)))
                    && matches!(frozen.before, MeshDraft::Scene(_)) {
                    state.surface_source().cloned().zip(state.surface_mesh().cloned())
                } else { None };
                let work = move |cancel: &AtomicBool| {
                    let converting = bridge.is_some();
                    let source = if let Some((native, prepared)) = bridge {
                        frozen.selected_elements = super::selection::recipe_selection(
                            &source, &prepared, &native.primitives, kind, &frozen.selected_elements, cancel)?;
                        frozen.before = MeshDraft::Native { source: native, positions: None, transforms: None,
                            scene_edits: None, topology: None, scene_topology_edits: None };
                        prepared
                    } else { source };
                    let (draft, prepared) = super::operation_preview::pointer_preview(&frozen, &source, kind, cursor, control, cancel)?;
                    let (mesh, visual, selected) = match prepared {
                        Some((mesh, selected)) => {
                            let visual = if converting && !file_source { Some(super::preview::converted_mesh(&draft)?) } else { None };
                            (mesh, visual, Some(selected))
                        }
                        None => {
                            let (mesh, visual) = if file_source && let MeshDraft::Scene(record) = &draft {
                                (prepare_world_mesh_in(record, frozen.author_world)?, None)
                            } else { prepare_draft(&draft)? };
                            if (sculpting || sliding) && matches!(draft, MeshDraft::Native { .. }) {
                                super::sculpt::validate_native(&source, &mesh)?;
                            }
                            let selected = match frozen.topology {
                                Some(TopologyOperation::Shape(ShapeEdit::SubdivisionSurface)) => Some(mesh.all(kind)),
                                Some(TopologyOperation::Slide | TopologyOperation::Shape(ShapeEdit::RecalculateNormals | ShapeEdit::FlipNormals)) =>
                                    Some(frozen.selected_elements.clone()),
                                Some(TopologyOperation::Shape(_)) => Some(MeshSelection::default()),
                                Some(TopologyOperation::Extrude { .. } | TopologyOperation::Sculpt(_)) =>
                                    Some(frozen.selected_elements.clone()),
                                _ => None,
                            };
                            (mesh, visual, selected)
                        }
                    };
                    let origin = (frozen.tool == MeshEditTool::Move).then(|| {
                        selection_center(&mesh.vertices, &frozen.selected_vertices)
                    }).flatten();
                    Ok(Prepared::Motion { draft, mesh, visual, origin, selected })
                };
                if file_source || sculpting || sliding || matches!(movement.topology, Some(TopologyOperation::Shape(_))) || movement.symmetry_x
                    || movement.proportional.enabled
                    || matches!(movement.topology, Some(TopologyOperation::Extrude { .. })) && movement.selected_elements.len() > 1
                    || mesh.vertices.len() > IMMEDIATE_VERTICES
                    || movement.topology.is_some() && mesh.vertices.len() > IMMEDIATE_VERTICES / 2
                {
                    movement.valid = false;
                    state.jobs.submit_async_cancellable(JobKind::Motion, move |cancel| async move { work(&cancel) });
                    editor.status = format!("正在计算{}预览", super::operation_preview::operation_label(&movement));
                } else if let Err(error) = apply_preview(work(&AtomicBool::new(false)), &mut movement, &mut state, &mut world, &session) {
                    editor.status = format!("{}预览无效：{error}", super::operation_preview::operation_label(&movement));
                }
            }
        }
        let confirm = deferred_confirmation.is_some() || movement.confirm_pending || keyboard.just_pressed(KeyCode::Enter)
            || request == Some(MeshEditAction::Confirm)
            || (pointer_over_viewport
                && if movement.dragging {
                    mouse.just_released(MouseButton::Left)
                } else {
                    mouse.just_pressed(MouseButton::Left)
                });
        keyboard.clear_just_pressed(KeyCode::Enter);
        keyboard.clear_just_pressed(KeyCode::KeyG);
        keyboard.clear_just_pressed(KeyCode::KeyR);
        keyboard.clear_just_pressed(KeyCode::KeyS);
        keyboard.clear_just_pressed(KeyCode::KeyA);
        for key in [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3] {
            keyboard.clear_just_pressed(key);
        }
        if confirm {
            if native_frame.is_some_and(|frame| frame.waiting_for_assets) {
                // 已采集本次落点和约束，但来源事件尚未收口时不能提交或用旧候选冒充新结果。
                movement.confirm_pending = true;
                state.movement = Some(movement);
                editor.status = "正在等待网格资源校验，再确认元素变换".into();
                return;
            }
            if state.jobs.waiting().is_some() {
                if !parameter_preview {
                    // 手柄释放后等待这一次真实输入对应的候选，不采用前一个落点。
                    movement.confirm_pending = true;
                }
                state.movement = Some(movement);
                return;
            }
            if !movement.valid {
                if movement.dragging {
                    world.restore(&mut state, &session);
                    state.release_capture = true;
                    if !sculpting { editor.status = "释放时几何无效，已恢复变换前的网格".into(); }
                    return;
                }
                if !parameter_preview {
                    editor.status = "当前几何无效，不能确认；请继续移动或 Esc 取消".into();
                }
                movement.confirm_pending = false; // 无效落点必须允许继续调整，不能被等待态永久锁住。
                state.movement = Some(movement);
                return;
            }
            use feathrise_editor_animation_model::media::ModelGestureStatus;
            let native_target = match state.target.as_ref() {
                Some(EditTarget::Native(target)) => Some(target),
                _ => None,
            };
            // 两种来源只负责取得各自的显示票据，确认、无变化和失败共用同一条交互流程。
            let status = if let Some(candidate) = native_target.and_then(|target|
                super::native_source::surface_candidate(target, &movement)) {
                let native = owners.p1();
                let status = native.preview.as_deref().and_then(|preview| preview.gesture_status(
                    &candidate.document, candidate.node, candidate.entity, candidate.world, candidate.ticket));
                Some(match status {
                    Some(ModelGestureStatus::Visible) if native.preview.as_deref().is_some_and(|preview|
                        preview.displayed_gesture_matches(&candidate.document, candidate.node,
                            candidate.entity, candidate.world, candidate.ticket)) => Some(ModelGestureStatus::Visible),
                    Some(ModelGestureStatus::Unchanged) => Some(ModelGestureStatus::Unchanged),
                    Some(ModelGestureStatus::Failed(error)) => Some(ModelGestureStatus::Failed(error.clone())),
                    _ => None,
                })
            } else if let Some(candidate) = native_target.and_then(|target|
                super::native_source::scene_surface_candidate(target, &movement)) {
                Some(owners.p1().scene_projection.as_deref().and_then(|projection|
                    projection.gesture_status(&candidate.entry(), candidate.ticket)))
            } else { None };
            if let Some(status) = status {
                match status {
                    Some(ModelGestureStatus::Visible) => {}
                    Some(ModelGestureStatus::Unchanged) => {
                        // 真正没有数据变化时直接结束，保留原选区与撤销链。
                        movement.preview = movement.before.clone();
                        movement.result_selection = None;
                    }
                    Some(ModelGestureStatus::Failed(error)) => {
                        editor.status = format!("GLB 表面预览失败：{error}");
                        movement.confirm_pending = false;
                        state.movement = Some(movement);
                        return;
                    }
                    _ => {
                        // 未取得与来源及手势同版的可见回执前，不能提交源草稿。
                        movement.confirm_pending = true;
                        state.movement = Some(movement);
                        editor.status = "正在显示 GLB 表面预览".into();
                        return;
                    }
                }
            }
            if let (MeshDraft::Scene(_), MeshDraft::Native { source, topology: Some(output), .. }) =
                (&movement.before, &movement.preview)
            {
                // 通过同一 GLB 表面事务一次提交配方转换与桥接，撤销不留下中间状态。
                world.restore(&mut state, &session);
                let mut native = owners.p1();
                let (before, output) = (source.clone(), output.clone());
                state.surface.open = false;
                editor.status = state.queue_surface_edit(source, &session, native.documents.as_deref(),
                    native.tree.p1().as_deref_mut(), move |draft, _| super::native_source::apply_topology(
                        draft, before.node, before.mesh, &before.primitives, &output))
                    .map_or_else(|reason| reason, |_| "正在提交桥接网格".into());
                state.release_capture = true;
                return;
            }
            let result = match (state.target.as_ref(), &movement.preview) {
                (Some(EditTarget::Scene(target)), MeshDraft::Scene(record)) =>
                    world.commit(target, record, &mut session, &mut editor).map(|changed| (changed, None)),
                (Some(EditTarget::Native(target)), MeshDraft::Scene(record)) => {
                    let Some(before) = target.author.as_ref() else { return; };
                    if before.asset_target == record.asset_target { Ok((false, None)) }
                    else if before.id != record.id { Err("作者网格目标身份已变化".into()) }
                    else if let NativeOrigin::Asset { binding, document, .. } = &target.origin {
                        let mut native = owners.p1();
                        let Some(documents) = native.documents.as_deref() else {
                            editor.status = "文件工作区不可用，未提交网格".into();
                            return;
                        };
                        let Some(project) = native.animation_host.as_deref().and_then(|host| host.project_identity.as_ref())
                            .filter(|project| project.asset_root.as_path() == documents.asset_root()).cloned() else {
                            editor.status = "工程身份尚未就绪，未提交网格".into();
                            return;
                        };
                        let mut animation = native.tree.p1();
                        match animation.as_deref_mut() {
                            Some(animation) => {
                                let owner = feathrise_editor_animation_model::resources::MeshGeometryTarget {
                                    tab: binding.tab, entity: target.entity, root: target.root, generation: binding.generation };
                                let result = crate::ui::asset_preview::structure_edits::queue_author_mesh(
                                    animation, binding, &session, documents, document, target.node, owner, &project, before, record);
                                result.map(|()| (true, Some(0)))
                            }
                            None => Err("GLB 文件工作区不可用".into()),
                        }
                    } else { Err("请重新选中源 GLB 网格".into()) }
                }
                (Some(EditTarget::Native(target)), MeshDraft::Native { source, positions, transforms, topology, .. }) => {
                    if positions.is_some() || topology.is_some() {
                        let mut native = owners.p1();
                        match &source.origin {
                            NativeOrigin::Asset { binding, .. } => {
                                let Some(documents) = native.documents.as_deref() else {
                                    editor.status = "文件工作区不可用，未提交网格".into();
                                    return;
                                };
                                let Some(project) = native.animation_host.as_deref().and_then(|host| host.project_identity.as_ref())
                                    .filter(|project| project.asset_root.as_path() == documents.asset_root()).cloned() else {
                                    editor.status = "工程身份尚未就绪，未提交网格".into();
                                    return;
                                };
                                let mut animation = native.tree.p1();
                                match animation.as_deref_mut() {
                                    Some(animation) => {
                                        let owner = feathrise_editor_animation_model::resources::MeshGeometryTarget {
                                            tab: binding.tab, entity: target.entity, root: target.root, generation: binding.generation };
                                        let result = if let Some(topology) = topology {
                                            source.commit_topology(topology.clone(), animation, &session, documents, owner, &project)
                                        } else {
                                            source.commit(positions.as_ref().expect("已有位置候选").clone(),
                                                transforms.as_ref().expect("位置候选带方向身份").clone(), animation, &session, documents, owner, &project)
                                        };
                                        result.map(|changed| (changed, changed.then_some(0)))
                                    }
                                    None => Err("GLB 文件工作区不可用".into()),
                                }
                            }
                            NativeOrigin::Scene { .. } => {
                                let NativeOrigin::Scene { object, edits, .. } = &target.origin else {
                                    return;
                                };
                                if !source.origin.same_version(&target.origin)
                                    || session.source_glb_busy
                                    || session.draft.as_ref().is_none_or(|draft| draft.source_glb_edits.verify_current(edits).is_err())
                                {
                                    Err("场景源 GLB 草稿已变化，请等待同步".into())
                                } else if let Some(edit) = super::native_source::scene_surface_candidate(target, &movement)
                                    .and_then(|candidate| native.scene_projection.as_deref().and_then(|projection|
                                        projection.prepared_gesture(&candidate.entry(), candidate.ticket)))
                                {
                                    if let Some(requests) = native.requests.as_deref_mut() {
                                        let receipt = crate::ui::scene_source_glb::SourceGlbReceipt::next_id();
                                        requests.write(crate::ui::scene_source_glb::SourceGlbRequest::MeshPrepared {
                                            target: object.clone(), edit, receipt,
                                        });
                                        Ok((true, Some(receipt)))
                                    } else { Err("场景源 GLB 事务不可用".into()) }
                                } else { Err("当前显示的场景网格候选已失效".into()) }
                            }
                        }
                    } else { Ok((false, None)) }
                }
                _ => Err("网格来源与候选不一致".into()),
            };
            match result {
                Ok((changed, pending_commit)) => {
                    world.restore(&mut state, &session);
                    let selection_kind = if matches!(movement.topology, Some(TopologyOperation::Knife | TopologyOperation::Bevel)) {
                        MeshElementKind::Face
                    } else { state.kind };
                    if let Some(EditTarget::Scene(target)) = state.target.as_mut() {
                        target.record = movement.preview.scene().expect("场景候选").clone();
                        if target.boundary.is_some() && changed {
                            target.boundary = session.draft.as_ref()
                                .and_then(|draft| draft.boundaries.as_ref())
                                .and_then(|doc| doc.paths.get(target.index)).cloned().map(Arc::new);
                        }
                        target.author_revision = session.revision;
                    } else if let Some(EditTarget::Native(target)) = state.target.as_mut() {
                        // 异步事务发布后用新草稿重建空间索引；失败时保留原工作网格。
                        target.pending_commit = pending_commit;
                        target.pending_selection = changed.then(|| movement.result_selection.take()
                            .map(|selected| SelectionTransfer::Elements(selection_kind, selected))).flatten();
                    }
                    if !matches!(state.target, Some(EditTarget::Native(_))) {
                        if let Some(selected) = movement.result_selection.take() {
                            state.selected = selected;
                        } else if movement.topology.is_some() {
                            state.kind = MeshElementKind::Face;
                            state.selected = match movement.topology {
                                Some(TopologyOperation::Extrude { .. } | TopologyOperation::Inset) => movement.selected_elements.clone(),
                                _ => movement.visual_mesh.as_ref()
                                    .map_or_else(MeshSelection::default, |mesh| mesh.all(MeshElementKind::Face)),
                            };
                        }
                        if let Some(mesh) = movement.visual_mesh.take() {
                            state.world_mesh = Some(mesh);
                            state.pivot = None;
                            if state.surface.entry.take().is_some() && state.surface.open {
                                if state.start_surface_entry(&session, None).is_err() { state.surface.open = false; }
                            }
                        }
                    }
                    state.release_capture = true;
                    editor.status = if changed && matches!(state.target, Some(EditTarget::Native(_))) {
                        "正在提交 GLB 网格修改".into()
                    } else if changed && let Some(TopologyOperation::Shape(edit)) = movement.topology {
                        format!("已完成{}，可一次撤销", edit.label())
                    } else if changed {
                        format!(
                            "已{}所选元素；一次撤销恢复完整网格",
                            super::operation_preview::operation_label(&movement)
                        )
                    } else {
                        "元素位置未改变".into()
                    };
                }
                Err(error) => {
                    world.restore(&mut state, &session);
                    state.release_capture = true;
                    editor.status = format!("未采用元素变换：{error}");
                }
            }
        } else {
            if sculpting && movement.valid {
                editor.status = "雕刻中，松开确认整笔，Esc 取消".into();
            } else if movement.valid && movement.topology.is_some() && !parameter_preview && state.jobs.waiting().is_none() {
                let mut message = super::operation_preview::operation_label(&movement).to_owned();
                if matches!(movement.topology, Some(TopologyOperation::Shape(ShapeEdit::MergeByDistance)))
                    && let Some((cursor, control, _)) = movement.last_input
                    && let Ok(distance) = super::operation_preview::merge_distance(&movement, cursor, control)
                {
                    message.push_str(&format!(" · {distance:.6} 米"));
                    if movement.parameter.is_none() { message.push_str("，左右移动调节"); }
                }
                editor.status = format!("{message} · 左键/Enter 确认，Esc 取消");
            } else if movement.valid && !parameter_preview && state.jobs.waiting().is_none() {
                editor.status = format!(
                    "正在{} · {}；XYZ 约束，{}，Esc/右键取消",
                    super::operation_preview::operation_label(&movement),
                    movement.constraint.label(),
                    if movement.dragging {
                        "松开/Enter 确认"
                    } else {
                        "左键/Enter 确认"
                    }
                );
            }
            state.movement = Some(movement);
        }
        return;
    }
    if state.uv_input(&uv_pointer, &mouse, &mut keyboard, &mut request, modified, &mut editor.status) { return; }
    if escape && state.surface.paint.drawing() {
        state.surface.paint.cancel();
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::Escape);
        editor.status = "已取消本次笔触".into();
        return;
    }
    if escape {
        if state.sculpt.active.take().is_some() {
            keyboard.clear_just_pressed(KeyCode::Escape);
            state.release_capture = true;
            editor.status = "已退出雕刻，保留当前选区".into();
            return;
        }
        state.selected = MeshSelection::default();
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::Escape);
        editor.status = "已清除元素选择；Tab 返回对象模式".into();
        return;
    }
    let control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    if let Some(action @ (MeshEditAction::Surface(_) | MeshEditAction::Modifier(_))) = request {
        let mut native = owners.p1();
        let modifier = match action { MeshEditAction::Modifier(edit) => Some(edit), _ => None };
        let opening = action == MeshEditAction::Surface(MeshSurfaceAction::Toggle);
        if action == MeshEditAction::Surface(MeshSurfaceAction::Paint(super::PaintAction::Save)) && state.inline_surface() {
            editor.save_requested = true;
            editor.status = "正在保存场景及贴图".into();
            return;
        }
        if (opening || modifier.is_some()) && !state.surface.open {
            match state.start_surface_entry(&session, modifier.map(MeshEditAction::Modifier)) {
                Ok(true) => { editor.status = if opening { "正在准备 UV 与材质" } else { "正在准备修改器" }.into(); return; }
                Err(reason) => { editor.status = reason; return; }
                Ok(false) => {}
            }
        }
        if (opening || modifier.is_some()) && !state.inline_surface() && let Some(entry) = state.native_scene_base() {
            // 逐面材质会增加图元。场景静态投影只替换原网格，须复用形态工具的原位完整模型。
            if entry.edits.version(&entry.source.path).is_some() {
                editor.status = "请先保存该 GLB 的结构改动，再编辑完整模型".into();
            } else if let Some(messages) = native.source_mesh.as_mut() {
                let path = feathrise_editor_core::workspace_asset_root().join(&entry.source.path);
                let selected = if state.kind == MeshElementKind::Face { state.selected.clone() } else { default() };
                messages.write(crate::ui::asset_preview::animation::OpenSourceMesh(entry.object));
                exit(&mut state, &mut world, &session);
                state.surface.entering = Some((path, entry.node, mesh, selected, modifier));
            }
        } else {
            editor.status = match action {
                MeshEditAction::Modifier(edit) => state.modifier_action(edit, &session, native.documents.as_deref(),
                    native.tree.p1().as_deref_mut()),
                MeshEditAction::Surface(edit) => state.surface_action(edit, None, &session, native.documents.as_deref(),
                    native.tree.p1().as_deref_mut(), native.files.as_deref_mut()).map(String::from),
                _ => unreachable!(),
            }.unwrap_or_else(|reason| reason);
            state.release_capture = true;
        }
        return;
    }
    if let Some(action @ (MeshEditAction::Inspect | MeshEditAction::SelectIssue(_) | MeshEditAction::SelectLoop { .. })) = request {
        state.release_capture = true;
        state.sculpt.active = None;
        editor.status = match action {
            MeshEditAction::Inspect => state.inspect(mesh).into(),
            MeshEditAction::SelectIssue(issue) => state.locate_issue(issue).unwrap_or_else(|e| e),
            MeshEditAction::SelectLoop { ring } => {
                let seeds = state.selected.clone();
                state.select_loop(mesh, seeds, ring).into()
            }
            _ => unreachable!(),
        };
        return;
    }
    if let Some(MeshEditAction::Sculpt(action)) = request {
        state.surface.paint.close();
        state.surface.nodes.open = false;
        state.surface.open = false;
        state.surface.entry = None;
        state.hover = None;
        state.handle_hover = None;
        state.release_capture = true;
        editor.status = state.sculpt.adjust(action);
        return;
    }
    if matches!(request, Some(MeshEditAction::Tool(_) | MeshEditAction::Kind(_) | MeshEditAction::Shape(_)
        | MeshEditAction::BoxSelect | MeshEditAction::Subdivide | MeshEditAction::JoinTriangles | MeshEditAction::Extrude
        | MeshEditAction::Inset | MeshEditAction::Bevel | MeshEditAction::Knife | MeshEditAction::LoopCut | MeshEditAction::Slide))
        || !modified && keyboard.any_just_pressed([KeyCode::KeyB, KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3]) {
        state.sculpt.active = None;
    }
    if state.paint_open() && (state.surface.paint.drawing()
        || pointer_over_viewport && mouse.just_pressed(MouseButton::Left) && !release_was_captured)
    {
        let mut native = owners.p1();
        let result = state.paint_pointer(&mouse, cursor.filter(|_| pointer_over_viewport), camera,
            &session, native.documents.as_deref(), native.tree.p1().as_deref_mut());
        match result {
            Ok(Some(message)) => editor.status = message.into(),
            Err(error) => editor.status = error,
            _ => {}
        }
        return;
    }
    if request == Some(MeshEditAction::BoxSelect)
        || (!modified && keyboard.just_pressed(KeyCode::KeyB))
    {
        state.box_selection = Some(BoxSelection {
            start: None,
            current: cursor,
            before: state.selected.clone(),
            add: false,
            subtract: false,
            camera,
            viewport_size: view_size.expect("框选需要视口尺寸"),
        });
        state.release_capture = true;
        keyboard.clear_just_pressed(KeyCode::KeyB);
        editor.status = "框选：左键拖动，Shift添加，Ctrl减选，Esc取消".into();
        return;
    }
    if let Some(action) = request.filter(|action| matches!(action, MeshEditAction::ToggleProportional
        | MeshEditAction::ProportionalRadius(_) | MeshEditAction::ToggleLinearFalloff))
        .or_else(|| (!modified && keyboard.just_pressed(KeyCode::KeyO)).then_some(MeshEditAction::ToggleProportional))
    {
        keyboard.clear_just_pressed(KeyCode::KeyO);
        state.release_capture = true;
        editor.status = state.proportional.adjust(action);
        return;
    }
    if request == Some(MeshEditAction::ToggleSymmetry) {
        state.symmetry_x = !state.symmetry_x;
        state.release_capture = true;
        editor.status = if state.symmetry_x { "已开启局部 X 对称，变换、挤出和雕刻同步对侧".into() }
            else { "已关闭局部 X 对称".into() };
        return;
    }
    let stroke = if state.sculpt.active.is_some() && request.is_none() && !keyboard.just_pressed(KeyCode::KeyA) {
        if !pointer_over_viewport || cursor.is_none() || !mouse.just_pressed(MouseButton::Left)
            || release_was_captured || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]) { return; }
        state.sculpt_pending = None;
        Some(state.sculpt.freeze(control, keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight])))
    } else { None };
    let topology = match request {
        _ if let Some(tip) = stroke.and_then(|brush| brush.active) => Some(MeshEditAction::Sculpt(SculptAction::Tip(tip))),
        Some(MeshEditAction::Shape(_) | MeshEditAction::Slide) => request,
        Some(MeshEditAction::Extrude) => Some(MeshEditAction::Extrude),
        Some(MeshEditAction::Inset) => Some(MeshEditAction::Inset),
        Some(MeshEditAction::Bevel) => Some(MeshEditAction::Bevel),
        Some(MeshEditAction::LoopCut) => Some(MeshEditAction::LoopCut),
        Some(MeshEditAction::Knife) => Some(MeshEditAction::Knife),
        Some(MeshEditAction::Subdivide) => Some(MeshEditAction::Subdivide),
        Some(MeshEditAction::JoinTriangles) => request,
        _ if !modified && keyboard.just_pressed(KeyCode::KeyE) => Some(MeshEditAction::Extrude),
        _ if !modified && keyboard.just_pressed(KeyCode::Delete) => Some(MeshEditAction::Shape(ShapeEdit::Delete)),
        _ if !modified && keyboard.just_pressed(KeyCode::KeyM) => Some(MeshEditAction::Shape(ShapeEdit::Merge)),
        _ if !modified && keyboard.just_pressed(KeyCode::KeyF) => Some(MeshEditAction::Shape(ShapeEdit::Fill)),
        _ if !modified && keyboard.just_pressed(KeyCode::KeyI) => Some(MeshEditAction::Inset),
        _ if !modified && keyboard.just_pressed(KeyCode::KeyK) => Some(MeshEditAction::Knife),
        _ if control && keyboard.just_pressed(KeyCode::KeyB) => Some(MeshEditAction::Bevel),
        _ if control && keyboard.just_pressed(KeyCode::KeyR) => Some(MeshEditAction::LoopCut),
        _ => None,
    };
    if let Some(action) = topology {
        if state.evaluated() {
            editor.status = "要修改网格，请先编辑基础或应用修改器".into();
            return;
        }
        for key in [
            KeyCode::KeyE,
            KeyCode::Delete,
            KeyCode::KeyM,
            KeyCode::KeyF,
            KeyCode::KeyI,
            KeyCode::KeyK,
            KeyCode::KeyB,
            KeyCode::KeyR,
        ] {
            keyboard.clear_just_pressed(key);
        }
        let scene_before = state.target.as_ref().and_then(|target| match target {
            EditTarget::Scene(target) => Some(&target.record),
            EditTarget::Native(target) => target.author.as_ref(),
        });
        // 已解析的拓扑动作由下面的公共预览分派；原生 GLB 和场景使用同一入口。
        let operation = match action {
            MeshEditAction::Sculpt(_) => TopologyOperation::Sculpt(stroke.expect("已冻结画笔")),
            MeshEditAction::Extrude
                if state.kind == MeshElementKind::Face && state.selected_count() > 0 =>
            {
                // 首面只确定手势在屏幕上的正方向。各相连区域的实际法线由后台任务按面积计算。
                let face = state.selected.iter().next().expect("选区非空");
                let normal = if let Some(before) = scene_before {
                    match state.target.as_ref() {
                        Some(EditTarget::Native(target)) if target.author.is_some() =>
                            feathrise_scene_content::extrusion_normal_in_world(before, face, target.world),
                        _ => feathrise_scene_content::extrusion_normal(before, face),
                    }
                } else {
                    let Some(EditTarget::Native(target)) = state.target.as_ref() else { return; };
                    let Some(source) = target.source.as_ref() else { return; };
                    super::topology_ops::extrusion_normal_native(&source.primitives, &mesh, source.world, face,
                        source.morph_offsets.as_deref().map(Vec::as_slice))
                };
                match normal {
                    Ok(normal) => TopologyOperation::Extrude { normal },
                    Err(error) => {
                        editor.status = error;
                        return;
                    }
                }
            }
            MeshEditAction::Extrude => {
                editor.status = "请在面模式选择要挤出的区域".into();
                return;
            }
            MeshEditAction::Inset => TopologyOperation::Inset,
            MeshEditAction::Shape(edit) => {
                if let Some(reason) = edit.unavailable(state.kind, state.selected_count()) {
                    editor.status = reason.into();
                    return;
                }
                // 两个开口来自同一连通配方时，封合会生成带柄曲面。只在确认时改用原生网格保存。
                if edit == ShapeEdit::Bridge && scene_before.is_some() && state.surface.entry.is_none() {
                    editor.status = match state.start_surface_entry(&session, Some(action)) {
                        Ok(true) => "正在读取桥接边界".into(),
                        Ok(false) => "当前对象不支持桥接".into(),
                        Err(reason) => reason,
                    };
                    return;
                }
                TopologyOperation::Shape(edit)
            }
            MeshEditAction::Bevel => TopologyOperation::Bevel,
            MeshEditAction::LoopCut => TopologyOperation::LoopCut,
            MeshEditAction::Slide if state.kind == MeshElementKind::Edge && !state.selected.is_empty() => TopologyOperation::Slide,
            MeshEditAction::Slide => { editor.status = "请先选择要滑移的边环".into(); return; }
            MeshEditAction::Knife => TopologyOperation::Knife,
            MeshEditAction::Subdivide => TopologyOperation::Subdivide(SubdivisionOptions::default()),
            MeshEditAction::JoinTriangles if state.kind == MeshElementKind::Face && state.selected_count() >= 2 =>
                TopologyOperation::JoinTriangles(QuadPreview::default()),
            MeshEditAction::JoinTriangles => {
                editor.status = "请在面模式选择至少两个相邻三角面".into();
                return;
            }
            _ => unreachable!(),
        };
        let mask = if matches!(operation, TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_)
            | TopologyOperation::Shape(_) | TopologyOperation::Extrude { .. } | TopologyOperation::Sculpt(_) | TopologyOperation::Slide) {
            MeshSelection::default() // 挤出只用首面定义手势。整个选区的区域划分和对称配对留在后台。
        } else {
            mesh.selected_vertices(state.kind, &state.selected)
        };
        let origin = if matches!(operation, TopologyOperation::Extrude { .. } | TopologyOperation::Shape(ShapeEdit::MergeByDistance)) {
            state.selected.iter().next().map(|index| mesh.center(state.kind, index))
        } else { selection_center(&mesh.vertices, &mask) }
            .or_else(|| scene_before.map(|before| before.translation.into()))
            .or_else(|| mesh.vertices.first().copied()).unwrap_or(Vec3::ZERO);
        let before = match state.target.as_ref().expect("活动网格来源") {
            EditTarget::Scene(target) => MeshDraft::Scene(target.record.clone()),
            EditTarget::Native(target) if target.author.is_some() => MeshDraft::Scene(target.author.as_ref().unwrap().clone()),
            EditTarget::Native(target) => MeshDraft::Native {
                source: target.source.clone().expect("活动原生来源已准备"), positions: None, transforms: None,
                scene_edits: None, topology: None, scene_topology_edits: None,
            },
        };
        let mut movement = ElementMove {
            preview: before.clone(),
            before,
            author_world: match state.target.as_ref() {
                Some(EditTarget::Native(target)) if target.author.is_some() => Some(target.world),
                _ => None,
            },
            selected_vertices: mask,
            selected_elements: state.selected.clone(),
            symmetry_x: state.symmetry_x,
            proportional: state.proportional,
            origin,
            start_cursor: if pointer_over_viewport { cursor } else { None },
            camera,
            viewport_size: view_size.expect("有视口尺寸"),
            constraint: MoveConstraint::View,
            handle: None,
            tool: MeshEditTool::Select,
            topology: Some(operation),
            parameter: None,
            dragging: stroke.is_some(),
            valid: false,
            snapping,
            visual_mesh: None,
            visual_origin: None,
            result_selection: None,
            surface_ticket: 0,
            last_input: None,
            confirm_pending: false,
            waiting_source: None,
        };
        if matches!(operation, TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_)) {
            editor.status = refresh_topology(&mut movement, operation, &mesh, &mut state, &mut world, &session);
            if !movement.valid && state.jobs.waiting().is_none() {
                state.release_capture = true;
                return;
            }
        } else if stroke.is_some() {
            editor.status = "雕刻中，松开确认整笔，Esc 取消".into();
        } else if matches!(operation, TopologyOperation::Slide) {
            editor.status = "左右移动调整滑移比例，Ctrl 按 10% 吸附，Enter 确认，Esc 取消".into();
        } else if let TopologyOperation::Shape(edit) = operation {
            editor.status = if edit == ShapeEdit::MergeByDistance {
                "移入视口并左右移动调节合并距离，Enter 确认，Esc 取消".into()
            } else { format!("{}预览，Enter 确认，Esc 取消", edit.label()) };
        } else {
            editor.status = format!(
                "{}预览：移动鼠标调整，左键/Enter确认，Esc取消",
                operation.label()
            );
        }
        state.movement = Some(movement);
        state.release_capture = true;
        return;
    }
    if let Some(MeshEditAction::Tool(tool)) = request {
        if state.supports_tool(tool) {
            state.tool = tool;
            state.release_capture = true; // 工具按钮的释放不能拾取背后的网格元素。
        }
        return;
    }
    let requested_kind = match request {
        Some(MeshEditAction::Kind(kind)) => Some(kind),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit1) => Some(MeshElementKind::Vertex),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit2) => Some(MeshElementKind::Edge),
        _ if !modified && keyboard.just_pressed(KeyCode::Digit3) => Some(MeshElementKind::Face),
        _ => None,
    };
    if let Some(kind) = requested_kind {
        state.selected = mesh.convert_selection(state.kind, kind, &state.selected);
        state.kind = kind;
        if !state.supports_tool(state.tool) {
            state.tool = ViewportMode::Move;
        }
        let shortcuts = if state.supports_tool(ViewportMode::Scale) {
            "G 移动 · R 旋转 · S 缩放"
        } else {
            "G 移动"
        };
        editor.status = format!("编辑模式 · {}选择 · Shift 多选 · {shortcuts}", kind.label());
    }
    for key in [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3] {
        keyboard.clear_just_pressed(key);
    }
    if request == Some(MeshEditAction::SelectAll)
        || (!modified && keyboard.just_pressed(KeyCode::KeyA))
    {
        state.selected = mesh.all(state.kind);
        keyboard.clear_just_pressed(KeyCode::KeyA);
    }
    let vertices = &mesh.vertices;
    let shift = keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if pointer_over_viewport
        && !shift
        && state.tool.transforms_placement()
        && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
        && let Some(origin) = state.selection_origin(&mesh)
    {
        state.handle_hover = cursor.and_then(|cursor| {
            pick_placement_handle(state.transform_handles(), camera, origin, Mat3::IDENTITY,
                cursor, false, false, true)
        });
    }
    let drag_handle = state.handle_hover
        .filter(|_| mouse.just_pressed(MouseButton::Left) && !release_was_captured);
    if pointer_while_waiting && drag_handle.is_some() {
        state.waiting_pick = None; // 手柄使用已有变换等待事务，不能同时保留普通选择。
    }
    if drag_handle.is_none()
        && pointer_over_viewport
        && !mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
    {
        state.hover = cursor.and_then(|cursor| mesh.pick(state.kind, camera, cursor));
        if mouse.just_pressed(MouseButton::Left) && !release_was_captured {
            if pointer_while_waiting {
                // 只冻结预期选区；来源或画面换代时整项撤销，不提前显示未经核验的拾取。
                let previous = state.waiting_pick.take();
                let original = previous.as_ref().map_or_else(|| state.selected.clone(), |pick| pick.original.clone());
                let mut proposed = previous.map_or_else(|| state.selected.clone(), |pick| pick.proposed);
                if let Some(index) = state.hover {
                    if shift { proposed.toggle(index); } else { proposed = MeshSelection::single(index); }
                } else if !shift { proposed = MeshSelection::default(); }
                state.waiting_pick = Some(WaitingSourcePick {
                    entry: native_frame.and_then(NativeFrame::scene_entry).expect("等待状态已核对场景来源"),
                    mesh: Arc::clone(&mesh), original, proposed, kind: state.kind, tool: state.tool,
                    camera, viewport_size: view_size.expect("拾取需要视口尺寸"),
                    #[cfg(feature = "validation")]
                    serial: state.validation_pick_press_serial,
                });
                state.release_capture = true;
                editor.status = "正在等待网格资源校验，再应用元素选择".into();
                return;
            }
            #[cfg(feature = "validation")]
            if validation_pick_press { state.validation_pick_press_handled = state.validation_pick_press_serial; }
            if let Some(index) = state.hover {
                if shift {
                    state.selected.toggle(index);
                } else {
                    state.selected = MeshSelection::single(index);
                }
            } else if !shift {
                state.selected = MeshSelection::default();
            }
        }
    }
    #[cfg(feature = "validation")]
    if validation_pick_press {
        let detail = format!("；拾取 {:?}，变换手柄 {:?}，处理后选区 {}", state.hover, drag_handle, state.selected_count());
        state.validation_pick_press_context.push_str(&detail);
    }
    if state.evaluated() {
        if drag_handle.is_some() || requested_transform { editor.status = "要修改网格，请先编辑基础或应用修改器".into(); }
        return;
    }
    if state.tool.transforms_placement() {
        state.selection_origin(&mesh);
    }
    let requested_tool = if let Some(handle) = drag_handle {
        Some(handle.mode())
    } else if request == Some(MeshEditAction::Rotate)
        || (!modified && keyboard.just_pressed(KeyCode::KeyR))
    {
        Some(ViewportMode::Rotate)
    } else if request == Some(MeshEditAction::Move)
        || (!modified && keyboard.just_pressed(KeyCode::KeyG))
    {
        Some(ViewportMode::Move)
    } else if request == Some(MeshEditAction::Scale)
        || (!modified && keyboard.just_pressed(KeyCode::KeyS))
    {
        Some(ViewportMode::Scale)
    } else {
        None
    };
    keyboard.clear_just_pressed(KeyCode::KeyG);
    keyboard.clear_just_pressed(KeyCode::KeyR);
    keyboard.clear_just_pressed(KeyCode::KeyS);
    if let Some(mode) = requested_tool.filter(|mode| state.supports_tool(*mode)) {
        let tool = match mode {
            ViewportMode::Move => MeshEditTool::Move,
            ViewportMode::Rotate if state.kind != MeshElementKind::Vertex || state.selected_count() > 1 => MeshEditTool::Rotate,
            ViewportMode::Scale => MeshEditTool::Scale,
            _ => return,
        };
        let mask = mesh.selected_vertices(state.kind, &state.selected);
        let Some(origin) = selection_center(&vertices, &mask) else {
            editor.status = "请先选择需要变换的点、边或面".into();
            return;
        };
        let start_cursor = if pointer_over_viewport { cursor } else { None };
        let before = match state.target.as_ref().expect("活动编辑目标存在") {
            EditTarget::Scene(target) => MeshDraft::Scene(target.record.clone()),
            EditTarget::Native(target) if target.author.is_some() => MeshDraft::Scene(target.author.as_ref().unwrap().clone()),
            EditTarget::Native(target) => MeshDraft::Native {
                source: target.source.clone().expect("活动原生来源已准备"), positions: None, transforms: None,
                scene_edits: None, topology: None, scene_topology_edits: None,
            },
        };
        let waiting_source = starting_while_waiting.then(|| WaitingSourceStart {
            kind: state.kind,
            tool: if state.tool.accepts_transform(mode) { state.tool } else { mode },
            mesh: Arc::clone(&mesh),
            confirmation: (keyboard.just_pressed(KeyCode::Enter) || request == Some(MeshEditAction::Confirm)
                || drag_handle.is_none() && pointer_over_viewport && mouse.just_pressed(MouseButton::Left)).then(|| WaitingSourceConfirmation {
                    cursor: pointer_over_viewport.then_some(cursor).flatten(),
                    control: keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
                }),
        });
        state.movement = Some(ElementMove {
            preview: before.clone(),
            before,
            author_world: match state.target.as_ref() {
                Some(EditTarget::Native(target)) if target.author.is_some() => Some(target.world),
                _ => None,
            },
            selected_vertices: mask,
            selected_elements: state.selected.clone(),
            symmetry_x: state.symmetry_x,
            proportional: state.proportional,
            origin,
            start_cursor,
            camera,
            viewport_size: view_size.expect("相机需要视口尺寸"),
            constraint: drag_handle.map_or(MoveConstraint::View, handle_constraint),
            handle: drag_handle,
            tool,
            topology: None,
            parameter: None,
            dragging: drag_handle.is_some(),
            valid: true,
            snapping,
            visual_mesh: None,
            visual_origin: None,
            result_selection: None,
            surface_ticket: 0,
            last_input: None,
            confirm_pending: false,
            waiting_source,
        });
        #[cfg(feature = "validation")]
        if validation_move_key {
            state.validation_move_key_started = state.validation_move_key_serial;
        }
        state.release_capture = true;
        if !state.tool.accepts_transform(mode) {
            state.tool = mode;
        }
        editor.status = if starting_while_waiting {
            "正在等待网格资源校验，再开始元素变换，Esc 取消".into()
        } else {
            format!("正在{}；XYZ 约束，{}，Esc/右键取消", tool.label(),
                if drag_handle.is_some() { "松开/Enter 确认" } else { "左键/Enter 确认" })
        };
    }
}
