//! 所选对象的图元材质槽。本文件复用材质索引，其他标签只复制所拖材质或纹理及其依赖。

use super::view::{button, wrap};
use super::*;
use crate::{data::{ContentItem, MaterialSlot}, resources::Edit};
use feathrise_editor_ui::localization::EditorLocale;

pub(super) const SLOTS: usize = 3;
pub(super) const OPEN_SLOTS: &str = "先选择含网格的对象并打开「替换材质槽」，再拖到对应槽位";

pub(super) fn slot_hint(kind: ContentKind) -> &'static str {
    if kind == ContentKind::Texture { "请将纹理拖到图元下的具体纹理槽" } else { "拖到图元材质槽后松开" }
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct Details;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct Hint;
#[derive(Component, Clone, Copy)]
pub(super) struct SlotText(usize);

fn slot(i: usize) -> impl Scene {
    bsn! { InteractionButton ~{Button::Slot(i)}
    Node { width: percent(100), height: px(24), padding: UiRect::horizontal(px(4)), align_items: AlignItems::Center,
        border: UiRect::all(px(1)), overflow: Overflow::clip() }
    BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
    Children [~{SlotText(i)} Text("") TextLayout::no_wrap() Pickable::IGNORE TextColor(colors::TEXT_PRIMARY)
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }] }
}

fn primitive(row: usize) -> impl Scene {
    // 整行接收材质。纹理拖动时在每行下方展开对应通道，窄栏随原按钮组换行。
    bsn! { ~{wrap()} Children [@slot(row)--
        @button(Button::Texture(row, TextureSlot::BaseColor), "基础色")--
        @button(Button::Texture(row, TextureSlot::Normal), "法线")--
        @button(Button::Texture(row, TextureSlot::MetallicRoughness), "金属粗糙度")--
        @button(Button::Texture(row, TextureSlot::Occlusion), "遮蔽")--
        @button(Button::Texture(row, TextureSlot::Emissive), "自发光")] }
}

pub(super) fn scene() -> impl Scene {
    bsn! { Details Node { display: Display::None, width: percent(100), flex_direction: FlexDirection::Column, row_gap: px(2) }
    Children [Hint Text("") Pickable::IGNORE TextColor(colors::TEXT_PRIMARY)
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }--
        @primitive(0)-- @primitive(1)-- @primitive(2)--
        ~{wrap()} Children [@button(Button::SlotsPrevious,"上一组图元")-- @button(Button::SlotsNext,"下一组图元")--
            @button(Button::Undo,"撤销")-- @button(Button::Redo,"重做")-- @button(Button::Save,"保存 GLB")] ] }
}

/// 只保存显式展开过的目标，页码由图元号还原，无需在标签切换时查找所有文档。
pub(super) fn remember_target(panel: &State, state: &mut AnimationEditorState) {
    let Some(path) = panel.path.as_deref() else { return; };
    let Some(session) = state.sessions.get_mut(path) else { return; };
    let Some(version) = panel.version.as_ref().filter(|v| v.matches(session)) else { return; };
    session.material_target = panel.slot_node.filter(|_| panel.slots_open).map(|node| {
        let primitive = panel.active_slot.filter(|index| index / SLOTS == panel.slot_page)
            .unwrap_or(panel.slot_page * SLOTS);
        (version.clone(), MaterialSlot { node, primitive })
    });
}

pub(super) fn restore_target(
    panel: &mut State,
    state: &AnimationEditorState,
    selection: &mut GlbTreeSelection,
    path: &Path,
) {
    if panel.selection_revision.is_some()
        || !panel.drag.as_ref().is_some_and(|drag| drag.targets_slot() && drag.origin != path)
        || state.author_path() != Some(path) { return; }
    let Some(session) = state.current() else { return; };
    let Some((version, slot)) = &session.material_target else { return; };
    if !version.matches(session) || session.source_changed || session.document.slot_material(*slot).is_none() {
        return;
    }
    let item = ContentItem { kind: ContentKind::Node, id: slot.node };
    // 离签会撤销可见行绑定，即使旧属性还在，也要交给新目录重新定位一次。
    selection.select(path.to_owned(), Some(item), false, false, false);
    panel.slot_node = Some(slot.node);
    panel.slot_page = slot.primitive / SLOTS;
    panel.active_slot = Some(slot.primitive);
    panel.slots_open = true;
}

pub(super) fn action(
    action: Button,
    doc: &AnimationDocument,
    panel: &mut State,
    state: &mut AnimationEditorState,
    project: Option<&feathrise_editor_animation_model::host::AnimationProjectIdentity>,
) {
    match action {
        Button::Slots => {
            panel.slots_open = !panel.slots_open;
        }
        Button::Slot(i) => {
            panel.active_slot = Some(panel.slot_page * SLOTS + i);
        }
        Button::SlotsPrevious => panel.slot_page = panel.slot_page.saturating_sub(1),
        Button::SlotsNext => {
            if let Some(n) = panel.slot_node {
                panel.slot_page =
                    (panel.slot_page + 1).min(doc.material_slot_count(n).saturating_sub(1) / SLOTS);
            }
        }
        Button::Undo | Button::Redo | Button::Save => {
            if let Some(reason) = panel.path.as_deref().and_then(|path| state.source_write_blocker(path)) {
                state.status = reason.into();
                return;
            }
            let op = match action {
                Button::Undo => PendingAction::Undo,
                Button::Redo => PendingAction::Redo,
                _ => PendingAction::Save,
            };
            panel.show_feedback = true;
            if let Some(s) = state.current().filter(|s| {
                s.material_action(&op) || matches!(op, PendingAction::Save) && s.dirty()
            }) {
                if s.pose.is_some() {
                    state.status = "请先插入或还原当前临时姿势".into();
                } else if matches!(op, PendingAction::Save) {
                    if let Some(path) = &panel.path
                        && let Err(error) = crate::drive::launch_save(state, path, project)
                    {
                        state.status = error;
                    }
                } else {
                    state.pending = Some(op);
                }
            }
        }
        _ => {}
    }
    if matches!(action, Button::Slots | Button::Slot(_) | Button::SlotsNext | Button::SlotsPrevious) {
        remember_target(panel, state);
    }
}

/// 松手只接受当前页实际显示的行，绝不把页内行号直接当作绝对图元号。
fn target_slot(panel: &State, state: &AnimationEditorState, row: usize) -> Result<MaterialSlot, String> {
    let path = panel.path.as_deref().ok_or("请选择目标 GLB")?;
    let doc = panel.shown.as_ref().ok_or("目标 GLB 尚未就绪")?;
    if row >= SLOTS || state.busy() || state.author_path() != Some(path)
        || !state.current().is_some_and(|s| Arc::ptr_eq(doc, &s.document) && !s.source_changed)
    { return Err("目标 GLB 已变化或正在处理其他操作".into()); }
    if let Some(reason) = state.source_write_blocker(path) { return Err(reason.into()); }
    let node = panel.slot_node.ok_or("先选择含网格的对象")?;
    let slot = MaterialSlot { node, primitive: panel.slot_page * SLOTS + row };
    doc.slot_material(slot).ok_or("所选对象或图元槽已改变")?;
    Ok(slot)
}

/// 公共跨标签命令负责签收与历史。计算池只在私有候选里追加资源并改这一个实例。
pub(super) fn drop_external(
    panel: &mut State,
    state: &mut AnimationEditorState,
    source: Copied,
    hit: Button,
) -> Result<(), String> {
    let (row, channel) = match (source.kind(), hit) {
        (ContentKind::Texture, Button::Texture(row, channel)) => (row, Some(channel)),
        (ContentKind::Material, Button::Slot(row)) => (row, None),
        _ => return Err(slot_hint(source.kind()).into()),
    };
    if !panel.slots_open || panel.path.as_ref() == Some(&source.origin) {
        return Err(if channel.is_some() {
            "请将纹理拖到另一份 GLB 的纹理槽"
        } else {
            "请将材质拖到另一份 GLB 的图元槽"
        }.into());
    }
    let slot = target_slot(panel, state, row)?;
    let session = state.current().ok_or("请选择目标 GLB")?;
    if !session.material_target.as_ref().is_some_and(|(version, shown)|
        version.matches(session) && shown.node == slot.node && shown.primitive / SLOTS == panel.slot_page)
    {
        return Err("所选对象或图元槽已改变".into());
    }
    panel.queue_transfer(state, source, true, move |source, spans, root, target, cancel| {
        let items = source.resolve_content_cancellable(spans, cancel)?;
        let [item] = items.as_slice() else {
            return Err(if channel.is_some() { "请只拖入一项纹理" } else { "请只拖入一种材质" }.into());
        };
        let snapshot = source.structure_snapshot_checked(Some(cancel))?;
        if let Some(channel) = channel {
            target.import_texture_slot(&snapshot, *item, slot, channel, root, cancel)?;
        } else {
            target.import_material_slot(&snapshot, *item, slot, root, cancel)?;
        }
        Ok(true)
    })?;
    panel.active_slot = Some(slot.primitive);
    panel.show_feedback = true;
    Ok(())
}

pub(super) fn drop_material(
    panel: &mut State,
    state: &mut AnimationEditorState,
    index: usize,
    row: usize,
) {
    let Ok(slot) = target_slot(panel, state, row) else { return; };
    let Some(doc) = panel.shown.as_ref() else { return; };
    panel.show_feedback = true;
    panel.active_slot = Some(slot.primitive);
    if state.current().is_some_and(|s| s.pose.is_some()) {
        state.status = "请先插入或还原当前临时姿势".into();
    } else {
        match doc.plan_material(slot, index) {
            Ok(change) => state.pending = Some(PendingAction::Edit(Edit::MaterialSlot(change))),
            Err(error) => state.status = error,
        }
    }
    state.changed();
}

pub(super) fn sync(
    panel: Res<State>,
    locale: Option<Res<EditorLocale>>,
    mut block: Query<&mut Node, With<Details>>,
    mut hints: Query<&mut Text, With<Hint>>,
    mut labels: Query<(&SlotText, &mut Text), Without<Hint>>,
) {
    if !panel.is_changed() && !locale.as_ref().is_some_and(|l| l.is_changed()) {
        return;
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    for mut n in &mut block {
        n.display = if panel.slots_open {
            Display::Flex
        } else {
            Display::None
        };
    }
    let Some(doc) = panel.shown.as_ref().filter(|_| panel.slots_open) else {
        return;
    };
    for mut text in &mut hints {
        let hint = panel
            .slot_node
            .and_then(|n| doc.content_at(ContentKind::Node, n))
            .map_or_else(
                || locale.editor_label("先选择含网格的对象").to_owned(),
                |(_, name)| {
                    let tip = if let Some(drag) = panel.drag.as_ref().filter(|d| d.targets_slot()) {
                        let external = panel.path.as_ref() != Some(&drag.origin);
                        match panel.slot_hover {
                            // 悬停期间保持提示高度稳定，避免文字换行把实际落点推离指针。
                            _ if drag.kind() == ContentKind::Texture && !external => "请将纹理拖到另一份 GLB 的纹理槽",
                            _ if drag.kind() == ContentKind::Texture => "拖到图元下的纹理槽，只替换这一张贴图",
                            Some(_) if external => "松开以复制材质和贴图并替换此图元",
                            Some(Button::Slot(row))
                                if panel
                                    .slot_node
                                    .and_then(|node| {
                                        doc.slot_material(MaterialSlot {
                                            node,
                                            primitive: panel.slot_page * SLOTS + row,
                                        })
                                    })
                                    .flatten()
                                    == drag.spans.first().map(|span| span.first) =>
                            {
                                "该图元已经使用所选材质"
                            }
                            Some(_) => "松开以替换此图元材质",
                            None => "拖到图元材质槽后松开",
                        }
                    } else {
                        "拖入材质，或从另一标签拖入纹理"
                    };
                    format!("{name} · {}", locale.editor_label(tip))
                },
            );
        text.set_if_neq(Text::new(hint));
    }
    for (row, mut text) in &mut labels {
        let primitive = panel.slot_page * SLOTS + row.0;
        let material = panel
            .slot_node
            .and_then(|node| doc.slot_material(MaterialSlot { node, primitive }))
            .flatten();
        let name = material
            .and_then(|m| doc.content_at(ContentKind::Material, m))
            .map(|(_, n)| n)
            .unwrap_or_else(|| locale.editor_label("默认材质").to_owned());
        // 与左树共用网格内的原始图元号，跨页拖放也可直接对照。
        text.set_if_neq(Text::new(format!("{} {primitive} · {name}", locale.editor_label("图元"))));
    }
}

#[test]
fn slot_labels_match_the_tree_indices_across_pages_and_locales() {
    use super::material_tests::{ROOF, click, slot_fixture};
    let (_temp, mut app) = slot_fixture(serde_json::json!({}));
    app.add_systems(Update, sync.after(super::sync));
    let first = app.world_mut().spawn((SlotText(0), Text::default())).id();
    let roof = app.world_mut().spawn((SlotText(1), Text::default())).id();
    app.update();
    let text = |app: &App, entity| app.world().get::<Text>(entity).unwrap().0.clone();
    assert!(text(&app, roof).starts_with(&format!("图元 {} · ", ROOF.primitive)), "{}", text(&app, roof));
    app.insert_resource(EditorLocale::English);
    click(&mut app, Button::SlotsPrevious);
    assert!(text(&app, first).starts_with("Primitive 0 · "), "{}", text(&app, first));
}
