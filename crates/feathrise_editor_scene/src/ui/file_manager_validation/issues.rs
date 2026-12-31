//! 从宿主问题入口定位两处同名摆放，补回同一缺失模型，保存当前院落的改动并复查。

use super::{Run, Stage, click, evidence, visible};
use crate::{
    authoring::{DraftSaveTask, EditorAuthoringSession, EditorCommand},
    components::SceneEditorActionButton, resources::SceneEditorState, types::EditorAction,
    ui::{asset_preview::{AssetPreviewWorkspace, gltf_tree}, gltf_browser::EditorGltfBrowserState, placement_transform::PlacementTransformField},
};
use bevy::{ecs::message::MessageCursor, prelude::*};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_documents_model::project_search::{LocateMissingAsset, MissingAssetIssue, MissingAssetReport, MissingAssetStatus};
use feathrise_editor_ui::{NumericInputCommitOutcome, NumericInputCommitSource, NumericInputCommitted, NumericInputValue, NumericValue};
use serde_json::{Value, json};
use std::{fs, io::Write, time::{Duration, Instant}};

const MISSING: &str = "损坏/原模型.glb";
const OTHER: &str = "file-manager-validation/absent.glb";
const COURTS: [(&str, &str, &str); 2] = [
    ("SCENE-reference-a", "引用场景甲", "issues-located-a.png"),
    ("SCENE-reference-b", "引用场景乙", "issues-located-b.png"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Open, Recheck, Result, Select, Inspect, Next, Layouts, Locate(usize), Request(usize), Located(usize), Repaired,
    Enter(usize), Ready(usize), Edit, Save(u64), Saving { sequence: u64, revision: u64, ticket: u64 }, Reopen, ReadSaved,
}

#[derive(Resource, Default)]
struct Check {
    fixed: bool,
    ticket: u64,
    cursor: MessageCursor<LocateMissingAsset>,
    previous: Option<(u64, usize, &'static str)>,
    entered: Option<usize>,
    located: Option<&'static str>,
    last_detail: String,
    stable_since: Option<Instant>,
    layouts: Option<evidence::Layouts>,
}

pub(super) fn begin(app: &mut App, reopen: bool) -> Step {
    app.insert_resource(Check { fixed: reopen, ..default() });
    if reopen { Step::Reopen } else { Step::Open }
}

fn button(world: &mut World, name: &str) -> Option<Entity> {
    visible(world, |n: &Name| n.as_str() == name)
}

fn content(world: &World, entity: Entity) -> String {
    let mut text = world.get::<Text>(entity).map_or_else(String::new, |t| t.0.clone());
    if let Some(children) = world.get::<Children>(entity) {
        for child in children.iter() { text.push_str(&content(world, child)); }
    }
    text
}

fn detail(world: &mut World) -> Option<String> {
    button(world, "issue-detail").map(|id| content(world, id))
}

fn selected(world: &World, scene: &str) -> bool {
    let browser = world.resource::<EditorGltfBrowserState>();
    // 同名摆放跨场景不能借用上一棵树的选区；子网格也会带有所属摆放的 ID。
    placement_x(world, scene).is_some() && browser.transform_placement_id() == Some("fixture-missing")
        && world.resource::<SceneEditorState>().selected_scene_id.as_ref().is_some_and(|id| browser.document_selection_ready(id))
}

/// 文件节点的变换、场景的高亮和标签布局都晚于树行激活。只采集与本次选择一致的可见读数。
fn presented(world: &mut World, scene: &str, source: bool) -> bool {
    if source {
        let pose = Transform::from_xyz(3., 0., 0.);
        return crate::ui::scene_source_glb::file_axes_for_validation(world, "fixture-missing", Some(pose)).is_some();
    }
    let view = world.resource::<crate::viewport::SelectedPlacementViewportState>();
    let camera = world.resource::<crate::resources::SceneEditorViewportState>().camera;
    let Some(outline) = world.get::<feathrise_scene::author_view::SelectionOutline>(camera) else { return false; };
    if view.previewing || view.outline_sources.is_empty() || !view.resolved_identity.as_ref().is_some_and(|selected|
        selected.scene_id.as_str() == scene && selected.placement_id == "fixture-missing" && selected.whole_instance)
        || outline.entities() != view.outline_sources {
        return false;
    }
    visible(world, |field: &PlacementTransformField| *field == PlacementTransformField::TranslationX)
        .and_then(|e| world.get::<NumericInputValue>(e)?.0.as_f32()) == Some(3.)
}

/// 标题与关闭键共用一个页签外框。按真实像素检查本夹具打开的每个页签，避免旧布局覆盖新标签。
fn tab_bounds(world: &mut World) -> Vec<Rect> {
    use feathrise_editor_ui::workspace_tabs::WorkspaceTabButton;
    let mut tabs = world.query_filtered::<(&ChildOf, &InheritedVisibility), With<WorkspaceTabButton>>();
    let mut bounds: Vec<_> = tabs.iter(world).filter(|(_, visible)| visible.get()).filter_map(|(parent, _)| {
        let tab = parent.parent();
        Some((tab, crate::ui::list_layout::physical_rect(world.get(tab)?, world.get(tab)?)))
    }).collect();
    bounds.sort_by_key(|(entity, _)| *entity);
    bounds.dedup_by_key(|(entity, _)| *entity);
    bounds.sort_by(|a, b| a.1.min.x.total_cmp(&b.1.min.x));
    bounds.into_iter().map(|(_, rect)| rect).collect()
}

fn in_court(issue: &MissingAssetIssue, scene: &str) -> bool {
    !issue.stale && issue.path == MISSING && issue.scene.as_ref().is_some_and(|s|
        s.scene_id.as_deref() == Some(scene) && s.placement_id.as_deref() == Some("fixture-missing"))
}

/// 缺件时核对原文件标签的真实节点行，不能拿检查结果本身代替操作后的树选区。
fn source_selection(world: &mut World, row: usize) -> Option<Value> {
    let report = world.resource::<MissingAssetReport>();
    let issue = report.rows.get(row)?;
    let reference = issue.scene.as_ref()?;
    let tree = world.get_resource::<gltf_tree::TreeState>()?;
    let selected = tree.selected.as_ref()?;
    let index = tree.search_index()?;
    let raw = tree.selected_row?;
    if selected.path != issue.source || selected.root != report.root
        || index.node_row(reference.node)? != raw { return None; }
    let node = index.get(raw)?.index;
    let placement = index.node_info(node)?.placement_id.as_deref()?;
    if reference.placement_id.as_deref() != Some(placement) { return None; }
    let result = json!({"source":selected.path, "node":node, "placement":placement,
        "field":issue.field, "path":issue.path});
    let button = gltf_tree::validation_node_row(world, node)?;
    world.get::<InheritedVisibility>(button)?.get().then_some(result)
}

/// 对照点击时可见的详情和真实按钮发出的行。完整令牌不能把同路径的 #Scene0 也当成摆放来源。
fn shows_reference(text: &str, issue: &MissingAssetIssue) -> bool {
    let Some(scene) = &issue.scene else { return false; };
    let node = format!("nodes[{}]", scene.node);
    [issue.source.as_str(), scene.scene_id.as_deref().unwrap_or_default(), node.as_str(),
        scene.placement_id.as_deref().unwrap_or_default(), issue.field.as_str(), issue.path.as_str()]
        .into_iter().all(|token| text.split_whitespace().any(|word| word == token))
}

/// 过期请求误开媒体时，原场景选区仍可能保留。逐帧核对中央工作台与媒体标签身份。
fn replay_workspace(world: &World) -> Result<Value, String> {
    let active = world.resource::<PresetWorkspaceState>().active_tab;
    let stage = world.resource::<crate::ui::gltf_browser::TreeReveal>().issue_stage(world);
    if active != PresetWorkspaceTab::Scene || stage != "idle" {
        return Err(format!("重放旧定位时工作台或树定位异常：{active:?} / {stage}"));
    }
    let media = world.resource::<AssetPreviewWorkspace>();
    let tabs: Vec<_> = media.tabs().map(|tab| (tab.id, &tab.path)).collect();
    Ok(json!({"tab":format!("{active:?}"), "stage":stage, "tabs":tabs,
        "expanded":media.expanded.as_ref().map(|tab| tab.id),
        "selected_asset":world.resource::<SceneEditorState>().selected_asset}))
}

fn requested<'a>(report: &MissingAssetReport, requests: impl Iterator<Item = &'a LocateMissingAsset>,
    scene: &str) -> Result<Option<(u64, usize)>, String> {
    let Some(&LocateMissingAsset { ticket, row }) = report.latest_location(requests) else { return Ok(None); };
    if !report.rows.get(row).is_some_and(|issue| in_court(issue, scene)) {
        return Err(format!("面板定位请求 {ticket}/{row} 未指向 {scene} 的缺失摆放"));
    }
    Ok(Some((ticket, row)))
}

fn placement_x(world: &World, scene: &str) -> Option<f32> {
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
    let editor = world.resource::<SceneEditorState>();
    if editor.selected_scene_id.as_ref() != Some(&draft.scene_id) || draft.scene_id.as_str() != scene
        || editor.pending_scene_transition.is_some() || editor.scene_transition_in_progress { return None; }
    draft.placements.placements.iter().find(|p| p.id == "fixture-missing" && p.asset_path == MISSING).map(|p| p.translation[0])
}

fn checked(report: &MissingAssetReport, fixed: bool) -> Result<Value, String> {
    let indices: Vec<_> = report.rows.iter().enumerate().filter_map(|(i, row)| (row.physical_path() == MISSING).then_some(i)).collect();
    let shared = indices.len();
    let other = report.rows.iter().filter(|row| row.physical_path() == OTHER && !row.stale).count();
    if other != 1 || shared != if fixed { 0 } else { 4 } {
        return Err(format!("原缺失检查未保留共因位置或独立问题：{:?}", report.rows));
    }
    if !fixed {
        // 两条预设字段和两处同名摆放属于一个物理源；同名摆放不能互相覆盖。
        let rows = &report.rows;
        if !report.groups.iter().any(|group| group.len() == shared && indices.iter().all(|i| group.contains(i)))
            || indices.iter().any(|&i| rows[i].stale || rows[i].reason != rows[indices[0]].reason)
            || !["#Scene0", "#Mesh0/Primitive0"].iter().all(|fragment| indices.iter().any(|&i| rows[i].path.ends_with(*fragment)))
            || !COURTS.iter().all(|(scene, _, _)| indices.iter().any(|&i| in_court(&rows[i], scene))) {
            return Err("共因组遗漏了同名摆放或预设片段".into());
        }
    }
    Ok(json!({"ticket":report.ticket,"shared":shared,"other":other,"checked":report.checked_paths}))
}

#[test]
fn issues_probe_checks_all_four_positions_in_any_order_and_keeps_the_other_error() {
    use feathrise_editor_documents_model::project_search::{MissingSourceVersion, SceneReference};
    let issue = |path: String, scene: Option<&str>| MissingAssetIssue {
        source: "fixture".into(), version: MissingSourceVersion::Disk([1; 32]), path,
        reason: "缺失", field: "asset_path".into(), line: 1, column: 1, stale: false,
        scene: scene.map(|id| SceneReference { scene_id: Some(id.into()), node: 1, placement_id: Some("fixture-missing".into()) }),
    };
    let mut report = MissingAssetReport {
        ticket: 7, status: MissingAssetStatus::Complete,
        rows: vec![
            issue(MISSING.into(), Some(COURTS[1].0)), issue(OTHER.into(), None),
            issue(format!("{MISSING}#Mesh0/Primitive0"), None), issue(MISSING.into(), Some(COURTS[0].0)),
            issue(format!("{MISSING}#Scene0"), None),
        ].into(),
        groups: vec![vec![1], vec![4, 2, 3, 0]].into(),
        ..default()
    };
    checked(&report, false).unwrap();
    let text = format!("fixture · {} · nodes[1] · fixture-missing asset_path\n{MISSING} · 文件缺失", COURTS[0].0);
    assert!(shows_reference(&text, &report.rows[3]));
    assert!(!shows_reference(&text, &report.rows[0])); // 同名摆放，院落不同。
    assert!(!shows_reference(&text.replace(MISSING, &format!("{MISSING}#Scene0")), &report.rows[3]));
    assert!(!shows_reference(&text.replace("nodes[1]", "nodes[10]"), &report.rows[3]));
    let mut events = Messages::<LocateMissingAsset>::default();
    let mut cursor = events.get_cursor_current();
    let locate = |cursor: &mut MessageCursor<_>, events: &Messages<_>| requested(&report, cursor.read(events), COURTS[0].0);
    events.write(LocateMissingAsset { ticket: report.ticket, row: 0 });
    assert!(locate(&mut cursor, &events).is_err()); // 同名的另一个院落。
    events.write(LocateMissingAsset { ticket: report.ticket, row: 3 });
    events.write(LocateMissingAsset { ticket: 6, row: 0 });
    assert_eq!(locate(&mut cursor, &events).unwrap(), Some((report.ticket, 3)));
    assert_eq!(locate(&mut cursor, &events).unwrap(), None);
    std::sync::Arc::make_mut(&mut report.rows)[0].stale = true;
    assert!(checked(&report, false).is_err());
    report.rows = vec![issue(OTHER.into(), None)].into();
    checked(&report, true).unwrap();
    assert!(checked(&MissingAssetReport::default(), true).is_err());
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    world.resource_scope(|world, mut state: Mut<Check>| {
        let press = |world: &mut World, run: &mut Run, name: &str| {
            let action = button(world, name);
            click(world, &mut run.click, window, action)
        };
        // 两次定位和截图都应使用首轮完整报告。补回原件后的复查也只能采用该轮结果。
        if matches!(step, Step::Locate(_) | Step::Request(_) | Step::Located(_) | Step::Repaired) {
            let report = world.resource::<MissingAssetReport>();
            if report.ticket != state.ticket || report.status != MissingAssetStatus::Complete {
                return Err("定位或采证期间检查结果已改变".into());
            }
        }
        let next = match step {
            Step::Open => {
                if !world.resource::<SceneEditorState>().open || !press(world, run, "issue-open") { return Ok(None); }
                // 首次定位只关闭浮窗。第二个院落沿用同一份结果，避免重复扫描掩盖旧票据被撤销。
                if !state.fixed && let Some((ticket, ..)) = state.previous {
                    let report = world.resource::<MissingAssetReport>();
                    if report.ticket != ticket || report.status != MissingAssetStatus::Complete {
                        return Err("切换院落使已完成的检查失效".into());
                    }
                    state.last_detail.clear();
                    Step::Select
                } else { Step::Recheck }
            }
            Step::Recheck => {
                if !press(world, run, "issue-recheck") { return Ok(None); }
                state.ticket = world.resource::<MissingAssetReport>().ticket;
                Step::Result
            }
            Step::Result => {
                let report = world.resource::<MissingAssetReport>();
                if report.status == MissingAssetStatus::Failed { return Err(report.error.clone()); }
                if report.ticket == state.ticket { return Ok(None); }
                if report.status != MissingAssetStatus::Complete {
                    return Err(format!("复查没有完整结束：{:?}，跳过 {}，受限 {}", report.status, report.skipped, report.limited));
                }
                let key = if state.fixed { "after" } else { "before" };
                run.steps.insert(key.into(), checked(report, state.fixed)?);
                state.ticket = report.ticket;
                state.last_detail.clear();
                Step::Select
            }
            Step::Select => {
                // 行号来自实际可见池，顺序不作假设；只用标签找按钮，命中身份另查正式检查结果。
                let needle = if state.fixed { "absent.glb" } else { "原模型.glb" };
                let action = world.query::<(Entity, &Name, &InheritedVisibility)>().iter(world).find_map(|(entity, name, visibility)|
                    (visibility.get() && name.as_str().starts_with("issue-row-") && content(world, entity).contains(needle)).then_some(entity));
                if !click(world, &mut run.click, window, action) { return Ok(None); }
                Step::Inspect
            }
            Step::Inspect => {
                let Some(text) = detail(world) else { return Ok(None); };
                if state.fixed {
                    if !text.contains(OTHER) || text.contains(MISSING) { return Ok(None); }
                    if let Some((ticket, row, origin)) = state.previous {
                        // 重放首个文件定位请求，必须来自未保存的另一座院落。
                        if state.located.is_none_or(|scene| scene == origin || !selected(world, scene)) {
                            return Err("旧票与当前院落未隔离，无法证明迟到定位被拒绝".into());
                        }
                        run.steps.insert("before_replay".into(), replay_workspace(world)?);
                        world.write_message(LocateMissingAsset { ticket, row });
                    }
                    Step::Repaired
                } else if !text.contains(MISSING) || text == state.last_detail {
                    return Ok(None);
                } else if state.layouts.is_none() {
                    state.layouts = Some(evidence::Layouts::begin(world)?);
                    Step::Layouts
                } else {
                    state.last_detail = text;
                    let key = if state.entered.is_some() { "locations" } else { "source_locations" };
                    match COURTS.iter().position(|(scene, name, _)| (state.last_detail.contains(*name)
                        || state.last_detail.contains(*scene)) && state.entered.is_none_or(|i| COURTS[i].0 == *scene)
                        && run.steps.get(key).is_none_or(|m| m[*scene].is_null())) {
                        Some(index) => Step::Locate(index),
                        None => Step::Next,
                    }
                }
            }
            Step::Layouts => {
                let layouts = state.layouts.as_mut().ok_or("缺少问题截图上下文")?;
                if !layouts.advance(world, &run.work, "issues", |world|
                    detail(world).is_some_and(|text| text.contains(MISSING)) && button(world, "issue-next").is_some())?
                { return Ok(None); }
                run.screenshots.extend(std::mem::take(&mut layouts.shots));
                Step::Inspect
            }
            Step::Next => {
                if !press(world, run, "issue-next") { return Ok(None); }
                Step::Inspect
            }
            Step::Locate(index) => {
                if state.entered.is_some() && selected(world, COURTS[index].0) {
                    return Err("定位前目标摆放已选中，无法证明定位生效".into());
                }
                if !press(world, run, "issue-locate") { return Ok(None); }
                state.last_detail = detail(world).ok_or("点击定位时未显示问题详情")?;
                // 松开事件下一帧才由面板处理。只回放真实发出的首张定位请求，不能从预期目标反推行号。
                state.cursor = world.resource::<Messages<LocateMissingAsset>>().get_cursor_current();
                Step::Request(index)
            }
            Step::Request(index) => {
                let scene = COURTS[index].0;
                let Some((ticket, row)) = requested(world.resource(), state.cursor.read(world.resource()), scene)?
                    else { return Ok(None); };
                let issue = &world.resource::<MissingAssetReport>().rows[row];
                if !shows_reference(&state.last_detail, issue) {
                    return Err(format!("定位行 {ticket}/{row} 与可见详情不符：{}", state.last_detail));
                }
                let key = if state.entered.is_some() { scene.to_owned() } else {
                    state.previous.get_or_insert((ticket, row, scene));
                    format!("source-{scene}")
                };
                run.steps.entry("location_details").or_insert_with(|| json!({}))[&key] = json!(state.last_detail);
                run.steps.entry("location_requests").or_insert_with(|| json!({}))[key] = json!({"ticket":ticket,"row":row});
                Step::Located(index)
            }
            Step::Located(index) => {
                let (id, _, name) = COURTS[index];
                let source = state.entered.is_none();
                let location = if source {
                    let row = run.steps["location_requests"][format!("source-{id}")]["row"].as_u64().ok_or("缺少源文件定位请求")?;
                    source_selection(world, row as usize)
                } else { selected(world, id).then(|| json!("fixture-missing")) };
                let tabs = tab_bounds(world);
                let expected = run.steps.get("location_requests").and_then(Value::as_object).map_or(0, |rows| rows.len());
                let separate = tabs.len() == expected && tabs.iter().all(|r| r.width() > 0.)
                    && tabs.windows(2).all(|pair| pair[0].max.x <= pair[1].min.x);
                if location.is_none() || button(world, "issue-close").is_some() || !presented(world, id, source) || !separate {
                    state.stable_since = None;
                    run.steps.insert("waiting_for_view".into(), json!({"scene":id, "source":source,
                        "tabs":tabs.iter().map(|r| [r.min.x,r.max.x]).collect::<Vec<_>>(), "expected":expected}));
                    return Ok(None);
                }
                // 首次描边着色器晚于相机组件。沿用窗口验收的稳定观察期，每帧重核，不阻塞业务帧。
                if state.stable_since.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(650) {
                    return Ok(None);
                }
                run.steps.remove("waiting_for_view");
                let name = if source { name } else { ["issues-placement-a.png", "issues-placement-b.png"][index] };
                let Some(shot) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(None); };
                state.stable_since = None;
                run.screenshots.insert(name.into(), shot);
                let key = if source { "source_locations" } else { "locations" };
                let locations = run.steps.entry(key).or_insert_with(|| json!({}));
                locations[id] = location.unwrap();
                if locations[COURTS[1 - index].0].is_null() {
                    if source { Step::Open } else { Step::Enter(1 - index) }
                } else if source {
                    // 只补回独占工程中缺少的文件，不改引用。后续面板刷新必须经原异步服务重新检查。
                    let assets = run.project.join("assets");
                    let model = fs::read(assets.join(super::SOURCE_ASSET)).map_err(|e| e.to_string())?;
                    fs::create_dir(assets.join("损坏")).map_err(|e| e.to_string())?;
                    fs::File::create_new(assets.join(MISSING)).and_then(|mut file| file.write_all(&model)).map_err(|e| e.to_string())?;
                    // 与首次定位同序进入，重放第一处旧票时必须留在最后保存的另一院落。
                    Step::Enter(1 - index)
                } else {
                    state.located = Some(id);
                    state.fixed = true;
                    Step::Edit
                }
            }
            Step::Enter(index) => {
                crate::standalone::request_open_scene(world, COURTS[index].0)?;
                Step::Ready(index)
            }
            Step::Ready(index) => {
                let id = COURTS[index].0;
                if !crate::standalone::preview_ready_for(world, id) { return Ok(None); }
                if placement_x(world, id) != Some(3.) { return Err("补回前后院落的原摆放不一致".into()); }
                state.entered = Some(index);
                Step::Open
            }
            Step::Edit => {
                let scene = state.located.ok_or("没有已定位的院落")?;
                if !selected(world, scene) || placement_x(world, scene) != Some(3.) {
                    return Err("补回文件改变了当前摆放或院落".into());
                }
                let Some(entity) = visible(world, |field: &PlacementTransformField| *field == PlacementTransformField::TranslationX)
                    else { return Ok(None); };
                // 修改当前院落这一处摆放的 X。业务提交、历史、保存及回执均走原数字框与顶栏。
                let sequence = world.resource::<EditorAuthoringSession>().successful_save_sequence;
                world.write_message(NumericInputCommitted { entity, value: NumericValue::F32(4.),
                    outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Text, changed: true, edited: true });
                Step::Save(sequence)
            }
            Step::Save(sequence) => {
                let scene = state.located.ok_or("保存缺少目标")?;
                if placement_x(world, scene) != Some(4.) || !world.resource::<SceneEditorState>().dirty { return Ok(None); }
                // 普通摆放变换由历史记录承担保存责任，不设置地形、环境等独立数据脏位。
                let session = world.resource::<EditorAuthoringSession>();
                let history = session.undo.last().map(EditorCommand::unscoped);
                if !matches!(history, Some(EditorCommand::PlacementChanged { before, after, .. })
                    if before.id == "fixture-missing" && after.id == before.id
                        && before.translation[0] == 3. && after.translation[0] == 4.) {
                    return Err("当前院落没有记录 X 从 3 到 4 的摆放历史".into());
                }
                if session.successful_save_sequence != sequence { return Err("点击前已出现其他保存回执".into()); }
                // click 送出松开事件，下一帧原业务才受理。冻结点击前的草稿修订和预期票号。
                let revision = session.revision;
                let ticket = world.resource::<DraftSaveTask>().ticket.wrapping_add(1);
                let action = visible(world, |button: &SceneEditorActionButton| button.0 == EditorAction::Save)
                    .filter(|&id| world.get::<bevy::ui::InteractionDisabled>(id).is_none());
                if !click(world, &mut run.click, window, action) { return Ok(None); }
                Step::Saving { sequence, revision, ticket }
            }
            Step::Saving { sequence, revision, ticket } => {
                let editor = world.resource::<SceneEditorState>();
                let session = world.resource::<EditorAuthoringSession>();
                if session.successful_save_sequence == sequence || session.saving || editor.dirty || editor.save_requested
                    || session.has_scene_data_changes() { return Ok(None); }
                let scene = state.located.ok_or("保存回执缺少目标")?;
                if placement_x(world, scene) != Some(4.) { return Err("保存后丢失当前院落或摆放改动".into()); }
                // 成功序号可以先于采用回执到达，沿用原保存清单等待本次保存的每一个文件。
                // 本次只移动院落摆放，不应出现地基整平的独立高度票。
                let Some(files) = crate::standalone::save_receipts::scene_save_files(world, scene, revision, ticket, None)?
                    else { return Ok(None); };
                // 真正写过场景主文件，旧位置即不能再跳转。保存成功本身不能代替缺失检查。
                let previous = world.resource::<MissingAssetReport>();
                if previous.ticket != state.ticket || previous.status != MissingAssetStatus::Stale
                    || state.previous.is_none_or(|(ticket, row, _)| ticket != previous.ticket || previous.locatable(row)) {
                    return Err("场景保存后仍能使用旧的定位结果".into());
                }
                run.steps.insert("save".into(), json!({"invalidated":previous.ticket,"scene":scene,"before":sequence,"after":session.successful_save_sequence,
                    "author_revision_after":revision,"ticket":ticket,"save_files":files}));
                Step::Open
            }
            Step::Reopen => {
                use feathrise_scene_content::{SceneCatalogAsset, SceneContentRegistry};
                let editor = world.resource::<SceneEditorState>();
                if !editor.open || editor.pending_scene_transition.is_some() || editor.scene_transition_in_progress { return Ok(None); }
                // 场景目录和文档异步就绪。不能把首帧没有目录当成重开失败，也不绕过原打开事务。
                if world.get_resource::<SceneContentRegistry>()
                    .and_then(|registry| world.get_resource::<Assets<SceneCatalogAsset>>()?.get(&registry.catalog))
                    .is_none() { return Ok(None); }
                let saved = std::env::var("FEATHRISE_ISSUES_SAVED_SCENE").map_err(|e| e.to_string())?;
                let scene = COURTS.iter().find(|(id, _, _)| *id == saved).ok_or("重开目标不属于两院落夹具")?.0;
                if editor.selected_scene_id.as_ref().is_none_or(|id| id.as_str() != scene) {
                    crate::standalone::request_open_scene(world, scene)?;
                }
                state.located = Some(scene);
                Step::ReadSaved
            }
            Step::ReadSaved => {
                let scene = state.located.ok_or("未指定重开目标")?;
                let Some(x) = placement_x(world, scene) else { return Ok(None); };
                if x != 4. { return Err("新进程未读到上次保存的位置".into()); }
                run.steps.insert("reopened".into(), json!({"scene":scene,"x":x}));
                Step::Open
            }
            Step::Repaired => {
                let after = state.previous.map(|_| replay_workspace(world)).transpose()?;
                if after.as_ref().is_some_and(|now| now != &run.steps["before_replay"]) {
                    return Err(format!("旧定位改变了媒体标签或选中资源：{after:?}"));
                }
                let name = "issues-rechecked.png";
                let Some(shot) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(None); };
                run.screenshots.insert(name.into(), shot);
                if let Some((ticket, row, origin)) = state.previous {
                    let report = world.resource::<MissingAssetReport>();
                    if report.status != MissingAssetStatus::Complete || report.ticket == ticket
                        || !state.located.is_some_and(|scene| selected(world, scene))
                        || !detail(world).is_some_and(|s| s.contains(OTHER) && !s.contains(MISSING)) {
                        return Err("旧定位干扰了修复后的独立问题".into());
                    }
                    run.steps.insert("old_location_rejected".into(), json!({"ticket":ticket, "row":row,
                        "origin":origin, "retained":state.located, "after":after}));
                }
                return Ok(Some(Stage::Complete));
            }
        };
        Ok(Some(Stage::Issues(next)))
    })
}
