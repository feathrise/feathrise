//! 独占实窗复用场景的网格输入、文件根菜单及 Blender 真实回执验证作者交接。

use super::{
    ASSET_PATH, GROUP, MODEL, branch_collapsed, click_control, folder_row, key, move_cursor,
    native_mesh, pointer_context, request_screenshot, right_click_tree, row_arrow, row_name, scene_row, tree_pointer_at, ui_visible,
};
use crate::{
    authoring::{EditorAuthoringSession, blender_mesh::BlenderMeshSession, mesh_edit::MeshEditState},
    components::{SceneEditorActionButton, SceneSwitchDialog},
    resources::SceneEditorState,
    types::EditorAction,
    ui::{
        file_manager::FileWriteReservations,
        gltf_browser::EditorGltfBrowserState,
        scene_context_menu::{SceneMenuAction, SceneObjectKey, visible_action_for_validation},
    },
};
use bevy::{input::keyboard::Key, prelude::*, window::PrimaryWindow};
use feathrise_scene_content::authoring_io::bytes_hash;
use serde_json::{Value, json};
use std::{fs, io::{self, Write}, path::{Path, PathBuf}};

const SAME_SOURCE: &str = "scene-tree-group-0";
const PEER: &str = "scene-tree-blender-peer";
const BLOCKED: &str = feathrise_editor_file_access::BLENDER_FILE_BLOCKER;
const DIALOG_IMAGE: &str = "blender-handoff-dialog.png";
const LOCK_IMAGE: &str = "blender-handoff-source-locked.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Visit { Cancel, Discard, Save }

impl Visit {
    fn phase(self) -> &'static str {
        match self {
            Self::Cancel | Self::Discard => "blender-discard",
            Self::Save => "blender-save",
        }
    }

    fn button(self) -> (EditorAction, &'static str) {
        match self {
            Self::Cancel => (EditorAction::CancelSceneSwitch, "取消"),
            Self::Discard => (EditorAction::DiscardAndSwitchScene, "放弃修改后打开"),
            Self::Save => (EditorAction::SaveAndSwitchScene, "保存后打开"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Entry { Draft(Visit), Locked, Peer, Unlocked }

impl Entry {
    fn placement(self) -> &'static str {
        match self {
            Self::Draft(_) => MODEL,
            Self::Locked | Self::Unlocked => SAME_SOURCE,
            Self::Peer => PEER,
        }
    }

    fn select(self) -> Step { Step::Reveal(self, 0) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    Reveal(Entry, u8),
    Focus(Entry, u8, u8),
    Expand(Entry, u8),
    Select(Entry, u8),
    Selected(Entry),
    EnterModel(Entry),
    Edit(Visit, native_mesh::Step),
    OpenMenu(Visit, u8),
    ChooseBlender(Visit, u8),
    DialogCapture,
    Ask(Visit, u8),
    Cancelled,
    Imported(Visit),
    VerifyTab(Entry),
    LockedCapture,
    Leave(Entry),
    Exported,
    Closed(Visit),
}

type Positions = Vec<[f32; 3]>;

struct Draft {
    before: Positions,
    after: Positions,
    digest: String,
    history: (u64, usize, usize),
}

#[derive(Resource)]
struct Run {
    assets: PathBuf,
    output: PathBuf,
    progress: fs::File,
    original: String,
    save_sequence: u64,
    checked_start: Option<Visit>,
    draft: Option<Draft>,
    cancelled: Value,
    discarded: Value,
    previewed: Value,
    exported: Value,
}

pub(super) fn begin(world: &mut World) -> Result<Step, String> {
    let paths = feathrise_editor_core::editor_project_paths().ok_or("找不到 Blender 验收夹具")?;
    let assets = paths.asset_root().to_owned();
    let output = PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("缺少 Blender 验收目录")?);
    let original = file_digest(&assets.join(ASSET_PATH))?;
    let save_sequence = world.resource::<EditorAuthoringSession>().successful_save_sequence;
    let progress = fs::File::create_new(output.join("blender-editor-progress.log")).map_err(|error| error.to_string())?;
    world.insert_resource(Run { assets, output, progress, original, save_sequence, checked_start: None, draft: None,
        cancelled: Value::Null, discarded: Value::Null, previewed: Value::Null, exported: Value::Null });
    Ok(Entry::Draft(Visit::Cancel).select())
}

pub(super) fn advance(world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
    // Blender 实窗可在前台。和原文件管理专项一样，给独占编辑器注入窗口焦点与键鼠事件。
    crate::ui::file_manager_validation::fixture_focus(world);
    world.resource_scope(|world, mut run: Mut<Run>| {
        let before = *step;
        let proof = advance_inner(world, step, &mut run)?;
        // 只在业务阶段切换时记录，能在独占实窗仍运行时定位当前等待的输入或回执。
        if std::mem::discriminant(&before) != std::mem::discriminant(step) || proof.is_some() {
            let browser = world.resource::<EditorGltfBrowserState>();
            let selection = browser.selection.as_ref().map(|mesh| &mesh.placement_id);
            writeln!(run.progress, "{before:?} -> {step:?}；选中 {selection:?}；{}；{}", browser.status, world.resource::<SceneEditorState>().status)
                .map_err(|error| error.to_string())?;
        }
        Ok(proof)
    })
}

fn advance_inner(world: &mut World, step: &mut Step, run: &mut Run) -> Result<Option<Value>, String> {
    *step = match *step {
        Step::Reveal(entry, frame) => {
            if matches!(entry, Entry::Locked | Entry::Unlocked)
                && (frame != 0 || branch_collapsed(world, GROUP).unwrap_or(false))
            {
                let Some(row) = folder_row(world, GROUP) else { return Ok(None); };
                let arrow = row_arrow(world, row)?;
                click_control(world, arrow, frame)?.map_or(Step::Expand(entry, 0), |frame| Step::Reveal(entry, frame))
            } else if matches!(entry, Entry::Draft(_)) {
                Step::Focus(entry, 0, 0)
            } else {
                Step::Expand(entry, 0)
            }
        }
        Step::Focus(entry, press, frame) => {
            let Some(row) = scene_row(world, entry.placement(), false) else { return Ok(None); };
            let Some(name) = row_name(world, row) else { return Ok(None); };
            // 真实双击把目标模型聚焦到画布，继续使用原单图元拾取与移动。
            match click_control(world, name, frame)? {
                Some(frame) => Step::Focus(entry, press, frame),
                None if press == 0 => Step::Focus(entry, 1, 0),
                None => Step::Expand(entry, 0),
            }
        }
        Step::Expand(entry, frame) => {
            let placement = entry.placement();
            let Some(row) = scene_row(world, placement, false) else { return Ok(None); };
            if frame == 0 && !branch_collapsed(world, placement)? {
                Step::Select(entry, 0)
            } else {
                let arrow = row_arrow(world, row)?;
                click_control(world, arrow, frame)?.map_or(Step::Select(entry, 0), |frame| Step::Expand(entry, frame))
            }
        }
        Step::Select(entry, frame) => {
            let revision = world.resource::<EditorAuthoringSession>().placement_structure_revision;
            let browser = world.resource::<EditorGltfBrowserState>();
            // 放开鼠标前完成原手势，下一次按下则只接受本次已发布签名、实际可见并命中的树行。
            if frame <= 1 && !browser.placement_index_ready(revision) { return Ok(None); }
            let Some(row) = scene_row(world, entry.placement(), true) else { return Ok(None); };
            let Some(name) = row_name(world, row) else { return Ok(None); };
            if frame == 1 {
                let (window, position) = pointer_context(world, name)?;
                if !tree_pointer_at(world, window, Some(row), position) {
                    move_cursor(world, window, position);
                    return Ok(None);
                }
            }
            click_control(world, name, frame)?.map_or(Step::Selected(entry), |frame| Step::Select(entry, frame))
        }
        Step::Selected(entry) => {
            let browser = world.resource::<EditorGltfBrowserState>();
            if !browser.selection.as_ref().is_some_and(|mesh| mesh.valid && mesh.placement_id == entry.placement()) {
                // 若条目在按下、释放之间换代，正式行会废弃这次点击。重新寻找当前实体再点击。
                Step::Select(entry, 0)
            } else if let Entry::Draft(visit) = entry {
                Step::Edit(visit, native_mesh::begin_blender_draft(world))
            } else {
                Step::EnterModel(entry)
            }
        }
        Step::EnterModel(entry) => {
            if !tab(world)? { return Ok(None); }
            Step::VerifyTab(entry)
        }
        Step::Edit(visit, mut edit) => {
            match native_mesh::advance(world, &mut edit)? {
                None => Step::Edit(visit, edit),
                Some(edit) => {
                    let before = positions(&edit, "before")?;
                    let after = positions(&edit, "after")?;
                    let digest = draft_digest(world)?.ok_or("原生建模没有产生未保存源草稿")?;
                    if before == after || digest == run.original || file_digest(&run.assets.join(ASSET_PATH))? != run.original {
                        return Err("退出建模时必须保留真实草稿，且磁盘仍为原 GLB".into());
                    }
                    run.draft = Some(Draft { before, after, digest, history: history(world) });
                    Step::OpenMenu(visit, 0)
                }
            }
        }
        Step::OpenMenu(visit, frame) => {
            let Some(row) = scene_row(world, MODEL, false) else { return Ok(None); };
            let Some(name) = row_name(world, row) else { return Ok(None); };
            right_click_tree(world, Some(row), name, frame)?
                .map_or(Step::ChooseBlender(visit, 0), |frame| Step::OpenMenu(visit, frame))
        }
        Step::ChooseBlender(visit, 3) => Step::Ask(visit, 0),
        Step::ChooseBlender(visit, frame) => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::EditInBlender) else { return Ok(None); };
            match click_control(world, button, frame)? {
                Some(frame) => Step::ChooseBlender(visit, frame),
                None => Step::Ask(visit, 0),
            }
        }
        // 按钮收到释放后可以立即隐藏；下一帧继续等待真实业务结果。
        Step::Ask(Visit::Cancel, 3) => Step::Cancelled,
        Step::Ask(visit, 3) => Step::Imported(visit),
        Step::Ask(visit, frame) => {
            let Some(button) = dialog_button(world, visit) else { return Ok(None); };
            if run.output.join(format!("{}.started", visit.phase())).exists() {
                return Err("尚未确认未保存草稿，Blender 已经启动".into());
            }
            if visit == Visit::Cancel && frame == 0 {
                for action in [Visit::Discard, Visit::Save] {
                    if dialog_button(world, action).is_none() { return Ok(None); }
                }
                let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world)
                    .map_err(|_| "未保存确认缺少本轮窗口")?;
                let position = world.get::<UiGlobalTransform>(button).ok_or("取消按钮尚未布局")?.translation.as_dvec2();
                move_cursor(world, window, position);
                request_screenshot(world, DIALOG_IMAGE)?;
                Step::DialogCapture
            } else {
                click_control(world, button, frame)?.map_or(
                    if visit == Visit::Cancel { Step::Cancelled } else { Step::Imported(visit) },
                    |frame| Step::Ask(visit, frame),
                )
            }
        }
        Step::DialogCapture => {
            if !native_mesh::screenshot_done(world)? { return Ok(None); }
            Step::Ask(Visit::Cancel, 1)
        }
        Step::Cancelled => {
            if dialog_button(world, Visit::Cancel).is_some() { return Ok(None); }
            let draft = run.draft.as_ref().ok_or("取消检查缺少原草稿")?;
            if draft_digest(world)?.as_deref() != Some(&draft.digest) || history(world) != draft.history
                || file_digest(&run.assets.join(ASSET_PATH))? != run.original || active(world)
                || run.output.join("blender-discard.started").exists()
                || save_sequence(world) != run.save_sequence
            {
                return Err("取消 Blender 打开后，草稿、历史、磁盘或进程与原状态不符".into());
            }
            if native_mesh::instance_positions(world, MODEL).as_ref() != Some(&draft.after) { return Ok(None); }
            run.cancelled = json!({"draft_sha256":draft.digest,"disk_sha256":run.original,"history":draft.history});
            Step::OpenMenu(Visit::Discard, 0)
        }
        Step::Imported(visit) => {
            let draft = run.draft.as_ref().ok_or("Blender 导入检查缺少原草稿")?;
            let (digest, expected) = match visit {
                Visit::Save => (&draft.digest, &draft.after),
                _ => (&run.original, &draft.before),
            };
            if run.checked_start != Some(visit) && run.output.join(format!("{}.started", visit.phase())).exists() {
                // 保存先落盘；放弃则保留原草稿，直到 Blender 确认已成功导入磁盘版本。
                let expected_draft = (visit == Visit::Discard).then_some(draft.digest.as_str());
                if draft_digest(world)?.as_deref() != expected_draft || world.resource::<EditorAuthoringSession>().saving
                    || file_digest(&run.assets.join(ASSET_PATH))? != *digest
                {
                    return Err("Blender 导入前的草稿和磁盘版本不符合所选处理方式".into());
                }
                run.checked_start = Some(visit);
                signal(&run.output, visit, "launch")?;
            }
            let Some(import) = read_evidence(&run.output, visit, "imported")? else {
                // 正式桥接脚本若在运行验收脚本前失败，直接返回编辑器的实际错误。
                if run.checked_start == Some(visit) && !active(world) {
                    return Err(format!("Blender 在生成导入回执前结束：{}", world.resource::<SceneEditorState>().status));
                }
                return Ok(None);
            };
            let actual = positions(&import, "positions")?;
            if import["receipt"] != json!(["0", "ready"]) || import["source_sha256"] != *digest || !same_positions(&actual, expected)
                || file_digest(&run.assets.join(ASSET_PATH))? != *digest || run.checked_start != Some(visit) || !active(world)
            {
                return Err(format!("Blender 没有导入经过所选处理的 GLB：{import}"));
            }
            if draft_digest(world)?.is_some() || native_mesh::instance_positions(world, MODEL).as_ref() != Some(expected) {
                return Ok(None); // 等正式系统领取导入回执、清理已放弃草稿并更新同源画面。
            }
            if visit == Visit::Save {
                signal(&run.output, visit, "export")?;
                Step::Exported
            } else {
                run.discarded = import;
                Entry::Locked.select()
            }
        }
        Step::VerifyTab(Entry::Locked) => {
            if world.resource::<MeshEditState>().active() || !active(world) {
                return Err("Blender 活跃时同源引用不应进入建模".into());
            }
            if world.resource::<SceneEditorState>().status != BLOCKED { return Ok(None); }
            request_screenshot(world, LOCK_IMAGE)?;
            Step::LockedCapture
        }
        Step::LockedCapture => {
            if !native_mesh::screenshot_done(world)? { return Ok(None); }
            Entry::Peer.select()
        }
        Step::VerifyTab(entry) => {
            let mesh = world.resource::<MeshEditState>();
            if !mesh.input_ready() || !mesh.native_scene_base().is_some_and(|base|
                matches!(&base.object.key, SceneObjectKey::Placement { id, .. } if id == entry.placement()))
            {
                return Ok(None);
            }
            if active(world) != (entry == Entry::Peer) {
                return Err("模型建模权限验证期间 Blender 会话状态不符".into());
            }
            if !tab(world)? { return Ok(None); }
            Step::Leave(entry)
        }
        Step::Leave(entry) => {
            if world.resource::<MeshEditState>().active() { return Ok(None); }
            if entry == Entry::Peer {
                signal(&run.output, Visit::Discard, "finish")?;
                Step::Closed(Visit::Discard)
            } else {
                let title = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world)
                    .map_err(|_| "Blender 交接缺少本轮窗口")?.title.clone();
                return Ok(Some(json!({"startup":{"blender_handoff":{
                    "cancel":run.cancelled,"discard":run.discarded,
                    "locked_placement":SAME_SOURCE,"lock_feedback":BLOCKED,"editable_peer":PEER,
                    "unlocked_placement":entry.placement(),"preview":run.previewed,"export":run.exported,
                    "saved_source_positions":run.draft.as_ref().ok_or("缺少已保存的 Feathrise 源几何")?.after,
                    "window_title":title,"editor_pid":std::process::id(),
                }}})));
            }
        }
        Step::Exported => {
            let Some(evidence) = read_evidence(&run.output, Visit::Save, "exported")? else { return Ok(None); };
            if !active(world) { return Err("首次 Blender 出件预览前会话已结束".into()); }
            let Some(preview) = confirm_export(world, &run.assets, evidence)? else { return Ok(None); };
            run.previewed = preview;
            signal(&run.output, Visit::Save, "finish")?;
            Step::Closed(Visit::Save)
        }
        Step::Closed(visit) => {
            if active(world) {
                if !world.resource::<FileWriteReservations>().blocks_blender(&run.assets.join(ASSET_PATH)) {
                    return Err("Blender 会话收取最终出件时提前释放了源文件的写入权".into());
                }
                return Ok(None);
            }
            let result = read_evidence(&run.output, visit, "finished")?.ok_or("真实 Blender 已退出但没有完成回执")?;
            let session = result["session"].as_str().ok_or("完成回执缺少 Blender 会话目录")?;
            if Path::new(session).exists() { return Err("本轮 Blender 会话结束后未回收".into()); }
            if visit == Visit::Save {
                let Some(export) = confirm_export(world, &run.assets, result)? else { return Ok(None); };
                run.exported = export;
                Entry::Unlocked.select()
            } else {
                Entry::Draft(Visit::Save).select()
            }
        }
    };
    Ok(None)
}

fn dialog_button(world: &mut World, visit: Visit) -> Option<Entity> {
    use feathrise_editor_ui::localization::EditorLocale;

    let (action, label) = visit.button();
    let label = world.get_resource::<EditorLocale>().copied().unwrap_or_default().editor_label(label);
    let root = world.query_filtered::<(Entity, &Node), With<SceneSwitchDialog>>().iter(world)
        .find_map(|(entity, node)| (node.display == Display::Flex).then_some(entity))?;
    let mut children_query = world.query::<&Children>();
    let children = children_query.query(world);
    children.iter_descendants(root).find(|&entity|
        world.get::<SceneEditorActionButton>(entity).is_some_and(|button| button.0 == action)
            && world.get::<bevy::ui::InteractionDisabled>(entity).is_none() && ui_visible(world, entity)
            && children.iter_descendants(entity).any(|child|
                world.get::<Text>(child).is_some_and(|text| text.0 == label)))
}

fn tab(world: &mut World) -> Result<bool, String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world)
        .map_err(|_| "Blender 交接缺少窗口")?;
    // Tab 只要求光标已在公共画布，和原生建模入口相同；移点才需要精确的像素坐标。
    let Some((cursor, relative)) = native_mesh::canvas(world) else { return Ok(false); };
    if !relative.cursor_over() {
        move_cursor(world, window, cursor);
        return Ok(false);
    }
    key(world, KeyCode::Tab, Key::Tab, None)?;
    Ok(true)
}

pub(super) fn active(world: &World) -> bool {
    world.resource::<BlenderMeshSession>().has_open_session()
}

fn history(world: &World) -> (u64, usize, usize) {
    let session = world.resource::<EditorAuthoringSession>();
    (session.revision, session.undo.len(), session.redo.len())
}

fn save_sequence(world: &World) -> u64 {
    world.resource::<EditorAuthoringSession>().successful_save_sequence
}

fn draft_digest(world: &World) -> Result<Option<String>, String> {
    world.resource::<EditorAuthoringSession>().draft.as_ref()
        .and_then(|draft| draft.source_glb_edits.version(ASSET_PATH))
        .map(|version| version.encoded_bytes().map(|bytes| bytes_hash(&bytes))).transpose()
}

fn file_digest(path: &Path) -> Result<String, String> {
    fs::read(path).map(|bytes| bytes_hash(&bytes)).map_err(|error| format!("{}：{error}", path.display()))
}

pub(super) fn positions(value: &Value, key: &str) -> Result<Positions, String> {
    serde_json::from_value(value[key].clone()).map_err(|error| error.to_string())
}

pub(super) fn same_positions(a: &[[f32; 3]], b: &[[f32; 3]]) -> bool {
    // glTF 重导会拆分或重排属性相同的顶点，实际空间点集仍须一致。
    let equal = |a: &[[f32; 3]], b: &[[f32; 3]]| a.iter().all(|p|
        b.iter().any(|q| p.iter().zip(q).all(|(p, q)| (p - q).abs() < 0.00005)));
    !a.is_empty() && !b.is_empty() && equal(a, b) && equal(b, a)
}

fn adopted_model(world: &mut World) -> Option<(String, Positions)> {
    let path = world.resource::<EditorAuthoringSession>().draft.as_ref()?.placements.placements
        .iter().find(|record| record.id == MODEL && record.asset_path != ASSET_PATH)?.asset_path.clone();
    let positions = native_mesh::instance_positions_at(world, MODEL, &path)?;
    Some((path, positions))
}

pub(super) fn confirm_export(world: &mut World, assets: &Path, mut evidence: Value) -> Result<Option<Value>, String> {
    let Some((path, actual)) = adopted_model(world) else { return Ok(None); };
    let expected = positions(&evidence, "positions")?;
    let digest = evidence["glb_sha256"].as_str().ok_or("缺少 Blender 导出摘要")?;
    if !same_positions(&actual, &expected) || !path.ends_with(&format!("blender-{digest}.glb"))
        || file_digest(&assets.join(&path))? != digest
    {
        return Err(format!("已采用的场景摆放与真实 Blender 导出不符：{path}"));
    }
    evidence["asset_path"] = json!(path);
    evidence["rendered_positions"] = json!(actual);
    Ok(Some(evidence))
}

pub(super) fn reopened(world: &mut World) -> Option<Value> {
    let (path, positions) = adopted_model(world)?;
    let source_positions = native_mesh::instance_positions(world, SAME_SOURCE)?;
    Some(json!({"asset_path":path,"positions":positions,"source_positions":source_positions}))
}

pub(super) fn read_evidence(output: &Path, visit: Visit, name: &str) -> Result<Option<Value>, String> {
    if let Ok(error) = fs::read_to_string(output.join(format!("{}.failed.json", visit.phase()))) {
        return Err(format!("本轮 Blender 驱动失败：{error}"));
    }
    let path = output.join(format!("{}.{name}.json", visit.phase()));
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|error| error.to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn signal(output: &Path, visit: Visit, name: &str) -> Result<(), String> {
    // 验收文件仅指挥本轮 Blender 执行下一步，实际 GLB 和保存回执由发布的导出脚本写入。
    fs::File::create_new(output.join(format!("{}.{name}", visit.phase()))).map(|_| ()).map_err(|error| error.to_string())
}
