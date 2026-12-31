//! 在精简 ECS 中驱动正式改名表和控件消息，覆盖视区移动与同帧输入。实窗另验点击、字形及落盘。
use super::{BatchRename, ContentRename, RenameStage, node};
use super::super::RenameAction;
use crate::{SceneEditorSystemSet, components::SceneEditorRoot, ui::asset_preview::batch_rename_ui::{
    self, BatchRenameAction, BatchRenameField, RenameConflict, RenameRow,
}};
use bevy::{asset::AssetPlugin, input::mouse::MouseWheel, input_focus::{FocusCause, InputFocus},
    prelude::*, text::{EditableText, FontCx, LayoutCx, TextEdit}};
use feathrise_editor_ui::{EditorButtonClick, EditorScrollArea, InteractionButton};

fn preview(count: usize) -> App {
    let mut app = App::new();
    let mut batch = BatchRename { ticket: 19, stage: RenameStage::Preparing, ..default() };
    let rows = (0..count).map(|id| ContentRename {
        item: node(id), old_name: format!("旧{id}"), new_name: format!("新{id}"), conflict: None,
    }).collect();
    batch.adopt_preview(rows, true, None);
    // 用官方文字系统收尾，消费新字段自带的 TextEnd，并模拟业务读取后才落定的输入。
    let mut font = FontCx::default();
    font.context.collection.register_fonts(Font::from_bytes(feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec()).data, None);
    font.set_sans_serif_family("Noto Sans CJK SC").unwrap();
    app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Font>()
        .insert_resource(font).init_resource::<LayoutCx>().init_resource::<bevy::clipboard::Clipboard>()
        .init_resource::<InputFocus>().add_systems(PostUpdate, bevy::text::apply_text_edits)
        .register_required_components::<InteractionButton, EditorButtonClick>()
        .add_message::<MouseWheel>().add_message::<RenameAction>().insert_resource(batch)
        .configure_sets(Update, (SceneEditorSystemSet::Input, SceneEditorSystemSet::Presentation).chain());
    app.world_mut().spawn(SceneEditorRoot);
    batch_rename_ui::install(&mut app);
    app.update();
    app
}

fn click(app: &mut App, wanted: &[BatchRenameAction]) -> Vec<RenameAction> {
    let world = app.world_mut();
    for (key, mut button) in world.query::<(&BatchRenameAction, &mut EditorButtonClick)>().iter_mut(world) {
        *button = if wanted.contains(key) { EditorButtonClick::triggered() } else { default() };
    }
    app.update();
    app.world_mut().resource_mut::<Messages<RenameAction>>().drain().collect()
}

fn two_row_view(world: &mut World) -> Entity {
    let mut views = world.query_filtered::<(Entity, &mut ComputedNode, &mut UiGlobalTransform), With<EditorScrollArea>>();
    let (entity, mut view, mut transform) = views.single_mut(world).unwrap();
    view.size = Vec2::new(720., 76.);
    view.inverse_scale_factor = 1.;
    // 无布局插件时列表顶边留在原点，视区中心应位于距顶边半个视区高度的位置。
    *transform = UiGlobalTransform::from_xy(360., 38.);
    entity
}

#[test]
fn scrolling_keeps_only_visible_names_and_rebinds_original_ids() {
    let mut app = preview(10_000);
    let world = app.world_mut();
    two_row_view(world);
    // 唯一冲突在末行。由预检回执驱动正式滚动逻辑，夹具不改滚动位置。
    let mut batch = world.resource_mut::<BatchRename>();
    let mut rows = std::mem::take(&mut batch.rows);
    rows[9_999].conflict = Some("同名".into());
    batch.adopt_preview(rows, true, Some(9_999));
    app.update();
    let world = app.world_mut();
    let mut ids = world.query::<(&RenameRow, &EditableText)>().iter(world).map(|(row, field)| {
        assert_eq!(field.value().to_string(), format!("新{}", row.0.id));
        row.0.id
    }).collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, [9_998, 9_999]);
    // 普通构建的冲突标记不带 GLB 编号。改动相邻行后，原提示仍要在同一控件上清空。
    let conflict = world.query_filtered::<(Entity, &Text), With<RenameConflict>>().iter(world)
        .find(|(_, text)| !text.0.is_empty()).expect("末行应有预检冲突").0;
    world.resource_mut::<BatchRename>().edit(9_998, "修正".into());
    app.update();
    assert!(app.world().get::<Text>(conflict).expect("输入不重建行").0.is_empty());
}

#[test]
fn pending_edit_precedes_the_same_frame_check_and_affixes_use_independent_inputs() {
    let mut app = preview(2);
    let world = app.world_mut();
    for (key, mut field) in world.query::<(&BatchRenameField, &mut EditableText)>().iter_mut(world) {
        let value = match key {
            BatchRenameField::Name(0) => "修正", BatchRenameField::Prefix => "甲",
            BatchRenameField::Suffix => "乙", _ => continue,
        };
        field.editor.set_text(value);
    }
    let actions = click(&mut app, &[BatchRenameAction::Check]);
    assert!(matches!(actions.as_slice(), [RenameAction::Edit { ticket: 19, row: 0, name },
        RenameAction::Check { ticket: 19 }] if name == "修正"));
    app.world_mut().resource_mut::<BatchRename>().edit(0, "修正".into());
    let actions = click(&mut app, &[BatchRenameAction::Affix]);
    assert!(matches!(actions.as_slice(), [RenameAction::Affix { ticket: 19, prefix, suffix }]
        if prefix == "甲" && suffix == "乙"));
}

#[test]
fn queued_text_and_unapplied_paste_block_commands_but_cancel_takes_priority() {
    use BatchRenameAction::{Affix, Apply, Cancel, Check};
    let mut app = preview(2);
    for action in [Apply, Check, Affix, Cancel] {
        let world = app.world_mut();
        let (_, mut field) = world.query::<(&BatchRenameField, &mut EditableText)>().iter_mut(world)
            .find(|(key, _)| **key == BatchRenameField::Name(0)).unwrap();
        if matches!(action, Apply | Affix) {
            // 只模拟剪贴板回执，控件还未把结果写入 value。
            field.pending_paste = Some(bevy::clipboard::ClipboardRead::Ready(Ok("粘贴".into())));
        } else {
            field.queue_edit(TextEdit::Insert("追加".into()));
        }
        if action == Cancel {
            assert!(matches!(click(&mut app, &[Apply, Cancel]).as_slice(), [RenameAction::Cancel { ticket: 19 }]));
        } else {
            assert!(click(&mut app, &[action]).is_empty());
        }
    }
}

#[test]
fn scrollbar_waits_for_pending_row_then_recycles_after_its_edit() {
    for paste in [false, true] {
        let mut app = preview(12);
        let world = app.world_mut();
        let view = two_row_view(world);
        let row = world.query::<(Entity, &RenameRow)>().iter(world).find(|(_, row)| row.0.id == 0).unwrap().0;
        let drag = |app: &mut App| {
            // 模拟滚动条直接写入位置，跳过面板滚轮逻辑，第一行将离开行池。
            app.world_mut().get_mut::<ScrollPosition>(view).unwrap().y = 380.;
            click(app, &[])
        };
        if paste {
            // 粘贴已失焦，不能仅保护当前聚焦字段。
            world.get_mut::<EditableText>(row).unwrap().pending_paste =
                Some(bevy::clipboard::ClipboardRead::Ready(Ok("改".into())));
        } else {
            world.resource_mut::<InputFocus>().set(row, FocusCause::Navigated);
            world.get_mut::<EditableText>(row).unwrap().queue_edit(TextEdit::ImeSetCompose { value: "待选".into(), cursor: None });
            app.update();
            assert!(app.world().get::<EditableText>(row).unwrap().is_composing());
            assert!(drag(&mut app).is_empty());
            assert_eq!(app.world().resource::<InputFocus>().get(), Some(row));
            app.world_mut().get_mut::<EditableText>(row).unwrap().queue_edit(TextEdit::ImeCommit { value: "改".into() });
        }
        assert!(drag(&mut app).is_empty());
        assert_eq!(app.world().get::<ScrollPosition>(view).unwrap().y, 0.);
        assert_eq!(app.world().get::<EditableText>(row).unwrap().value(), "新0改");
        assert!(matches!(drag(&mut app).as_slice(), [RenameAction::Edit { ticket: 19, row: 0, name }] if name == "新0改"));
        assert!(!app.world().entities().contains(row));
        assert_eq!(app.world().resource::<InputFocus>().get(), None);
    }
}
