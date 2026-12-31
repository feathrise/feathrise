//! 所选 GLB 资源的编辑操作。浏览和多选始终发生在公共场景树，剪贴板冻结确切来源。

use super::super::{
    context::AnimationContext,
    root_motion::slot as root_motion,
    request::open_clip,
    data::{AnimationDocument, ContentKind, ContentSpan, TextureSlot},
    resources::{AnimationDocumentVersion, AnimationEditorState, PendingAction, SelectionOutput, TaskResult, Work},
    types::Command,
};
use bevy::{
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    tasks::IoTaskPool,
    text::{EditableText, FontSourceTemplate, TextEdit},
    ui::RelativeCursorPosition,
};
use feathrise_editor_animation_model::{
    assembly::AnimationSystems,
    host::AnimationProjectIdentity,
    resources::{LocalDocumentOutcome, TransferFile, TransferWork},
    media::{AssetPreviewState, AssetPreviewWorkspace},
    request::{GarmentClipboard, GarmentCopy, GlbObjectCommand, GlbObjectContext, GlbObjectMenu, GlbTreeRow, GlbTreeSelection},
};
use feathrise_editor_core::{EditorTextInput, FONT_PATH, SceneEditorSystemSet};
use feathrise_editor_ui::{
    EditorButtonClick, InteractionButton, colors, localization::label_scene, metrics,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
mod dependencies;
pub use dependencies::{GlbHealth, GlbHealthAction};
mod copies;
mod drag;
mod import;
mod mapping;
mod material;
mod material_preview;
#[cfg(test)]
mod material_tests;
mod output;
#[cfg(test)]
mod quality_tests;
#[cfg(test)]
mod texture_tests;
mod transfer;
mod view;
use feathrise_editor_animation_model::retarget::contact::{ContactRequest, sockets};
pub(crate) use output::{finish_export, start_export};
pub(crate) use view::{material_slots, scene};
use view::sync;

#[derive(Component, Clone, Copy, Default)]
struct Body;
#[derive(Component, Clone, Copy, Default)]
struct Output;
#[derive(Component, Clone, Copy, Default)]
struct OutputName;

#[derive(Clone, Copy, Component, PartialEq, Eq)]
enum Button {
    OpenClip,
    Copy,
    Duplicate,
    CancelDuplicate,
    RetryDuplicate,
    CopyObjects,
    PasteObjects,
    CopyGarment,
    Paste,
    Adapt,
    RootFromSelection,
    RootFromClipboard,
    MarkWeapon,
    CompareFeet,
    CompareSword,
    ContactVersion(bool),
    LocateMiss,
    RootVersion(bool),
    RootBake,
    RootClose,
    Dependency(dependencies::Action),
    Map(mapping::Action),
    Import(import::Action),
    Export,
    Confirm,
    Overwrite,
    Cancel,
    Slots,
    Slot(usize),
    Texture(usize, TextureSlot),
    SlotsPrevious,
    SlotsNext,
    Undo,
    Redo,
    Save,
}

#[derive(Clone)]
pub(super) struct Copied {
    document: Arc<AnimationDocument>,
    spans: Arc<[ContentSpan]>,
    kind: ContentKind,
    root: PathBuf,
    origin: PathBuf,
    tab: Option<u64>,
    version: Option<AnimationDocumentVersion>,
}

struct CopyInfo {
    names: Vec<String>,
    count: usize,
    source: String,
    draft: bool,
}

#[derive(Resource, Default)]
pub(crate) struct State {
    selection_revision: Option<u64>,
    shown: Option<Arc<AnimationDocument>>,
    path: Option<PathBuf>,
    project: Option<AnimationProjectIdentity>,
    model: (Option<Entity>, Option<u64>),
    tab: Option<u64>,
    version: Option<AnimationDocumentVersion>,
    root: PathBuf,
    export: bool,
    exporting: bool,
    output_request: Option<std::sync::Weak<crate::resources::TransferWork>>,
    output_name: Option<PathBuf>,
    confirming: bool,
    show_feedback: bool,
    /// 本文件副本只持有原任务的票据。重试重新冻结当前选择，不延长旧文档及其大数组的寿命。
    copies: Option<Arc<TransferWork>>,
    retry_copies: bool,
    duplicate_action: Option<Button>,
    /// 单击和多选都只授权首次展示该选区的草稿。弱引用不延长旧文档寿命。
    copy_selection_version: Option<AnimationDocumentVersion>,
    copied: Option<Copied>,
    copied_info: Option<CopyInfo>,
    inspection: Option<dependencies::Inspection>,
    health: Option<GlbHealth>,
    dependency_busy: bool,
    load_failed: bool,
    cleanable: bool,
    mapping: mapping::Editor,
    review: Option<import::Review>,
    /// None 为常规目录，试播时记录当前版本以便按变化刷新同一组控件。
    motion: Option<(bool, bool, bool)>,
    // 面板只记作者挑选的确切版本。文档卸载或换代后要求重新指定武器。
    weapon: Option<(PathBuf, usize, AnimationDocumentVersion)>,
    drag: Option<Copied>,
    pending_drop: Option<(TransferFile, Copied)>,
    drop_entered: bool,
    drop_hint: Option<String>,
    slots_open: bool,
    slot_node: Option<usize>,
    active_slot: Option<usize>,
    slot_controls: Option<(bool, bool, bool)>,
    writable: bool,
    slot_page: usize,
    slot_hover: Option<Button>,
}

pub(crate) fn install(app: &mut App) {
    app.add_message::<GlbHealthAction>().add_systems(Update, dependencies::act_on_health
        .after(input).in_set(AnimationSystems::Input).in_set(SceneEditorSystemSet::Input));
    app.init_resource::<GlbObjectMenu>().add_message::<GlbObjectCommand>()
        .init_resource::<State>().init_resource::<GlbTreeSelection>().init_resource::<GarmentClipboard>()
        .add_systems(
            Update,
            input
                // 先由时间轴归还上帧鼠标，再认领属性区本帧的真实点击。
                .after(crate::control::input)
                .in_set(AnimationSystems::Input)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (mapping::poll, dependencies::poll, sync, dependencies::labels, mapping::labels, import::labels, material::sync, view::feedback)
                .chain()
                .in_set(AnimationSystems::Presentation)
                .in_set(SceneEditorSystemSet::Presentation),
        );
    drag::install(app);
    material_preview::install(app);
}

impl State {
    // 导入、撤销和重做会更换文档。只让同一会话内仍存在的目标图元沿用原页。
    fn keeps_slot(&self, session: &crate::resources::Session) -> bool {
        !session.source_changed && session.material_target.as_ref().is_some_and(|(version, slot)|
            version.same_session(session) && self.slot_node == Some(slot.node) && session.document.slot_material(*slot).is_some())
            && (session.material_action(&PendingAction::Undo) || session.material_action(&PendingAction::Redo))
    }

    #[cfg(feature = "validation")]
    pub(crate) fn drag_origin(&self) -> Option<&std::path::Path> {
        self.drag.as_ref().map(|source| source.origin.as_path())
    }
}

#[cfg(feature = "validation")]
pub(crate) fn original_button(world: &mut World, action: &str) -> Option<Entity> {
    if action == "dependency-caption" {
        return world.query_filtered::<(Entity, &ComputedNode, &InheritedVisibility), With<dependencies::Caption>>()
            .iter(world).find_map(|(entity, node, visible)|
                (visible.get() && !node.is_empty()).then_some(entity));
    }
    if action == "open-clip" {
        return world.query_filtered::<(Entity, &ComputedNode, &InheritedVisibility),
            With<feathrise_editor_animation_model::request::OpenTreeClip>>()
            .iter(world).find_map(|(entity, node, visible)|
                (visible.get() && node.size().min_element() > 1.).then_some(entity));
    }
    if action == "p3-name" {
        return world.query_filtered::<(Entity, &ComputedNode, &InheritedVisibility), With<import::ReviewName>>()
            .iter(world).find_map(|(entity, node, visible)|
                (visible.get() && node.size().min_element() > 1.).then_some(entity));
    }
    let button = match action {
        "export-cancel" => Button::Cancel,
        key if key.starts_with("p3-") => Button::Import(import::validation_action(world, key)?),
        "copy" => Button::Copy,
        "duplicate-selected" => Button::Duplicate,
        "cancel-duplicate" => Button::CancelDuplicate,
        "retry-duplicate" => Button::RetryDuplicate,
        "copy-objects" => Button::CopyObjects,
        "paste-objects" => Button::PasteObjects,
        "copy-garment" => Button::CopyGarment,
        "paste" => Button::Paste,
        "mapping" => Button::Map(mapping::Action::Toggle),
        "humanoid" => Button::Map(mapping::Action::Definition),
        "mapping-target" => Button::Map(mapping::Action::Pick(1)),
        "mapping-source" => Button::Map(mapping::Action::Pick(0)),
        "mapping-prev" => Button::Map(mapping::Action::Prev),
        "mapping-next" => Button::Map(mapping::Action::Next),
        "mapping-auto" => Button::Map(mapping::Action::Auto),
        "mapping-back" => Button::Map(mapping::Action::Back),
        "mapping-clear" => Button::Map(mapping::Action::Clear),
        row if row.starts_with("mapping-row-") => Button::Map(mapping::Action::Row(row.strip_prefix("mapping-row-")?.parse().ok()?)),
        "mapping-apply" => Button::Map(mapping::Action::Apply),
        "adapt" => Button::Adapt,
        "root-selected" => Button::RootFromSelection,
        "root-copied" => Button::RootFromClipboard,
        "contact-weapon" => Button::MarkWeapon,
        "contact-feet" => Button::CompareFeet,
        "contact-sword" => Button::CompareSword,
        "contact-before" => Button::ContactVersion(false),
        "contact-after" => Button::ContactVersion(true),
        "contact-miss" => Button::LocateMiss,
        "root-moving" => Button::RootVersion(true),
        "root-fixed" => Button::RootVersion(false),
        "root-bake" => Button::RootBake,
        "root-close" => Button::RootClose,
        "dependencies" => Button::Dependency(dependencies::Action::Open),
        "asset-health" => Button::Dependency(dependencies::Action::Health),
        "dependency-locate" => Button::Dependency(dependencies::Action::Locate),
        "cleanup" => Button::Dependency(dependencies::Action::Cleanup),
        "cleanup-confirm" => Button::Dependency(dependencies::Action::ConfirmCleanup),
        "dependency-next" => Button::Dependency(dependencies::Action::Next),
        "dependency-close" => Button::Dependency(dependencies::Action::Close),
        "export" => Button::Export,
        "confirm" => Button::Confirm,
        "slots" => Button::Slots,
        "hovered-slot" => world.resource::<State>().slot_hover?,
        "slot-first" => Button::Slot(0),
        "slot-second" => Button::Slot(1),
        name if name.starts_with("texture-") => {
            // 驱动先点选图元，再检查该页同一行的真实纹理落点。
            let panel = world.get_resource::<State>()?;
            let primitive = panel.active_slot.filter(|i| i / material::SLOTS == panel.slot_page)?;
            let channel = match name {
                "texture-base" => TextureSlot::BaseColor,
                "texture-normal" => TextureSlot::Normal,
                "texture-metal" => TextureSlot::MetallicRoughness,
                "texture-occlusion" => TextureSlot::Occlusion,
                "texture-emissive" => TextureSlot::Emissive,
                _ => return None,
            };
            Button::Texture(primitive % material::SLOTS, channel)
        }
        "slot-undo" => Button::Undo,
        "slot-redo" => Button::Redo,
        "slot-save" => Button::Save,
        _ => return None,
    };
    world
        .query::<(Entity, &Button, &ComputedNode, &InheritedVisibility)>()
        .iter(world)
        .find_map(|(e, b, n, v)| {
            (*b == button && n.size().min_element() > 1. && v.get()).then_some(e)
        })
}

fn copy_info(copied: &Copied, draft: bool, projected: Option<usize>) -> CopyInfo {
    // Ctrl、Shift、框选、文件混选均在投影时去重计数。单选和单类别全选只含一个区间。
    let limit = copied.spans.len().min(6);
    let mut spans = copied.document.tree_rows_checked(&copied.spans[..limit], || false).unwrap_or_default();
    spans.sort_unstable_by_key(|span| (span.kind,span.first));
    let mut previous = None;
    let mut next = 0;
    let mut count = 0;
    let mut names = Vec::new();
    // 重叠区间只计一次；名称只读取前六项，完整选择仍由原快照处理。
    for span in spans {
        if previous != Some(span.kind) { next = 0; previous = Some(span.kind); }
        let first = span.first.max(next);
        if first > span.last { continue; }
        count += span.last - first + 1;
        for row in (first..=span.last).take(6usize.saturating_sub(names.len())) {
            if let Some((_, name)) = copied.document.content_at(span.kind, row) {
                names.push(format!("{} · {name}", row + 1));
            }
        }
        next = span.last.saturating_add(1);
    }
    let source = copied.origin.strip_prefix(&copied.root).unwrap_or(&copied.origin)
        .to_string_lossy().replace('\\', "/");
    CopyInfo { names, count: projected.unwrap_or(count), source, draft }
}


fn queue_paste(state: &mut AnimationEditorState, source: Copied) -> Result<(), String> {
    if state.mix.is_some() { return Err("请先结束当前动作试播或组合".into()); }
    if state.busy() {
        return Err("请等待当前动画任务完成".into());
    }
    // 左树快捷键、粘贴按钮和跨标签拖放都写活动模型。在结束预览或占用任务槽前核对目标。
    if let Some(reason) = state.active.as_deref().and_then(|target| state.source_write_blocker(target)) {
        return Err(reason.into());
    }
    if state.current().is_some_and(|s| s.pose.is_some()) {
        return Err("请先插入或还原当前临时姿势".into());
    }
    state.stop_rig_preview();
    if !state.can_create_clip() {
        return Err("当前目标没有可写入动画的节点".into());
    }
    state.pending = Some(PendingAction::Command(Command::ImportClips {
        source: source.document,
        rows: source.spans,
        adapt: false, plan: None, prepared: None,
        ticket: Arc::downgrade(state.composition_ticket.insert(Arc::new(()))),
    }));
    state.playing = false;
    state.changed();
    Ok(())
}

/// 撤销发布许可，保留原任务槽和输出路径，直到 worker 交还真实写入结果。
fn cancel_output(panel: &mut State, state: &mut AnimationEditorState) -> bool {
    let Some(request) = state.transfer_work.as_ref().filter(|request|
        state.composition_output.is_some() && panel.output_request.as_ref()
            .is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(request)))) else { return false; };
    request.cancel.store(true, std::sync::atomic::Ordering::Release);
    state.composition_ticket = None;
    state.status = if state.export_pending.is_some() { "所选另存已取消，原草稿保留" }
        else { "正在取消所选另存，等待写入结果" }.into();
    panel.output_request = None;
    true
}

fn input(
    mut commands: Commands,
    mut contexts: ParamSet<(AnimationContext, Option<ResMut<InputFocus>>)>,
    mut panel: ResMut<State>,
    mut state: ResMut<AnimationEditorState>,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    buttons: Query<(&Button, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut selection: ResMut<GlbTreeSelection>,
    mut garment: ResMut<GarmentClipboard>,
    mut retirement: Option<ResMut<feathrise_editor_core::retirement::AuthoringRetirement>>,
    (cleanup_references, runtime, binding): (Option<Res<crate::resources::CleanupReferences>>,
        Option<Res<crate::preview::PreviewRuntime>>, Option<Res<crate::resources::BindingState>>),
    tree_rows: Query<(&GlbTreeRow, &RelativeCursorPosition, &InheritedVisibility)>,
    body: Query<&RelativeCursorPosition, With<Body>>,
    (mut fields, mut names): (Query<(Entity, &mut EditableText), With<OutputName>>,
        Query<&mut EditableText, (With<import::ReviewName>, Without<OutputName>)>),
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut menu: MessageReader<GlbObjectCommand>,
) {
    let command = menu.read().last();
    // 原位试播的目录仍属于宿主，作者历史却指向动作源。只撤下控件，保留两份文件各自的槽。
    let previewing = state.in_place_rig_preview();
    if previewing && (panel.slots_open || panel.slot_hover.is_some()) {
        panel.slots_open = false;
        panel.slot_hover = None;
    }
    // 试播和折叠期间仍接受宿主目录的明确改选。离签、目录投影或待映射的骨骼都不能清掉原槽。
    if panel.selection_revision != Some(selection.revision) && !selection.projecting && selection.pending_rig_node.is_none()
        && let Some(path) = selection.path.as_ref()
        && state.active.as_ref() == Some(path) && panel.path.as_ref() == Some(path)
        && let Some(session) = state.sessions.get(path)
        && selection.matches_document(path, &session.document)
        && let Some((_, slot)) = session.material_target.as_ref()
        && !selection.single_item().is_some_and(|i| i.kind == ContentKind::Node && i.id == slot.node)
    {
        if let Some(session) = state.sessions.get_mut(path) { session.material_target = None; }
        panel.slots_open = false;
        panel.slot_hover = None;
        panel.active_slot = None;
    }
    let (available, focused) = {
        let c = contexts.p0();
        (
            c.available(&preview, &media)
                && !c.host.weights_own_viewport
                && !c.guard.blocked()
                && !c.host.scene_dragging
                && panel.project == c.host.project_identity && panel.root == c.host.asset_root
                && (panel.pending_drop.is_some() || media.active(c.host.tab) || c.host.selected_asset == preview.selected_path),
            c.text_input_focused() || c.text.as_deref().is_some_and(|guard| guard.block_shortcuts),
        )
    };
    // 失焦、切标签和忙碌也要领取本次回执。请求取消不会丢弃 work，实际退出仍由 drive 负责。
    if let Some(work) = panel.copies.clone() {
        if let Some(result) = state.bypass_change_detection().take_local_receipt(&work) {
            panel.copies = None;
            panel.retry_copies = matches!(result, LocalDocumentOutcome::Rejected(_) | LocalDocumentOutcome::Cancelled)
                && panel.selection_revision == Some(selection.revision)
                && work.current(&state, &contexts.p0().host, &media, &preview);
            return;
        } else if state.transfer_work.as_ref().is_none_or(|active| !Arc::ptr_eq(active, &work)) {
            // 工程切换可能连同任务和回执一起替换动画状态，旧票不能永久占住新面板。
            panel.copies = None;
            return;
        }
    }
    // 同帧取消优先于清理确认和导入。输入法独占的 Esc 不会撤销面板或后台任务。
    let escape = contexts.p0().cancel_requested(keys.as_deref());
    if state.ready_import.is_some() || panel.review.is_some() {
        let action = buttons.iter().find_map(|(b, click)| match b {
            Button::Import(action) if click.is_clicked() => Some(*action), _ => None,
        });
        let closing = {
            let c = contexts.p0();
            escape || !c.window_accepts_input() || state.ready_import.as_ref().is_none_or(|p|
                !p.transfer.current(&state, &c.host, &media, &preview)
                    || p.transfer.cancel.load(std::sync::atomic::Ordering::Acquire))
        };
        if let Some(retirement) = retirement.as_deref_mut() {
            let decision = if closing { Some(import::Action::Cancel) } else { action.filter(|_| available) };
            if decision.is_some() { state.mouse_owned = true; }
            import::input(&mut panel, &mut state, decision, names.single_mut().ok().as_deref_mut(), retirement,
                |state| crate::preview::check_clip_import_preview(state, &preview, runtime.as_deref(), binding.as_deref()));
        }
        if panel.review.is_none() && let Some(mut focus) = contexts.p1() { focus.clear(); }
        return;
    }
    if !available { return; }
    // 取消按钮和 Esc 共用同一票据。后台核对磁盘尚未退出时也要显示取消中，Esc 不占用鼠标。
    if let Some(work) = &panel.copies {
        let clicked = buttons.iter().any(|(button, click)| *button == Button::CancelDuplicate && click.is_clicked());
        if escape || clicked {
            work.cancel.store(true, std::sync::atomic::Ordering::Release);
            state.status = "正在取消创建动画副本…".into();
            state.mouse_owned |= clicked;
            state.changed();
            return;
        }
    }
    if escape { return; }
    // 已经核过摘要的旧路径不能被编辑框中的新名字继承。即使改回旧名也重新询问。
    if state.export_overwrite.is_some() && panel.export && let Ok((_, edit)) = fields.single()
        && output::destination(&panel.root, &edit.value().to_string()).ok().as_ref() != panel.output_name.as_ref()
    {
        state.export_guard = None;
        state.export_selection = None;
        state.export_overwrite = None;
        panel.confirming = false;
    }
    // 忙碌提示也要核对菜单身份和快捷键归属，不能把旧标签的粘贴提示留给新文档。
    let command = command.filter(|GlbObjectCommand(binding, _)|
        state.active.as_ref() == Some(&binding.path)
            && panel.object_context(selection.revision).as_ref() == Some(binding)
            && state.sessions.get(&binding.path).is_some_and(|s| binding.version.matches(s)));
    let shortcuts = keys.as_deref().filter(|k| !focused && k.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])
        && k.any_just_pressed([KeyCode::KeyC, KeyCode::KeyV, KeyCode::KeyA])
        && (body.iter().any(|b| b.cursor_over()) || tree_rows.iter().any(|(row,c,v)|
            state.active.as_ref() == Some(&row.path) && c.cursor_over() && v.get())));
    if state.busy() {
        // 副本正在显示具体进度，拒绝其他命令时要保留创建或取消状态。
        let generic_notice = panel.copies.is_none();
        if command.is_some() || shortcuts.is_some_and(|k| k.any_just_pressed([KeyCode::KeyC, KeyCode::KeyV])) {
            panel.dependency_busy = generic_notice;
        }
        for (button, click) in &buttons {
            if !click.is_clicked() { continue; }
            match button {
                Button::Cancel if cancel_output(&mut panel, &mut state) => {}
                Button::Dependency(dependencies::Action::Close) => dependencies::close(&mut panel, retirement.as_deref_mut()),
                Button::Dependency(_) | Button::Copy | Button::CopyObjects | Button::Paste
                    | Button::PasteObjects | Button::Adapt => panel.dependency_busy = generic_notice,
                _ => continue,
            }
            state.mouse_owned = true;
            break;
        }
        return;
    }
    let Some(path) = state.active.clone() else {
        return;
    };
    let Some(doc) = state.sessions.get(&path).map(|s| s.document.clone()) else {
        return;
    };
    if panel.path.as_ref() != Some(&path)
        || panel.tab.is_some_and(|id| preview.selected_tab != Some(id) || media.expanded.as_ref().is_none_or(|tab| tab.id != id))
        || !panel
            .shown
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(shown, &doc))
    {
        return;
    }
    if panel
        .pending_drop
        .as_ref()
        .is_some_and(|(target, _)| target.path == path)
    {
        let (target, source) = panel.pending_drop.take().unwrap();
        panel.show_feedback = true;
        if panel.tab != Some(target.tab) || panel.version.as_ref() != Some(&target.version)
            || !source.live(&state, &media)
        {
            state.status = "拖放的来源或目标已变化，请重新选择".into();
            state.changed();
        } else if let Err(error) = panel.paste(&mut state, source, true, false) {
            state.status = error;
            state.changed();
        }
        return;
    }
    // 切签恢复的是当前宿主已验证的槽，不能覆盖同文件待处理的双击或目录投影。
    if !previewing && (selection.path.as_ref() != Some(&path)
        || !selection.open && !selection.projecting && selection.pending_rig_node.is_none())
    {
        let revision = selection.revision;
        material::restore_target(&mut panel, &state, &mut selection, &path);
        if selection.revision != revision { selection.bind_primary(Some(Arc::downgrade(&doc))); }
    }
    let tree_bound = selection.matches_document(&path, &doc);
    let item = selection.item.filter(|_| tree_bound);
    // 同路径新草稿可能早于目录发布。等目录复核原主项后再消费双击或更新槽位。
    let updated = panel.selection_revision != Some(selection.revision)
        && (tree_bound || selection.path.as_ref() != Some(&path));
    // 打开是一次性请求。编辑事件后属性刷新也会推进选区修订，不能据此再次打开只读时间轴。
    let open = updated && tree_bound && std::mem::take(&mut selection.open);
    if updated {
        panel.selection_revision = Some(selection.revision);
        panel.retry_copies = false;
        panel.show_feedback = false;
        if let Some(item) = selection.single_item().filter(|i| tree_bound && i.kind == ContentKind::Node) {
            let same = panel.slot_node == Some(item.id);
            panel.slot_node = (doc.material_slot_count(item.id) > 0).then_some(item.id);
            if !same {
                panel.slot_page = 0;
                panel.active_slot = None;
            }
        } else {
            panel.slot_node = None;
            panel.slots_open = false;
        }
        panel.export = false;
    }
    // 目录投影晚于材质回执。这里只续记已验证的图元，不给旧稿树行重新授权。
    if panel.slots_open && state.sessions.get(&path).is_some_and(|s|
        s.material_target.as_ref().is_none_or(|(v, slot)| !v.matches(s) || panel.slot_node != Some(slot.node))
        && (tree_bound || panel.selection_revision == Some(selection.revision) && panel.keeps_slot(s)))
    {
        material::remember_target(&panel, &mut state);
    }
    let mut action = buttons.iter().find(|(_, c)| c.is_clicked()).map(|(b, _)| *b);
    let menu_row = if let Some(GlbObjectCommand(_, row)) = command {
        action = Some(if row.is_some() { Button::CopyObjects } else { Button::PasteObjects });
        row.as_ref()
    } else { None };
    if open && item.is_some_and(|item| item.kind == ContentKind::Node) {
        if previewing { return; }
        // 只有经源路径和网格号复核、实际选中的节点才会带此标记。直接展开，重复定位不能反向关掉。
        panel.slots_open = panel.slot_node.is_some_and(|node| doc.can_replace_material(node));
        material::remember_target(&panel, &mut state);
        if !panel.slots_open { state.status = "当前 GLB 节点没有可替换的材质槽".into(); }
        return;
    }
    if open { action = Some(Button::OpenClip); }
    if action.is_none() && let Some(keys) = shortcuts {
        if keys.just_pressed(KeyCode::KeyC) { action = Some(Button::Copy); }
        if keys.just_pressed(KeyCode::KeyV) { action = Some(Button::Paste); }
        if let Some(item) = item && keys.just_pressed(KeyCode::KeyA) {
            selection.all_in_document(&doc, item.kind);
        }
    }
    let Some(action) = action else {
        return;
    };
    // 试播时只允许切换这份候选、确认或关闭。树双击和粘贴快捷键也走同一分发。
    if state.mix.as_ref().is_some_and(|draft| draft.motion.is_some())
        && !matches!(action, Button::RootVersion(_) | Button::ContactVersion(_) | Button::LocateMiss | Button::RootBake | Button::RootClose)
    {
        return;
    }
    state.mouse_owned = true;
    if matches!(
        action,
        Button::Copy | Button::CopyObjects | Button::PasteObjects
            | Button::CopyGarment
            | Button::Paste
            | Button::Adapt
            | Button::RootFromSelection | Button::RootFromClipboard | Button::RootVersion(_) | Button::RootBake
            | Button::MarkWeapon | Button::CompareFeet | Button::CompareSword | Button::ContactVersion(_) | Button::LocateMiss
            | Button::Export
            | Button::Confirm
            | Button::Overwrite
    ) {
        panel.show_feedback = true;
    }
    match action {
        Button::Dependency(action) => {
            if updated { return; }
            let context = contexts.p0();
            if let Err(error) = dependencies::input(action, &mut panel, &mut state, &selection, &context.host,
                &preview, &media, cleanup_references.as_deref(), retirement.as_deref_mut(), &mut commands) {
                panel.show_feedback = true;
                state.status = error;
            }
            return;
        }
        Button::Duplicate | Button::RetryDuplicate => {
            if updated || panel.duplicate_action != Some(action) { return; }
            panel.show_feedback = true;
            let context = contexts.p0();
            if let Err(error) = panel.queue_copies(&mut state, &selection, &context.host, &media, &preview) {
                state.status = error;
                panel.retry_copies = true;
            }
        }
        Button::CancelDuplicate | Button::Import(_) => return,
        Button::CopyGarment => {
            let Some(item) = selection.single_item().filter(|item| tree_bound && !updated
                && item.kind == ContentKind::Node && doc.material_slot_count(item.id) > 0) else { return };
            if state.sessions.get(&path).is_none_or(|s| s.source_changed || s.pose.is_some()) {
                state.status = "请先处理来源更新或未插帧的临时姿势".into();
            } else {
                // 与动作剪贴板一样只捕获作者所见的版本，切换目标后不会重新读取来源文件。
                let previous = garment.0.replace(GarmentCopy { document: doc.clone(), node: item.id, root: panel.root.clone() });
                if let Some(retirement) = retirement.as_deref_mut() { retirement.push(previous); }
                state.status = "已复制服装网格，请在角色修权页选中身体图元后绑定".into();
            }
        }
        Button::OpenClip => {
            let row = item.filter(|i| i.kind == ContentKind::Animation)
                .and_then(|i| doc.clip_position(i.id));
            if let Some(row) = row && let Err(error) = open_clip(&mut state, &path, &doc, row) {
                state.status = error.into();
            }
        }
        // 纹理槽仅接收正在拖动的纹理，点击或键盘触发绝不执行替换。
        Button::Texture(..) => return,
        Button::Slots | Button::Slot(_) | Button::SlotsNext | Button::SlotsPrevious | Button::Undo | Button::Redo | Button::Save => {
            if previewing { return; }
            let context = contexts.p0();
            material::action(action, &doc, &mut panel, &mut state, context.host.project_identity.as_ref());
        }
        Button::Copy | Button::CopyObjects if state.current().is_some_and(|session| session.pose.is_some())
            || state.sessions.get(&path).is_some_and(|session| session.pose.is_some()) => {
                state.status = "请先插入或还原临时姿势".into();
            }
        Button::Copy | Button::CopyObjects if doc.read_only => {
            state.status = doc.warnings.first().cloned().unwrap_or_else(|| "来源只读，请检查 GLB 及其外部资源".into());
        }
        Button::Copy | Button::CopyObjects if !state.can_freeze_transfer(&path) => {
            state.status = "请先处理来源更新或未确认的操作".into();
        }
        Button::Copy | Button::CopyObjects => match menu_row.map_or_else(
            || panel.freeze(&selection), |row| panel.freeze_row(&selection, row)) {
            Some(copied) => {
                panel.mapping.close();
                let count = selection.visible_count().filter(|_| menu_row.is_none_or(|row| selection.contains(&row.path, row.item)));
                panel.copied_info = Some(copy_info(&copied, state.sessions.get(&path).is_some_and(|session| session.dirty()), count));
                state.status = if copied.kind() == ContentKind::Node {
                    "已复制所选模型，打开另一个 GLB 后粘贴"
                } else { "已复制所选动画，打开目标 GLB 后粘贴" }.into();
                let previous = panel.copied.replace(copied);
                if let Some(retirement) = retirement.as_deref_mut() { retirement.push(previous); }
            }
            None => state.status = "请选择模型节点、动画片段，或连同骨架选择可组合的内容".into(),
        },
        Button::MarkWeapon => {
            if !updated && tree_bound && let Some(item) = selection.single_item()
                && item.kind == ContentKind::Node
                && doc.nodes.get(item.id).is_some_and(|node| node.name == sockets::GRIP)
            {
                let version = AnimationDocumentVersion::capture(&state.sessions[&path]);
                panel.weapon = Some((path, item.id, version));
                state.status = "已选定武器。复制来源动作后，在目标角色上选择双手剑对照".into();
            }
        }
        Button::LocateMiss => {
            if let Err(error) = root_motion::locate_miss(&mut state) { state.status = error; }
        }
        Button::RootFromSelection | Button::RootFromClipboard | Button::RootVersion(_) | Button::RootBake
        | Button::CompareFeet | Button::CompareSword | Button::ContactVersion(_) => {
            let result = match action {
                Button::RootVersion(moving) | Button::ContactVersion(moving) => root_motion::select(&mut state, moving),
                Button::RootBake => root_motion::confirm(&mut state),
                _ if panel.mapping.open() => Err("请先应用或关闭骨架映射".into()),
                Button::RootFromSelection => selection.single_item()
                    .filter(|entry| tree_bound && !updated && entry.kind == ContentKind::Animation)
                    .and_then(|entry| doc.clip_position(entry.id))
                    .ok_or_else(|| "请在当前模型选择一个动画片段".to_owned())
                    .and_then(|row| root_motion::preview(&mut state, &path, &doc, row, true)),
                _ => panel.copied.as_ref()
                    .filter(|copy| copy.kind() == ContentKind::Animation && copy.root == panel.root && panel.copied_info.as_ref().is_some_and(|info| info.count == 1))
                    .and_then(|copy| Some((copy, copy.document.clip_position(copy.spans.first()?.first)?)))
                    .ok_or_else(|| "请先复制一个来源动作".to_owned())
                    .and_then(|(copy, row)| {
                        let contacts = match action {
                            Button::CompareFeet => Some(ContactRequest::Feet),
                            Button::CompareSword => {
                                let (path, grip_node, identity) = panel.weapon.as_ref().ok_or("请先在武器上选择 Socket_Grip 并指定武器")?;
                                let weapon = state.sessions.get(path).ok_or("武器已关闭，请重新指定")?;
                                Some(ContactRequest::Sword {
                                    path: path.clone(), grip_node: *grip_node,
                                    document: weapon.document.clone(), version: identity.clone(),
                                })
                            }
                            _ => None,
                        };
                        root_motion::preview_trial(&mut state, &copy.origin, &copy.document, row, true, contacts)
                    }),
            };
            if let Err(error) = result { state.status = error; }
        }
        Button::RootClose => root_motion::dismiss(&mut state),
        Button::Map(action) => {
            panel.show_feedback = true;
            if let Err(error) = mapping::input(action, &mut panel, &mut state, &doc) {
                state.status = error;
            }
        }
        Button::Paste | Button::PasteObjects | Button::Adapt => {
            if panel.mapping.open() { state.status = "请先应用或关闭骨架映射".into(); return; }
            let result = panel
                .copied
                .clone()
                .filter(|c| c.root == panel.root && (action != Button::PasteObjects || c.kind() == ContentKind::Node))
                .ok_or_else(|| "请先从来源 GLB 复制模型或动作".to_owned())
                .and_then(|c| panel.paste(&mut state, c, false, action == Button::Adapt));
            if let Err(error) = result {
                state.status = error;
            }
        }
        Button::Export => {
            state.export_guard = None;
            state.export_selection = None;
            state.export_overwrite = None;
            if selection.frozen_spans_in(&path, &doc).is_empty() {
                state.status = "请先选择要另存的 GLB 内容".into();
            } else if let Ok((entity, mut edit)) = fields.single_mut() {
                let relative = path.strip_prefix(&panel.root).unwrap_or(path.as_path());
                let stem = relative
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("内容");
                edit.clear();
                edit.editor.set_text(
                    &relative
                        .with_file_name(format!("{stem}_所选.glb"))
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
                edit.queue_edit(TextEdit::SelectAll);
                if let Some(mut f) = contexts.p1() {
                    f.set(entity, FocusCause::Navigated);
                }
                panel.export = true;
            }
        }
        Button::Confirm | Button::Overwrite if panel.export => {
            let Ok((_, edit)) = fields.single() else {
                return;
            };
            if edit.is_composing() {
                return;
            }
            let root = panel.root.clone();
            let destination = match output::destination(&root, &edit.value().to_string()) {
                Ok(path) => path,
                Err(error) => { state.status = error; state.changed(); return; }
            };
            if action == Button::Overwrite {
                let context = contexts.p0();
                if state.export_guard.as_ref().is_none_or(|guard|
                    !guard.current(&state, &context.host, &media, &preview))
                {
                    state.status = "覆盖确认已过期，请重新选择另存内容".into();
                    state.export_overwrite = None;
                    state.export_guard = None;
                    state.changed();
                    return;
                }
            }
            state.export_guard = None;
            panel.output_name = Some(destination.clone());
            if let Err(error) = output::queue(&mut panel, &mut state, &selection, destination, action == Button::Overwrite) {
                state.status = error;
                state.changed();
                return;
            }
            if let Some(mut f) = contexts.p1() {
                f.clear();
            }
        }
        Button::Cancel | Button::Confirm | Button::Overwrite => {
            panel.export = false;
            state.export_guard = None;
            state.export_selection = None;
            state.export_overwrite = None;
            if let Some(mut f) = contexts.p1() {
                f.clear();
            }
        }
    }
    state.changed();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data::tests::test_document, resources::Session, types::PoseProperty};

    #[test]
    fn copy_summary_uses_frozen_selection_and_deduplicates_overlapping_ranges() {
        let root = PathBuf::from("assets");
        let path = root.join("动作/来源.glb");
        let mut document = test_document();
        for i in 2..8 {
            let mut clip = document.clips[0].clone();
            clip.name = format!("动作 {i}");
            clip.source_index = i;
            document.clips.push(clip);
        }
        let panel = State {
            shown: Some(Arc::new(document)),
            path: Some(path),
            root,
            ..default()
        };
        let mut selection = GlbTreeSelection::default();
        let source = panel.path.clone().unwrap();
        let select = |selection: &mut GlbTreeSelection, kind, id, ctrl, shift| selection.select(
            source.clone(), Some(crate::data::ContentItem { kind, id }), ctrl, shift, false);
        select(&mut selection, ContentKind::Animation, 0, false, false);
        select(&mut selection, ContentKind::Animation, 5, true, true); // Ctrl+Shift 包含已选的第 1 行。
        select(&mut selection, ContentKind::Animation, 7, true, false);
        let frozen = panel.freeze(&selection).expect("动画选区可复制");
        select(&mut selection, ContentKind::Node, 0, true, false);
        assert!(panel.freeze(&selection).is_none(), "跨类别选区不能当成整组动画复制");
        let info = copy_info(&frozen, true, None);
        assert_eq!(info.count, 7);
        assert_eq!(info.names.len(), 6);
        assert_eq!(info.names[0], "1 · 挥剑");
        assert_eq!(info.names[1], "2 · 待机");
        assert_eq!(info.source, "动作/来源.glb");
        assert!(info.draft);
    }

    #[test]
    fn double_clicked_clip_opens_its_timeline_and_preserves_pending_pose() {
        let path = PathBuf::from("assets/来源.glb");
        let mut document = test_document();
        document.clips[1].source_index = 17; // 会话稳定 ID 不等于当前显示行号。
        let session = Session::new(document);
        let document = session.document.clone();
        let mut state = AnimationEditorState { active: Some(path.clone()), visible: true, ..default() };
        state.sessions.insert(path.clone(), session);
        assert!(state.select_current_clip());
        assert!(state.enter_animation_edit());
        open_clip(&mut state, &path, &document, 1).expect("播放第二个显示行");
        assert_eq!(state.active_clip(), 1);
        assert!(!state.playing);
        assert!(state.timeline_shown() && !state.editing_animation() && !state.editable());
        assert!(state.can_edit_selected() && state.enter_animation_edit());
        open_clip(&mut state, &path, &document, 1).unwrap();
        assert!(!state.editing_animation(), "重新双击当前片段也必须回到预览");
        assert!(state.enter_animation_edit());
        state.current_mut().unwrap().set_pose(0, Transform::from_xyz(1.0, 0.0, 0.0), PoseProperty::Translation);
        assert!(open_clip(&mut state, &path, &document, 0).unwrap_err().contains("临时姿势"));
        assert_eq!(state.active_clip(), 1);
        assert!(state.current().unwrap().pose.is_some());
        assert!(!state.playing);
        state.current_mut().unwrap().pose = None;
        state.current_mut().unwrap().source_changed = true;
        assert!(open_clip(&mut state, &path, &document, 0).unwrap_err().contains("已更新"));
        assert_eq!(state.active_clip(), 1);
    }
}
