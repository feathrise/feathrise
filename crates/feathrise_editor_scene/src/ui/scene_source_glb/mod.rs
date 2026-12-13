//! 从已呈现场景树冻结源 GLB 和节点，再由单飞后台任务生成完整源文件草稿。

use crate::{
    SceneEditorSystemSet,
    authoring::{
        EditorAuthoringSession, EditorCommand, EditorSceneDraft,
        source_glbs::{
            self, PreparedSceneMeshEdit, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, SourceNodeAddress,
            SourceMeshProperties,
        },
    },
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::scene_context_menu::{
        SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectTarget,
    },
};
use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
};
use feathrise_scene_content::SceneId;
use std::{path::{Path, PathBuf}, sync::Arc};
use crate::ui::file_manager::FileWriteReservations;
mod pose;
mod file_node; // 文件标签只适配作者文档和当前动画帧，字段和操作仍由同一源节点检查器持有。
mod properties;
mod spaces; // 源 GLB、所在场景和世界坐标的矩阵换算与引用核对。
mod actions;
mod instance_batch;
mod instance_scan;
#[cfg(all(test, feathrise_model_rest_probe))]
mod model_rest_source;
#[cfg(all(test, feathrise_model_rest_probe))]
mod model_rest_write;
mod projection;
pub(crate) mod source_ownership;
pub(crate) use projection::SceneProjection;
pub(crate) use instance_scan::{HierarchyWatch, ModelHierarchyTicket, WeightHierarchyTicket};
pub(crate) use instance_scan::{HAS_WORLD_INSTANCE_MAPPING, authored_scene_node, mapped_instance_entity};
pub(crate) use projection::{begin_model_hierarchy_watch, end_model_hierarchy_watch,
    begin_weight_hierarchy_watch, end_weight_hierarchy_watch};
#[cfg(test)]
pub(crate) use projection::install_hierarchy_watch_for_tests;
pub(crate) use pose::Inspector as SourceNodeInspector;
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
    ReplaceWeights {
        target: SceneObjectTarget,
        /// 已确认笔画对应的原始实例和节点；完成事务不再依赖当前树选择。
        source: SourceGlbTarget,
        expected_hash: String,
        bytes: Arc<Vec<u8>>,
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
    /// 多种工作台共享事务回执，进程内使用同一序号避免误认其他工具的结果。
    pub(crate) fn next_id() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
}

impl SourceGlbRequest {
    fn receipt(&self) -> Option<ReceiptGuard> {
        match self {
            Self::MeshPrepared { target, receipt, edit } =>
                Some(ReceiptGuard { id: *receipt, target: target.clone(), same_node: true,
                    confirmed_source: Some(edit.source.clone()) }),
            Self::ReplaceWeights { target, source, receipt, .. } =>
                Some(ReceiptGuard { id: *receipt, target: target.clone(), same_node: false,
                    confirmed_source: Some(source.clone()) }),
            _ => None,
        }
    }
}

type Prepared = Result<Option<(SourceGlbEdits, usize)>, String>;

struct ReceiptGuard {
    id: u64,
    target: SceneObjectTarget,
    same_node: bool,
    confirmed_source: Option<SourceGlbTarget>,
}

struct Pending {
    scene: SceneId,
    revision: u64,
    before: SourceGlbEdits,
    task: Task<Prepared>,
    paths: [Option<PathBuf>; 2],
    coupled: Option<[String; 2]>,
    receipt: Option<ReceiptGuard>,
    weight_origin: Option<(String, usize, usize)>,
}

#[derive(Resource, Default)]
struct Editing(Option<Pending>, Option<String>);

pub(crate) fn preparing_file_write(world: &World, path: &Path) -> bool {
    use feathrise_editor_project_browser_model::file_operations::path_key;
    world.get_resource::<Editing>().and_then(|editing| editing.0.as_ref()).is_some_and(|edit|
        edit.paths.iter().flatten().any(|target| path_key(target) == path_key(path)))
}

pub(crate) fn confirmed_failure(world: &World) -> Option<&str> {
    world.get_resource::<Editing>()?.1.as_deref()
}

pub(crate) fn take_confirmed_failure(world: &mut World) -> Option<String> {
    world.get_resource_mut::<Editing>()?.1.take()
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<Editing>()
        .add_message::<SourceGlbRequest>()
        .add_message::<SourceGlbReceipt>()
        .add_systems(Update, advance.in_set(SceneEditorSystemSet::Tasks));
    source_ownership::install(app);
    pose::install(app);
    actions::install(app);
    projection::install(app);
}

/// 回归直接安装生产源事务系统；不为测试复制另一条提交或回执流程。
#[cfg(all(test, feature = "validation"))]
pub(crate) fn install_test_transactions(app: &mut App) {
    app.init_resource::<Editing>().add_message::<SourceGlbRequest>().add_message::<SourceGlbReceipt>()
        .add_systems(Update, advance);
}

fn remains_selected(guard: &ReceiptGuard, browser: Option<&crate::ui::gltf_browser::EditorGltfBrowserState>) -> bool {
    let (Some(browser), SceneObjectKey::Placement { id, mesh, .. }) = (browser, &guard.target.key) else {
        return false;
    };
    // 修权允许同一实例内换选骨骼；点边面拖动还必须保持原网格节点。
    browser.selected_placement_id.as_ref() == Some(id)
        && (!guard.same_node || match mesh {
            Some(mesh) => browser.transform_source_node() == Some(mesh),
            None => browser.transform_placement_id() == Some(id.as_str()),
        })
}

/// 已确认手势不因换选、关闭请求或目录令牌重建而丢弃；源文件由后台事务再次核对。
fn receipt_target_current(guard: &ReceiptGuard, editor: &SceneEditorState, session: &EditorAuthoringSession,
    browser: Option<&crate::ui::gltf_browser::EditorGltfBrowserState>) -> bool {
    let Some(source) = &guard.confirmed_source else {
        return guard.target.current(editor, session) && remains_selected(guard, browser);
    };
    let Some(draft) = session.draft.as_ref() else { return false; };
    editor.open && !session.saving && editor.selected_scene_id.as_ref() == Some(&guard.target.scene_id)
        && draft.scene_id == guard.target.scene_id && session.revision == guard.target.revision
        && resolve_source_target(&guard.target, draft, false).is_ok_and(|current| current.same_confirmed_address(source))
}

fn preserve_confirmed_failure(editor: &mut SceneEditorState, reason: &str) {
    if editor.close_requested { editor.cancel_close_request("已取消关闭，源 GLB 修改未完成"); }
    if editor.pending_scene_transition.is_some() { editor.cancel_pending_scene_transition(); }
    editor.status = format!("源 GLB 修改未完成：{reason}；当前场景保持打开");
}

/// 已确认手势即使在入队前被拒绝，也必须取消原关闭意图并保留工程级失败。
fn reject_receipt(guard: ReceiptGuard, reason: &str, receipts: &mut MessageWriter<SourceGlbReceipt>,
    editing: &mut Editing, editor: &mut SceneEditorState) -> bool {
    receipts.write(SourceGlbReceipt { id: guard.id, result: Err(reason.into()) });
    if guard.confirmed_source.is_none() { return false; }
    editing.1 = Some(reason.into());
    preserve_confirmed_failure(editor, reason);
    true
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
    if hierarchy_changed && !record.water_surfaces.is_empty() {
        return Err("当前实例包含按节点路径引用的水域，请先解除相关网格水绑定".into());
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
    use crate::ui::gltf_browser::{EditorGltfBrowserState, EditorGltfMeshSelection};

    fn mesh_request(target: SceneObjectTarget, receipt: u64) -> SourceGlbRequest {
        let before = SourceGlbEdits::default();
        SourceGlbRequest::MeshPrepared { target, receipt, edit: PreparedSceneMeshEdit {
            after: before.clone(), before, source: SourceGlbTarget {
                path: "test.glb".into(), node: None, world: Mat4::IDENTITY,
            }, bytes: 0,
        }}
    }

    #[test]
    fn direct_main_mesh_receipt_requires_the_same_placement_selection() {
        let target = SceneObjectTarget {
            scene_id: SceneId::parse("TEST").unwrap(), revision: 1,
            key: SceneObjectKey::Placement { index: 0, id: "主网格".into(), mesh: None },
            name: "主网格".into(), hidden: false, locked: false, copyable: false,
        };
        let guard = mesh_request(target, SourceGlbReceipt::next_id()).receipt().unwrap();
        let mut browser = EditorGltfBrowserState::default();
        browser.selected_placement_id = Some("主网格".into());
        assert!(remains_selected(&guard, Some(&browser)));
        browser.selected_placement_id = Some("其他".into());
        assert!(!remains_selected(&guard, Some(&browser)));
        browser.selected_placement_id = None;
        assert!(!remains_selected(&guard, Some(&browser)));
    }

    #[test]
    fn mesh_receipt_keeps_the_selected_node_while_weights_can_select_another_joint() {
        let mesh = EditorGltfMeshSelection {
            placement_id: "模型".into(), node_path: vec!["网格".into()], mesh_name: "网格".into(),
            mesh_index: Some(0), node_index: Some(1), valid: true,
            orphaned_water_binding: false, empty_source_folder: false,
        };
        let target = SceneObjectTarget {
            scene_id: SceneId::parse("TEST").unwrap(), revision: 1,
            key: SceneObjectKey::Placement { index: 0, id: "模型".into(), mesh: Some(mesh.clone()) },
            name: "网格".into(), hidden: false, locked: false, copyable: false,
        };
        let mesh_id = SourceGlbReceipt::next_id();
        let weight_id = SourceGlbReceipt::next_id();
        assert_ne!(mesh_id, weight_id);
        let mesh_guard = mesh_request(target.clone(), mesh_id).receipt().unwrap();
        let weight_guard = SourceGlbRequest::ReplaceWeights { target,
            source: SourceGlbTarget { path: "test.glb".into(), node: None, world: Mat4::IDENTITY },
            expected_hash: "v1".into(), bytes: Arc::new(Vec::new()), receipt: weight_id }.receipt().unwrap();
        assert!(weight_guard.confirmed_source.is_some(), "已确认权重应复用源事务的完成资格");
        let mut browser = EditorGltfBrowserState::default();
        browser.selected_placement_id = Some("模型".into());
        browser.selection = Some(mesh.clone());
        assert!(remains_selected(&mesh_guard, Some(&browser)));
        assert!(remains_selected(&weight_guard, Some(&browser)));
        browser.selection.as_mut().unwrap().node_index = Some(2);
        assert!(!remains_selected(&mesh_guard, Some(&browser)));
        assert!(remains_selected(&weight_guard, Some(&browser)));
        browser.selected_placement_id = Some("其他模型".into());
        assert!(!remains_selected(&weight_guard, Some(&browser)));
    }

    #[test]
    fn rejected_confirmed_mesh_receipt_cancels_close_and_remains_blocked_after_other_job_finishes() {
        use bevy::tasks::TaskPool;
        use std::{sync::mpsc, time::Duration};

        let mut app = App::new();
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
        app.insert_resource(Editing(Some(Pending { scene, revision: 0, before: SourceGlbEdits::default(), paths: default(), coupled: None,
            task, receipt: None, weight_origin: None }), None));
        app.world_mut().resource_mut::<EditorAuthoringSession>().source_glb_busy = true;
        {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.open = true;
            editor.request_close();
            editor.pending_scene_transition = Some(SceneId::parse("NEXT").unwrap());
        }
        let receipt = SourceGlbReceipt::next_id();
        app.world_mut().write_message(mesh_request(target, receipt));
        app.update(); // 使用真实源事务系统消费请求，不能直接伪造失败回执。
        let result = app.world_mut().resource_mut::<Messages<SourceGlbReceipt>>().drain().next().unwrap();
        assert_eq!(result.id, receipt);
        assert!(result.result.unwrap_err().contains("正在处理其他操作"));
        assert!(!app.world().resource::<SceneEditorState>().close_requested);
        assert!(app.world().resource::<SceneEditorState>().pending_scene_transition.is_none());
        assert!(crate::standalone::project_close_snapshot(app.world()).blocked.is_some());

        release.send(()).unwrap();
        for _ in 0..5_000 {
            app.update();
            if !app.world().resource::<EditorAuthoringSession>().source_glb_busy { break; }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!app.world().resource::<EditorAuthoringSession>().source_glb_busy);
        assert!(!app.world().resource::<SceneEditorState>().close_requested, "旧任务结束不能自动恢复被取消的关闭");
        assert!(crate::standalone::project_close_snapshot(app.world()).blocked.is_some());
    }
}

fn advance(
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editing: ResMut<Editing>,
    menu: Option<Res<SceneContextMenuState>>,
    viewport: Option<Res<SceneEditorViewportState>>,
    browser: Option<Res<crate::ui::gltf_browser::EditorGltfBrowserState>>,
    mut requests: MessageReader<SourceGlbRequest>,
    mut receipts: MessageWriter<SourceGlbReceipt>,
    mut retirement: ResMut<crate::authoring::AuthoringRetirement>,
    writes: Option<Res<FileWriteReservations>>,
) {
    let mut request = None;
    let mut rejected_confirmed = false;
    for next in requests.read().cloned() {
        if let Some(guard) = request.replace(next).as_ref().and_then(SourceGlbRequest::receipt) {
            rejected_confirmed |= reject_receipt(guard, "已有更新的源 GLB 请求", &mut receipts, &mut editing, &mut editor);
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
        let confirmed = pending.receipt.as_ref().is_some_and(|guard| guard.confirmed_source.is_some());
        session.source_glb_busy = false;
        // 文件任务或外部编辑可能在候选准备期间取得路径，不能让旧候选进入作者历史。
        if let Some(reason) = source_write_blocker(writes.as_deref(), &pending.paths) {
            if let Some(guard) = pending.receipt {
                reject_receipt(guard, reason, &mut receipts, &mut editing, &mut editor);
            } else { editor.status = reason.into(); }
            retirement.push(result);
            return;
        }
        let current = editor.open
            && !session.saving
            && session.revision == pending.revision
            && pending.receipt.as_ref().is_none_or(|guard|
                receipt_target_current(guard, &editor, &session, browser.as_deref()))
            && session.draft.as_ref().is_some_and(|draft| {
                draft.scene_id == pending.scene
                    && draft
                        .source_glb_edits
                        .verify_current(&pending.before)
                        .is_ok()
            });
        if !current {
            if let Some(guard) = pending.receipt {
                receipts.write(SourceGlbReceipt { id: guard.id, result: Err("场景、选择或源 GLB 草稿已变化".into()) });
            }
            retirement.push(result);
            if confirmed {
                let reason = "场景、源节点或草稿已变化";
                editing.1 = Some(reason.into());
                preserve_confirmed_failure(&mut editor, reason);
            }
            else { editor.status = "场景或源 GLB 草稿已变化，已取消这次源编辑".into(); }
        } else {
            match result {
                Ok(Some((after, bytes))) => {
                    session.draft.as_mut().unwrap().source_glb_edits = after.clone();
                    let coupled = pending.coupled.filter(|paths| paths.iter().all(|path| pending.before.differs_at(&after, path)));
                    let command = EditorCommand::SourceGlbsChanged {
                        before: pending.before,
                        after,
                        bytes,
                        coupled,
                        weight_origin: pending.weight_origin,
                    };
                    let mut retired = Vec::new();
                    session.push_bounded_history_retiring(command, &mut retired);
                    retirement.push(retired);
                    session.mark_changed(&mut editor);
                    editor.status = "源 GLB 草稿已修改，保存场景将写回源文件".into();
                    if let Some(guard) = pending.receipt {
                        receipts.write(SourceGlbReceipt { id: guard.id, result: Ok(true) });
                    }
                }
                Ok(None) => {
                    editor.status = "源 GLB 保持原状".into();
                    if let Some(guard) = pending.receipt {
                        receipts.write(SourceGlbReceipt { id: guard.id, result: Ok(false) });
                    }
                }
                Err(error) => {
                    if let Some(guard) = pending.receipt {
                        receipts.write(SourceGlbReceipt { id: guard.id, result: Err(error.clone()) });
                    }
                    if confirmed {
                        editing.1 = Some(error.clone());
                        preserve_confirmed_failure(&mut editor, &error);
                    }
                    else { editor.status = error; }
                }
            }
        }
        if let Some(reason) = editing.1.as_deref() {
            preserve_confirmed_failure(&mut editor, reason); // 在途旧事务的状态不能覆盖新手势的失败提示。
        }
        return;
    }
    let receipt = request.as_ref().and_then(SourceGlbRequest::receipt);
    if let Some(guard) = receipt.as_ref() {
        let current = if guard.confirmed_source.is_some() {
            receipt_target_current(guard, &editor, &session, browser.as_deref())
                && !guard.target.hidden && !guard.target.locked
        } else { remains_selected(guard, browser.as_deref()) };
        if !current {
            reject_receipt(receipt.expect("已核对回执"), "场景或源 GLB 目标已变化", &mut receipts, &mut editing, &mut editor);
            return;
        }
    }
    if request.is_some() && !rejected_confirmed { editing.1 = None; } // 新手势不能抹掉同帧另一笔确认失败。
    let menu_request = menu
        .as_ref()
        .and_then(|menu| menu.ready.as_ref())
        .filter(|request| {
            let source_action = match request.action {
                SceneMenuAction::NewGlbCuboid | SceneMenuAction::NewGlbPlane =>
                    matches!(request.target.key, SceneObjectKey::Placement { mesh: None, .. }),
                SceneMenuAction::RenameSourceNode | SceneMenuAction::NewSourceFolder | SceneMenuAction::DeleteSourceFolder => true,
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
        (Some(SourceGlbRequest::ReplaceWeights { target: object, expected_hash, bytes, .. }), _) =>
            session.draft.as_ref().ok_or_else(|| "场景尚未打开".to_owned())
                .and_then(|draft| resolve_source_target(&object, draft, false))
                .map(|target| (target, SourceGlbOperation::ReplaceBytes { expected_hash, bytes })),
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
                if reject_receipt(guard, &error, &mut receipts, &mut editing, &mut editor) { return; }
            }
            editor.status = error;
            return;
        }
    };
    let Some(draft) = session.draft.as_ref() else {
        return;
    };
    let before = draft.source_glb_edits.clone();
    let original = before.clone();
    // 只标记调权入口自己的完整文件事务；普通网格或节点修改不能继承顶点选区。
    let weight_origin = if matches!(&operation, SourceGlbOperation::ReplaceBytes { .. }) {
        source.node.as_ref().map(|node| (source.path.clone(), node.scene, node.index))
    } else { None };
    let root = feathrise_editor_core::workspace_asset_root();
    let paths = [Some(root.join(&source.path)), match &operation {
        SourceGlbOperation::Move(destination) => Some(root.join(&destination.path)),
        _ => None,
    }];
    let coupled = match &operation {
        SourceGlbOperation::Move(destination) if source.path != destination.path =>
            Some([source.path.clone(), destination.path.clone()]),
        _ => None,
    };
    if let Some(reason) = source_write_blocker(writes.as_deref(), &paths) {
        if let Some(guard) = receipt {
            reject_receipt(guard, reason, &mut receipts, &mut editing, &mut editor);
        } else { editor.status = reason.into(); }
        return;
    }
    let task = IoTaskPool::get()
        .spawn(async move { source_glbs::edit_async(&root, &original, source, operation).await });
    editing.0 = Some(Pending {
        scene: draft.scene_id.clone(),
        revision: session.revision,
        before,
        task,
        paths,
        coupled,
        receipt,
        weight_origin,
    });
    session.source_glb_busy = true;
    editor.status = "正在准备源 GLB 修改".into();
}

fn source_write_blocker(writes: Option<&FileWriteReservations>, paths: &[Option<PathBuf>; 2]) -> Option<&'static str> {
    let writes = writes?;
    paths.iter().flatten().find_map(|path| writes.write_blocker(path))
}
