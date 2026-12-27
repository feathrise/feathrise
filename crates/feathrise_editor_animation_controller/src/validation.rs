//! 独占工程内沿原按钮、独立弹框草稿和真实播放器验收；宿主独立回读同一个状态机文件。

mod composition;
mod player;

use super::{view::{Action, Field}, *};
use feathrise_editor_animation_model::media::AssetPreviewCanvas;
use feathrise_editor_file_manager_model::{
    catalog::EditorAssetCatalog,
    components::{FileManagerButton, FileNameInput},
    fixed::resources::ProjectBrowserState,
    messages::{OpenManagedFile, PickedSceneGlb},
    project_files::EditorProjectFileCatalog,
    resources::{FileManagerState, FixedFileSelection},
    types::FileAction,
    validation::{click, evidence, fixed_blank_position, fixture_focus, move_cursor, right_click, visible},
};
use feathrise_editor_scene_model::{
    input::EditorAction,
    sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarTabButton},
    workbench::SceneEditorActionButton,
};
use feathrise_editor_thumbnails_model::SceneEditorAssetRow;
use bevy::{animation::AnimatedBy, app::AppExit, math::{Affine2, DVec2}, mesh::skinning::SkinnedMesh, text::{EditableText, TextEdit, TextLayoutInfo}, time::Real, window::PrimaryWindow};
use feathrise_character::character_animation::{ControllerAsset, ControllerBinding, ControllerStatus, LayerKind, LayerStatus, Transition};
use feathrise_editor_project_browser_model::file_operations::{FileOperationKind, path_key, platform_path};
use serde_json::{Map, Value, json};
use std::{path::PathBuf, sync::Arc, time::{Duration, Instant}};

const NAME: &str = "状态图验收.animation_controller.json";
const TITLE: &str = "状态图验收";
const MODEL: &str = "scene/controller-preview-rig.glb";
const JOINT: &str = "LeftForeArm";
const ATTACK: &str = "普通攻击";
const WRAP_PROBE: &str = "检查动画状态机弹框目标候选在当前窗口宽度不足时自动换到下一行";

#[derive(Clone, PartialEq)]
struct DocumentProof { revision: u64, source: Arc<str>, dirty: bool, history: (usize, usize) }

#[derive(PartialEq, Debug)]
struct PreviewLayout {
    status: (Entity, Rect), cancel: (Entity, Rect), canvas: (Entity, Rect),
}

#[derive(Resource)]
struct Run {
    work: PathBuf, phase: String, stage: usize, since: Instant,
    pending_click: Option<(Entity, bool)>, right: Option<(DVec2, u8)>,
    capture: Option<evidence::CaptureTask>, shot: Option<Value>, screenshots: Map<String, Value>, checks: Map<String, Value>,
    source: Option<String>, target: Option<String>, edge: Option<String>, baseline: Option<DocumentProof>,
    preview_layout: Option<PreviewLayout>,
    author_toolbars: Option<[(Entity, Rect); 2]>,
    player: player::Proof,
    directional: composition::directional::Proof,
    graph: composition::graph::Proof,
    history: composition::MixHistory,
    first_mix: Option<(f64, f32)>, blend_seconds: Option<f64>, first_pose: Option<(Entity, f32)>, pose_delta: Option<f32>,
}

pub fn install(app: &mut App, work: PathBuf, phase: String) -> Result<(), String> {
    if !matches!(phase.as_str(), "edit" | "reopen" | "preview" | "delete" | "player" | "composition" | "composition-reopen"
        | "directional" | "directional-reopen" | "graph" | "graph-reopen")
        || std::fs::read(work.join(".animation-controller-fixture")).ok().as_deref() != Some(b"animation-controller-v2")
    { return Err("动画控制器验收归属或阶段无效".into()); }
    // 归属确认后仅隐藏本轮作者窗口；仍使用真实窗口目标、原输入系统和 GPU 截图，不争抢桌面。
    hide_window(app.world_mut());
    app.insert_resource(Run {
        work, phase, stage: 0, since: Instant::now(), pending_click: None, right: None,
        capture: None, shot: None, screenshots: Map::new(), checks: Map::new(),
        source: None, target: None, edge: None, baseline: None,
        preview_layout: None, author_toolbars: None,
        player: player::Proof::default(),
        directional: composition::directional::Proof::default(),
        graph: default(), history: default(),
        first_mix: None, blend_seconds: None, first_pose: None, pose_delta: None,
    }).add_systems(PreStartup, hide_window)
        .add_systems(PreUpdate, hold.before(bevy::ui::UiSystems::Focus))
        .add_systems(Update, fixture_focus.before(crate::SceneEditorSystemSet::Input))
        .add_systems(Last, drive);
    Ok(())
}

fn hide_window(world: &mut World) {
    for mut window in world.query_filtered::<&mut Window, With<PrimaryWindow>>().iter_mut(world) { window.visible = false; }
}

fn hold(world: &mut World) {
    let run = world.resource::<Run>();
    let at = run.right.map(|(position, _)| position).or_else(|| run.pending_click
        .and_then(|(entity, _)| world.get::<UiGlobalTransform>(entity).map(|t| t.translation.as_dvec2())));
    if let Some(at) = at && let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next() { move_cursor(world, window, at); }
}

fn action(world: &mut World, run: &mut Run, window: Entity, action: Action) -> bool {
    let target = visible(world, |candidate: &Action| *candidate == action);
    click(world, &mut run.pending_click, window, target)
}

fn global_action(world: &mut World, run: &mut Run, window: Entity, action: EditorAction) -> bool {
    let target = visible(world, |candidate: &SceneEditorActionButton| candidate.0 == action);
    click(world, &mut run.pending_click, window, target)
}

fn file_action(world: &mut World, run: &mut Run, window: Entity, action: FileAction) -> bool {
    let target = visible(world, |button: &FileManagerButton| button.window.is_none() && button.action == action);
    click(world, &mut run.pending_click, window, target)
}

fn field(world: &mut World, kind: Field, value: &str) -> bool {
    let Some(entity) = visible(world, |candidate: &Field| *candidate == kind) else { return false; };
    let Some(mut text) = world.get_mut::<EditableText>(entity) else { return false; };
    if text.value() == value { return true; }
    if text.pending_edits.is_empty() { text.pending_edits.extend([TextEdit::SelectAll, TextEdit::Insert(value.into())]); }
    false
}

fn ready(world: &World) -> bool {
    ready_document(world, NAME)
}

fn ready_document(world: &World, name: &str) -> bool {
    let s = world.resource::<Studio>();
    let docs = world.resource::<DocumentState>();
    s.job.is_none() && s.definition.is_some() && s.key == active(docs) && docs.current().is_some_and(|doc| doc.path == name)
}

fn proof(world: &World) -> Result<DocumentProof, String> {
    let doc = world.resource::<DocumentState>().current().ok_or("验收控制器文档缺失")?;
    Ok(DocumentProof { revision: doc.revision, source: doc.source.clone(), dirty: doc.dirty(), history: feathrise_editor_documents_model::session::history::validation_lengths(&doc.history) })
}

fn unchanged(world: &World, run: &Run) -> Result<bool, String> {
    let expected = run.baseline.as_ref().ok_or("验收文档基线缺失")?;
    if proof(world)? != *expected { return Err("取消或实时预览修改了文档内容、修订、历史或脏状态".into()); }
    Ok(true)
}

fn remember_ids(world: &World, run: &mut Run) -> bool {
    let Some(def) = world.resource::<Studio>().definition.as_ref() else { return false; };
    let mut states = def.layers.iter().flat_map(|layer| &layer.states);
    run.source = states.clone().find(|state| state.name == "待机").map(|state| state.id.clone());
    run.target = states.find(|state| state.name == "走路").map(|state| state.id.clone());
    run.edge = def.layers.iter().flat_map(|layer| &layer.transitions)
        .find(|edge| Some(&edge.from) == run.source.as_ref()).map(|edge| edge.id.clone());
    run.source.is_some() && run.target.is_some()
}

fn authored_edge<'a>(world: &'a World, run: &Run) -> Option<&'a Transition> {
    world.resource::<Studio>().definition.as_ref()?.layers.iter().flat_map(|layer| &layer.transitions)
        .find(|edge| Some(&edge.id) == run.edge.as_ref())
}

fn state_count(world: &World) -> usize { world.resource::<Studio>().definition.as_ref().map_or(0, |d| d.layers.iter().map(|l| l.states.len()).sum()) }

fn listed_rule_ids(world: &mut World, mixing: bool) -> Vec<String> {
    let mut ids: Vec<_> = world.query_filtered::<&Action, With<view::RuleRow>>().iter(world).filter_map(|action| match action {
        Action::Mix(_, id) if mixing => Some(id.clone()), Action::Edge(_, id) if !mixing => Some(id.clone()), _ => None,
    }).collect();
    ids.sort_unstable(); ids
}

fn active_rules_text(world: &mut World) -> Option<String> {
    let entity = visible(world, |_: &view::ActiveRules| true)?;
    world.get::<Text>(entity).map(|text| text.0.clone())
}

fn state_id(world: &World, name: &str) -> Option<String> {
    world.resource::<Studio>().definition.as_ref()?.layers.iter().flat_map(|layer| &layer.states)
        .find(|state| state.name == name).map(|state| state.id.clone())
}

fn clip_receipt(world: &mut World) -> bool {
    let Some((_, target)) = world.resource::<Studio>().clip_target.clone() else { return false; };
    // 按原按钮打开选择器，再交回生产选片回执；不直接写草稿或控制器成功状态。
    world.write_message(PickControllerClip { target, path: MODEL.into(), name: Some("FixtureMotion".into()) });
    true
}

fn model_receipt(world: &mut World) -> bool {
    let Some((_, window)) = world.resource::<Studio>().model_picker.as_ref() else { return false; };
    let window = *window;
    world.write_message(PickedSceneGlb { window, path: MODEL.into() });
    true
}

fn draft_has_clip(world: &World) -> bool {
    matches!(&world.resource::<Studio>().dialog, Some(Dialog::State(draft)) if draft.clip.as_ref().is_some_and(|clip| clip.path == MODEL && clip.name == "FixtureMotion"))
}

fn verify_target_choices(world: &mut World, expected: [&str; 3]) -> Result<bool, String> {
    let Some(body) = visible(world, |_: &view::DialogBody| true) else { return Ok(false); };
    let Some(children) = world.get::<Children>(body) else { return Ok(false); };
    let Some(choices) = children.iter().find_map(|entity| world.get::<Children>(entity)) else { return Ok(false); };
    let ids = choices.iter().map(|entity| match world.get::<Action>(entity) {
        Some(Action::TargetChoice(id)) => Some(id.as_str()), _ => None,
    });
    if !ids.eq(expected.map(Some)) { return Err("目标框没有只列同层可切换的已有状态".into()); }
    let [Some(first), Some(second), Some(last), Some(body)] = [choices[0], choices[1], choices[2], body]
        .map(|entity| ui_bounds(world, entity)) else { return Ok(false); };
    if (first.center().y - second.center().y).abs() > 1. || first.max.x > second.min.x + 1.
        || last.min.y < first.max.y || ![first, second, last].iter().all(|bounds| contains_bounds(body, *bounds))
    {
        return Err(format!("目标候选未同排或未在正文内换行：{first:?} {second:?} {last:?}"));
    }
    Ok(true)
}

fn screenshot(world: &mut World, run: &mut Run, name: &str) -> Result<bool, String> {
    if name.ends_with("-dialog.png") {
        if !verify_dialog_layout(world)? { return Ok(false); }
        run.checks.insert(format!("{}_layout", name.trim_end_matches(".png")), json!(true));
        for action in [Action::Cancel, Action::Confirm] {
            let Some(entity) = visible(world, |candidate: &Action| *candidate == action) else { return Ok(false); };
            if !verify_horizontal_label(world, entity)? { return Ok(false); }
        }
        if name == "controller-state-dialog.png" {
            let Some(entity) = visible(world, |candidate: &Action| *candidate == Action::Clip) else { return Ok(false); };
            if !verify_horizontal_label(world, entity)? { return Ok(false); }
        }
    }
    if let Some(shot) = evidence::capture(world, &mut run.capture, &run.work.join(name))? { run.screenshots.insert(name.into(), shot); return Ok(true); }
    Ok(false)
}

fn button_label(world: &World, entity: Entity) -> String {
    let mut pending = vec![entity]; let mut text = String::new();
    while let Some(entity) = pending.pop() {
        if let Some(label) = world.get::<Text>(entity) { text.push_str(&label.0); }
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter()); }
    }
    text
}

fn label_entity(world: &World, entity: Entity, expected: &str) -> Option<Entity> {
    let mut pending = vec![entity];
    while let Some(entity) = pending.pop() {
        if world.get::<Text>(entity).is_some_and(|text| text.0 == expected) { return Some(entity); }
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter()); }
    }
    None
}

fn verify_horizontal_label(world: &World, entity: Entity) -> Result<bool, String> {
    let Some(container) = world.get::<ComputedNode>(entity) else { return Ok(false); };
    let Some(transform) = world.get::<UiGlobalTransform>(entity) else { return Ok(false); };
    let inverse = transform.try_inverse().ok_or("文字容器变换不可逆")?;
    // ComputedNode 与字形均为物理像素；只放宽一像素的布局取整边缘。
    let content = container.content_box();
    let content = Rect { min: content.min - Vec2::ONE, max: content.max + Vec2::ONE };
    let mut pending = vec![entity];
    let mut checked = false;
    while let Some(entity) = pending.pop() {
        if let Some(label) = world.get::<Text>(entity) && !label.0.is_empty()
            && let Some(node) = world.get::<ComputedNode>(entity)
        {
            let Some(layout) = world.get::<TextLayoutInfo>(entity) else { return Ok(false); };
            let Some(transform) = world.get::<UiGlobalTransform>(entity) else { return Ok(false); };
            if layout.glyphs.is_empty() { return Ok(false); }
            let to_container = inverse * Affine2::from(*transform) * Affine2::from_translation(node.content_box().min);
            for glyph in &layout.glyphs {
                if glyph.line_index != 0 { return Err(format!("固定标签没有保持水平单行：{}", label.0)); }
                // 使用与 UI 渲染器相同的字形矩形，防止 nowrap 后文字仍溢出按钮内容区。
                let glyph = Rect::from_center_size(glyph.position, glyph.atlas_info.rect.size());
                for corner in [glyph.min, Vec2::new(glyph.max.x, glyph.min.y), glyph.max, Vec2::new(glyph.min.x, glyph.max.y)] {
                    let point = to_container.transform_point2(corner);
                    if !content.contains(point) { return Err(format!("固定标签溢出内容区：{}，字形点 {:?}，内容 {:?}", label.0, point, content)); }
                }
            }
            checked = true;
        }
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter()); }
    }
    Ok(checked)
}

fn verify_toolbars(world: &mut World) -> Result<bool, String> {
    let Some(toolbars) = author_toolbars(world) else { return Ok(false); };
    for ((container, bounds), title, list) in [
        (toolbars[0], "状态", visible(world, |_: &view::StateList| true)),
        (toolbars[1], "规则", visible(world, |_: &view::TransitionList| true)),
    ] {
        let Some(list) = list.and_then(|entity| ui_bounds(world, entity)) else { return Ok(false); };
        if bounds.max.y > list.min.y + 1. { return Err("状态或规则操作栏没有固定在滚动正文上方".into()); }
        let Some(label) = label_entity(world, container, title) else { return Ok(false); };
        if !verify_horizontal_label(world, label)? { return Ok(false); }
    }
    let mut first: Option<Vec2> = None;
    for (action, label) in [(Action::NewState,"新建"),(Action::EditState,"编辑"),(Action::DeleteState,"删除"),
        (Action::NewRule,"新建"),(Action::EditRule,"编辑"),(Action::DeleteRule,"删除")]
    {
        let Some(entity) = visible(world, |candidate: &Action| *candidate == action) else { return Ok(false); };
        if button_label(world, entity) != label { return Err("状态和规则工具条没有统一使用纯文字新建、编辑、删除".into()); }
        if !verify_horizontal_label(world, entity)? { return Ok(false); }
        let Some(node) = world.get::<ComputedNode>(entity) else { return Ok(false); };
        if let Some(size) = first {
            if (node.size() - size).abs().max_element() > 1. { return Err("状态和规则工具条按钮尺寸不一致".into()); }
        } else { first = Some(node.size()); }
    }
    Ok(true)
}

fn author_toolbars(world: &mut World) -> Option<[(Entity, Rect); 2]> {
    let [Some(states), Some(rules)] = [view::AuthorToolbar::States, view::AuthorToolbar::Rules]
        .map(|kind| visible(world, |toolbar: &view::AuthorToolbar| *toolbar == kind))
    else { return None; };
    Some([(states, ui_bounds(world, states)?), (rules, ui_bounds(world, rules)?)])
}

fn ui_bounds(world: &World, entity: Entity) -> Option<Rect> {
    let node = world.get::<ComputedNode>(entity)?;
    let transform = Affine2::from(*world.get::<UiGlobalTransform>(entity)?);
    if node.size().min_element() <= 0. { return None; }
    let rect = node.border_box();
    let mut bounds = Rect { min: Vec2::splat(f32::INFINITY), max: Vec2::splat(f32::NEG_INFINITY) };
    for point in [rect.min, Vec2::new(rect.max.x, rect.min.y), rect.max, Vec2::new(rect.min.x, rect.max.y)] {
        let point = transform.transform_point2(point);
        bounds.min = bounds.min.min(point); bounds.max = bounds.max.max(point);
    }
    Some(bounds)
}

fn contains_bounds(outer: Rect, inner: Rect) -> bool {
    // 统一比较真实渲染坐标，允许一物理像素取整；不复制逻辑像素宽度或列比例。
    (inner.min + Vec2::ONE).cmpge(outer.min).all() && (inner.max - Vec2::ONE).cmple(outer.max).all()
}

fn verify_dialog_layout(world: &mut World) -> Result<bool, String> {
    let Some(frame) = visible(world, |_: &view::DialogFrame| true) else { return Ok(false); };
    let Some(body) = visible(world, |_: &view::DialogBody| true) else { return Ok(false); };
    let Some(cancel) = visible(world, |action: &Action| *action == Action::Cancel) else { return Ok(false); };
    let Some(confirm) = visible(world, |action: &Action| *action == Action::Confirm) else { return Ok(false); };
    let Some(footer) = world.get::<ChildOf>(cancel).map(ChildOf::parent) else { return Ok(false); };
    if world.get::<ChildOf>(confirm).map(ChildOf::parent) != Some(footer) { return Err("弹框确认与取消没有共用操作栏".into()); }
    let [Some(frame), Some(body), Some(footer), Some(cancel), Some(confirm)] = [frame, body, footer, cancel, confirm]
        .map(|entity| ui_bounds(world, entity))
    else { return Ok(false); };
    if !contains_bounds(frame, body) || !contains_bounds(frame, footer)
        || !contains_bounds(footer, cancel) || !contains_bounds(footer, confirm)
    { return Err("弹框正文或操作按钮越过容器边界".into()); }
    if body.max.y > footer.min.y + 1. { return Err("弹框正文与底部操作栏重叠".into()); }
    if cancel.max.x > confirm.min.x + 1. || (cancel.min.y-confirm.min.y).abs() > 1.
        || (cancel.max.y-confirm.max.y).abs() > 1.
    { return Err("弹框确认与取消没有保持同排、分离排列".into()); }
    Ok(true)
}

fn verify_author_layout(world: &mut World) -> Result<bool, String> {
    let Some(workspace) = visible(world, |_: &view::AuthorWorkspace| true) else { return Ok(false); };
    let Some(states) = visible(world, |_: &view::StateList| true) else { return Ok(false); };
    let Some(rules) = visible(world, |_: &view::TransitionList| true) else { return Ok(false); };
    let (Some(states), Some(rules)) = (world.get::<ChildOf>(states).map(ChildOf::parent),
        world.get::<ChildOf>(rules).map(ChildOf::parent)) else { return Ok(false); };
    let [Some(workspace), Some(states), Some(rules)] = [workspace, states, rules]
        .map(|entity| ui_bounds(world, entity))
    else { return Ok(false); };
    if !contains_bounds(workspace, states) || !contains_bounds(workspace, rules) { return Err("状态或规则面板越过作者区边界".into()); }
    if states.max.x > rules.min.x + 1. || (states.min.y-rules.min.y).abs() > 1.
        || (states.max.y-rules.max.y).abs() > 1.
    { return Err("状态与规则面板没有保持顶底对齐、并排分离".into()); }
    let Some(preview) = visible(world, |_: &view::PreviewSection| true) else { return Ok(false); };
    let Some(host) = visible(world, |_: &view::ControllerPreviewHost| true) else { return Ok(false); };
    let Some(preview) = ui_bounds(world, preview) else { return Ok(false); };
    let Some(host) = ui_bounds(world, host) else { return Ok(false); };
    if !contains_bounds(preview, host) { return Err("真实模型预览越过属性栏预览区域".into()); }
    let overlap = workspace.intersect(preview).size();
    if overlap.min_element() > 1. { return Err("属性栏预览覆盖了中央作者区".into()); }
    let studio = world.resource::<Studio>();
    // 空筛选没有关系列；其余可见切换行仍核对共用网格布局。
    if studio.rule_kind == RuleKind::Transition && studio.definition.as_ref().is_some_and(|doc| doc.layers.iter()
        .any(|layer| layer.transitions.iter().any(|edge| studio.transition_visible(layer.kind, edge))))
    {
        return verify_relation_layout(world);
    }
    Ok(true)
}

fn route_columns(world: &World, entity: Entity) -> Result<Option<[Rect; 3]>, String> {
    let Some(children) = world.get::<Children>(entity) else { return Ok(None); };
    if children.len() != 5 { return Err("关系列没有保持源状态、规则、目标状态和两个箭头的独立单元".into()); }
    // 表头的箭头占位没有正文高度，只比较三个有内容的列，不能把合法空白当成未布局。
    let [Some(source), Some(rule), Some(target)] = [children[0], children[2], children[4]]
        .map(|entity| ui_bounds(world, entity))
    else { return Ok(None); };
    Ok(Some([source, rule, target]))
}

fn verify_relation_layout(world: &mut World) -> Result<bool, String> {
    let Some(labels) = visible(world, |_: &view::RouteLabels| true) else { return Ok(false); };
    let Some(header) = ui_bounds(world, labels) else { return Ok(false); };
    let Some(columns) = route_columns(world, labels)? else { return Ok(false); };
    for title in ["源状态", "规则", "目标状态"] {
        let Some(label) = label_entity(world, labels, title) else { return Ok(false); };
        if !verify_horizontal_label(world, label)? { return Ok(false); }
    }
    let rows = world.query::<(Entity, &view::RelationRow, &InheritedVisibility)>().iter(world)
        .filter(|(_, _, visibility)| visibility.get()).map(|(entity, row, _)| (entity, row.0, row.1.clone())).collect::<Vec<_>>();
    if rows.is_empty() { return Ok(false); }
    for (row, layer, edge) in rows {
        let Some(bounds) = ui_bounds(world, row) else { return Ok(false); };
        let Some(cells) = route_columns(world, row)? else { return Ok(false); };
        if header.max.y > bounds.min.y + 1. { return Err("关系列标题与关系卡片重叠".into()); }
        for index in 0..3 {
            if (columns[index].min.x-cells[index].min.x).abs() > 1.
                || (columns[index].max.x-cells[index].max.x).abs() > 1.
            { return Err("源状态、规则、目标状态没有与列标题对齐".into()); }
        }
        if cells.iter().any(|cell| !contains_bounds(bounds, *cell))
            || cells.windows(2).any(|pair| pair[0].max.x > pair[1].min.x + 1.)
        { return Err("关系卡片内部单元溢出或相互重叠".into()); }
        // 整条关系必须可辨识，不能只有中间规则有边框，留下两侧悬空文字。
        let node = world.get::<ComputedNode>(row).ok_or("关系卡片没有布局")?;
        let border = world.get::<BorderColor>(row).ok_or("关系卡片没有可见边框")?;
        if node.border.min_inset.min_element() <= 0. || node.border.max_inset.min_element() <= 0.
            || [border.top, border.right, border.bottom, border.left].iter().any(|color| color.alpha() <= 0.)
            || world.get::<BackgroundColor>(row).is_none_or(|color| color.0.alpha() <= 0.)
        { return Err("关系卡片的完整边框或背景不可见".into()); }
        let Some(target) = visible(world, |action: &Action| *action == Action::Target(layer, edge.clone())) else { return Ok(false); };
        let Some(target_bounds) = ui_bounds(world, target) else { return Ok(false); };
        if !contains_bounds(cells[2], target_bounds) || target_bounds.width() >= cells[2].width() - 1.
        { return Err("目标操作没有保持列内紧凑文字链接".into()); }
        if !verify_horizontal_label(world, target)? { return Ok(false); }
    }
    Ok(true)
}

fn edit_step(world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path) -> Result<bool, String> {
    let source = run.source.clone().unwrap_or_default();
    let target = run.target.clone().unwrap_or_default();
    let attack = state_id(world, ATTACK).unwrap_or_default();
    Ok(match run.stage {
        0 => {
            if world.resource::<DocumentContext>().scene_changing { return Ok(false); }
            let target = visible(world, |tab: &SceneEditorSidebarTabButton| tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets));
            click(world, &mut run.pending_click, window, target)
        }
        1 => {
            let Some(at) = fixed_blank_position(world) else { return Ok(false); };
            right_click(world, &mut run.right, window, at) && world.resource::<FileManagerState>().context_menu_open()
        }
        2 => file_action(world, run, window, FileAction::NewMenu),
        3 => file_action(world, run, window, FileAction::NewController),
        4 => {
            let Some(entity) = visible(world, |_: &FileNameInput| true) else { return Ok(false); };
            let Some(mut input) = world.get_mut::<EditableText>(entity) else { return Ok(false); };
            if input.value() == TITLE { true } else { if input.pending_edits.is_empty() { input.pending_edits.extend([TextEdit::SelectAll,TextEdit::Insert(TITLE.into())]); } false }
        }
        5 => file_action(world, run, window, FileAction::Confirm),
        6 => {
            if !ready(world) || !assets.join(NAME).is_file() { return Ok(false); }
            let def = world.resource::<Studio>().definition.as_ref().unwrap();
            if !def.layers.is_empty() || !def.parameters.is_empty() { return Err("新建状态机含有预置状态、参数或播放层".into()); }
            run.checks.insert("empty_new".into(), json!(true)); run.baseline = Some(proof(world)?); true
        }
        7 => action(world, run, window, Action::NewState),
        8 => field(world, Field::Name, "取消的新状态"),
        9 => return screenshot(world, run, "controller-state-dialog.png"),
        10 => action(world, run, window, Action::Cancel),
        11 => { if !ready(world) { return Ok(false); } unchanged(world, run)?; run.checks.insert("cancel_state".into(),json!(true)); action(world, run, window, Action::NewState) }
        12 => field(world, Field::Name, "待机"),
        13 => action(world, run, window, Action::ToggleInitial),
        14 => action(world, run, window, Action::Clip),
        15 => clip_receipt(world),
        16 => draft_has_clip(world) && action(world, run, window, Action::Confirm),
        17 => {
            if !ready(world) || state_count(world) != 1 { return Ok(false); }
            if proof(world)?.history.0 != run.baseline.as_ref().unwrap().history.0 + 1 { return Err("一次状态确认没有形成一笔历史".into()); }
            run.checks.insert("atomic_confirmation".into(),json!(true));
            action(world, run, window, Action::NewState)
        }
        18 => field(world, Field::Name, "走路"),
        19 => action(world, run, window, Action::Clip),
        20 => clip_receipt(world),
        21 => draft_has_clip(world) && action(world, run, window, Action::Confirm),
        22 => ready(world) && state_count(world) == 2 && remember_ids(world, run) && global_action(world, run, window, EditorAction::Undo),
        23 => ready(world) && state_count(world) == 1 && global_action(world, run, window, EditorAction::Redo),
        24 => { if !ready(world) || state_count(world) != 2 { return Ok(false); } run.checks.insert("global_history".into(),json!(true)); action(world, run, window, Action::NewState) }
        25 => field(world, Field::Name, ATTACK),
        26 => action(world, run, window, Action::Confirm),
        27 => ready(world) && state_count(world) == 3 && action(world, run, window, Action::NewState),
        28 => field(world, Field::Name, WRAP_PROBE),
        29 => action(world, run, window, Action::Confirm),
        30 => ready(world) && state_count(world) == 4 && action(world, run, window, Action::PickModel),
        31 => model_receipt(world),
        32 => {
            if !ready(world) || world.resource::<Studio>().definition.as_ref().unwrap().preview_model.as_deref() != Some(MODEL) { return Ok(false); }
            action(world, run, window, Action::State(LayerKind::Base, source.clone()))
        }
        33 => { run.baseline = Some(proof(world)?); action(world, run, window, Action::NewRule) }
        34 => action(world, run, window, Action::AddCondition),
        35 => action(world, run, window, Action::Cancel),
        36 => { if !ready(world) { return Ok(false); } unchanged(world, run)?; run.checks.insert("cancel_rule".into(),json!(true)); action(world, run, window, Action::NewRule) }
        37 => action(world, run, window, Action::AddCondition),
        38 => {
            if matches!(&world.resource::<Studio>().dialog, Some(Dialog::Rule(draft)) if draft.choosing_condition == Some(0)) { true }
            else { action(world, run, window, Action::ChooseCondition(0)) }
        }
        39 => action(world, run, window, Action::ConditionState(0, LayerKind::Base, source.clone())),
        40 => action(world, run, window, Action::Blend(true)),
        41 => field(world, Field::Seconds, "0.8"),
        42 => return screenshot(world, run, "controller-rule-dialog.png"),
        43 => action(world, run, window, Action::Confirm),
        44 => {
            if !ready(world) || !remember_ids(world, run) { return Ok(false); }
            let Some(edge) = authored_edge(world, run) else { return Ok(false); };
            if !edge.targets.is_empty() { return Err("新规则确认前被强制绑定目标".into()); }
            run.checks.insert("rule_before_target".into(),json!(true));
            let edge = run.edge.clone().unwrap();
            run.baseline = Some(proof(world)?);
            action(world, run, window, Action::Target(LayerKind::Base, edge))
        }
        45 => action(world, run, window, Action::TargetChoice(target.clone())),
        46 => matches!(&world.resource::<Studio>().dialog, Some(Dialog::Target(draft)) if draft.targets == [target.clone()]),
        47 => action(world, run, window, Action::Confirm),
        48 => {
            if !ready(world) || !authored_edge(world, run).is_some_and(|edge| edge.targets == [target.clone()]) { return Ok(false); }
            if !run.checks.contains_key("single_target_commit") {
                if proof(world)?.history.0 != run.baseline.as_ref().unwrap().history.0 + 1 {
                    return Err("目标确认没有形成一笔历史".into());
                }
                run.checks.insert("single_target_commit".into(), json!(true));
                run.baseline = Some(proof(world)?);
            }
            action(world, run, window, Action::Target(LayerKind::Base, run.edge.clone().unwrap()))
        }
        49 => {
            let Some(wrap) = state_id(world, WRAP_PROBE) else { return Ok(false); };
            if !matches!(&world.resource::<Studio>().dialog, Some(Dialog::Target(draft)) if draft.targets == [target.clone()])
                || !verify_target_choices(world, [&target, &attack, &wrap])? { return Ok(false); }
            run.checks.insert("existing_targets_only".into(),json!(true));
            run.checks.insert("wrapped_target_choices".into(), json!(true));
            return screenshot(world, run, "controller-target-dialog.png");
        }
        50 => action(world, run, window, Action::TargetChoice(attack.clone())),
        51 => {
            matches!(&world.resource::<Studio>().dialog, Some(Dialog::Target(draft)) if draft.targets == [attack])
                && action(world, run, window, Action::Cancel)
        }
        52 => {
            if !ready(world) || world.resource::<Studio>().dialog.is_some() { return Ok(false); }
            unchanged(world, run)?;
            run.checks.insert("cancel_retarget".into(),json!(true));
            if !verify_toolbars(world)? { return Ok(false); }
            run.checks.insert("uniform_toolbars".into(),json!(true)); global_action(world, run, window, EditorAction::Save)
        }
        53 => { if !ready(world) || proof(world)?.dirty { return Ok(false); } run.checks.insert("global_save".into(),json!(true)); true }
        _ => return capture(world, run),
    })
}

fn preview_layer(world: &World) -> Option<(Entity, &LayerStatus)> {
    let studio = world.resource::<Studio>();
    let rig = world.resource::<Playback>().rig?;
    let player = world.get::<ControllerBinding>(rig)?.player;
    let status = world.get::<ControllerStatus>(rig)?;
    if !world.resource::<Assets<ControllerAsset>>().get(&studio.asset).is_some_and(|asset| status.uses_definition(asset)) { return None; }
    Some((player, status.layers.iter().find(|layer| layer.kind == LayerKind::Base)?))
}

fn preview_pose(world: &mut World, player: Entity) -> Option<(Entity, f32)> {
    let (joint,y) = world.query::<(Entity,&AnimatedBy,&Name,&Transform)>().iter(world)
        .find_map(|(joint,owner,name,transform)| (owner.0 == player && name.as_str() == JOINT).then_some((joint,transform.translation.y)))?;
    world.query::<(&SkinnedMesh,&InheritedVisibility)>().iter(world)
        .any(|(skin,visibility)| visibility.get() && skin.joints.contains(&joint)).then_some((joint,y))
}

fn waiting_for_target(world: &World, run: &Run) -> bool {
    let Some((_, layer)) = preview_layer(world) else { return false; };
    let Some(rig) = world.resource::<Playback>().rig else { return false; };
    Some(&layer.state) == run.source.as_ref() && world.get::<ControllerStatus>(rig).is_some_and(|status| {
        status.requested_state.as_ref() == run.target.as_ref() && status.request_blocker.is_some()
    })
}

fn preview_layout(world: &mut World) -> Option<PreviewLayout> {
    let status = visible(world, |_: &view::CurrentStatus| true)?;
    let cancel = visible(world, |action: &Action| *action == Action::CancelRequest)?;
    let canvas = visible(world, |_: &AssetPreviewCanvas| true)?;
    Some(PreviewLayout {
        status: (status, ui_bounds(world, status)?),
        cancel: (cancel, ui_bounds(world, cancel)?),
        canvas: (canvas, ui_bounds(world, canvas)?),
    })
}

fn preview_step(world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path) -> Result<bool, String> {
    let source = run.source.clone().unwrap_or_default();
    let target = run.target.clone().unwrap_or_default();
    if let Some(expected) = &run.preview_layout {
        // 从第一次点击前开始逐帧检查真实画布，连短到无法截图的跳动也要检出。
        let Some(actual) = preview_layout(world) else { return Ok(false); };
        // 播放按钮改变会重建工具栏实体，但状态区、画布和取消按钮的位置仍须不动。
        if actual.status != expected.status || actual.canvas != expected.canvas || actual.cancel.1 != expected.cancel.1 {
            return Err(format!("点播时预览布局发生变化：{expected:?} → {actual:?}"));
        }
        let label = world.get::<Text>(expected.status.0).ok_or("预览状态文字丢失")?;
        if label.0.contains("请求：") || (run.stage >= 10 && label.0.contains("等待：")) {
            return Err(format!("点播时出现多余的请求提示：{}", label.0));
        }
        if run.stage >= 10 && world.get::<bevy::ui::InteractionDisabled>(actual.cancel.0).is_none() {
            return Err("直接切换短暂启用了取消请求".into());
        }
    }
    Ok(match run.stage {
        0 => { world.write_message(OpenManagedFile {path:assets.join(NAME)}); true }
        1 => {
            if !ready(world) || !remember_ids(world,run) { return Ok(false); }
            if !preview_layer(world).is_some_and(|(_, layer)| Some(&layer.state) == run.source.as_ref()) { return Ok(false); }
            let Some(layout) = preview_layout(world) else { return Ok(false); };
            if world.get::<bevy::ui::InteractionDisabled>(layout.cancel.0).is_none() { return Err("无请求时取消按钮仍可点击".into()); }
            run.preview_layout.get_or_insert(layout);
            run.baseline = Some(proof(world)?);
            let source = run.source.clone().unwrap();
            action(world,run,window,Action::State(LayerKind::Base,source))
        }
        2 => preview_layer(world).is_some_and(|(_,layer)| Some(&layer.state) == run.source.as_ref())
            && action(world,run,window,Action::LayerPlayback(LayerKind::Base,target.clone())),
        3 => {
            if !waiting_for_target(world, run) { return Ok(false); }
            if world.resource::<Studio>().rule_target.as_ref() != run.target.as_ref() { return Err("等待条件时丢失点击目标".into()); }
            let layout = run.preview_layout.as_ref().unwrap();
            let label = world.get::<Text>(layout.status.0).unwrap();
            if !label.0.contains("等待：走路") || !label.0.contains("尚未提供") { return Ok(false); }
            let cancel = preview_layout(world).ok_or("取消按钮不可见")?.cancel.0;
            if world.get::<bevy::ui::InteractionDisabled>(cancel).is_some() { return Err("等待切换时取消按钮不可用".into()); }
            if !run.screenshots.contains_key("controller-waiting.png") && !screenshot(world, run, "controller-waiting.png")? { return Ok(false); }
            run.checks.insert("condition_wait".into(),json!(true)); action(world,run,window,Action::PreviewInputs)
        }
        4 => action(world,run,window,Action::InputActivity(LayerKind::Base,source.clone())),
        5 => action(world,run,window,Action::Confirm),
        6 => waiting_for_target(world, run)
            && action(world,run,window,Action::PreviewInputs),
        7 => action(world,run,window,Action::InputActivity(LayerKind::Base,source.clone())),
        8 => action(world,run,window,Action::Confirm),
        9 => {
            let Some((player,layer)) = preview_layer(world) else { return Ok(false); };
            if Some(&layer.state) != run.target.as_ref() { return Ok(false); }
            if layer.blend_progress < 1. {
                if layer.transition.as_ref() != run.edge.as_ref() { return Err("实时点击未采用作者创建的规则".into()); }
                let progress = layer.blend_progress;
                let two_weights = world.get::<AnimationPlayer>(player).is_some_and(|player| player.playing_animations()
                    .filter(|(_,clip)| (0.02..0.98).contains(&clip.weight())).count() == 2);
                if two_weights && run.blend_seconds.is_none() {
                    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
                    let (at,first_progress) = *run.first_mix.get_or_insert((now,progress));
                    if progress - first_progress >= 0.15 { run.blend_seconds = Some((now-at)/f64::from(progress-first_progress)); }
                }
                if active_rules_text(world).is_some_and(|text| text.contains("切换规则：待机 → 走路")) {
                    run.checks.insert("active_transition_feedback".into(), json!(true));
                }
                return Ok(false);
            }
            if run.blend_seconds.is_none() { return Err("没有观察到两段动画的真实中间混合权重".into()); }
            let Some((joint,y)) = preview_pose(world,player) else { return Ok(false); };
            if let Some((first_joint,first_y)) = run.first_pose && first_joint == joint {
                let delta = (y-first_y).abs(); if delta <= 0.02 { return Ok(false); }
                run.pose_delta = Some(delta); run.checks.insert("condition_resume".into(),json!(true)); true
            } else { run.first_pose = Some((joint,y)); false }
        }
        10 => {
            // 等过交接完成后的多帧，证明规则提示可持续查看，而非仅在混合瞬间出现。
            if run.since.elapsed() < Duration::from_secs(2) { return Ok(false); }
            if !active_rules_text(world).is_some_and(|text| text.contains("切换规则：待机 → 走路 · 已完成")) {
                return Err("切换完成后没有保留最近一次规则".into());
            }
            if !screenshot(world, run, "controller-transition-completed.png")? { return Ok(false); }
            run.checks.insert("completed_transition_feedback".into(), json!(true)); true
        }
        11 => {
            action(world,run,window,Action::LayerPlayback(LayerKind::Base,target.clone()))
        }
        12 => {
            if world.resource::<Studio>().playing { return Ok(false); }
            if !active_rules_text(world).is_some_and(|text| text.contains("切换规则：无")) { return Ok(false); }
            run.checks.insert("stopped_transition_feedback".into(), json!(true)); true
        }
        // 无片段状态仍走普通直接切换；带片段的其他行则按用户要求同时播放。
        13 => state_id(world, WRAP_PROBE).is_some_and(|id| action(world,run,window,Action::LayerPlayback(LayerKind::Base,id))),
        14 => {
            let direct = state_id(world, WRAP_PROBE);
            if !preview_layer(world).is_some_and(|(_,layer)| Some(&layer.state) == direct.as_ref() && layer.blend_progress == 1. && layer.transition.is_none()) { return Ok(false); }
            run.checks.insert("direct".into(),json!(true)); unchanged(world,run)?;
            if !active_rules_text(world).is_some_and(|text| text.contains("切换规则：无")) { return Ok(false); }
            run.checks.insert("inactive_transition_feedback".into(), json!(true));
            run.checks.insert("stable_preview_layout".into(),json!(true));
            run.checks.insert("document_unchanged".into(),json!(true)); true
        }
        _ => return capture(world,run),
    })
}

fn delete_step(world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path) -> Result<bool, String> {
    let path = assets.join(NAME);
    Ok(match run.stage {
        0 => { let tab = visible(world, |tab:&SceneEditorSidebarTabButton| tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)); click(world,&mut run.pending_click,window,tab) }
        1 => { world.resource_mut::<EditorProjectFileCatalog>().request_folder("assets")?; world.write_message(OpenManagedFile {path}); true }
        2 => {
            if !ready(world) || proof(world)?.dirty || !world.resource::<ProjectBrowserState>().assets_visible() { return Ok(false); }
            let catalog = world.resource::<EditorAssetCatalog>();
            let Some(index) = catalog.entries.iter().position(|entry| entry.asset_path == NAME) else { return Ok(false); };
            let row = visible(world, |row:&SceneEditorAssetRow| row.entry_index == Some(index));
            let Some(at) = row.and_then(|row| world.get::<UiGlobalTransform>(row)).map(|t| t.translation.as_dvec2()) else { return Ok(false); };
            if !right_click(world,&mut run.right,window,at) { return Ok(false); }
            let selection = &world.resource::<FixedFileSelection>().selected;
            if selection.len() != 1 || selection.first().is_none_or(|selected| path_key(selected) != path_key(&path)) { return Err("文件回收没有选中本轮状态机".into()); }
            true
        }
        3 => file_action(world,run,window,FileAction::Delete),
        4 => file_action(world,run,window,FileAction::Confirm),
        5 => {
            let files = world.resource::<FileManagerState>();
            let Some(receipt) = files.receipts().rfind(|r| r.kind == FileOperationKind::Delete) else { return Ok(false); };
            if let Some(error) = &receipt.error { return Err(error.clone()); }
            if path.exists() || !receipt.change_for(&path).is_some_and(|(change,_)| !change.source_retained) { return Err("回收回执与磁盘状态不符".into()); }
            !world.resource::<DocumentState>().tabs().any(|tab| tab.path == NAME)
        }
        _ => return capture(world,run),
    })
}

fn step(world: &mut World, run: &mut Run, window: Entity) -> Result<bool, String> {
    let assets = run.work.join("project/assets");
    let context = world.get_resource::<FileManagerState>().is_some_and(|files| files.service_context() != 0);
    let matches = world.get_resource::<EditorProjectFileCatalog>().and_then(|c| c.asset_root())
        .map(platform_path).is_some_and(|root| root == platform_path(&assets));
    if !world.resource::<DocumentContext>().open || !context || !matches { return Ok(false); }
    let edge = run.edge.clone().unwrap_or_default();
    match run.phase.as_str() {
        "edit" => edit_step(world,run,window,&assets),
        "preview" => preview_step(world,run,window,&assets),
        "delete" => delete_step(world,run,window,&assets),
        "player" => player::step(world, run, window, &assets),
        "composition" | "composition-reopen" => composition::step(world, run, window, &assets),
        "directional" | "directional-reopen" => composition::directional::step(world, run, window, &assets),
        "graph" | "graph-reopen" => composition::graph::step(world, run, window, &assets),
        _ => Ok(match run.stage {
            0 => { world.write_message(OpenManagedFile {path:assets.join(NAME)}); true }
            1 => {
                if !ready(world) || !remember_ids(world,run) { return Ok(false); }
                let source = run.source.clone().unwrap();
                action(world,run,window,Action::State(LayerKind::Base,source))
            }
            2 => action(world,run,window,Action::Edge(LayerKind::Base,edge)),
            3 => verify_toolbars(world)?,
            _ => return capture(world,run),
        }),
    }
}

fn capture(world: &mut World, run: &mut Run) -> Result<bool, String> {
    if run.phase != "delete" {
        if !verify_author_layout(world)? { return Ok(false); }
        run.checks.insert("author_layout".into(), json!(true));
    }
    run.shot = evidence::capture(world,&mut run.capture,&run.work.join(format!("controller-{}.png",run.phase)))?;
    Ok(false)
}

fn drive(world: &mut World) {
    world.resource_scope(|world,mut run:Mut<Run>| {
        if run.stage == usize::MAX { return; }
        let Some(window) = world.query_filtered::<Entity,With<PrimaryWindow>>().iter(world).next() else { return; };
        let error = if run.since.elapsed() > Duration::from_secs(35) {
            // 区分资源反复换代、绑定未采用和窗口控件等待，不把播放器故障误诊为按钮超时。
            let layout = preview_layout(world);
            let labels = active_rules_text(world);
            let preview = world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewState>()
                .and_then(|preview| preview.model.as_ref().map(|model| (model.generation, &preview.status)));
            let playback = world.resource::<Playback>();
            let status = playback.rig.and_then(|entity| world.get::<ControllerStatus>(entity));
            Some(format!("状态机 {} 阶段步骤 {} 超时；控制器 {:?}；文档 {:?}；按钮 {:?}；场景 {preview:?}；模型代次 {:?}；根 {:?}；播放器 {:?}；预览 {:?}；布局 {layout:?}；规则 {labels:?}；回执 {status:?}",
                run.phase,run.stage,world.resource::<Studio>().notice,world.resource::<DocumentState>().current().map(|doc| (&doc.path,&doc.status)),
                run.pending_click,playback.generation,playback.rig,playback.player,playback.notice))
        } else { match step(world,&mut run,window) { Ok(true) => {run.stage+=1;run.since=Instant::now();None} Ok(false) => None,Err(error) => Some(error) } };
        if error.is_none() && run.shot.is_none() { return; }
        let native = world.get::<Window>(window).map(|w| json!({"pid":std::process::id(),"title":w.title,"visible":w.visible}));
        let mut report = json!({"passed":error.is_none(),"error":error,"stage":run.stage,"window":native,
            "screenshot":run.shot,"screenshots":run.screenshots,"checks":run.checks,
            "blend":run.blend_seconds.map(|s|json!({"edge":run.edge,"observed_seconds":s})),
            "pose":run.pose_delta.map(|d|json!({"joint":JOINT,"translation_y_delta":d})),
            "native_os_input_verified":false,"asset_picker_input":"原选择按钮与生产选片回执；未覆盖系统文件对话框"});
        for key in ["direct","condition_wait","condition_resume","document_unchanged"] { report[key] = run.checks.get(key).cloned().unwrap_or(json!(false)); }
        let saved = evidence::report(&run.work.join(format!("controller-{}.json",run.phase)),&report);
        run.stage=usize::MAX;
        world.write_message(if error.is_none() && saved.is_ok() {AppExit::Success} else {AppExit::error()});
    });
}
