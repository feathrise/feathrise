//! 从已呈现场景树冻结源 GLB 和节点，再由单飞后台任务生成完整源文件草稿。

use crate::ui::scene_context_menu::SceneObjectAccess;
use crate::ui::gltf_browser::mounted::MountedRow;
use crate::{
    SceneEditorSystemSet,
    authoring::{
        EditorAuthoringSession, EditorCommand, EditorSceneDraft,
        source_glbs::{
            PreparedSceneMeshEdit, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, SourceNodeAddress,
            SourceMeshProperties,
        },
    },
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::scene_context_menu::{
        SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectTarget,
    },
};
#[cfg(test)]
use bevy::tasks::IoTaskPool;
use bevy::{
    prelude::*,
    tasks::{Task, futures::check_ready},
};
use feathrise_scene_content::SceneId;
use std::path::{Path, PathBuf};
use crate::ui::file_manager::FileWriteReservations;
mod pose;
mod file_node; // 文件标签只适配作者文档和当前动画帧，字段和操作仍由同一源节点检查器持有。
mod properties;
mod spaces; // 源 GLB、所在场景和世界坐标的矩阵换算与引用核对。
mod actions;
mod instance_batch;
#[cfg(all(test, feathrise_model_rest_probe))]
mod model_rest_source;
#[cfg(all(test, feathrise_model_rest_probe))]
mod model_rest_write;
mod projection;
pub(crate) mod source_ownership;
pub(crate) use projection::SceneProjection;
pub(crate) use pose::{Inspector as SourceNodeInspector, SourcePublication, selected as selected_source_object, source_publication};
pub(super) use pose::{AdoptNodeSnapshot, node_properties, node_scale_scrub, selected_record};
#[cfg(feature = "validation")]
pub(crate) use pose::{file_axes_for_validation, object_sections_for_validation, source_position_field_for_validation};
#[cfg(feature = "validation")]
pub(crate) use actions::{edit_animation_button_for_validation, source_name_input_for_validation};

#[derive(Message, Clone)]
pub(crate) enum SourceGlbRequest {
    Move {
        source: SceneObjectTarget,
        destination: SceneObjectTarget,
    },
    NodeEdit {
        target: SceneObjectTarget,
        expected_hash: String,
        pose: Option<Transform>,
        properties: Option<SourceMeshProperties>,
    },
    Rename { target: SceneObjectTarget, expected_hash: String, name: String },
    ApplyTransform { target: SceneObjectTarget, expected_hash: String, remaining: Transform },
    MeshPrepared {
        target: SceneObjectTarget,
        edit: PreparedSceneMeshEdit,
        receipt: u64,
    },
}

/// 后台事务结果回到发起者，失败或无变化均不得冒充一次成功的草稿提交。
#[derive(Message, Clone)]
pub(crate) struct SourceGlbReceipt {
    pub(crate) id: u64,
    pub(crate) result: Result<bool, String>,
}

impl SourceGlbReceipt {
    /// 使用进程内唯一序号，避免新手势误认迟到的事务回执。
    pub(crate) fn next_id() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
}

impl SourceGlbRequest {
    fn receipt(&self) -> Option<ReceiptGuard> {
        match self {
            Self::MeshPrepared { target, receipt, edit } => Some(ReceiptGuard {
                id: *receipt, target: target.clone(), source: edit.source.clone(),
            }),
            _ => None,
        }
    }
}

use feathrise_editor_scene_model::source_glbs::{Prepared, SourceGlbBackend};

struct ReceiptGuard {
    id: u64,
    target: SceneObjectTarget,
    source: SourceGlbTarget,
}

struct Pending {
    scene: SceneId,
    revision: u64,
    failure_revision: u64,
    before: SourceGlbEdits,
    task: Task<Prepared>,
    cleaning_materials: bool,
    paths: [Option<PathBuf>; 2],
    sources: Vec<String>,
    receipt: Option<ReceiptGuard>,
}

#[derive(Resource, Default)]
pub(crate) struct Editing(Option<Pending>, MeshFailures);

#[derive(Default)]
struct MeshFailures {
    revision: u64,
    close: Option<String>,
}

impl Editing {
    /// 工程关闭由宿主逐次确认。另一份文件成功、普通源请求和预览检查都不能替它签收。
    pub(crate) fn record_mesh_failure(&mut self, reason: &str) {
        self.1.revision = self.1.revision.wrapping_add(1);
        self.1.close = Some(reason.to_owned());
    }

    /// 预览只关心受理后发生的新失败。关闭确认取走说明也不改变这个序号。
    pub(crate) fn failure_revision(&self) -> u64 { self.1.revision }
}

pub(crate) fn preparing_file_write(world: &World, path: &Path) -> bool {
    use feathrise_editor_project_browser_model::file_operations::path_key;
    world.get_resource::<Editing>().and_then(|editing| editing.0.as_ref()).is_some_and(|edit|
        edit.paths.iter().flatten().any(|target| path_key(target) == path_key(path)))
}

pub(crate) fn confirmed_failure(world: &World) -> Option<&str> {
    world.get_resource::<Editing>()?.1.close.as_deref()
}

pub(crate) fn take_confirmed_failure(world: &mut World) -> Option<String> {
    world.get_resource_mut::<Editing>()?.1.close.take()
}

pub(crate) fn install(app: &mut App) {
    install_mesh_edit(app);
    source_ownership::install(app);
    pose::install(app);
    actions::install(app);
}

/// 网格工作台共用场景历史、回执与投影。场景菜单和姿态入口独立安装。
pub(crate) fn install_mesh_edit(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_source_glb::SourceGlbPlugin>() {
        app.add_plugins(feathrise_editor_source_glb::SourceGlbPlugin);
    }
    app.init_resource::<Editing>()
        .init_resource::<crate::authoring::AuthoringRetirement>()
        .add_message::<SourceGlbRequest>()
        .add_message::<SourceGlbReceipt>()
        .add_systems(Update, advance.in_set(SceneEditorSystemSet::Tasks));
    projection::install(app);
}

/// 已确认手势不因换选、关闭请求或目录令牌重建而丢弃；源文件由后台事务再次核对。
fn receipt_target_current(guard: &ReceiptGuard, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
    let Some(draft) = session.draft.as_ref() else { return false; };
    editor.open && !session.saving && editor.selected_scene_id.as_ref() == Some(&guard.target.scene_id)
        && draft.scene_id == guard.target.scene_id && session.revision == guard.target.revision
        && resolve_source_target(&guard.target, draft, false).is_ok_and(|current| current.same_confirmed_address(&guard.source))
}

fn cancel_source_leave(editor: &mut SceneEditorState) {
    if editor.close_requested { editor.cancel_close_request("源修改未完成，已取消关闭"); }
    if editor.pending_scene_transition.is_some() { editor.cancel_pending_scene_transition(); }
}

pub(crate) fn preserve_confirmed_failure(editor: &mut SceneEditorState, reason: &str) {
    cancel_source_leave(editor);
    editor.status = format!("未采用网格修改：{reason}");
}

/// 已确认手势即使在入队前被拒绝，也必须取消原关闭意图并保留工程级失败。
fn reject_receipt(guard: ReceiptGuard, reason: &str, receipts: &mut MessageWriter<SourceGlbReceipt>,
    editing: &mut Editing, editor: &mut SceneEditorState) {
    receipts.write(SourceGlbReceipt { id: guard.id, result: Err(reason.into()) });
    // 原请求仍需销账，迟到的拒收不接管新场景的关闭、切换和错误提示。
    if editor.selected_scene_id.as_ref().is_some_and(|scene| scene != &guard.target.scene_id) { return; }
    editing.record_mesh_failure(reason);
    preserve_confirmed_failure(editor, reason);
}

fn target(
    object: &SceneObjectTarget,
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
    hierarchy_changed: bool,
) -> Result<SourceGlbTarget, String> {
    if !object.current(editor, session) || object.hidden || object.locked {
        return Err("GLB 目标已变化、隐藏或锁定".into());
    }
    let draft = session.draft.as_ref().ok_or("场景尚未打开")?;
    if let SceneObjectKey::GlbMaterials { file, placement } = &object.key {
        let path = file.material_path(*placement, draft).ok_or("材质所属的 GLB 已变化")?;
        if placement.is_none() {
            draft.source_glb_edits.verify_scene(&path, draft.placement_glb_hash.as_deref())?;
        }
        return Ok(SourceGlbTarget { path, node: None, world: Mat4::IDENTITY });
    }
    if object.key == SceneObjectKey::LooseNodes {
        let path = draft.placements_path();
        draft.source_glb_edits.verify_scene(&path, draft.placement_glb_hash.as_deref())?;
        return Ok(SourceGlbTarget { path, node: None, world: Mat4::IDENTITY });
    }
    resolve_source_target(object, draft, hierarchy_changed)
}

/// 属性读取也使用同一节点地址校验，锁定或隐藏仅限制写入。
pub(crate) fn resolve_source_target(
    object: &SceneObjectTarget,
    draft: &EditorSceneDraft,
    hierarchy_changed: bool,
) -> Result<SourceGlbTarget, String> {
    let SceneObjectKey::Placement { index, id, mesh } = &object.key else {
        return Err("请选择一个外部 GLB 或其中的节点".into());
    };
    let record = draft.placements.placements.get(*index).filter(|record| &record.id == id)
        .ok_or("源 GLB 摆放已变化")?;
    let main_path = draft.placements_path();
    let is_main = record.asset_path == main_path;
    if is_main {
        let source_mesh = match &record.asset_target {
            feathrise_scene_content::ScenePlacementAssetTarget::Primitive { mesh, .. }
            | feathrise_scene_content::ScenePlacementAssetTarget::Mesh { mesh, .. } => mesh,
            _ => return Err("此摆放不是主场景的原生网格".into()),
        };
        if hierarchy_changed || mesh.is_some() {
            return Err("主场景节点必须通过场景层级编辑".into());
        }
        draft.source_glb_edits.verify_scene(&main_path, draft.placement_glb_hash.as_deref())?;
        let node = draft.motion.main_file().and_then(|file| file.scene_node(id))
            .ok_or("主场景节点身份尚未就绪")?;
        if node.mesh != Some(*source_mesh) { return Err("主场景摆放与源网格已不一致".into()); }
        return Ok(SourceGlbTarget {
            path: record.asset_path.clone(),
            node: Some(SourceNodeAddress { scene: node.scene, index: node.index,
                path: node.path.clone(), mesh: node.mesh }),
            world: placement_world(draft, record)?,
        });
    }
    if !record.asset_target.is_scene0() {
        return Err("此节点不属于可直接编辑的源 GLB".into());
    }
    let node = mesh
        .as_ref()
        .map(|mesh| {
            Ok::<_, String>(SourceNodeAddress {
                scene: 0, // 外部引用明确实例化 Scene0；主场景使用其冻结的默认场景。
                index: mesh.node_index.ok_or("源 GLB 节点索引尚未就绪")?,
                path: mesh.node_path.clone().into(),
                mesh: mesh.mesh_index,
            })
        })
        .transpose()?;
    let world = placement_world(draft, record)?;
    Ok(SourceGlbTarget {
        path: record.asset_path.clone(),
        node,
        world,
    })
}

fn placement_world(
    draft: &EditorSceneDraft,
    record: &feathrise_scene_content::ScenePlacementRecord,
) -> Result<Mat4, String> {
    use crate::authoring::placement_pose::{placement_record_frame, placement_rotation};
    let frame = placement_record_frame(draft, record)?
        .as_transform()
        .to_matrix();
    let local = Mat4::from_scale_rotation_translation(
        record.scale.into(),
        placement_rotation(record),
        record.translation.into(),
    );
    Ok(frame * local) // 跨源时在当前场景的两个摆放坐标系之间换算。
}

#[cfg(test)]
mod receipt_tests {
    use super::*;
    use crate::ui::gltf_browser::EditorGltfMeshSelection;

    fn mesh_request(target: SceneObjectTarget, receipt: u64) -> SourceGlbRequest {
        let before = SourceGlbEdits::default();
        let revision = target.revision;
        SourceGlbRequest::MeshPrepared { target, receipt, edit: PreparedSceneMeshEdit {
            revision, after: before.clone(), before, source: SourceGlbTarget {
                path: "test.glb".into(), node: None, world: Mat4::IDENTITY,
            }, bytes: 0,
        }}
    }

    #[test]
    fn confirmed_mesh_receipt_requires_the_original_document_node_and_placement() {
        let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        let scene = draft.scene_id.clone();
        draft.placements.placements.push(serde_json::from_value(serde_json::json!({
            "id": "actor", "asset_path": "fixture.glb", "translation": [0., 0., 0.],
            "yaw_degrees": 0., "scale": [1., 1., 1.]
        })).unwrap());
        let mesh = EditorGltfMeshSelection { placement_id: "actor".into(), node_path: vec!["FixtureMesh".into()],
            mesh_name: "FixtureMesh".into(), mesh_index: Some(0), node_index: Some(65), valid: true,
            empty_source_folder: false };
        let object = SceneObjectTarget { scene_id: scene.clone(), revision: 7,
            key: SceneObjectKey::Placement { index: 0, id: "actor".into(), mesh: Some(mesh) },
            name: "FixtureMesh".into(), hidden: false, locked: false, copyable: false };
        let editor = SceneEditorState { open: true, selected_scene_id: Some(scene), ..default() };
        let source = resolve_source_target(&object, &draft, false).unwrap();
        let session = EditorAuthoringSession { draft: Some(draft), revision: 7, ..default() };
        let mut guard = ReceiptGuard { id: SourceGlbReceipt::next_id(), target: object, source };
        assert!(receipt_target_current(&guard, &editor, &session));
        guard.source.node.as_mut().unwrap().index += 1;
        assert!(!receipt_target_current(&guard, &editor, &session));
        guard.source.node.as_mut().unwrap().index -= 1;
        guard.source.world = Mat4::from_translation(Vec3::X) * guard.source.world;
        assert!(!receipt_target_current(&guard, &editor, &session));
    }

    #[test]
    fn rejected_confirmed_mesh_receipt_cancels_close_and_remains_blocked_after_other_job_finishes() {
        use bevy::tasks::TaskPool;
        use std::{sync::mpsc, time::Duration};

        let mut app = App::new();
        app.add_plugins(feathrise_editor_source_glb::SourceGlbPlugin);
        app.init_resource::<SceneEditorState>().init_resource::<EditorAuthoringSession>()
            .init_resource::<crate::authoring::AuthoringRetirement>()
            .add_message::<SourceGlbRequest>().add_message::<SourceGlbReceipt>()
            .add_systems(Update, advance);
        let scene = SceneId::parse("TEST").unwrap();
        let target = SceneObjectTarget {
            scene_id: scene.clone(), revision: 0,
            key: SceneObjectKey::Placement { index: 0, id: "主网格".into(), mesh: None },
            name: "主网格".into(), hidden: false, locked: false, copyable: false,
        };
        let (release, wait) = mpsc::channel::<()>();
        let task = IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            let _ = wait.recv();
            Err("另一笔源事务失败".to_owned())
        });
        app.insert_resource(Editing(Some(Pending { scene, revision: 0, failure_revision: 0, before: SourceGlbEdits::default(), paths: default(), sources: default(),
            task, cleaning_materials: false, receipt: None }), default()));
        app.world_mut().resource_mut::<EditorAuthoringSession>().source_glb_busy = true;
        {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.open = true;
            editor.request_close();
            editor.pending_scene_transition = Some(SceneId::parse("NEXT").unwrap());
        }
        let receipt = SourceGlbReceipt::next_id();
        app.world_mut().write_message(mesh_request(target.clone(), receipt));
        app.update(); // 使用真实源事务系统消费请求，不能直接伪造失败回执。
        let result = app.world_mut().resource_mut::<Messages<SourceGlbReceipt>>().drain().next().unwrap();
        assert_eq!(result.id, receipt);
        assert!(result.result.unwrap_err().contains("正在处理其他操作"));
        assert!(!app.world().resource::<SceneEditorState>().close_requested);
        assert!(app.world().resource::<SceneEditorState>().pending_scene_transition.is_none());
        assert!(crate::standalone::project_close_snapshot(app.world()).blocked.is_some());

        // 另一场景已提出自己的关闭。迟到拒收和旧工作槽收尾都不能再取消它。
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.selected_scene_id = Some(SceneId::parse("NEXT").unwrap());
        editor.request_close();
        let late = SourceGlbReceipt::next_id();
        app.world_mut().write_message(mesh_request(target, late));
        app.update();
        assert_eq!(app.world_mut().resource_mut::<Messages<SourceGlbReceipt>>().drain().next().unwrap().id, late);
        assert!(app.world().resource::<SceneEditorState>().close_requested);
        release.send(()).unwrap();
        for _ in 0..5_000 {
            app.update();
            if !app.world().resource::<EditorAuthoringSession>().source_glb_busy { break; }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!app.world().resource::<EditorAuthoringSession>().source_glb_busy);
        assert!(app.world().resource::<SceneEditorState>().close_requested);
        assert!(crate::standalone::project_close_snapshot(app.world()).blocked.is_some());
    }

    #[test]
    fn failed_source_edit_releases_only_waiting_scene_tab() {
        use bevy::{ecs::system::RunSystemOnce, tasks::TaskPool};
        use crate::ui::scene_documents::{SceneDocuments, SceneDocumentButton, handle_scene_document_buttons};
        use std::time::{Duration, Instant};

        let draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
        let scene = draft.scene_id.clone();
        let task = IoTaskPool::get_or_init(TaskPool::new).spawn(async { Err("来源冲突".to_owned()) });
        let mut app = App::new();
        app.add_plugins(feathrise_editor_source_glb::SourceGlbPlugin);
        app.init_resource::<SceneDocuments>().init_resource::<crate::resources::SceneBrowserDragState>()
            .init_resource::<crate::resources::SceneEditorNumericScrubMouseGuard>()
            .init_resource::<feathrise_editor_core::PresetWorkspaceState>()
            .init_resource::<crate::authoring::AuthoringRetirement>()
            .insert_resource(Editing(Some(Pending { scene: scene.clone(), revision: 0, failure_revision: 0,
                before: draft.source_glb_edits.clone(), paths: default(), sources: default(),
                task, cleaning_materials: false, receipt: None }), default()))
            .insert_resource(EditorAuthoringSession { draft: Some(draft), source_glb_busy: true, ..default() })
            .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene.clone()), ..default() })
            .add_message::<SourceGlbRequest>().add_message::<SourceGlbReceipt>()
            .add_systems(Update, advance);
        let world = app.world_mut();
        world.resource_mut::<SceneDocuments>().upsert(scene.clone(), "场景".into(), false);
        world.spawn((SceneDocumentButton::Close(scene.clone()), feathrise_editor_ui::EditorButtonClick::triggered()));
        world.run_system_once(handle_scene_document_buttons).unwrap();
        assert_eq!(world.resource::<SceneDocuments>().close_requested.as_ref(), Some(&scene));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<EditorAuthoringSession>().source_glb_busy {
            app.update();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let tabs = app.world().resource::<SceneDocuments>();
        assert!(tabs.contains(&scene) && tabs.close_requested.is_none());
        assert_eq!(app.world().resource::<SceneEditorState>().status, "来源冲突");
    }
}

fn advance(
    backend: Res<SourceGlbBackend>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editing: ResMut<Editing>,
    menu: Option<Res<SceneContextMenuState>>,
    viewport: Option<Res<SceneEditorViewportState>>,
    mut requests: MessageReader<SourceGlbRequest>,
    mut receipts: MessageWriter<SourceGlbReceipt>,
    mut retirement: ResMut<crate::authoring::AuthoringRetirement>,
    writes: Option<Res<FileWriteReservations>>,
    documents: Option<Res<crate::ui::asset_preview::DocumentState>>,
    mut scene_tabs: Option<ResMut<crate::ui::scene_documents::SceneDocuments>>,
) {
    let mut request = None;
    for next in requests.read().cloned() {
        if let Some(guard) = request.replace(next).as_ref().and_then(SourceGlbRequest::receipt) {
            reject_receipt(guard, "已有更新的源 GLB 请求", &mut receipts, &mut editing, &mut editor);
        }
    }
    if editing.0.is_some() {
        if let Some(guard) = request.as_ref().and_then(SourceGlbRequest::receipt) {
            reject_receipt(guard, "源 GLB 正在处理其他操作", &mut receipts, &mut editing, &mut editor);
        }
        let Some(result) = check_ready(&mut editing.0.as_mut().expect("已核对在途事务").task) else {
            return;
        };
        let pending = editing.0.take().expect("已就绪的任务仍由该槽持有");
        session.source_glb_busy = false;
        // 普通源编辑没有网格回执，须在事务拒收时释放等待本笔的标签、关闭和切换请求。
        let mut reject_source = |editor: &mut SceneEditorState, reason: String| {
            if editor.selected_scene_id.as_ref() != Some(&pending.scene) { return; }
            if let Some(tabs) = &mut scene_tabs { tabs.cancel_mesh_tab(); }
            cancel_source_leave(editor);
            editor.status = reason;
        };
        // 文件任务或外部编辑可能在候选准备期间取得路径，不能让旧候选进入作者历史。
        if let Some(reason) = source_write_blocker(writes.as_deref(), &pending.paths) {
            if let Some(guard) = pending.receipt {
                reject_receipt(guard, reason, &mut receipts, &mut editing, &mut editor);
            } else { reject_source(&mut editor, reason.into()); }
            retirement.push(result);
            return;
        }
        let current = editor.open
            && !session.saving
            && session.revision == pending.revision
            && pending.receipt.as_ref().is_none_or(|guard| receipt_target_current(guard, &editor, &session))
            && session.draft.as_ref().is_some_and(|draft| {
                draft.scene_id == pending.scene
                    && draft
                        .source_glb_edits
                        .verify_current(&pending.before)
                        .is_ok()
            });
        if !current {
            retirement.push(result);
            if let Some(guard) = pending.receipt {
                reject_receipt(guard, "场景、源节点或草稿已变化", &mut receipts, &mut editing, &mut editor);
            } else { reject_source(&mut editor, "场景或源 GLB 草稿已变化，已取消这次源编辑".into()); }
        } else {
            match result {
                Ok(Some((after, bytes))) => {
                    let draft = session.draft.as_mut().unwrap();
                    let cleanup = after.cleanup_since(&pending.before);
                    if let Some(change) = cleanup { draft.motion.set_main_file(Some(change.after.clone())); }
                    let status = if pending.cleaning_materials {
                        Some("已清理未使用材质，可撤销。保存场景后写回所属 GLB".to_owned())
                    } else {
                        cleanup.map(|change| format!("已清理 {} 个未引用的摆放节点，可撤销。保存场景后生效，源文件保留", change.count))
                    };
                    draft.source_glb_edits = after.clone();
                    let mut sources = pending.sources;
                    sources.retain(|path| pending.before.differs_at(&after, path));
                    let command = EditorCommand::SourceGlbsChanged {
                        before: pending.before,
                        after,
                        bytes,
                        sources: sources.into(),
                    };
                    // 仅成功采用的修改终止旧重做分支。空操作和拒收都保留原游标。
                    let retired = session.push_history_branch(command);
                    if !retired.is_empty() { retirement.push(retired); }
                    session.mark_changed(&mut editor);
                    editor.status = status.unwrap_or_else(|| "源 GLB 草稿已修改，保存场景将写回源文件".into());
                    if let Some(guard) = pending.receipt {
                        receipts.write(SourceGlbReceipt { id: guard.id, result: Ok(true) });
                    }
                }
                Ok(None) => {
                    editor.status = if pending.cleaning_materials { "没有未使用的材质" } else { "源 GLB 保持原状" }.into();
                    if let Some(guard) = pending.receipt {
                        receipts.write(SourceGlbReceipt { id: guard.id, result: Ok(false) });
                    }
                }
                Err(error) => {
                    if let Some(guard) = pending.receipt {
                        reject_receipt(guard, &error, &mut receipts, &mut editing, &mut editor);
                    } else { reject_source(&mut editor, error); }
                }
            }
        }
        if pending.failure_revision != editing.failure_revision() && let Some(reason) = editing.1.close.as_deref()
            && editor.selected_scene_id.as_ref() == Some(&pending.scene) {
            // 在途旧事务只恢复新手势的失败提示，不得重复取消用户刚重新发起的请求。
            editor.status = format!("未采用网格修改：{reason}");
        }
        return;
    }
    let receipt = request.as_ref().and_then(SourceGlbRequest::receipt);
    if let Some(guard) = receipt.as_ref()
        && (guard.target.hidden || guard.target.locked || !receipt_target_current(guard, &editor, &session))
    {
        reject_receipt(receipt.expect("已核对回执"), "场景或源 GLB 目标已变化", &mut receipts, &mut editing, &mut editor);
        return;
    }
    let menu_request = menu
        .as_ref()
        .and_then(|menu| menu.ready.as_ref())
        .filter(|request| {
            let source_action = match request.action {
                SceneMenuAction::NewGlbCuboid | SceneMenuAction::NewGlbPlane =>
                    matches!(request.target.key, SceneObjectKey::Placement { mesh: None, .. }),
                SceneMenuAction::RenameSourceNode | SceneMenuAction::NewSourceFolder
                | SceneMenuAction::DeleteSourceFolder | SceneMenuAction::CleanLoosePlacements | SceneMenuAction::CleanUnusedMaterials => true,
                _ => false,
            };
            source_action && request.target.allows(request.action)
        });
    let resolved = match (request, menu_request) {
        (
            Some(SourceGlbRequest::Move {
                source,
                destination,
            }),
            _,
        ) => target(&source, &editor, &session, true).and_then(|source| {
            Ok((
                source,
                SourceGlbOperation::Move(target(&destination, &editor, &session, false)?),
            ))
        }),
        (
            Some(SourceGlbRequest::NodeEdit {
                target: object,
                expected_hash,
                pose,
                properties,
            }),
            _,
        ) => target(&object, &editor, &session, false).map(|target| {
            (target, SourceGlbOperation::NodeEdit { expected_hash, pose, properties })
        }),
        (Some(SourceGlbRequest::Rename { target: object, expected_hash, name }), _) => {
            target(&object, &editor, &session, true).map(|target| {
                (target, SourceGlbOperation::Rename { name, expected_hash: Some(expected_hash) })
            })
        }
        (Some(SourceGlbRequest::ApplyTransform { target: object, expected_hash, remaining }), _) =>
            target(&object, &editor, &session, false).map(|target| {
                (target, SourceGlbOperation::ApplyTransform { expected_hash, remaining })
            }),
        (Some(SourceGlbRequest::MeshPrepared { target: object, edit, .. }), _) =>
            session.draft.as_ref().ok_or_else(|| "场景尚未打开".to_owned())
                .and_then(|draft| resolve_source_target(&object, draft, false))
                .map(|target| (target, SourceGlbOperation::PreparedMesh(edit))),
        (None, Some(request)) => target(
            &request.target,
            &editor,
            &session,
            request.action == SceneMenuAction::RenameSourceNode,
        )
        .and_then(|target| {
            let operation = match request.action {
                SceneMenuAction::RenameSourceNode => {
                    SourceGlbOperation::Rename { name: request.name.clone(), expected_hash: None }
                }
                SceneMenuAction::DeleteSourceFolder => SourceGlbOperation::DeleteFolder,
                SceneMenuAction::CleanUnusedMaterials => {
                    let draft = session.draft.as_ref().ok_or("场景尚未打开")?;
                    let main = if target.path == draft.placements_path() {
                        Some(draft.motion.main_file().ok_or("主场景目录尚未就绪")?.clone())
                    } else { None };
                    SourceGlbOperation::CleanUnusedMaterials(main)
                }
                SceneMenuAction::CleanLoosePlacements => {
                    let main = session.draft.as_ref().and_then(|draft| draft.motion.main_file()).ok_or("主场景目录尚未就绪")?;
                    SourceGlbOperation::CleanLoosePlacements(main.clone())
                }
                SceneMenuAction::NewGlbCuboid | SceneMenuAction::NewGlbPlane => {
                    let plane = request.action == SceneMenuAction::NewGlbPlane;
                    let world_center = if plane { Some(viewport.as_deref().ok_or("场景中心尚未就绪")?.scene_center) }
                        else { None }; // 立方体由源文件事务直接写入局部原点。
                    SourceGlbOperation::AddPrimitive {
                        shape: crate::ui::terrain_objects::tree_shape_target(plane)?,
                        world_center,
                    }
                }
                _ => SourceGlbOperation::Folder(request.name.clone()),
            };
            Ok((target, operation))
        }),
        _ => return,
    };
    let (source, operation) = match resolved {
        Ok(source) => source,
        Err(error) => {
            if let Some(guard) = receipt {
                reject_receipt(guard, &error, &mut receipts, &mut editing, &mut editor);
            } else { editor.status = error; }
            return;
        }
    };
    let Some(draft) = session.draft.as_ref() else {
        return;
    };
    let before = draft.source_glb_edits.clone();
    let original = before.clone();
    let root = documents.as_ref().map(|documents| documents.asset_root().to_path_buf())
        .unwrap_or_else(feathrise_editor_core::workspace_asset_root);
    let paths = [Some(root.join(&source.path)), match &operation {
        SourceGlbOperation::Move(destination) => Some(root.join(&destination.path)),
        _ => None,
    }];
    let mut sources = vec![source.path.clone()];
    if let SourceGlbOperation::Move(destination) = &operation && source.path != destination.path {
        sources.push(destination.path.clone());
    }
    if let Some(reason) = source_write_blocker(writes.as_deref(), &paths) {
        if let Some(guard) = receipt {
            reject_receipt(guard, reason, &mut receipts, &mut editing, &mut editor);
        } else { editor.status = reason.into(); }
        return;
    }
    let cleaning_materials = matches!(operation, SourceGlbOperation::CleanUnusedMaterials(_));
    let task = (backend.0)(root, original, source, operation);
    editing.0 = Some(Pending {
        scene: draft.scene_id.clone(),
        revision: session.revision,
        failure_revision: editing.failure_revision(),
        before,
        task,
        cleaning_materials,
        paths,
        sources,
        receipt,
    });
    session.source_glb_busy = true;
    editor.status = "正在准备源 GLB 修改".into();
}

fn source_write_blocker(writes: Option<&FileWriteReservations>, paths: &[Option<PathBuf>; 2]) -> Option<&'static str> {
    let writes = writes?;
    paths.iter().flatten().find_map(|path| writes.write_blocker(path))
}
