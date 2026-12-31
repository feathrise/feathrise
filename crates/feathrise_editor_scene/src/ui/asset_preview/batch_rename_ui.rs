//! 独立 GLB 内容树的改名预览。只提交本次面板的可见输入，整批校验与历史由文档任务处理。
use super::structure_edits::batch_rename::{BatchRename, RenameAction, RenameDispatch, RenameStage};
use crate::{SceneEditorSystemSet, components::SceneEditorRoot, ui::scene::FONT_PATH, workbench::WorkbenchFloatingPanel};
use bevy::{input::mouse::MouseWheel, input_focus::InputFocus, prelude::*, text::EditableText,
    ui::{FocusPolicy, InteractionDisabled, RelativeCursorPosition}};
#[cfg(any(test, feature = "validation"))]
use feathrise_editor_animation_model::data::ContentItem;
use feathrise_editor_core::{EditorSettings, EditorTextInput, EditorTextInputGuard, editor_scroll_delta};
use feathrise_editor_documents_model::ui_layout::input_pending;
use feathrise_editor_ui::{self as ui, EditorButtonClick, colors, continuous_list, data_table, localization::EditorLocale};
use std::ops::Range;

mod panel;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchRenameAction { Affix, Check, Apply, Cancel }

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchRenameField { Prefix, Suffix, Name(usize) }

// 普通编辑按 Slot 和输入字段定位行。只有回归检查需要反查 GLB 原编号。
#[cfg(any(test, feature = "validation"))]
#[derive(Component)]
pub(crate) struct RenameRow(pub ContentItem);
#[cfg(feature = "validation")]
#[derive(Component)]
pub(crate) struct RenameOriginal(pub ContentItem);
// 冲突提示清空依赖 With<RenameConflict>，普通构建也必须保留这个标记。
#[derive(Component)]
pub(crate) struct RenameConflict(#[cfg(feature = "validation")] pub ContentItem);

#[derive(Component)]
struct Panel { ticket: u64, locale: EditorLocale, font: Handle<Font> }
#[derive(Component)]
struct Status;
#[derive(Component)]
struct Viewport;
#[derive(Component)]
struct List { table: Entity }
#[derive(Component)]
struct Slot(usize);

const PITCH: f32 = 38.;

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (
        input.in_set(SceneEditorSystemSet::Input).before(RenameDispatch),
        (mount, sync).chain().in_set(SceneEditorSystemSet::Presentation),
    ));
}

fn input(
    batch: Res<BatchRename>, panel: Query<&Panel>,
    fields: Query<(&BatchRenameField, Ref<EditableText>)>,
    buttons: Query<(&BatchRenameAction, &EditorButtonClick), (Changed<EditorButtonClick>, Without<InteractionDisabled>)>,
    mut actions: MessageWriter<RenameAction>, guard: Option<Res<EditorTextInputGuard>>,
    mut wheels: MessageReader<MouseWheel>, settings: Option<Res<EditorSettings>>,
    mut viewport: Query<(&RelativeCursorPosition, &ComputedNode, &mut ScrollPosition), With<Viewport>>,
) {
    let ticket = batch.ticket();
    let delta = wheels.read().map(|e| editor_scroll_delta(settings.as_deref(), e.unit, e.y, PITCH)).sum::<f32>();
    if !panel.single().is_ok_and(|panel| panel.ticket == ticket) { return; }
    let mut clicked = None;
    for (action, click) in &buttons {
        if !click.is_clicked() { continue; }
        if *action == BatchRenameAction::Cancel {
            actions.write(RenameAction::Cancel { ticket });
            return;
        }
        clicked = Some(*action);
    }
    if !matches!(batch.stage(), RenameStage::Editing | RenameStage::Ready) { return; }
    // 同帧逐行提交后再派发预检。编辑会撤销 Ready，不能用旧的冲突结论提交新值。
    let (mut prefix, mut suffix) = (String::new(), String::new());
    let mut pending = false;
    for (key, field) in &fields {
        // 首轮文字处理后仍可能有新编辑或未完成的粘贴。不能按旧值预检或确认后回收该行。
        if input_pending(&field) {
            pending = true;
            continue;
        }
        match *key {
            BatchRenameField::Name(row) if field.is_changed() => {
                if batch.row(row).is_some_and(|r| field.value() != r.new_name.as_str()) {
                    actions.write(RenameAction::Edit { ticket, row, name: field.value().to_string() });
                }
            }
            BatchRenameField::Prefix if clicked == Some(BatchRenameAction::Affix) => prefix = field.value().to_string(),
            BatchRenameField::Suffix if clicked == Some(BatchRenameAction::Affix) => suffix = field.value().to_string(),
            _ => {}
        }
    }
    if pending || guard.is_some_and(|g| g.block_shortcuts) { return; }
    if delta != 0. && let Ok((cursor, node, mut scroll)) = viewport.single_mut() && cursor.cursor_over() {
        let maximum = (node.content_size().y - node.size().y).max(0.) * node.inverse_scale_factor();
        scroll.y = (scroll.y + delta).clamp(0., maximum);
    }
    let action = match clicked {
        Some(BatchRenameAction::Affix) => RenameAction::Affix { ticket, prefix, suffix },
        Some(BatchRenameAction::Check) => RenameAction::Check { ticket },
        Some(BatchRenameAction::Apply) if batch.stage() == RenameStage::Ready => RenameAction::Apply { ticket },
        _ => return,
    };
    actions.write(action);
}

fn mount(
    mut commands: Commands, batch: Res<BatchRename>, locale: Option<Res<EditorLocale>>,
    roots: Query<Entity, With<SceneEditorRoot>>, panels: Query<(Entity, &Panel)>,
    assets: Option<Res<AssetServer>>, mut focus: Option<ResMut<InputFocus>>,
    fields: Query<(), With<BatchRenameField>>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    let open = batch.stage() != RenameStage::Closed;
    if let Ok((entity, panel)) = panels.single() {
        if open && panel.ticket == batch.ticket() && panel.locale == locale { return; }
        if let Some(focus) = focus.as_deref_mut() && focus.get().is_some_and(|id| fields.contains(id)) {
            focus.clear();
        }
        commands.entity(entity).despawn();
    }
    if open && let (Ok(root), Some(assets)) = (roots.single(), assets) {
        panel::spawn(&mut commands, root, feathrise_editor_core::editor_font(&assets, FONT_PATH), batch.ticket(), locale);
    }
}

#[derive(Default)]
struct Displayed {
    list: Option<Entity>,
    rows: Range<usize>,
    revision: u64,
}

fn sync(
    mut commands: Commands, mut shown: Local<Displayed>, batch: Res<BatchRename>,
    panels: Query<&Panel>, mut status: Query<&mut Text, With<Status>>,
    mut views: Query<(&ComputedNode, &UiGlobalTransform, &mut ScrollPosition), With<Viewport>>,
    mut lists: Query<(Entity, &List, &mut Node, &ComputedNode, &UiGlobalTransform)>,
    slots: Query<(Entity, &Slot)>, mut conflicts: Query<&mut Text, (With<RenameConflict>, Without<Status>)>,
    mut buttons: Query<(Entity, &BatchRenameAction, &mut EditorButtonClick, Has<InteractionDisabled>)>,
    mut focus: Option<ResMut<InputFocus>>, fields: Query<(&BatchRenameField, &EditableText)>,
) {
    let (Ok(panel), Ok(mut status), Ok((viewport, view_at, mut scroll)), Ok((entity, list, mut node, layout, at))) =
        (panels.single(), status.single_mut(), views.single_mut(), lists.single_mut()) else { return; };
    let view_height = viewport.size().y * viewport.inverse_scale_factor();
    let changed = shown.list != Some(entity) || shown.revision != batch.revision();
    let editable = matches!(batch.stage(), RenameStage::Editing | RenameStage::Ready);
    if changed {
        let message = batch.error().unwrap_or(match batch.stage() {
            RenameStage::Preparing => "正在读取所选名称",
            RenameStage::Checking => "正在预检重命名",
            RenameStage::Applying => "正在批量重命名",
            RenameStage::Ready => "预检通过，可确认改名",
            _ => "修改新名称后请预检",
        });
        let text = panel.locale.editor_notice(message).into_owned();
        let text = if editable {
            panel.locale.format("glb.rename.summary", &[("count", batch.len().to_string()), ("status", text)])
        } else { text };
        if status.0 != text { status.0 = text; }
        for (id, key, mut click, disabled) in &mut buttons {
            let allow = match key {
                BatchRenameAction::Apply => batch.stage() == RenameStage::Ready,
                BatchRenameAction::Cancel => true,
                _ => editable,
            };
            if allow == disabled {
                click.invalidate();
                if allow { commands.entity(id).remove::<InteractionDisabled>(); }
                else { commands.entity(id).insert(InteractionDisabled); }
            }
        }
        if !batch.checked() {
            for mut conflict in &mut conflicts {
                if !conflict.0.is_empty() { conflict.0.clear(); }
            }
        }
        // 后台拥有行表时保持滚动长度，回执可直接回到原来的位置。
        if editable {
            let height = continuous_list::content_height(batch.len(), 1, PITCH, 0.);
            if node.height != px(height) { node.height = px(height); }
            // 冲突行号由预检任务带回。即使只有最后一行有问题，也无需在主线程遍历整表。
            if let Some(first) = batch.first_conflict() {
                let top = first as f32 * PITCH;
                let view = Rect::new(0., scroll.y, 1., scroll.y + view_height);
                let item = Rect::new(0., top, 1., top + PITCH);
                let delta = crate::ui::list_layout::visible_delta(view, item);
                scroll.y = (scroll.y + delta).clamp(0., (height - view_height).max(0.));
            }
        }
    }
    let start = continuous_list::first_visible(layout, at, viewport, view_at, &scroll, 1, PITCH, batch.len());
    let capacity = continuous_list::pool_capacity(view_height, 1, PITCH);
    let rows = start..start.saturating_add(capacity).min(batch.len());
    if !changed && shown.rows == rows { return; }
    // 输入改一个字不重建字段。仅回执替换旧值或滚动移出视区时回收，保持焦点和输入法上下文。
    let rebind = changed && batch.checked();
    let recycle = |key: &BatchRenameField| matches!(key, BatchRenameField::Name(index) if rebind || !rows.contains(index));
    // 拖动公共滚动条可绕过本面板的滚轮入口。待回收行还有输入时保持上次布局，失焦的粘贴也不能丢。
    if editable && fields.iter().any(|(key, text)| recycle(key) && input_pending(text)) {
        scroll.y = viewport.scroll_position.y * viewport.inverse_scale_factor();
        return;
    }
    if let Some(focus) = focus.as_deref_mut()
        && focus.get().is_some_and(|id| fields.get(id).is_ok_and(|(key, _)| recycle(key))) { focus.clear(); }
    for (id, slot) in &slots {
        if rebind || !rows.contains(&slot.0) { commands.entity(id).despawn(); }
    }
    for index in rows.clone() {
        if !rebind && shown.list == Some(entity) && shown.rows.contains(&index) { continue; }
        let Some(row) = batch.row(index) else { continue; };
        panel::row(&mut commands, entity, list.table, panel, index, row, batch.checked());
    }
    *shown = Displayed { list: Some(entity), rows, revision: batch.revision() };
}
