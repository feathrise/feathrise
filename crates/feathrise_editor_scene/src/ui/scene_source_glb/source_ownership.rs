//! 场景冻结来源的文档所有权与分帧退休；几何仍由公共表面和正式候选发布。

use std::{collections::{BTreeMap, VecDeque, btree_map::IntoValues}, ops::Bound::{Excluded, Unbounded}, sync::Arc};

use bevy::{asset::io::embedded::EmbeddedAssetRegistry, prelude::*, world_serialization::{WorldAsset, WorldAssetRoot}};
use feathrise_scene_content::{SceneId, SceneSourcePreviews};

use crate::{
    authoring::{AuthoringRetirement, EditorAuthoringSession, source_glbs::{SourceGlbEdits, surface::MountedSurface}},
    components::EditorPlacedAsset, resources::SceneEditorState, ui::placement_instances::PlacementInstanceIndex,
    ui::{asset_preview::surface_projection::candidate_asset::{FrozenSceneCandidate, MeshCandidateAsset, RetiredSceneCandidate},
        scene_documents::SceneDocuments},
};

const RETIRE_PER_FRAME: usize = 16;

struct DocumentSources {
    session: Arc<()>,
    revision: u64,
    sources: BTreeMap<String, FrozenSceneCandidate>,
    surfaces: BTreeMap<String, Arc<MountedSurface>>,
}

/// 每个场景只拥有自己的路径；关闭后的资源只持有可回收游标和资产身份。
#[derive(Resource, Default)]
pub(super) struct SceneFrozenSources {
    rebind: BTreeMap<(SceneId, String), (Option<u64>, usize)>,
    active: BTreeMap<SceneId, DocumentSources>,
    closing: BTreeMap<SceneId, u64>,
    closing_cursor: Option<SceneId>,
    pending: BTreeMap<SceneId, usize>,
    retired_documents: VecDeque<(Arc<SceneId>, IntoValues<String, FrozenSceneCandidate>)>,
    retired: VecDeque<(Arc<SceneId>, RetiredSceneCandidate)>,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<SceneSourcePreviews>().init_resource::<SceneFrozenSources>()
        .add_observer(bind_new_root)
        .add_systems(Update, (sync_surfaces, rebind_editor_roots, retire_sources).chain().in_set(crate::SceneEditorSystemSet::Tasks));
}

/// 正式根通过 SDK 的整批候选更新碰撞。未保存的 Scene0 没有这层批次，
/// 只重绑作者预览实体，保留它第一次挂接的磁盘句柄供撤销和保存交接。
#[derive(Component)]
struct DiskScene(Handle<WorldAsset>);

fn source_changed(world: &mut World, scene: &SceneId, path: &str) {
    if let Some(mut messages) = world.get_resource_mut::<Messages<feathrise_scene::ScenePlacementRebuildRequest>>() {
        messages.write(feathrise_scene::ScenePlacementRebuildRequest { scene_id: scene.clone() });
    }
    world.resource_mut::<SceneFrozenSources>().rebind.insert((scene.clone(), path.to_owned()), (None, 0));
}

fn bind_editor_root(world: &mut World, root: Entity) {
    if world.get::<EditorPlacedAsset>(root).is_none() { return; }
    let Some(placement) = world.get::<feathrise_scene::ScenePlacementInstance>(root) else { return; };
    let Some(bound) = world.get::<WorldAssetRoot>(root) else { return; };
    let source = world.get_resource::<SceneSourcePreviews>()
        .and_then(|p| p.source(placement.scene_id(), placement.asset_path())).cloned();
    if let Some(source) = source {
        if bound.0.id() == source.id() { return; }
        if world.get::<DiskScene>(root).is_none() {
            let disk = bound.0.clone();
            world.entity_mut(root).insert(DiskScene(disk));
        }
        world.entity_mut(root).insert(WorldAssetRoot(source));
    } else if let Some(disk) = world.entity_mut(root).take::<DiskScene>() {
        world.entity_mut(root).insert(WorldAssetRoot(disk.0));
    }
}

fn bind_new_root(event: On<Add<WorldAssetRoot>>, authors: Query<(), With<EditorPlacedAsset>>, mut commands: Commands) {
    let root = event.entity;
    if authors.contains(root) {
        commands.queue(move |world: &mut World| bind_editor_root(world, root));
    }
}

fn rebind_editor_roots(world: &mut World) {
    let Some(((scene, path), (revision, mut cursor))) = world.resource_mut::<SceneFrozenSources>().rebind.pop_first() else { return; };
    let Some(index) = world.get_resource::<PlacementInstanceIndex>() else { return; };
    // 根删除时索引会交换末项。跨帧有成员变化就重头核对，自己的重绑采用更新后的版本。
    if revision != index.source_revision(&path) { cursor = 0; }
    for _ in 0..RETIRE_PER_FRAME {
        let Some(&root) = world.resource::<PlacementInstanceIndex>().roots_for_source(&path).get(cursor) else { return; };
        cursor += 1;
        if world.get::<feathrise_scene::ScenePlacementInstance>(root).is_some_and(|p| p.scene_id() == &scene) {
            bind_editor_root(world, root);
        }
    }
    let revision = world.resource::<PlacementInstanceIndex>().source_revision(&path);
    world.resource_mut::<SceneFrozenSources>().rebind.insert((scene, path), (revision, cursor));
}

/// 仅当材质、UV 或贴图事务更换了完整表面时通知 SDK 重新采用 Scene0。
/// 普通移动继续在相同版本上使用局部投影。每帧有界检查路径，最多一个后台资源任务。
#[derive(Default)]
struct SurfaceSync {
    input: Option<(Arc<()>, SourceGlbEdits)>,
    cursor: Option<String>,
    complete: bool,
    task: Option<bevy::tasks::Task<Result<Vec<u8>, String>>>,
    pending: Option<(Arc<()>, String, Arc<MountedSurface>)>,
    loading: Option<MeshCandidateAsset>,
}

impl SurfaceSync {
    fn retire_pending(&mut self, world: &mut World) {
        let asset = self.loading.take().map(|asset| asset.retire(world.resource::<EmbeddedAssetRegistry>()));
        world.resource_mut::<AuthoringRetirement>().push((self.pending.take(), self.task.take(), asset));
    }
}

fn sync_surfaces(world: &mut World, mut sync: Local<SurfaceSync>) {
    use bevy::tasks::{AsyncComputeTaskPool, futures::check_ready};
    let input = world.get_resource::<EditorAuthoringSession>().and_then(|s| s.draft.as_ref()).and_then(|draft| {
        let session = world.get_resource::<SceneDocuments>()?.session_identity(&draft.scene_id)?.clone();
        Some((draft, session))
    });
    let Some((draft, session)) = input else {
        if let Some(input) = sync.input.take() {
            sync.retire_pending(world);
            world.resource_mut::<AuthoringRetirement>().push(input);
        }
        return;
    };
    let scene = draft.scene_id.clone();
    let edits = draft.source_glb_edits.clone();
    if sync.input.as_ref().is_none_or(|(id, old)| !Arc::ptr_eq(id, &session) || !Arc::ptr_eq(&old.0, &edits.0)) {
        if let Some(old) = sync.input.replace((session.clone(), edits.clone())) {
            world.resource_mut::<AuthoringRetirement>().push(old);
        }
        sync.cursor = None;
        sync.complete = false;
    }
    if let Some((id, path, expected)) = &sync.pending {
        // 编码和 GLTF 依赖加载共用一个槽。等待期间换文档或撤销表面时同时撤销临时来源。
        if !Arc::ptr_eq(&session, id) || edits.version(path).and_then(|v| v.mounted_surface.as_ref())
            .is_none_or(|surface| !Arc::ptr_eq(surface, expected)) {
            sync.retire_pending(world);
            return;
        }
        if let Some(task) = sync.task.as_mut() {
            let Some(result) = check_ready(task) else { return; };
            sync.task = None;
            match result {
                Ok(bytes) => sync.loading = Some(MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
                    world.resource::<AssetServer>(), bytes)),
                Err(error) => {
                    sync.retire_pending(world);
                    world.resource_mut::<SceneEditorState>().status = format!("网格表面显示失败，{error}");
                    return;
                }
            }
        }
        let candidate = match FrozenSceneCandidate::ready(sync.loading.as_ref().expect("已登记草稿 GLTF"), world) {
            Ok(Some(candidate)) => candidate,
            Ok(None) => return,
            Err(error) => {
                sync.retire_pending(world);
                world.resource_mut::<SceneEditorState>().status = format!("网格表面显示失败，{error}");
                return;
            }
        };
        sync.loading = None;
        let (_, path, expected) = sync.pending.take().unwrap();
        if let Err((failed, error)) = publish(world, &scene, &session, path.clone(), candidate) {
            let retired = failed.retire(&mut world.resource_mut::<AuthoringRetirement>());
            let mut state = world.resource_mut::<SceneFrozenSources>();
            *state.pending.entry(scene.clone()).or_default() += 1;
            state.retired.push_back((Arc::new(scene.clone()), retired));
            world.resource_mut::<SceneEditorState>().status = format!("网格表面显示失败，{error}");
            world.resource_mut::<AuthoringRetirement>().push(expected);
            return;
        }
        let old = world.resource_mut::<SceneFrozenSources>().active.get_mut(&scene).unwrap()
            .surfaces.insert(path, expected);
        if let Some(old) = old { world.resource_mut::<AuthoringRetirement>().push(old); }
    }
    if sync.complete { return; }
    for _ in 0..RETIRE_PER_FRAME {
        let bound = sync.cursor.as_ref().map_or(Unbounded, Excluded);
        let owned = world.resource::<SceneFrozenSources>().active.get(&scene);
        let next = edits.0.range::<String, _>((bound, Unbounded)).next().map(|(path, _)| path);
        let old = owned.and_then(|o| o.surfaces.range::<String, _>((bound, Unbounded)).next()).map(|(path, _)| path);
        let Some(path) = next.into_iter().chain(old).min().cloned() else { sync.complete = true; break; };
        sync.cursor = Some(path.clone());
        let current = owned.and_then(|v| v.surfaces.get(&path));
        if let Some(version) = edits.version(&path) && let Some(surface) = &version.mounted_surface {
            if current.is_some_and(|s| Arc::ptr_eq(s, surface)) { continue; }
            let version = version.clone();
            sync.pending = Some((session, path, surface.clone()));
            sync.task = Some(AsyncComputeTaskPool::get().spawn(async move { version.surface_preview_bytes() }));
            break;
        } else if current.is_some() && let Err(error) = clear_path(world, &scene, Some(&session), &path) {
            world.resource_mut::<SceneEditorState>().status = error;
        }
    }
}

pub(super) fn matches_surface(world: &World, scene: &SceneId, path: &str, edits: &SourceGlbEdits, root: Entity) -> bool {
    let expected = edits.version(path).and_then(|v| v.mounted_surface.as_ref());
    let current = world.get_resource::<SceneFrozenSources>().and_then(|s| s.active.get(scene)).and_then(|d| d.surfaces.get(path));
    match (expected, current) {
        (Some(a), Some(b)) if Arc::ptr_eq(a, b) => world.get_resource::<SceneSourcePreviews>()
            .and_then(|p| p.source(scene, path)).is_some_and(|asset| world.get::<bevy::world_serialization::WorldAssetRoot>(root)
                .is_some_and(|r| r.0.id() == asset.id())),
        (None, None) => world.get::<DiskScene>(root).is_none() && world.get::<WorldAssetRoot>(root)
            .and_then(|r| r.0.path()).is_none_or(|p| !p.path().starts_with("feathrise/glb-surface")),
        _ => false,
    }
}

/// 调用者先完成来源、实例、画面和草稿的同版证明；本层负责文档和来源表的唯一所有权。
pub(super) fn publish(world: &mut World, scene: &SceneId, session: &Arc<()>, path: String,
    candidate: FrozenSceneCandidate) -> Result<(), (FrozenSceneCandidate, &'static str)> {
    let current = world.get_resource::<SceneDocuments>().and_then(|documents| documents.session_identity(scene));
    if current.is_none_or(|current| !Arc::ptr_eq(current, session)) {
        return Err((candidate, "场景文档会话已变化"));
    }
    let Some(mut state) = world.remove_resource::<SceneFrozenSources>() else {
        return Err((candidate, "场景冻结来源未初始化"));
    };
    let revision = world.resource::<SceneSourcePreviews>().revision(scene);
    let owned = state.active.get(scene);
    let valid = owned.map_or_else(|| revision == 0 || state.closing.get(scene) == Some(&revision), |owned|
        Arc::ptr_eq(&owned.session, session) && owned.revision == revision);
    if !valid {
        world.insert_resource(state);
        return Err((candidate, "场景冻结来源已被其他会话修改"));
    }
    if let Some(old) = state.active.get(scene).and_then(|owned| owned.sources.get(&path))
        && old.same_source(&candidate) {
        world.resource_scope(|world, mut retirement: Mut<AuthoringRetirement>| {
            candidate.release_duplicate(world.resource::<EmbeddedAssetRegistry>(), &mut retirement);
        });
        world.insert_resource(state);
        return Ok(()); // 重复采用同一候选不能持续积累退休票据。
    }
    let scene_handle = candidate.scene().clone();
    let result = {
        let mut previews = world.resource_mut::<SceneSourcePreviews>();
        previews.set(scene.clone(), path.clone(), scene_handle)
    };
    let previous = match result {
        Ok(previous) => previous,
        Err(error) => {
            world.insert_resource(state);
            return Err((candidate, error));
        }
    };
    let revision = world.resource::<SceneSourcePreviews>().revision(scene);
    let owned = state.active.entry(scene.clone()).or_insert_with(|| DocumentSources {
        session: session.clone(), revision, sources: BTreeMap::new(), surfaces: BTreeMap::new(),
    });
    owned.revision = revision;
    if let Some(old) = owned.sources.insert(path.clone(), candidate) {
        *state.pending.entry(scene.clone()).or_default() += 1;
        state.retired.push_back((Arc::new(scene.clone()), old.retire(&mut world.resource_mut::<AuthoringRetirement>())));
    }
    if let Some(previous) = previous { world.resource_mut::<AuthoringRetirement>().push(previous); }
    state.closing.remove(scene);
    world.insert_resource(state);
    source_changed(world, scene, &path);
    Ok(())
}

pub(crate) fn verify_path(world: &World, scene: &SceneId, session: Option<&Arc<()>>, path: &str) -> Result<bool, String> {
    let Some(previews) = world.get_resource::<SceneSourcePreviews>() else { return Ok(false); };
    if previews.source(scene, path).is_none() { return Ok(false); }
    let revision = previews.revision(scene);
    let valid = world.get_resource::<SceneFrozenSources>()
        .and_then(|state| state.active.get(scene)).is_some_and(|owned|
            session.is_some_and(|session| Arc::ptr_eq(&owned.session, session))
                && owned.revision == revision && owned.sources.contains_key(path));
    if valid { Ok(true) } else { Err("原冻结预览已由其他场景会话接管".into()) }
}

/// 外部编辑交接只撤回该作者会话的目标预览，其他模型继续使用原冻结版本。
pub(crate) fn clear_path(world: &mut World, scene: &SceneId, session: Option<&Arc<()>>, path: &str) -> Result<(), String> {
    if !verify_path(world, scene, session, path)? { return Ok(()); }
    let handle = world.resource_mut::<SceneSourcePreviews>().remove(scene, path);
    let revision = world.resource::<SceneSourcePreviews>().revision(scene);
    world.resource_scope(|world, mut state: Mut<SceneFrozenSources>| {
        let owned = state.active.get_mut(scene).expect("已核对场景预览所有权");
        owned.revision = revision;
        let candidate = owned.sources.remove(path).expect("已核对目标冻结来源");
        if let Some(surface) = owned.surfaces.remove(path) { world.resource_mut::<AuthoringRetirement>().push(surface); }
        let mut retirement = world.get_resource_or_init::<AuthoringRetirement>();
        let candidate = candidate.retire(&mut retirement);
        retirement.push(handle);
        *state.pending.entry(scene.clone()).or_default() += 1;
        state.retired.push_back((Arc::new(scene.clone()), candidate));
    });
    source_changed(world, scene, path);
    Ok(())
}

/// 只撤销关闭回执所属的文档；新会话已接管或来源表被外部改写时不得清空它。
pub(in crate::ui) fn close(world: &mut World, scene: SceneId, session: Arc<()>) {
    let Some(mut state) = world.remove_resource::<SceneFrozenSources>() else { return; };
    let revision = world.resource::<SceneSourcePreviews>().revision(&scene);
    let owned = state.active.get(&scene).is_some_and(|owned|
        Arc::ptr_eq(&owned.session, &session) && owned.revision == revision);
    if owned {
        let source = state.active.remove(&scene).unwrap();
        let handles = world.resource_mut::<SceneSourcePreviews>().take_scene(&scene);
        if let Some(handles) = handles {
            world.resource_mut::<AuthoringRetirement>().push(handles); // 整表移动，不在关闭帧析构来源集合。
            state.closing.insert(scene.clone(), world.resource::<SceneSourcePreviews>().revision(&scene));
        }
        world.resource_mut::<AuthoringRetirement>().push(source.surfaces);
        let count = source.sources.len();
        if count != 0 {
            let pending = state.pending.entry(scene.clone()).or_default();
            *pending = pending.checked_add(count).expect("场景来源退休计数已耗尽");
            state.retired_documents.push_back((Arc::new(scene.clone()), source.sources.into_values()));
        }
    } else if state.active.get(&scene).is_some_and(|owned| Arc::ptr_eq(&owned.session, &session))
        && let Some(mut editor) = world.get_resource_mut::<SceneEditorState>() {
        editor.status = "场景冻结来源已被外部接管；旧来源暂时保留，未清除其他会话".into();
    }
    world.insert_resource(state);
}

/// 来源、计划和实例的退出时间不同；轮转待退休来源，不能被仍活动的根或重开的文档饿死。
pub(super) fn retire_sources(
    server: Res<AssetServer>, registry: Res<EmbeddedAssetRegistry>,
    documents: Res<SceneDocuments>, editor: Res<SceneEditorState>,
    scenes: Option<Res<feathrise_scene::ResidentScenes>>,
    mut state: ResMut<SceneFrozenSources>, mut previews: ResMut<SceneSourcePreviews>,
    mut retirement: ResMut<AuthoringRetirement>,
) {
    if state.retired_documents.is_empty() && state.retired.is_empty() && state.closing.is_empty() { return; }
    let state = &mut *state;
    for _ in 0..RETIRE_PER_FRAME {
        let Some((scene, mut document)) = state.retired_documents.pop_front() else { break; };
        if let Some(candidate) = document.next() {
            state.retired.push_back((scene.clone(), candidate.retire(&mut retirement)));
            state.retired_documents.push_back((scene, document));
        }
    }
    for _ in 0..state.retired.len().min(RETIRE_PER_FRAME) {
        let (scene, candidate) = state.retired.pop_front().unwrap();
        if let Some(candidate) = candidate.poll(&server, &registry, &mut retirement) {
            state.retired.push_back((scene, candidate));
        } else {
            let count = state.pending.get_mut(scene.as_ref()).expect("退休来源必须属于原场景");
            *count -= 1;
            if *count == 0 { state.pending.remove(scene.as_ref()); }
        }
    }
    // 一帧只处理一个关闭回执；重开但新根尚不存在时，文档身份本身仍阻止旧回执清理墓碑。
    let next = state.closing_cursor.as_ref().and_then(|cursor| state.closing.range((Excluded(cursor), Unbounded)).next())
        .or_else(|| state.closing.first_key_value()).map(|(scene, revision)| (scene.clone(), *revision));
    if let Some((scene, revision)) = next {
        state.closing_cursor = Some(scene.clone());
        let open = documents.session_identity(&scene).is_some()
            || editor.pending_scene_transition.as_ref() == Some(&scene);
        if !open && !state.pending.contains_key(&scene)
            && scenes.as_ref().is_none_or(|scenes| !scenes.contains(&scene)) {
            let _ = previews.forget_closed_scene(&scene, revision);
            state.closing.remove(&scene);
        } else if previews.revision(&scene) != revision {
            state.closing.remove(&scene); // 新来源换代已使旧回执失效。
        }
    } else {
        state.closing_cursor = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::{AssetApp, AssetPlugin}, ecs::system::RunSystemOnce,
        gltf::GltfPlugin};
    use crate::ui::asset_preview::surface_projection::candidate_asset::MeshCandidateAsset;
    use std::time::{Duration, Instant};

    fn candidate(app: &mut App) -> FrozenSceneCandidate {
        let world = app.world();
        let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[]}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((20 + json.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), bytes);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(loaded) = FrozenSceneCandidate::ready(&asset, app.world()).unwrap() { return loaded; }
            app.update();
            assert!(Instant::now() < deadline, "冻结 GLB 仍未就绪");
            std::thread::yield_now();
        }
    }

    fn open_document() -> (App, SceneId, Arc<()>) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), GltfPlugin::default(), bevy::state::app::StatesPlugin))
            .configure_sets(Update, crate::SceneEditorSystemSet::Tasks.run_if(crate::scene_residency::document_active))
            .init_state::<feathrise_scene_core::state::ScenePhase>()
            .init_asset::<WorldAsset>().init_asset::<Mesh>().init_asset::<Image>()
            .init_asset::<StandardMaterial>().init_asset::<AnimationClip>()
            .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>()
            .init_asset::<feathrise_scene_content::SceneManifestAsset>()
            .init_resource::<SceneDocuments>().init_resource::<crate::resources::SceneCursorHit>()
                .init_resource::<SceneEditorState>()
            .init_resource::<AuthoringRetirement>()
            .init_resource::<crate::authoring::EditorAuthoringSession>()
            .init_resource::<crate::authoring::GlobalEnvironmentAuthoringState>()
            .init_resource::<crate::authoring::SparseTerrainAuthoringState>()
            .init_resource::<crate::authoring::WaterBrushStroke>()
            .init_resource::<feathrise_scene_content::SparseHeightLiveOverride>()
            .init_resource::<crate::resources::EditorViewportSelectionState>()
            .init_resource::<feathrise_editor_core::PresetWorkspaceState>()
            .init_resource::<feathrise_scene_content::ActiveDynamicScene>()
            .init_resource::<feathrise_portal::PortalDestination>()
            .add_systems(Update, crate::authoring::poll_authoring_retirement.in_set(crate::SceneEditorSystemSet::Tasks));
        install(&mut app); // 使用产品相同的来源退休系统与活动文档门。
        app.finish();
        app.cleanup();
        let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let scene = draft.scene_id.clone();
        app.insert_resource(crate::authoring::EditorAuthoringSession { draft: Some(draft), ..default() })
            .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene.clone()), ..default() });
        let old_session = {
            let mut documents = app.world_mut().resource_mut::<SceneDocuments>();
            documents.upsert(scene.clone(), "旧场景".into(), false);
            documents.close_requested = Some(scene.clone());
            documents.session_identity(&scene).unwrap().clone()
        };
        (app, scene, old_session)
    }

    #[test]
    fn mounted_scene_rebinds_existing_and_new_editor_roots_and_restores_disk_on_undo() {
        use crate::ui::placement_instances::{observe_placement_world_inserted, register_placement_instance_root};
        let (mut app, scene, session) = open_document();
        app.init_resource::<PlacementInstanceIndex>()
            .add_message::<feathrise_scene::ScenePlacementRebuildRequest>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_world_inserted);
        let path = "models/a.glb";
        let spawn = |world: &mut World, id: &str| {
            let record = feathrise_scene_content::ScenePlacementRecord {
                id: id.into(), asset_path: path.into(), asset_target: Default::default(),
                editor: default(), building_preset_id: None, courtyard: None, terrain_patch: None, terrain_binding: None,
                height_mode: feathrise_scene_content::ScenePlacementHeightMode::FixedHeight, terrain_offset: 0.,
                translation: [0.; 3], yaw_degrees: 0., scale: [1.; 3],
                collision_layer: default(), mesh_lod: None,
            };
            world.spawn((EditorPlacedAsset, feathrise_scene::ScenePlacementInstance::new(&scene, &record),
                WorldAssetRoot(Handle::default()))).id()
        };
        let first = spawn(app.world_mut(), "before");
        let frozen = candidate(&mut app);
        let id = frozen.scene().id();
        assert!(publish(app.world_mut(), &scene, &session, path.into(), frozen).is_ok());
        rebind_editor_roots(app.world_mut());
        let second = spawn(app.world_mut(), "after");
        app.world_mut().flush();
        for root in [first, second] {
            assert_eq!(app.world().get::<WorldAssetRoot>(root).unwrap().0.id(), id);
        }
        clear_path(app.world_mut(), &scene, Some(&session), path).unwrap();
        assert!(!matches_surface(app.world(), &scene, path, &SourceGlbEdits::default(), first));
        rebind_editor_roots(app.world_mut());
        for root in [first, second] {
            assert_eq!(app.world().get::<WorldAssetRoot>(root).unwrap().0, Handle::default());
            assert!(matches_surface(app.world(), &scene, path, &SourceGlbEdits::default(), root));
        }
        assert_eq!(app.world().resource::<Messages<feathrise_scene::ScenePlacementRebuildRequest>>().len(), 2);
    }

    #[test]
    fn old_close_cannot_forget_reopened_document_before_its_first_root_or_source() {
        let (mut app, scene, old_session) = open_document();
        let first = candidate(&mut app);
        assert!(publish(app.world_mut(), &scene, &old_session, "models/a.glb".into(), first).is_ok());
        app.world_mut().run_system_once(crate::ui::scene_documents::finish_scene_document_close).unwrap();
        assert!(!app.world().resource::<SceneDocuments>().contains(&scene));
        let closing = app.world().resource::<SceneSourcePreviews>().revision(&scene);
        assert_ne!(closing, 0);
        assert!(app.world().resource::<SceneSourcePreviews>().source(&scene, "models/a.glb").is_none());

        // 新文档的打开请求已建立，但还没有场景根、标签或第一次来源 set。
        app.world_mut().resource_mut::<SceneEditorState>().queue_scene_transition(scene.clone(), "重开来源场景");
        app.world_mut().run_system_once(crate::ui::scene_transition::drive_pending_scene_transition).unwrap();
        let current = app.world().resource::<SceneDocuments>().session_identity(&scene).unwrap().clone();
        assert!(!Arc::ptr_eq(&current, &old_session));
        assert!(!app.world().resource::<SceneDocuments>().contains(&scene));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.world().resource::<SceneFrozenSources>().pending.is_empty() {
            app.update();
            assert!(Instant::now() < deadline, "旧来源的真实资产未能退出");
            std::thread::yield_now();
        }
        // 已无资产、计划或实例，仅新文档会话应阻止迟到回执重置修订。
        app.update();
        assert_eq!(app.world().resource::<SceneSourcePreviews>().revision(&scene), closing);
        assert!(app.world().get_resource::<feathrise_scene::ResidentScenes>().is_none());

        let next = candidate(&mut app);
        let next_id = next.scene().id();
        assert!(publish(app.world_mut(), &scene, &current, "models/a.glb".into(), next).is_ok());
        close(app.world_mut(), scene.clone(), old_session); // 迟到的旧关闭回执。
        app.update();
        assert_eq!(app.world().resource::<SceneSourcePreviews>().source(&scene, "models/a.glb").unwrap().id(), next_id);
    }

    #[test]
    fn closing_last_document_without_reopening_retires_its_frozen_source() {
        let (mut app, scene, session) = open_document();
        let source = candidate(&mut app);
        let path = source.scene().path().unwrap().path().to_path_buf();
        assert!(publish(app.world_mut(), &scene, &session, "models/a.glb".into(), source).is_ok());
        app.world_mut().run_system_once(crate::ui::scene_documents::finish_scene_document_close).unwrap();
        let editor = app.world().resource::<SceneEditorState>();
        assert!(editor.selected_scene_id.is_none() && editor.pending_scene_transition.is_none());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update(); // 同一活动文档门和来源退休安装入口继续运作，不请求打开新场景。
            let state = app.world().resource::<SceneFrozenSources>();
            if state.pending.is_empty() && state.closing.is_empty() { break; }
            assert!(Instant::now() < deadline, "关闭末张场景后冻结来源仍未完成退休");
            std::thread::yield_now();
        }
        assert_eq!(app.world().resource::<SceneSourcePreviews>().revision(&scene), 0);
        assert!(app.world().resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }
}
