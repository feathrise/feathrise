//! 在同一对共享网格实例上，走内容树多选、冲突取消、名称互换与新进程重开。

use super::*;
use crate::{
    standalone::{glb_tree_validation, validation_fixture::ui_visible},
    ui::{
        asset_preview::{
            batch_rename_ui::{BatchRenameAction as Action, RenameConflict, RenameOriginal, RenameRow},
            structure_edits::batch_rename::{BatchRename, RenameStage},
        },
        file_manager_validation::replace_validation_field,
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
    },
};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind}, request::GlbTreeSelection, resources::{Edit, StructureOrigin},
};

const PAIR: [(usize, &str, &str); 2] = [(49, "HeroMesh", "HeroTwin"), (51, "HeroTwin", "HeroMesh")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    First, PressCtrl, Second, Menu, Open, Type(usize), Check, Conflict, Cancel, Cancelled,
    Preview, Apply, Result,
}

fn item(id: usize) -> ContentItem {
    ContentItem { kind: ContentKind::Node, id }
}

pub(super) fn matches_names(s: &Session, swapped: bool) -> bool {
    let doc = &s.document;
    let raw = doc.source_structure().json();
    PAIR.iter().all(|&(id, before, after)| {
        let name = if swapped { after } else { before };
        doc.nodes.get(id).is_some_and(|node| node.name == name) && raw["nodes"][id]["name"] == name
            && raw["nodes"][id]["mesh"] == 0 && raw["nodes"][id]["skin"] == 0
    }) && doc.clips.first().is_some_and(|clip| clip.channels.iter().any(|channel|
        channel.path == "weights" && channel.node == 49 && channel.node_name == doc.nodes[49].name))
}

/// 菜单与预检表共用真实字形的裁剪检查，不能以已排版的文字外壳代替可见内容。
fn label_bounds(world: &World, label: Entity) -> Option<Rect> {
    let bounds = crate::ui::list_layout::glyph_bounds_from(world, label, 0)?;
    if world.get::<bevy::ui::CalculatedClip>(label)
        .is_some_and(|clip| !clip.contains_point(bounds.min) || !clip.contains_point(bounds.max)) {
        return None;
    }
    Some(bounds)
}

fn menu_label(world: &World, window: Entity, button: Entity) -> Option<String> {
    if !ui_visible(world, button) || world.get::<InteractionDisabled>(button).is_some() { return None; }
    let label = world.get::<Children>(button)?.iter().find(|&child| world.get::<Text>(child).is_some())?;
    let text = world.get::<Text>(label)?;
    let shaped = world.get::<TextLayoutInfo>(label)?;
    let bounds = label_bounds(world, label)?;
    let row = crate::ui::list_layout::physical_rect(world.get::<ComputedNode>(button)?, world.get::<UiGlobalTransform>(button)?);
    let view = row.intersect(Rect::from_corners(Vec2::ZERO, world.get::<Window>(window)?.physical_size().as_vec2()));
    // 英文空格没有墨迹。首帧菜单宽度、翻译和字形图集可能尚未就绪，等末尾省略号也完整出现。
    if text.0 != world.get_resource::<EditorLocale>()?.text("glb.rename.action")
        || shaped.glyphs.iter().any(|g| g.line_index != 0)
        || shaped.glyphs.iter().filter(|g| g.atlas_info.rect.size().min_element() > 0.).count()
            < text.0.chars().filter(|c| !c.is_whitespace()).count()
        || !view.contains(bounds.min) || !view.contains(bounds.max) { return None; }
    Some(text.0.clone())
}

fn panel_label<T: Component>(world: &mut World, matches: impl Fn(&T) -> bool) -> Option<String> {
    let label = visible(world, matches)?;
    label_bounds(world, label)?;
    Some(world.get::<Text>(label)?.0.clone())
}

fn table(world: &mut World, conflict: bool) -> Option<Value> {
    let batch = world.resource::<BatchRename>();
    let expected = if conflict { RenameStage::Editing } else { RenameStage::Ready };
    if batch.stage() != expected || !batch.checked() || batch.len() != 2 { return None; }
    let mut evidence = Vec::new();
    for (id, old, new) in PAIR {
        let row = (0..2).find_map(|i| batch.row(i).filter(|row| row.item == item(id)))?;
        let target = if conflict && id == 51 { old } else { new };
        if row.old_name != old || row.new_name != target || row.conflict.is_some() != (conflict && id == 49) {
            return None;
        }
        evidence.push(json!([row.item.id, row.old_name, row.new_name]));
    }
    for (id, old, new) in PAIR {
        let original = panel_label(world, |label: &RenameOriginal| label.0 == item(id))?;
        let field = visible(world, |row: &RenameRow| row.0 == item(id))?;
        let target = if conflict && id == 51 { old } else { new };
        if !original.contains(old) || !ui_visible(world, field)
            || world.get::<EditableText>(field)?.value() != target { return None; }
    }
    let button = laid_out(world, |action: &Action| *action == Action::Apply, true)?;
    if world.get::<InteractionDisabled>(button).is_some() != conflict { return None; }
    if conflict {
        let reason = panel_label(world, |label: &RenameConflict| label.0 == item(49))?;
        return (!reason.trim().is_empty()).then_some(json!(reason));
    }
    Some(Value::Array(evidence))
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, phase: Phase) -> Result<Option<Stage>, String> {
    use Phase::*;
    let source = run.assets.join(skin::PATH);
    let state = world.resource::<AnimationEditorState>();
    let Some(s) = state.sessions.get(&source).filter(|_| !state.busy()) else { return Ok(None); };
    let batch = world.resource::<BatchRename>();
    let retry = run.steps.contains_key("rename_cancel");
    if phase != Result && (!matches_names(s, false) || s.dirty() || s.cursor != 0 || !s.history.is_empty()) {
        return Err("批量改名尚未确认，文档或历史已变化".into());
    }
    let next = match phase {
        First | Second => {
            let id = if phase == First { 49 } else { 51 };
            if run.object_pointer.is_none() && gltf_tree::validation_node_row(world, id)
                .is_none_or(|row| !ui_visible(world, row)) {
                skin::collapse_skeleton(world, run, window);
                return Ok(None);
            }
            if !glb_tree_validation::select_item(world, &mut run.object_pointer, item(id))? { return Ok(None); }
            if phase == First {
                // 先等第一次单击的释放生效，第二行从按下到释放都保持 Ctrl。
                PressCtrl
            } else {
                Menu
            }
        }
        PressCtrl => {
            let pick = world.resource::<GlbTreeSelection>();
            if !pick.contains(&source, item(49)) || pick.contains(&source, item(51)) { return Ok(None); }
            object_copy::control(world, window, ButtonState::Pressed);
            Second
        }
        Menu => {
            let pick = world.resource::<GlbTreeSelection>();
            if pick.projecting || pick.visible_count() != Some(2) || !PAIR.iter().all(|&(id, ..)| pick.contains(&source, item(id))) { return Ok(None); }
            if world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ControlLeft) {
                object_copy::control(world, window, ButtonState::Released);
                return Ok(None);
            }
            let Some(row) = gltf_tree::validation_node_row(world, 51) else { return Ok(None); };
            if !author::tree_menu(world, run, window, row)? { return Ok(None); }
            Open
        }
        Open => {
            let button = visible_action_for_validation(world, SceneMenuAction::BatchRename);
            if run.click.is_none() {
                let Some(label) = button.and_then(|b| menu_label(world, window, b)) else { return Ok(None); };
                if !run.steps.contains_key("rename_menu") {
                    if !capture(world, run, "rename-menu.png")? { return Ok(None); }
                    run.steps.insert("rename_menu".into(), json!(label));
                    return Ok(None);
                }
            }
            if !click_entity(world, run, window, button) { return Ok(None); }
            Type(0)
        }
        Type(index) => {
            if batch.stage() != RenameStage::Editing || batch.len() != 2 { return Ok(None); }
            let (id, _, name) = PAIR[index];
            let Some(input) = visible(world, |row: &RenameRow| row.0 == item(id)) else { return Ok(None); };
            if !replace_validation_field(world, &mut run.click, &mut run.field_step, window, input, name) {
                return Ok(None);
            }
            run.field_step = 0;
            if index == 0 && retry { Type(1) } else { Check }
        }
        Check => {
            if !click(world, run, window, |action: &Action| *action == Action::Check) { return Ok(None); }
            if retry { Preview } else { Conflict }
        }
        Conflict | Preview => {
            let conflict = phase == Conflict;
            let Some(proof) = table(world, conflict) else { return Ok(None); };
            let (key, image) = if conflict { ("rename_conflict", "rename-conflict.png") }
                else { ("rename_preview", "rename-preview.png") };
            if !capture(world, run, image)? { return Ok(None); }
            run.steps.insert(key.into(), proof);
            if conflict { Cancel } else { Apply }
        }
        Cancel | Apply => {
            let target = if phase == Cancel { Action::Cancel } else { Action::Apply };
            if !click(world, run, window, |action: &Action| *action == target) { return Ok(None); }
            if phase == Cancel { Cancelled } else { Result }
        }
        Cancelled => {
            if batch.stage() != RenameStage::Closed
                || !skin::source_unchanged(run, "取消批量重命名时源文件已变化")? { return Ok(None); }
            run.steps.insert("rename_cancel".into(), json!(s.cursor));
            First
        }
        Result => {
            let reopen = run.character_mode.as_deref() == Some("reopen");
            if let Some(error) = batch.error() { return Err(error.into()); }
            if batch.stage() != RenameStage::Closed { return Ok(None); }
            // 后台已结单且对话框关闭，拒绝或过期不会再补发成功回执。
            if s.dirty() == reopen || !matches_names(s, true) {
                return Err(format!("未采用共享网格的名称互换：{}", state.status));
            }
            if reopen {
                if s.cursor != 0 || !s.history.is_empty() || s.transfer_dirty() || state.glb_publication_sequence != 0 {
                    return Err("新进程继承了改名历史或重新发布了 GLB".into());
                }
                run.steps.insert("rename_reopened_history".into(), json!([s.cursor, s.history.len()]));
            } else if s.cursor != 1 || !s.transfer_dirty()
                || !matches!(s.history.as_slice(), [Edit::Structure { origin: StructureOrigin::BatchRename, .. }]) {
                return Err("批量重命名未进入单笔结构历史".into());
            }
            if world.resource::<AssetPreviewState>().displayed_model_document(&s.document).is_none() { return Ok(None); }
            if !gltf_tree::validation_tree_settled(world, &source) { return Ok(None); }
            let Some(index) = gltf_tree::validation_file_index(world, &source) else { return Ok(None); };
            let mut rows = Vec::new();
            for (id, _, expected) in PAIR {
                let Some(row) = index.node_row(id).and_then(|raw| index.get(raw)) else { return Ok(None); };
                if row.index != id || row.name != expected { return Ok(None); }
                rows.push(json!([row.index, row.name]));
            }
            let Some((path, labels)) = gltf_tree::validation_rows(world) else { return Ok(None); };
            // 互换前后名称集合相同。除了目录编号，还要核对裁剪范围内实际绘制的两行先后次序。
            let position = |name: &str| labels.iter().position(|text| text == name);
            let Some((first, second)) = position(PAIR[0].2).zip(position(PAIR[1].2)) else { return Ok(None); };
            if path != skin::PATH || first >= second || PAIR.iter().any(|&(id, ..)|
                gltf_tree::validation_node_row(world, id).is_none_or(|row| !ui_visible(world, row))) {
                return Ok(None);
            }
            let (key, image) = if reopen { ("rename_reopened", "reopen.png") }
                else { ("rename_result", "rename-result.png") };
            if !capture_canvas(world, run, image, evidence::Region::Renamed)? { return Ok(None); }
            run.steps.insert(key.into(), Value::Array(rows));
            return Ok(Some(if reopen { Stage::Complete } else { Stage::Character(super::Step::Undo) }));
        }
    };
    Ok(Some(Stage::Character(super::Step::Rename(next))))
}
