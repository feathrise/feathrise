//! 冻结打开 Blender 的实际来源。切换文件选择或重复使用场景 ID 不会改派原请求。

use super::{BlenderMainSceneAction, BlenderMeshAction, placement_copy::can_preview};
use crate::{
    authoring::{EditorAuthoringSession, EditorSceneDraft, asset_target_with_mesh_collision, blender_mesh::{files::SourceVersion, scene_drafts}},
    resources::SceneEditorState,
    ui::{file_manager::{ExtraAction, ExtraRequest}, gltf_browser::EditorGltfBrowserState, scene_documents::SceneDocuments},
    workbench::WorkbenchModel,
};
use crate::ui::scene_context_menu::{SceneContextMenuState, SceneMenuAction};
use bevy::prelude::*;
use feathrise_editor_project_browser_model::file_operations::{FileEntryStamp, path_key};
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use std::{path::{Path, PathBuf}, sync::Arc};

pub(in crate::authoring::blender_mesh) enum SavedSource {
    Sha256(String),
    Bytes(Arc<[u8]>),
}

#[derive(Clone)]
pub(in crate::authoring::blender_mesh) struct LaunchTarget {
    pub(super) project: Option<u64>,
    pub(super) root: PathBuf,
    pub(super) path: PathBuf,
    pub(super) version: SourceVersion,
    pub(super) kind: TargetKind,
    pub(super) main: Option<MainSource>,
}

#[derive(Clone)]
pub(super) enum TargetKind {
    Placement(Placement),
    Main,
    File,
}

pub(super) enum PlacementState {
    Active,
    Switching,
    Parked,
}

#[derive(Clone)]
pub(super) struct MainSource {
    pub(super) scene: SceneOrigin,
    pub(super) relative: String,
    expected: String,
}

#[derive(Clone)]
pub(super) struct Placement {
    pub(super) scene: SceneOrigin,
    pub(super) action: BlenderMeshAction,
    pub(super) basis: ScenePlacementRecord,
    index: usize,
}

#[derive(Clone)]
pub(super) struct SceneOrigin {
    pub(super) id: SceneId,
    pub(super) folder: String,
    pub(super) document: Option<Arc<()>>,
}

impl SceneOrigin {
    fn capture(world: &World, id: &SceneId) -> Option<Self> {
        let (draft, _) = scene_draft(world, id)?;
        let document = world.get_resource::<SceneDocuments>()
            .and_then(|scenes| scenes.sessions.identity(id)).cloned();
        Some(Self { id: id.clone(), folder: draft.folder.clone(), document })
    }

    fn verify_document(&self, world: &World) -> Result<(), String> {
        let identity = world.get_resource::<SceneDocuments>()
            .and_then(|scenes| scenes.sessions.identity(&self.id));
        if self.document.as_ref().is_some_and(|frozen| !identity.is_some_and(|now| Arc::ptr_eq(now, frozen))) {
            return Err("原场景标签已关闭或重新打开".into());
        }
        Ok(())
    }

    pub(super) fn current<'a>(&self, world: &'a World) -> Result<(&'a EditorSceneDraft, bool), String> {
        self.verify_document(world)?;
        scene_draft(world, &self.id).filter(|(draft, _)| draft.folder == self.folder)
            .ok_or_else(|| "原场景目录或作者文档已更换".into())
    }
}

impl LaunchTarget {
    pub(super) fn for_placement(world: &World, action: BlenderMeshAction) -> Result<Self, String> {
        let (project, root) = open_project(world).ok_or("工程已关闭或正在处理其他操作")?;
        let scene = SceneOrigin::capture(world, &action.scene_id).ok_or("原场景已关闭")?;
        let (draft, true) = scene.current(world)? else { return Err("请切回原场景".into()); };
        let index = selected_index(world, &action.placement_id).ok_or("请等待摆放索引就绪")?;
        let basis = find_placement(draft, index, &action.placement_id).cloned()
            .ok_or("摆放不可编辑或不是独立的外链 GLB")?;
        Ok(Self {
            project, path: root.join(&basis.asset_path), root, version: SourceVersion::Current,
            kind: TargetKind::Placement(Placement { scene, action, index, basis }), main: None,
        })
    }

    pub(in crate::authoring::blender_mesh) fn path(&self) -> &Path { &self.path }

    pub(in crate::authoring::blender_mesh) fn root(&self) -> &Path { &self.root }

    pub(super) fn owns(&self, project: Option<&WorkbenchModel>) -> bool {
        project.map(|model| model.context) == self.project
            && project.is_none_or(|model| model.asset_root.as_ref() == Some(&self.root))
    }

    pub(super) fn check_project(&self, world: &World) -> Result<(), String> {
        if !world.get_resource::<SceneEditorState>().is_some_and(|editor| editor.open && !editor.close_requested)
            || !self.owns(world.get_resource::<WorkbenchModel>())
        {
            return Err("原工程已关闭或更换".into());
        }
        Ok(())
    }

    pub(super) fn placement_state(&self, world: &World) -> Result<PlacementState, String> {
        self.check_project(world)?;
        let TargetKind::Placement(placement) = &self.kind else { return Err("摆放回填来源无效".into()); };
        // 切换帧里草稿和索引可能正在迁移。保留原文档身份，等它重新取得活动摆放索引。
        if world.get_resource::<SceneEditorState>().is_some_and(|editor|
            editor.scene_transition_in_progress || editor.pending_scene_transition.is_some())
            || world.get_resource::<SceneDocuments>().is_some_and(|docs|
                docs.history_task.is_some() || docs.pending_history.is_some() || docs.preparing_target.is_some())
        {
            placement.scene.verify_document(world)?;
            return Ok(PlacementState::Switching);
        }
        let (_, active) = placement.scene.current(world)?;
        if !active { return Ok(PlacementState::Parked); }
        let session = world.resource::<EditorAuthoringSession>();
        if !world.resource::<EditorGltfBrowserState>().placement_index_ready(session.placement_structure_revision) {
            return Ok(PlacementState::Switching);
        }
        self.current(world)?;
        Ok(PlacementState::Active)
    }

    pub(in crate::authoring::blender_mesh) fn current(&self, world: &World) -> Result<(), String> {
        self.check_project(world)?;
        if let Some(main) = &self.main {
            let (draft, _) = main.scene.current(world)?;
            if draft.placement_glb_hash.as_ref() != Some(&main.expected) || draft.placements_path() != main.relative {
                return Err("主场景 GLB 路径或版本已更换".into());
            }
        }
        if let TargetKind::Placement(placement) = &self.kind {
            let (draft, active) = placement.scene.current(world)?;
            let index = active.then(|| selected_index(world, &placement.action.placement_id)).flatten()
                .unwrap_or(placement.index);
            let record = find_placement(draft, index, &placement.action.placement_id)
                .ok_or("原场景对象已隐藏、锁定或移除")?;
            if !same_source(&placement.basis, record) {
                return Err("原场景对象的模型已更换".into());
            }
        }
        Ok(())
    }

    pub(in crate::authoring::blender_mesh) fn after_save(&mut self, world: &World, saved: SavedSource) {
        if let Some(main) = &mut self.main
            && let Ok((draft, _)) = main.scene.current(world)
            && let Some(hash) = draft.placement_glb_hash.clone()
        {
            main.expected = hash;
        }
        self.version = match saved {
            SavedSource::Sha256(hash) => SourceVersion::Hash(hash),
            SavedSource::Bytes(bytes) => SourceVersion::Saved(bytes),
        };
    }
}

pub(in crate::authoring::blender_mesh) fn collect_scene_requests(
    mut placements: MessageReader<BlenderMeshAction>, mut main: MessageReader<BlenderMainSceneAction>, mut commands: Commands,
) {
    for action in main.read().cloned() {
        commands.queue(move |world: &mut World| {
            let Some((project, root)) = open_project(world) else { return; };
            let Some(scene) = SceneOrigin::capture(world, &action.scene_id) else { return; };
            let Ok((draft, true)) = scene.current(world) else { return; };
            let Some(hash) = draft.placement_glb_hash.clone() else { return; };
            let relative = draft.placements_path();
            submit(world, LaunchTarget {
                project, path: root.join(&relative), root, version: SourceVersion::Hash(hash.clone()),
                kind: TargetKind::Main, main: Some(MainSource { scene, relative, expected: hash }),
            });
        });
    }
    for action in placements.read().cloned() {
        commands.queue(move |world: &mut World| {
            if let Ok(target) = LaunchTarget::for_placement(world, action)
                && matches!(&target.kind, TargetKind::Placement(p) if p.basis.asset_target.is_scene0())
            {
                submit(world, target);
            }
        });
    }
}

pub(in crate::authoring::blender_mesh) fn collect_file_requests(
    mut requests: MessageReader<ExtraRequest>, menu: Option<Res<SceneContextMenuState>>, mut commands: Commands,
) {
    // GLB 树在派发时已复核文件和标签代次。与文件窗口共用草稿交接，不读取当前文件选择。
    if let Some((file, SceneMenuAction::EditInBlender)) = menu.as_ref().and_then(|menu| menu.asset_ready.as_ref()) {
        let path = file.asset_root.join(&file.path);
        commands.queue(move |world: &mut World| collect_file(world, path, FileEntryStamp::Untracked));
    }
    for request in requests.read().filter(|request| request.action == ExtraAction::Blender) {
        let target = &request.target;
        if target.is_directory != Some(false) || target.sources.len() != 1 { continue; }
        let Some((path, stamp)) = target.sources.iter_with_stamp().next().filter(|(path, _)| path.is_absolute()
            && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))) else { continue; };
        let path = path.to_owned();
        commands.queue(move |world: &mut World| collect_file(world, path, stamp));
    }
}

fn collect_file(world: &mut World, path: PathBuf, stamp: FileEntryStamp) {
    let Some((project, root)) = open_project(world) else { return; };
    let main = scene_drafts::source_scene(world, &root, &path).and_then(|(id, relative)| {
        let expected = scene_draft(world, &id)?.0.placement_glb_hash.clone()?;
        let scene = SceneOrigin::capture(world, &id)?;
        Some(MainSource { scene, relative, expected })
    });
    // GLB 树的文件绑定没有目录戳，仍须和场景树使用同一份主文件摘要。
    let version = match &main {
        Some(main) => SourceVersion::StampedHash(stamp, main.expected.clone()),
        None => SourceVersion::Stamp(stamp),
    };
    submit(world, LaunchTarget { project, root, path, version, kind: TargetKind::File, main });
}

fn submit(world: &mut World, target: LaunchTarget) {
    super::super::handoff::request(world, target);
}

fn open_project(world: &World) -> Option<(Option<u64>, PathBuf)> {
    let editor = world.get_resource::<SceneEditorState>()?;
    if !editor.open || editor.close_requested { return None; }
    match world.get_resource::<WorkbenchModel>() {
        Some(project) if project.visible && !project.modal && !project.busy => {
            project.asset_root.clone().map(|root| (Some(project.context), root))
        }
        Some(_) => None,
        None => Some((None, feathrise_editor_core::workspace_asset_root())),
    }
}

fn scene_draft<'a>(world: &'a World, id: &SceneId) -> Option<(&'a EditorSceneDraft, bool)> {
    if let Some(draft) = world.get_resource::<EditorAuthoringSession>().and_then(|session| session.draft.as_ref())
        .filter(|draft| &draft.scene_id == id)
    {
        return Some((draft, true));
    }
    let draft = world.get_resource::<SceneDocuments>()?.parked.get(id)?.session.draft.as_ref()?;
    (&draft.scene_id == id).then_some((draft, false))
}

fn selected_index(world: &World, placement: &str) -> Option<usize> {
    let revision = world.get_resource::<EditorAuthoringSession>()?.placement_structure_revision;
    world.get_resource::<EditorGltfBrowserState>()?.placement_record_index(placement, revision)
}

fn find_placement<'a>(draft: &'a EditorSceneDraft, index: usize, id: &str) -> Option<&'a ScenePlacementRecord> {
    let record = draft.placements.placements.get(index)?;
    (record.id == id && can_preview(draft, record) && !record.editor.locked && !record.editor.hidden).then_some(record)
}

pub(super) fn same_source(before: &ScenePlacementRecord, after: &ScenePlacementRecord) -> bool {
    let source = |record: &ScenePlacementRecord| asset_target_with_mesh_collision(&record.asset_target, false)
        .unwrap_or_else(|| record.asset_target.clone());
    path_key(Path::new(&before.asset_path)) == path_key(Path::new(&after.asset_path)) && source(before) == source(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authoring::test_heightfield_draft, ui::scene_documents::SceneDocumentSnapshot};
    use feathrise_scene_content::ScenePlacementAssetTarget;

    #[test]
    fn published_placement_rebinds_the_source_without_resetting_controller_collision_or_new_pose() {
        use crate::authoring::{EditorCommand, mesh_edit::MeshEditState, placement_batch::PlacementBatchState};
        use bevy::{ecs::system::SystemState, world_serialization::WorldAsset};
        let (mut app, _, _) = crate::viewport::placement_move::interaction_tests::app();
        app.init_asset::<WorldAsset>().init_resource::<MeshEditState>().init_resource::<PlacementBatchState>();
        let world = app.world_mut();
        let (scene, basis, latest) = {
            let mut session = world.resource_mut::<EditorAuthoringSession>();
            let draft = session.draft.as_mut().unwrap();
            let record = &mut draft.placements.placements[0];
            record.asset_target = ScenePlacementAssetTarget::Scene {
                collision: false, animation_controller: Some("controllers/actor.animation_controller.json".into()),
            };
            let basis = record.clone();
            record.translation[1] += 1.0;
            record.asset_target = asset_target_with_mesh_collision(&record.asset_target, true).unwrap();
            (draft.scene_id.clone(), basis, record.clone())
        };
        let mut target = LaunchTarget {
            project: None, root: "fixture".into(), path: "fixture/gltf/test.glb".into(),
            version: SourceVersion::Current, main: None,
            kind: TargetKind::Placement(Placement {
                scene: SceneOrigin::capture(world, &scene).unwrap(),
                action: BlenderMeshAction { scene_id: scene, placement_id: basis.id.clone() }, index: 0, basis,
            }),
        };
        assert!(matches!(target.placement_state(world), Ok(PlacementState::Active)));
        let mut author = SystemState::new(world);
        let path = "scenes/2/models/exported.glb";
        assert!(super::super::adopt_mesh(world, &mut author, &mut target, path, false).unwrap());
        let session = world.resource::<EditorAuthoringSession>();
        let expected = ScenePlacementRecord { asset_path: path.into(), ..latest.clone() };
        assert_eq!(session.draft.as_ref().unwrap().placements.placements[0], expected);
        assert!(world.resource::<SceneEditorState>().dirty);
        assert!(matches!(session.undo.last(), Some(EditorCommand::PlacementChanged { before, after, .. })
            if before == &latest && after == &expected));
    }

    #[test]
    fn blender_placement_waits_for_the_original_parked_document_and_rejects_a_reopened_tab() {
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        let scene = draft.scene_id.clone();
        let basis = ScenePlacementRecord {
            asset_target: ScenePlacementAssetTarget::Scene0, asset_path: "model.glb".into(),
            ..crate::viewport::placement_move::interaction_tests::record()
        };
        draft.placements.placements = vec![basis.clone()];
        let session = EditorAuthoringSession { draft: Some(draft), ..default() };
        let mut browser = EditorGltfBrowserState::default();
        browser.select_indexed_test_placement(&basis.id, 0, session.placement_structure_revision);
        let mut documents = SceneDocuments::default();
        documents.upsert(scene.clone(), "原场景".into(), false);
        let mut world = World::new();
        world.insert_resource(documents);
        world.insert_resource(session);
        world.insert_resource(browser);
        world.insert_resource(SceneEditorState { open: true, ..default() });
        let target = LaunchTarget {
            project: None, root: "fixture".into(), path: "fixture/model.glb".into(), version: SourceVersion::Current, main: None,
            kind: TargetKind::Placement(Placement {
                scene: SceneOrigin::capture(&world, &scene).unwrap(),
                action: BlenderMeshAction { scene_id: scene.clone(), placement_id: basis.id.clone() }, index: 0, basis,
            }),
        };
        assert!(matches!(target.placement_state(&world), Ok(PlacementState::Active)));
        let session = world.remove_resource::<EditorAuthoringSession>().unwrap();
        world.resource_mut::<SceneDocuments>().parked.insert(scene.clone(), SceneDocumentSnapshot::with_test_session(session));
        assert!(matches!(target.placement_state(&world), Ok(PlacementState::Parked)));
        let parked = world.resource_mut::<SceneDocuments>().parked.remove(&scene).unwrap();
        world.resource_mut::<SceneEditorState>().scene_transition_in_progress = true;
        assert!(matches!(target.placement_state(&world), Ok(PlacementState::Switching)));
        world.insert_resource(parked.session);
        world.resource_mut::<SceneEditorState>().scene_transition_in_progress = false;
        assert!(matches!(target.placement_state(&world), Ok(PlacementState::Active)));
        let mut documents = world.resource_mut::<SceneDocuments>();
        documents.end_session(&scene);
        documents.upsert(scene, "重新打开的同名场景".into(), false);
        assert!(target.placement_state(&world).is_err());
    }
}
