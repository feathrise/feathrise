//! 只通过场景树、属性栏、历史栏和原保存按钮操作。冲突只占用独占工程里尚不存在的副本目标。

use super::*;
use crate::{
    authoring::blender_mesh::{PlacementCopyPhase as Phase, PlacementCopyState},
    standalone::validation_fixture::numeric_displayed,
    types::EditorAction,
    ui::{
        asset_preview::documents::{ReferenceTabAction, ReferenceWorkspace},
        file_manager_validation::{evidence, visible},
        scene_inspector::InstanceAction,
    },
};
use feathrise_scene_content::{ScenePlacementRecord, authoring_io::{file_hash, safe_content_path}};

#[path = "placement_copy/blender.rs"]
mod blender;

fn with_blender() -> bool {
    std::env::var("FEATHRISE_PLACEMENT_COPY_BLENDER").as_deref() == Ok("1")
}

fn with_direct() -> bool {
    std::env::var("FEATHRISE_PLACEMENT_COPY_DIRECT").as_deref() == Ok("1")
}

const DIRECT_X: f32 = 0.625;
const CONTROLLER: &str = "scene/gate.animation_controller.json";

/// 三门夹具的路径是无空格 ASCII。原地换选后，值正确也可能只画出残字，需核排版与实图。
fn controller_field(world: &mut World) -> Option<URect> {
    use crate::ui::{list_layout, placement_transform::animation_controller::PathInput};
    let id = visible(world, |_: &PathInput| true)?;
    let text = world.get::<bevy::text::EditableText>(id)?;
    let layout = world.get::<bevy::text::TextLayoutInfo>(id)?;
    if !ui_visible(world, id) || text.value() != CONTROLLER || layout.glyphs.len() < CONTROLLER.len()
        || layout.glyphs.iter().any(|g| g.line_index != 0) { return None; }
    let bounds = list_layout::physical_rect(world.get::<ComputedNode>(id)?, world.get::<UiGlobalTransform>(id)?);
    let ink = list_layout::glyph_bounds_from(world, id, 0)?.translate(-text.viewport.offset);
    if !bounds.contains(ink.center()) || world.get::<bevy::ui::CalculatedClip>(id)
        .is_some_and(|clip| !clip.contains_point(ink.min) || !clip.contains_point(ink.max)) { return None; }
    Some(ink.intersect(bounds).as_urect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Stage {
    Select, References, Users, CloseUsers, Preview, Ready, Layouts, Page(usize), Cancelled,
    Confirm, Conflict, Verify(u8), Expand(u8), PickNode(u8), EditX, CheckEdit, Finish,
}

#[derive(Resource)]
struct Run {
    output: PathBuf,
    assets: PathBuf,
    original: Vec<ScenePlacementRecord>,
    layouts: evidence::Layouts,
    capture: Option<evidence::CaptureTask>,
    users: Value,
    destination: String,
    cancelled: String,
    conflict: Option<String>,
    conflict_shot: Value,
    menu_shot: Value,
    history: Vec<[usize; 2]>,
    summaries: Vec<String>,
    pages: Vec<String>,
    initial_sha256: String,
    direct: Value,
    blender: Value,
}

fn gates(world: &World) -> Option<Vec<ScenePlacementRecord>> {
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
    [MODEL, "scene-tree-group-0", "scene-tree-group-1"].into_iter()
        .map(|id| draft.placements.placements.iter().find(|r| r.id == id).cloned()).collect()
}

/// 新进程也要等三个实际渲染实例挂在各自路径；仅比较作者草稿无法发现视口还使用旧来源。
pub(super) fn reopened(world: &mut World) -> Option<Value> {
    let summary = saved_summary(world)?;
    let mut proof = json!({"summary":summary,"instances":rendered(world, with_blender())?});
    if with_direct() {
        use bevy::world_serialization::{WorldAsset, WorldAssetRoot};
        use feathrise_scene_content::gltf_source::EmbeddedSceneRestPose;
        // 东门的动画控制器也会写平移。取新进程活动实例实际加载的源姿态，避免把某帧播放值当成文件。
        let assets = world.resource::<Assets<WorldAsset>>();
        let mut positions = Vec::new();
        for gate in gates(world)? {
            let entity = native_mesh::instance_root(world, &gate.id, &gate.asset_path)?;
            let root = world.get::<WorldAssetRoot>(entity)?;
            let source = EmbeddedSceneRestPose::from_asset(assets.get(&root.0)?)?;
            positions.push(source.node(0)?.transform.translation.to_array());
        }
        proof["source_translations"] = json!(positions);
    }
    Some(proof)
}

fn rendered(world: &mut World, edited: bool) -> Option<Value> {
    let records = gates(world)?;
    let mut vertices = Vec::new();
    for gate in &records {
        vertices.push(native_mesh::instance_positions_at(world, &gate.id, &gate.asset_path)?);
    }
    (vertices[0].len() == 4 && vertices[1].len() == 4 && vertices[1] == vertices[2]
        && (edited || vertices[0] == vertices[1]))
        .then(|| json!({"gates":records,"east":vertices[0],"vertices":vertices[1]}))
}

pub(super) fn begin(world: &mut World) -> Result<Stage, String> {
    let original = gates(world).ok_or("缺少三门摆放")?;
    if original[0].asset_path.is_empty() || original.iter().any(|gate| gate.asset_path != original[0].asset_path) {
        return Err("三门没有共用同一模型".into());
    }
    let assets = feathrise_editor_core::editor_project_paths().ok_or("三门工程不可用")?.asset_root().to_owned();
    let output = PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("缺少本轮验收输出目录")?);
    let layouts = evidence::Layouts::begin(world)?;
    world.insert_resource(Run { output, assets, original, layouts, capture: None, users: Value::Null,
        destination: String::new(), cancelled: String::new(), conflict: None, conflict_shot: Value::Null, menu_shot: Value::Null, history: Vec::new(), summaries: Vec::new(), pages: Vec::new(),
        initial_sha256: String::new(), direct: Value::Null, blender: Value::Null });
    Ok(Stage::Select)
}

fn control(world: &mut World, action: InstanceAction) -> Option<Entity> {
    visible(world, |value: &InstanceAction| *value == action).filter(|&id|
        ui_visible(world, id) && world.get::<bevy::ui::InteractionDisabled>(id).is_none())
}

fn click(world: &mut World, action: InstanceAction, pulse: &mut Option<Entity>) -> bool {
    let Some(button) = control(world, action) else { return false; };
    world.entity_mut(button).insert(EditorButtonClick::triggered());
    *pulse = Some(button);
    true
}

fn label(world: &mut World) -> Option<String> {
    let id = visible(world, |name: &Name| name.as_str() == "placement-copy-summary")?;
    Some(world.get::<Text>(id)?.0.clone())
}

fn dependency_page(world: &mut World, index: usize) -> Option<String> {
    let text = label(world)?;
    let copy = world.resource::<PlacementCopyState>();
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
    let gate = draft.placements.placements.iter().filter(|r| r.asset_path == copy.source).nth(index)?;
    // T6 仍有三位使用者，内嵌几何和贴图后只有首页显示外链控制器。
    let linked = copy.shared.get(index).is_none_or(|path| text.contains(path));
    (text.contains(&copy.destination) && linked && text.contains(&gate.id)).then_some(text)
}

fn summary(world: &mut World, path: &str, applied: bool) -> Option<String> {
    let text = label(world)?;
    let done = world.resource::<feathrise_editor_ui::localization::EditorLocale>().text("placement.copy.done");
    (text.lines().next() == Some(path) && text.contains(done) == applied).then_some(text)
}

/// 重开的新进程没有上个窗口的选区。重新点选东门，核对当前来源且不再提示保存。
pub(in crate::standalone) fn saved_summary(world: &mut World) -> Option<String> {
    if !open_scene_tree(world).ok()? { return None; }
    if world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() != Some(MODEL) {
        click_row(world, MODEL, false)?;
        return None;
    }
    let records = gates(world)?;
    summary(world, &records[0].asset_path, false)
}

pub(super) fn advance(world: &mut World, stage: &mut Stage, revision: &mut u64, pulse: &mut Option<Entity>)
    -> Result<Option<Value>, String>
{
    world.resource_scope(|world, mut run: Mut<Run>| {
        let session = world.resource::<EditorAuthoringSession>();
        let cursor = [session.undo.len(), session.redo.len()];
        let current = gates(world).ok_or("三门换源期间丢失摆放")?;
        if !matches!(stage, Stage::Verify(_) | Stage::Expand(_) | Stage::PickNode(_) | Stage::EditX | Stage::CheckEdit | Stage::Finish)
            && (session.revision != *revision || cursor != [0, 0] || current != run.original) {
            return Err(format!("查看引用、取消或目标冲突改变了摆放或历史：{stage:?}，{cursor:?}"));
        }
        let copy = world.resource::<PlacementCopyState>();
        let next = match *stage {
            Stage::Select => {
                let Some(row) = click_row(world, MODEL, false) else { return Ok(None); };
                *pulse = Some(row);
                Stage::References
            }
            Stage::References => {
                if world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() != Some(MODEL)
                    || !click(world, InstanceAction::References, pulse) { return Ok(None); }
                Stage::Users
            }
            Stage::Users => {
                let Some((ticket, hits, files)) = world.resource::<ReferenceWorkspace>().validation_result(&run.original[0].asset_path)
                    else { return Ok(None); };
                if hits < 3 || !files.iter().any(|p| p == MAIN_ASSET_PATH) {
                    return Err(format!("共享引用结果未覆盖三门：{hits}，{files:?}"));
                }
                let path = run.output.join("placement-users.png");
                let Some(field) = controller_field(world) else { return Ok(None); };
                let Some(shot) = evidence::capture_field(world, &mut run.capture, &path, Some(field))? else { return Ok(None); };
                run.users = json!({"ticket":ticket,"hits":hits,"files":files,"screenshot":shot});
                Stage::CloseUsers
            }
            Stage::CloseUsers => {
                let Some(tab) = visible(world, |a: &ReferenceTabAction| *a == ReferenceTabAction::Close) else { return Ok(None); };
                world.entity_mut(tab).insert(EditorButtonClick::triggered());
                *pulse = Some(tab);
                Stage::Preview
            }
            Stage::Preview => {
                if !click(world, InstanceAction::Preview, pulse) { return Ok(None); }
                Stage::Ready
            }
            Stage::Ready => {
                if matches!(copy.phase, Phase::Failed) && copy.error != run.conflict {
                    return Err(format!("副本预检被拒绝：{:?}", copy.error));
                }
                if !matches!(copy.phase, Phase::Ready) { return Ok(None); }
                let expected: &[&str] = if with_blender() { &[CONTROLLER] }
                    else { &["scene/albedo.png", CONTROLLER, "scene/gate.bin"] };
                if copy.placement_id != MODEL || copy.source != run.original[0].asset_path || copy.destination == copy.source
                    || !copy.shared.iter().map(String::as_str).eq(expected.iter().copied())
                { return Err(format!("预检对象、目标或共享依赖错误：{}，{:?}", copy.destination, copy.shared)); }
                run.destination = copy.destination.clone();
                let destination = safe_content_path(&run.assets, &run.destination)?;
                if destination.exists() { return Err("预览已经创建或选中了已有文件".into()); }
                if run.layouts.shots.is_empty() {
                    Stage::Layouts
                } else {
                    if run.conflict.is_none() {
                        // Ready 和 Confirm 之间由外部抢先占位。正式写入必须拒绝覆盖该文件。
                        let witness = fs::read(run.assets.join("scene/animation.glb")).map_err(|e| e.to_string())?;
                        use std::io::Write;
                        fs::File::create_new(destination).and_then(|mut f| f.write_all(&witness)).map_err(|e| e.to_string())?;
                    }
                    Stage::Confirm
                }
            }
            Stage::Layouts => {
                let output = run.output.clone();
                if !run.layouts.advance(world, &output, "placement-copy", |world|
                    control(world, InstanceAction::Confirm).is_some() && control(world, InstanceAction::Cancel).is_some())?
                { return Ok(None); }
                Stage::Page(0)
            }
            Stage::Page(pass) => {
                // 遍历三处真实使用者和该模式保留的共享外链，再用上一项返回。
                use InstanceAction::{Next, Previous, Cancel};
                let (index, action) = [(0, Next), (1, Next), (2, Previous), (1, Previous), (0, Cancel)][pass];
                let Some(page) = dependency_page(world, index) else { return Ok(None); };
                if !click(world, action, pulse) { return Ok(None); }
                if pass < 3 { run.pages.push(page); }
                if action == Cancel { Stage::Cancelled } else { Stage::Page(pass + 1) }
            }
            Stage::Cancelled => {
                if !matches!(copy.phase, Phase::Cancelled) { return Ok(None); }
                if safe_content_path(&run.assets, &run.destination)?.exists() { return Err("取消后留下了副本".into()); }
                run.cancelled = run.destination.clone();
                Stage::Preview
            }
            Stage::Confirm => {
                if !click(world, InstanceAction::Confirm, pulse) { return Ok(None); }
                if run.conflict.is_none() { Stage::Conflict } else { Stage::Verify(0) }
            }
            Stage::Conflict => {
                if !matches!(copy.phase, Phase::Failed) { return Ok(None); }
                let reason = copy.error.clone().ok_or("拒绝覆盖时没有具体反馈")?;
                // 异步回执在属性系统之后送达。等底栏和原摆放属性均已呈现失败且可重试，再留存稳定帧。
                let notice = copy.notice();
                let localized = world.resource::<feathrise_editor_ui::localization::EditorLocale>().editor_notice(&notice);
                let expected = format!("{}\n{localized}", current[0].asset_path);
                if world.resource::<SceneEditorState>().status != notice || label(world).as_deref() != Some(expected.as_str())
                    || control(world, InstanceAction::Preview).is_none() || control(world, InstanceAction::References).is_none()
                    || control(world, InstanceAction::Cancel).is_some() { return Ok(None); }
                let destination = safe_content_path(&run.assets, &run.destination)?;
                if run.conflict.is_none() {
                    if file_hash(&destination)? != file_hash(&run.assets.join("scene/animation.glb"))? {
                        return Err("目标抢占后原有文件被覆盖".into());
                    }
                    run.conflict = Some(reason);
                    return Ok(None);
                }
                let path = run.output.join("placement-conflict.png");
                let Some(shot) = evidence::capture(world, &mut run.capture, &path)? else { return Ok(None); };
                run.conflict_shot = shot;
                let witness = run.output.join("occupied.glb");
                if witness.exists() { return Err("占位文件证据已经存在".into()); }
                fs::rename(destination, witness).map_err(|e| e.to_string())?;
                Stage::Preview
            }
            Stage::Verify(pass) => {
                if matches!(copy.phase, Phase::Failed) { return Err(format!("重新复制失败：{:?}", copy.error)); }
                if session.revision == *revision { return Ok(None); }
                let applied = session.revision;
                let mut expected = run.original.clone();
                if pass != 1 { expected[0].asset_path = run.destination.clone(); }
                if current != expected || cursor != if pass == 1 { [0, 1] } else { [1, 0] } {
                    return Err(format!("换源、撤销或重做未保持三门的原记录或单笔历史：{pass}，{cursor:?}"));
                }
                let Some(label) = summary(world, &expected[0].asset_path, pass != 1) else { return Ok(None); };
                if rendered(world, false).is_none() { return Ok(None); }
                if pass != 2 {
                    let action = if pass == 0 { EditorAction::Undo } else { EditorAction::Redo };
                    if !press_scene_history(world, action, pulse) { return Ok(None); }
                }
                *revision = applied;
                run.history.push(cursor);
                run.summaries.push(label);
                if pass == 2 {
                    run.initial_sha256 = file_hash(&safe_content_path(&run.assets, &run.destination)?)?;
                    if with_direct() { Stage::Expand(0) } else { Stage::Finish }
                } else { Stage::Verify(pass + 1) }
            }
            Stage::Expand(frame) => {
                if frame == 0 && !branch_collapsed(world, MODEL)? {
                    Stage::PickNode(0)
                } else {
                    let Some(row) = scene_row(world, MODEL, false) else { return Ok(None); };
                    let arrow = row_arrow(world, row)?;
                    click_control(world, arrow, frame)?.map_or(Stage::PickNode(0), Stage::Expand)
                }
            }
            Stage::PickNode(frame) => {
                let Some(name) = scene_row(world, MODEL, true).and_then(|row| row_name(world, row)) else { return Ok(None); };
                click_control(world, name, frame)?.map_or(Stage::EditX, Stage::PickNode)
            }
            Stage::EditX => {
                let browser = world.resource::<EditorGltfBrowserState>();
                if !browser.selection.as_ref().is_some_and(|s| s.placement_id == MODEL && s.valid
                    && s.node_index == Some(0) && matches_native_mesh(s)) { return Ok(None); }
                if session.revision != *revision || cursor != [1, 0] || current[0].asset_path != run.destination {
                    return Err("进入源节点编辑时东门换源或历史已失效".into());
                }
                let Some((entity, space)) = source_position_field_for_validation(world) else { return Ok(None); };
                // 源节点复用摆放的属性框。等原 X 数值和可见文字都切换到源坐标，再发唯一一次提交。
                if space != SOURCE_SPACES[0] || !numeric_displayed(world, entity, 0.) { return Ok(None); }
                // 与原场景树坐标验收使用同一个数字框协议。仅投递输入，不写源草稿、磁盘或成功状态。
                world.write_message(NumericInputCommitted { entity, value: NumericValue::F32(DIRECT_X),
                    outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Text,
                    changed: true, edited: true });
                Stage::CheckEdit
            }
            Stage::CheckEdit => {
                if session.revision == *revision { return Ok(None); }
                let applied = session.revision;
                if applied != revision.wrapping_add(1) || cursor != [2, 0]
                    || !matches!(session.undo.last().map(EditorCommand::unscoped), Some(EditorCommand::SourceGlbsChanged { sources, .. })
                        if matches!(sources.as_ref(), [one] if one == &run.destination)) {
                    return Err("副本坐标提交未形成只涉及东门副本的一笔源编辑".into());
                }
                let Some((field, space)) = source_position_field_for_validation(world) else { return Ok(None); };
                if space != SOURCE_SPACES[0] || !numeric_displayed(world, field, DIRECT_X) { return Ok(None); }
                let x = world.get::<NumericInputValue>(field).and_then(|v| v.0.as_f32());
                let Some(row) = click_row(world, MODEL, false) else { return Ok(None); };
                *pulse = Some(row);
                *revision = applied;
                run.direct = json!({"source_x":x, "revision":applied, "history":cursor,
                    "before_save":file_hash(&safe_content_path(&run.assets, &run.destination)?)?});
                Stage::Finish
            }
            Stage::Finish => {
                if with_direct() && world.resource::<EditorGltfBrowserState>().selection.is_some() { return Ok(None); }
                // Blender 专项只接手已走完整条复制与历史链的东门，不能绕过首次副本和原件核查。
                if with_blender() && run.blender.is_null() {
                    let Some(proof) = blender::advance(world, &mut run, pulse)? else { return Ok(None); };
                    run.blender = proof;
                    *revision = world.resource::<EditorAuthoringSession>().revision;
                }
                let Some(visible) = rendered(world, with_blender()) else { return Ok(None); };
                return Ok(Some(json!({"startup":{"placement_copy":{
                    "users":run.users, "pages":run.pages, "screenshots":run.layouts.shots, "destination":run.destination,
                    "history":run.history, "summaries":run.summaries,
                    "cancelled":run.cancelled, "conflict":run.conflict, "conflict_screenshot":run.conflict_shot, "instances":visible,
                    "initial_sha256":run.initial_sha256, "blender":run.blender, "blender_menu":run.menu_shot, "direct":run.direct,
                    "before_save":file_hash(&run.assets.join(MAIN_ASSET_PATH))?
                }}})));
            }
        };
        *stage = next;
        Ok(None)
    })
}
