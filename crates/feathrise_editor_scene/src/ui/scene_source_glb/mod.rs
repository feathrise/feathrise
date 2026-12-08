//! 从已呈现场景树冻结源 GLB 和节点，再由单飞后台任务生成完整源文件草稿。

use crate::{
    SceneEditorSystemSet,
    authoring::{
        EditorAuthoringSession, EditorCommand, EditorSceneDraft,
        source_glbs::{
            self, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, SourceNodeAddress,
            SourceMeshProperties, SourcePrimitivePositionEdit, SourcePrimitiveTopologyEdit,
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
use std::sync::Arc;
mod pose;
mod properties;
mod spaces; // 源 GLB、所在场景和世界坐标的矩阵换算与引用核对。
mod actions;
mod instance_batch;
mod instance_scan;
mod projection;
pub(crate) use projection::SceneProjection;
pub(crate) use pose::Inspector as SourceNodeInspector;
pub(super) use pose::{AdoptNodeSnapshot, panel, selected_record};
#[cfg(feature = "validation")]
pub(crate) use pose::source_position_field_for_validation;
#[cfg(feature = "validation")]
pub(crate) use actions::source_name_input_for_validation;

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
    MeshPositions {
        target: SceneObjectTarget,
        expected_hash: String,
        expected_mesh: usize,
        edits: Arc<[SourcePrimitivePositionEdit]>,
        receipt: u64,
    },
    MeshTopology {
        target: SceneObjectTarget,
        expected_hash: String,
        expected_mesh: usize,
        edits: Arc<[SourcePrimitiveTopologyEdit]>,
        receipt: u64,
    },
    ReplaceBytes {
        target: SceneObjectTarget,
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
            Self::MeshPositions { target, receipt, .. } | Self::MeshTopology { target, receipt, .. } =>
                Some(ReceiptGuard { id: *receipt, target: target.clone(), same_node: true }),
            Self::ReplaceBytes { target, receipt, .. } =>
                Some(ReceiptGuard { id: *receipt, target: target.clone(), same_node: false }),
            _ => None,
        }
    }
}

type Prepared = Result<Option<(SourceGlbEdits, usize)>, String>;

struct ReceiptGuard {
    id: u64,
    target: SceneObjectTarget,
    same_node: bool,
}

struct Pending {
    scene: SceneId,
    revision: u64,
    before: SourceGlbEdits,
    task: Task<Prepared>,
    receipt: Option<ReceiptGuard>,
}

#[derive(Resource, Default)]
struct Editing(Option<Pending>);

pub(crate) fn install(app: &mut App) {
    app.init_resource::<Editing>()
        .add_message::<SourceGlbRequest>()
        .add_message::<SourceGlbReceipt>()
        .add_systems(Update, advance.in_set(SceneEditorSystemSet::Tasks));
    pose::install(app);
    actions::install(app);
    projection::install(app);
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

    #[test]
    fn direct_main_mesh_receipt_requires_the_same_placement_selection() {
        let target = SceneObjectTarget {
            scene_id: SceneId::parse("TEST").unwrap(), revision: 1,
            key: SceneObjectKey::Placement { index: 0, id: "主网格".into(), mesh: None },
            name: "主网格".into(), hidden: false, locked: false, copyable: false,
        };
        let guard = SourceGlbRequest::MeshPositions { target, expected_hash: "v1".into(),
            expected_mesh: 0, edits: Arc::from([]), receipt: SourceGlbReceipt::next_id() }.receipt().unwrap();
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
        let mesh_guard = SourceGlbRequest::MeshPositions { target: target.clone(), expected_hash: "v1".into(),
            expected_mesh: 0, edits: Arc::from([]), receipt: mesh_id }.receipt().unwrap();
        let topology_guard = SourceGlbRequest::MeshTopology { target: target.clone(), expected_hash: "v1".into(),
            expected_mesh: 0, edits: Arc::from([]), receipt: SourceGlbReceipt::next_id() }.receipt().unwrap();
        let weight_guard = SourceGlbRequest::ReplaceBytes { target, expected_hash: "v1".into(),
            bytes: Arc::new(Vec::new()), receipt: weight_id }.receipt().unwrap();
        let mut browser = EditorGltfBrowserState::default();
        browser.selected_placement_id = Some("模型".into());
        browser.selection = Some(mesh.clone());
        assert!(remains_selected(&mesh_guard, Some(&browser)));
        assert!(remains_selected(&topology_guard, Some(&browser)));
        assert!(remains_selected(&weight_guard, Some(&browser)));
        browser.selection.as_mut().unwrap().node_index = Some(2);
        assert!(!remains_selected(&mesh_guard, Some(&browser)));
        assert!(!remains_selected(&topology_guard, Some(&browser)));
        assert!(remains_selected(&weight_guard, Some(&browser)));
        browser.selected_placement_id = Some("其他模型".into());
        assert!(!remains_selected(&weight_guard, Some(&browser)));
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
) {
    let mut request = None;
    for next in requests.read().cloned() {
        if let Some(guard) = request.replace(next).as_ref().and_then(SourceGlbRequest::receipt) {
            receipts.write(SourceGlbReceipt { id: guard.id, result: Err("已有更新的源 GLB 请求".into()) });
        }
    }
    if let Some(pending) = editing.0.as_mut() {
        if let Some(guard) = request.as_ref().and_then(SourceGlbRequest::receipt) {
            receipts.write(SourceGlbReceipt { id: guard.id, result: Err("源 GLB 正在处理其他操作".into()) });
        }
        let Some(result) = check_ready(&mut pending.task) else {
            return;
        };
        let pending = editing.0.take().expect("已就绪的任务仍由该槽持有");
        session.source_glb_busy = false;
        let current = editor.open
            && !session.saving
            && session.revision == pending.revision
            && pending.receipt.as_ref().is_none_or(|guard| {
                guard.target.current(&editor, &session)
                    && remains_selected(guard, browser.as_deref())
            })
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
            editor.status = "场景或源 GLB 草稿已变化，已取消这次源编辑".into();
        } else {
            match result {
                Ok(Some((after, bytes))) => {
                    session.draft.as_mut().unwrap().source_glb_edits = after.clone();
                    let command = EditorCommand::SourceGlbsChanged {
                        before: pending.before,
                        after,
                        bytes,
                    };
                    let mut retired = Vec::new();
                    session.push_bounded_history_retiring(command, &mut retired);
                    retirement.push(retired);
                    session.mark_changed(&mut editor);
                    editor.status = "源 GLB 已修改，保存场景后更新所有引用实例".into();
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
                    editor.status = error;
                }
            }
        }
        return;
    }
    let receipt = request.as_ref().and_then(SourceGlbRequest::receipt);
    if let Some(guard) = receipt.as_ref()
        && !remains_selected(guard, browser.as_deref())
    {
        receipts.write(SourceGlbReceipt { id: guard.id, result: Err("请重新选择需要编辑的源 GLB 节点".into()) });
        return;
    }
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
        (Some(SourceGlbRequest::MeshPositions { target: object, expected_hash, expected_mesh, edits, .. }), _) =>
            target(&object, &editor, &session, false).map(|target| {
                (target, SourceGlbOperation::MeshPositions { expected_hash, expected_mesh, edits })
            }),
        (Some(SourceGlbRequest::MeshTopology { target: object, expected_hash, expected_mesh, edits, .. }), _) =>
            target(&object, &editor, &session, false).map(|target| {
                (target, SourceGlbOperation::MeshTopology { expected_hash, expected_mesh, edits })
            }),
        (Some(SourceGlbRequest::ReplaceBytes { target: object, expected_hash, bytes, .. }), _) =>
            target(&object, &editor, &session, false).map(|target| {
                (target, SourceGlbOperation::ReplaceBytes { expected_hash, bytes })
            }),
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
                receipts.write(SourceGlbReceipt { id: guard.id, result: Err(error.clone()) });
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
    let root = feathrise_editor_core::workspace_asset_root();
    let task = IoTaskPool::get()
        .spawn(async move { source_glbs::edit_async(&root, &original, source, operation).await });
    editing.0 = Some(Pending {
        scene: draft.scene_id.clone(),
        revision: session.revision,
        before,
        task,
        receipt,
    });
    session.source_glb_busy = true;
    editor.status = "正在准备源 GLB 修改".into();
}
