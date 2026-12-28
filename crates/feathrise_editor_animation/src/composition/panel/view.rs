//! 右栏展示当前树选区的可用操作、剪贴板与回执。文件内部目录只在左侧绘制。

use super::*;
use feathrise_editor_animation_model::media::AssetPreviewModelTarget;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct Feedback;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipboardInfo;

fn label(value: &'static str) -> impl Scene {
    bsn! { Text(value) @label_scene(value) Pickable::IGNORE TextColor(colors::TEXT_PRIMARY)
    TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) } }
}

/// 动作剪贴板属于文件或动画片段。选中骨骼、材质等对象期间保留剪贴板，但让右栏只呈现该对象。
pub(super) fn clip_context(selection: &GlbTreeSelection, path: Option<&Path>) -> bool {
    selection.path.as_deref() != path || selection.properties.is_none()
        || selection.item.is_some_and(|item| item.kind == ContentKind::Animation)
}
pub(super) fn button(action: Button, value: &'static str) -> impl Scene {
    bsn! { InteractionButton ~{action}
    Node { min_height: px(24), padding: UiRect::horizontal(px(5)), align_items: AlignItems::Center,
        border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(2)) }
    BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
    Children [@label(value)] }
}
pub(super) fn wrap() -> Node {
    Node {
        width: percent(100),
        flex_wrap: FlexWrap::Wrap,
        column_gap: px(3),
        row_gap: px(2),
        ..default()
    }
}

/// 保留原材质拖放、槽位翻页和撤销操作，只把这一组控件交给公共对象属性区。
pub(crate) fn material_slots() -> impl Scene {
    bsn! { Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_direction: FlexDirection::Column, row_gap: px(3) }
        Children [
            feathrise_editor_animation_model::assembly::MaterialSlotsButton @button(Button::Slots, "替换材质槽")--
            @material::scene()
        ]
    }
}

pub(crate) fn scene() -> impl Scene {
    bsn! { Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(2) }
    Children [
        Body RelativeCursorPosition::default() Node { display: Display::None, width: percent(100), min_width: px(0),
                flex_direction: FlexDirection::Column, row_gap: px(2) }
        Children [
            ~{wrap()} Children [@button(Button::CopyObjects, "复制模型")-- @button(Button::PasteObjects, "粘贴模型")--
                @button(Button::Copy, "复制动作")-- @button(Button::Paste, "粘贴动作")-- @button(Button::Adapt, "按预览适配粘贴")--
                @button(Button::Duplicate, "为所选动画创建副本")--
                @button(Button::CancelDuplicate, "取消创建副本")-- @button(Button::RetryDuplicate, "重试创建副本")--
                @button(Button::RootFromSelection, "提取所选根运动")--
                @button(Button::RootFromClipboard, "适配已复制根运动")--
                @button(Button::MarkWeapon, "指定持握武器")--
                @button(Button::CompareFeet, "走跑接触对照")-- @button(Button::CompareSword, "双手剑对照")--
                @button(Button::ContactVersion(false), "修正前")-- @button(Button::ContactVersion(true), "修正后")--
                @button(Button::LocateMiss, "定位不可达")--
                @button(Button::RootVersion(true), "带运动")-- @button(Button::RootVersion(false), "原地")--
                @button(Button::RootBake, "烘焙为新动作")-- @button(Button::RootClose, "关闭试播")--
                @button(Button::Map(mapping::Action::Toggle), "骨架映射")--
                @button(Button::Map(mapping::Action::Definition), "人形定义")--
                @button(Button::CopyGarment, "复制为服装")-- @button(Button::Export, "所选另存为…")--
                @button(Button::Dependency(dependencies::Action::Open), "检查依赖")--
                @button(Button::Dependency(dependencies::Action::Health), "资产体检")--
                @button(Button::Dependency(dependencies::Action::Cleanup), "清理未使用资源…")]--
            @dependencies::scene()--
            @mapping::scene()--
            @import::scene()--
            ClipboardInfo Text("") Pickable::IGNORE Node { display: Display::None, width: percent(100), min_width: px(0) }
                TextColor(colors::TEXT_PRIMARY) TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }--
            Output Node { display: Display::None, width: percent(100), flex_wrap: FlexWrap::Wrap, column_gap: px(3) }
            Children [OutputName EditorTextInput ~{EditableText { allow_newlines: false, ..EditableText::new("") }}
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }
                TextColor(colors::TEXT_PRIMARY) TextLayout::no_wrap() Node { width: percent(100), height: px(25), overflow: Overflow::clip() }
                    BackgroundColor(colors::INPUT_BG)-- @button(Button::Confirm, "保存副本")-- @button(Button::Overwrite, "确认覆盖副本")-- @button(Button::Cancel, "取消")]--
                Feedback Text("") Pickable::IGNORE Node { display: Display::None, width: percent(100), min_width: px(0) }
                    TextColor(colors::TEXT_PRIMARY) TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }
        ]
    ] }
}

pub(super) fn sync(
    mut panel: ResMut<State>,
    state: Res<AnimationEditorState>,
    host: Res<feathrise_editor_animation_model::host::AnimationHost>,
    media: Res<AssetPreviewWorkspace>,
    preview: Res<AssetPreviewState>,
    mut body: Query<&mut Node, (With<Body>, Without<Output>, Without<Button>)>,
    mut out: Query<&mut Node, (With<Output>, Without<Button>, Without<Body>)>,
    mut buttons: Query<(
        &Button,
        &mut Node,
        &mut BackgroundColor,
        &mut EditorButtonClick,
    )>,
    selection: Res<GlbTreeSelection>,
    mut displayed_selection: Local<Option<u64>>,
    mut garment: ResMut<GarmentClipboard>,
    mut menu: ResMut<GlbObjectMenu>,
    mut retirement: Option<ResMut<feathrise_editor_core::retirement::AuthoringRetirement>>,
) {
    // 目录、槽和显示版本始终属于宿主。试播时 state.current() 可能是另一个动作文件。
    let session = state.active.as_ref().and_then(|p| state.sessions.get(p));
    let current = session.map(|s| &s.document);
    let tab = media.expanded.as_ref().filter(|tab| media.active(host.tab)
        && preview.selected_tab == Some(tab.id)
        && state.active.as_ref().is_some_and(|p| *p == host.asset_root.join(&tab.path))).map(|tab| tab.id);
    let version = session.map(AnimationDocumentVersion::capture);
    let model = (preview.scene_root(), preview.model.as_ref().map(|m| m.generation));
    // Input 可能先更新面板的选区版本。用上次展示的版本决定是否取消按压，普通可变访问不换绑。
    let selection_changed = displayed_selection.replace(selection.revision) != Some(selection.revision);
    // 首次单击可能早于文档加载。只补上第一份同路径版本，之后换稿必须重新选择。
    let selected_version = version.as_ref().filter(|_| selection.path == state.active);
    if selection_changed || panel.copy_selection_version.is_none() && selected_version.is_some() {
        // Input 的旧目录点选和 Drive 的同路径换稿可能同帧到达。只重新核对单行原名及稳定编号，
        // 普通多选仍归旧目录，Ctrl+A 另由 projection_matches 核对全选文档。
        let crossed = panel.path == state.active && panel.version.as_ref().zip(selected_version)
            .is_some_and(|(old, new)| old != new);
        panel.copy_selection_version = if crossed && !selection.explicit_all
            && current.is_some_and(|doc| !copies::verified_single(&selection, doc)) {
            panel.version.clone()
        } else {
            selected_version.cloned()
        };
    }
    let copies_changed = panel.model != model || panel.tab != tab || panel.version != version
        || panel.project != host.project_identity || selection_changed;
    if copies_changed && panel.retry_copies { panel.retry_copies = false; }
    if panel.model != model { panel.model = model; }
    if panel.tab != tab { panel.tab = tab; }
    if panel.version != version { panel.version = version; }
    let refreshed = panel.path != state.active
        || !match (current, &panel.shown) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
    if refreshed {
        panel.mapping.close();
        if panel.path != state.active {
            panel.show_feedback = false;
            panel.selection_revision = None;
        }
        let keep_slot = panel.slots_open && session.is_some_and(|s| panel.keeps_slot(s));
        if panel.path != state.active || !keep_slot && !current.zip(panel.shown.as_ref())
            .is_some_and(|(a,b)| Arc::ptr_eq(&a.source_identity, &b.source_identity)) {
            panel.slot_node = None;
            panel.slot_page = 0;
            panel.active_slot = None;
            panel.slot_hover = None;
            panel.slots_open = false;
        }
        panel.path.clone_from(&state.active);
        let old = std::mem::replace(&mut panel.shown, current.cloned());
        if let Some(retirement) = retirement.as_deref_mut() { retirement.push(old); }
        panel.export = false;
        panel.exporting = false;
        panel.output_request = None;
        panel.output_name = None;
    }
    if panel.exporting && !state.busy() {
        panel.exporting = false;
        panel.output_request = None;
        panel.export = !state.selection_written;
    }
    let confirming = state.export_overwrite.as_ref().is_some_and(|(from, _, _)| {
        current.is_some_and(|doc| std::sync::Weak::ptr_eq(from, &Arc::downgrade(doc)))
    });
    if panel.confirming != confirming {
        panel.confirming = confirming;
    }
    // 拖放只授权这次标签切换。转到第三个文件或目标读取失败后不保留迟到动作。
    let active_drop = media.expanded.as_ref().filter(|_| media.active(host.tab)).map(|t| t.id);
    if panel.pending_drop.as_ref().is_some_and(|(target, _)| active_drop == Some(target.tab)) {
        panel.drop_entered = true;
    }
    if panel.pending_drop.as_ref().is_some_and(|(target, source)| {
        active_drop.is_none() || active_drop != Some(target.tab) && (panel.drop_entered || active_drop != source.tab)
            || state.failed.as_ref() == Some(&target.path) || !source.live(&state, &media)
            || !media.tabs().any(|tab| tab.id == target.tab && host.asset_root.join(&tab.path) == target.path)
            || state.active.as_ref().is_some_and(|p| p != &source.origin && *p != target.path)
    }) {
        panel.pending_drop = None;
    }
    if panel.root != host.asset_root || panel.project != host.project_identity {
        panel.mapping.close();
        let previous = garment.0.take();
        if let Some(retirement) = retirement.as_deref_mut() { retirement.push(previous); }
        panel.root.clone_from(&host.asset_root);
        panel.project.clone_from(&host.project_identity);
        let previous = panel.copied.take();
        if let Some(retirement) = retirement.as_deref_mut() { retirement.push(previous); }
        panel.copied_info = None;
        panel.weapon = None;
        panel.drag = None;
        panel.pending_drop = None;
        panel.slot_hover = None;
    }
    if panel.slots_open && !host.sidebar_assets_visible {
        panel.slots_open = false;
        panel.slot_hover = None;
    }
    let writable = panel.path.as_ref().is_some_and(|path| state.source_write_blocker(path).is_none());
    let failed = state.failed == state.active && state.active.as_ref().and_then(|path| path.extension())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"));
    if panel.load_failed != failed { panel.load_failed = failed; }
    // 预览的开始和取消不换文档或选区，仍须撤下或恢复原粘贴及材质按钮。
    if panel.writable != writable { panel.writable = writable; }
    let cleanable = dependencies::can_clean(&state, &host, &preview, &media);
    if panel.cleanable != cleanable { panel.cleanable = cleanable; }
    // 场景属性通过此入口首次打开源 GLB，此时还没有文档会话。只有试播会撤下入口。
    let controls = (!state.in_place_rig_preview()).then(|| {
        session.filter(|_| panel.slots_open && writable).map_or((false, false, false), |s|
            (s.material_action(&PendingAction::Undo), s.material_action(&PendingAction::Redo), s.dirty()))
    });
    if panel.slot_controls != controls { panel.slot_controls = controls; }
    let motion = state.trial_draft().and_then(|d| d.preview.as_ref()).and_then(|preview| {
        let clips = preview.motion.as_ref()?;
        Some((Arc::ptr_eq(&preview.snapshot.clip, clips.trial_clip(true)), clips.comparison.is_some(),
            clips.comparison.as_ref().is_some_and(|view| !view.report.misses.is_empty())))
    });
    if panel.motion != motion { panel.motion = motion; }
    let duplicate_action = if let Some(work) = &panel.copies {
        (state.transfer_work.as_ref().is_some_and(|active| Arc::ptr_eq(active, work))
            && !work.cancel.load(std::sync::atomic::Ordering::Acquire)).then_some(Button::CancelDuplicate)
    } else if tab.is_some() && writable && !state.busy() && state.mix.is_none()
        && !panel.mapping.open() && !state.retargeting()
        && current.is_some_and(|doc| panel.copy_selection_matches(&selection, doc)) {
        Some(if panel.retry_copies { Button::RetryDuplicate } else { Button::Duplicate })
    } else { None };
    if panel.duplicate_action != duplicate_action { panel.duplicate_action = duplicate_action; }
    if !panel.is_changed() && !refreshed && !copies_changed && !selection.is_changed() {
        return;
    }
    menu.0 = panel.object_context(selection.revision);
    let display = |show| if show { Display::Flex } else { Display::None };
    let bound = panel.path.as_deref().zip(current)
        .is_some_and(|(path, doc)| selection.matches_document(path, doc));
    let item = selection.item.filter(|_| bound);
    let can_paste = clip_context(&selection, panel.path.as_deref())
        && panel.copied.as_ref().is_some_and(|c| c.kind() == ContentKind::Animation) && state.can_create_clip();
    let paste_objects = writable && tab.is_some() && !panel.mapping.open()
        && current.is_some_and(|doc| !doc.read_only)
        && panel.copied.as_ref().is_some_and(|c| c.kind() == ContentKind::Node && panel.path.as_ref() != Some(&c.origin));
    // 文件本身即可定义角色；只读目录长度，不为显示按钮在每帧遍历关节。
    let can_define = writable && current.is_some_and(|doc| !doc.read_only && doc.content_count(ContentKind::Skin) > 0);
    let can_export = bound && selection.has_items() && current.is_some_and(|doc| !doc.read_only);
    // 文件根和无骨架的资源库也可体检。试播期间沿用根运动面板，结束后恢复检查结果。
    let health = dependencies::visible(&panel, dependencies::Action::Health, &selection);
    let clips_selected = can_export && selection.only_animations();
    for mut n in &mut body {
        n.display = display(failed || current.is_some_and(|doc| motion.is_some() || health || panel.inspection.is_some()
            || can_define || item.is_some() || doc.read_only || panel.copied.is_some() || panel.drag.is_some()
            || panel.exporting || panel.show_feedback || panel.dependency_busy || panel.review.is_some()));
    }
    for mut n in &mut out {
        n.display = display(panel.export && panel.review.is_none());
    }
    for (button, mut node, mut color, mut click) in &mut buttons {
        let (show, active) = match *button {
            Button::Import(action) => import::button(&panel, &state, action),
            _ if panel.review.is_some() => (false, false),
            Button::RootVersion(moving) => (matches!(motion, Some((_, false, _))), motion.is_some_and(|v| v.0 == moving)),
            Button::ContactVersion(after) => (matches!(motion, Some((_, true, _))), motion.is_some_and(|v| v.0 == after)),
            Button::LocateMiss => (motion.is_some_and(|v| v.2), false),
            Button::RootBake | Button::RootClose => (motion.is_some(), false),
            _ if motion.is_some() => (false, false),
            Button::RootFromSelection => (bound && selection.single_item().is_some_and(|i| i.kind == ContentKind::Animation)
                && !panel.mapping.open() && state.can_create_clip(), false),
            Button::MarkWeapon => (bound && selection.single_item().is_some_and(|item| item.kind == ContentKind::Node
                && current.and_then(|doc| doc.nodes.get(item.id)).is_some_and(|node| node.name == sockets::GRIP)), false),
            Button::RootFromClipboard | Button::CompareFeet | Button::CompareSword => (can_paste && !panel.mapping.open()
                && panel.copied_info.as_ref().is_some_and(|info| info.count == 1), false),
            Button::OpenClip => (item.is_some_and(|i| i.kind == ContentKind::Animation), false),
            Button::Copy => (clips_selected, false),
            Button::Duplicate | Button::RetryDuplicate | Button::CancelDuplicate => (duplicate_action == Some(*button), false),
            Button::CopyObjects => (tab.is_some() && can_export && (selection.only_kind(ContentKind::Node) || selection.includes(ContentKind::Skin)), false),
            Button::PasteObjects => (paste_objects, false),
            Button::CopyGarment => (can_export && selection.single_item().is_some_and(|i|
                i.kind == ContentKind::Node && current.is_some_and(|d| d.material_slot_count(i.id) > 0)), false),
            Button::Export => (can_export, false),
            Button::Dependency(action) => (dependencies::visible(&panel, action, &selection), false),
            Button::Paste | Button::Adapt => (can_paste && !panel.mapping.open(), false),
            Button::Map(action) => panel.mapping.button(action, can_paste, can_define),
            Button::Overwrite => (confirming, false),
            Button::Confirm => (!confirming, false),
            Button::Slots => (controls.is_some(), panel.slots_open),
            Button::Slot(i) | Button::Texture(i, _) => {
                let slot = panel.slot_page * material::SLOTS + i;
                let drag = panel.drag.as_ref().filter(|source| source.targets_slot());
                let texture = matches!(button, Button::Texture(..));
                let show = panel.slots_open && controls.is_some()
                    && current.zip(panel.slot_node).is_some_and(|(d,n)| slot < d.material_slot_count(n))
                    && (!texture || writable && tab.is_some() && drag.is_some_and(|source|
                        source.kind() == ContentKind::Texture && panel.path.as_ref() != Some(&source.origin)));
                let active = if drag.is_some() { panel.slot_hover == Some(*button) }
                    else { !texture && panel.active_slot == Some(slot) };
                (show, active)
            }
            Button::SlotsPrevious => (panel.slot_page > 0, false),
            Button::SlotsNext => (current.zip(panel.slot_node).is_some_and(|(d,n)| (panel.slot_page + 1) * material::SLOTS < d.material_slot_count(n)), false),
            Button::Undo => (controls.is_some_and(|c| c.0), false),
            Button::Redo => (controls.is_some_and(|c| c.1), false),
            Button::Save => (controls.is_some_and(|c| c.2), false),
            _ => (true, false),
        };
        if refreshed || node.display != display(show)
            || copies_changed && matches!(*button, Button::Duplicate | Button::RetryDuplicate | Button::CancelDuplicate) {
            click.invalidate();
        }
        node.display = display(show);
        color.0 = if active { colors::PANEL_BG_STRONG } else { colors::SLOT_BG };
    }
}

/// 无动作角色也能在原内容目录看到映射失败、实际副本路径与覆盖确认。
pub(super) fn feedback(
    panel: Res<State>,
    state: Res<AnimationEditorState>,
    preview: Res<AssetPreviewState>,
    selection: Res<GlbTreeSelection>,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    mut lines: Query<(&mut Text, &mut Node), (With<Feedback>, Without<ClipboardInfo>)>,
    mut clipboard: Query<(&mut Text, &mut Node), (With<ClipboardInfo>, Without<Feedback>)>,
) {
    if !panel.is_changed() && !state.is_changed() && !selection.is_changed() && !preview.is_changed()
        && !locale.as_ref().is_some_and(|l| l.is_changed()) {
        return;
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (mut text, mut node) in &mut clipboard {
        let objects = panel.copied.as_ref().is_some_and(|c| c.kind() == ContentKind::Node);
        let info = panel.copied_info.as_ref().filter(|_| objects || clip_context(&selection, panel.path.as_deref()));
        node.display = if info.is_some() { Display::Flex } else { Display::None };
        if let Some(info) = info {
            let mut names = info.names.join("、");
            if info.count > info.names.len() { names.push_str(" …"); }
            let version = locale.text(if info.draft { "animation.content.draft" } else { "animation.content.disk" });
            let key = if objects { "animation.content.objects_copied" } else { "animation.content.copied" };
            let message = locale.format(key, &[
                ("names", names), ("count", info.count.to_string()),
                ("source", info.source.clone()), ("version", version.to_owned()),
            ]);
            if text.as_str() != message { **text = message; }
        }
    }
    for (mut text, mut node) in &mut lines {
        let hint = panel.drop_hint.as_ref().filter(|_| panel.drag.is_some());
        let needs_slot = !panel.slots_open && !state.busy() && !state.in_place_rig_preview() && panel.drag.as_ref()
            .is_some_and(|d| d.targets_slot() && panel.path.as_ref() != Some(&d.origin));
        // 空动画模型也必须看得见读取阶段记录的缺失外链和只读原因。
        let warning = panel.shown.as_ref().filter(|doc| doc.read_only).and_then(|doc| doc.warnings.first());
        let notice = panel.show_feedback && !state.status.is_empty();
        let visible = panel.load_failed || panel.dependency_busy || hint.is_some() || needs_slot || warning.is_some() || notice;
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if !visible { continue; }
        // 读取失败和任务占用优先。只读文件仍可体检，保留路径和本次检查失败的具体原因。
        let mut message = if panel.load_failed {
            format!("{}\n{}", locale.text("animation.deps.unavailable"), locale.editor_notice(&state.status)).into()
        } else if panel.dependency_busy {
            locale.editor_notice("请等待当前动画任务完成")
        } else if needs_slot && warning.is_none() {
            locale.editor_notice(material::OPEN_SLOTS)
        } else if let Some(path) = hint {
            locale.format("animation.content.drop_here", &[("target", path.clone())]).into()
        } else if let (Some(warning), Some(path)) = (warning, &panel.path) {
            let source = path.strip_prefix(&panel.root).unwrap_or(path).display();
            let mut message = format!("{source} · {}", locale.editor_notice(warning));
            if notice && warning != &state.status {
                message.push('\n');
                message.push_str(&locale.editor_notice(&state.status));
            }
            message.into()
        } else {
            locale.editor_notice(&state.status)
        };
        if !panel.load_failed && panel.slots_open && !panel.dependency_busy
            && let Some(session) = panel.path.as_ref().and_then(|p| state.sessions.get(p))
            && session.document.has_structure_draft()
            && (session.document.has_material_draft() || session.material_action(&PendingAction::Undo)
                || session.material_action(&PendingAction::Redo))
            && let Some(model) = preview.model.as_ref()
            && model.target != AssetPreviewModelTarget::Scene0
            // 当前单体有明确实例时，由同一份冻结草稿成对发布网格与材质。
            && !model.selected_primitive.is_some_and(|p| model.target == AssetPreviewModelTarget::Primitive(p.id)
                && model.primitive_root.is_some() && session.projected_material_slot(p.id.mesh, p.id.primitive).is_some())
        {
            message.to_mut().push('\n');
            message.to_mut().push_str(locale.text("animation.cleanup.material_preview"));
        }
        if text.as_str() != message.as_ref() { **text = message.into_owned(); }
    }
}
