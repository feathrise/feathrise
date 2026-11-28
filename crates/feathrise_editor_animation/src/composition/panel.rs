//! 当前文件的 GLB 内容目录，按页投影有限行。剪贴板持有明确来源的草稿快照。

use super::super::{
    context::AnimationContext,
    data::{AnimationDocument, ContentKind, ContentSpan},
    resources::{AnimationEditorState, PendingAction, SelectionOutput, TaskResult, Work},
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
    media::{AssetPreviewState, AssetPreviewWorkspace},
};
use feathrise_editor_core::{EditorTextInput, FONT_PATH, SceneEditorSystemSet};
use feathrise_editor_ui::{
    EditorButtonClick, InteractionButton, colors, localization::label_scene, metrics,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
mod drag;
mod material;
mod material_preview;
mod output;
mod view;
use output::export;
pub(crate) use view::scene;
use view::sync;

const ROWS: usize = 6;
#[derive(Component, Clone, Copy, Default)]
struct Body;
#[derive(Component, Clone, Copy, Default)]
struct Output;
#[derive(Component, Clone, Copy, Default)]
struct OutputName;
#[derive(Component, Clone, Copy, Default)]
struct RowText(usize);

#[derive(Clone, Copy, Component, PartialEq, Eq)]
enum Button {
    Open,
    Kind(ContentKind),
    Row(usize),
    Previous,
    Next,
    Copy,
    Paste,
    Adapt,
    Export,
    Confirm,
    Overwrite,
    Cancel,
    Slots,
    Slot(usize),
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
    root: PathBuf,
    origin: PathBuf,
}

struct CopyInfo {
    names: Vec<String>,
    count: usize,
    source: String,
    draft: bool,
}

#[derive(Resource, Default)]
pub(super) struct State {
    open: bool,
    kind: ContentKind,
    page: usize,
    spans: Vec<ContentSpan>,
    anchor: Option<usize>,
    shown: Option<Arc<AnimationDocument>>,
    path: Option<PathBuf>,
    root: PathBuf,
    export: bool,
    exporting: bool,
    confirming: bool,
    show_feedback: bool,
    copied: Option<Copied>,
    copied_info: Option<CopyInfo>,
    drag: Option<Copied>,
    pending_drop: Option<(PathBuf, Copied)>,
    slots_open: bool,
    slot_node: Option<usize>,
    active_slot: Option<usize>,
    slot_controls: (bool, bool, bool),
    slot_page: usize,
    slot_drag: Option<(std::sync::Weak<AnimationDocument>, usize)>,
    slot_hover: Option<usize>,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<State>()
        .add_systems(
            Update,
            input
                .in_set(AnimationSystems::Input)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (sync, material::sync, view::feedback)
                .chain()
                .in_set(AnimationSystems::Presentation)
                .in_set(SceneEditorSystemSet::Presentation),
        );
    drag::install(app);
    material_preview::install(app);
}

fn selected(spans: &[ContentSpan], kind: ContentKind, i: usize) -> bool {
    spans
        .iter()
        .any(|s| s.kind == kind && (s.first..=s.last).contains(&i))
}

#[cfg(feature = "validation")]
pub(crate) fn original_button(world: &mut World, action: &str) -> Option<Entity> {
    let button = match action {
        "open" => Button::Open,
        "first" => Button::Row(0),
        "second" => Button::Row(1),
        "copy" => Button::Copy,
        "paste" => Button::Paste,
        "export" => Button::Export,
        "confirm" => Button::Confirm,
        "slots" => Button::Slots,
        "slot-first" => Button::Slot(0),
        "slot-second" => Button::Slot(1),
        "objects" => Button::Kind(ContentKind::Node),
        "materials" => Button::Kind(ContentKind::Material),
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

impl State {
    fn select(&mut self, row: usize, ctrl: bool, shift: bool) {
        let kind = self.kind;
        let anchor = if shift {
            self.anchor.unwrap_or(row)
        } else {
            row
        };
        if !ctrl {
            self.spans.clear();
        }
        if ctrl && !shift && selected(&self.spans, kind, row) {
            let mut split = Vec::new();
            self.spans.retain(|s| {
                if s.kind != kind || row < s.first || row > s.last {
                    return true;
                }
                if s.first < row {
                    split.push(ContentSpan {
                        last: row - 1,
                        ..*s
                    });
                }
                if s.last > row {
                    split.push(ContentSpan {
                        first: row + 1,
                        ..*s
                    });
                }
                false
            });
            self.spans.extend(split);
        } else {
            self.spans.push(ContentSpan {
                kind,
                first: anchor.min(row),
                last: anchor.max(row),
            });
        }
        self.anchor = Some(anchor);
    }
    pub(super) fn freeze(&self) -> Option<Copied> {
        if self.spans.is_empty() || self.spans.iter().any(|s| s.kind != ContentKind::Animation) {
            return None;
        }
        Some(Copied {
            document: self.shown.clone()?,
            spans: self.spans.clone().into(),
            root: self.root.clone(),
            origin: self.path.clone()?,
        })
    }
}

fn copy_info(copied: &Copied, draft: bool) -> CopyInfo {
    let mut spans = copied.spans.to_vec();
    spans.sort_unstable_by_key(|span| span.first);
    let mut next = 0;
    let mut count = 0;
    let mut names = Vec::new();
    // 重叠区间只计一次；名称只读取前六项，整组动画仍由原快照处理。
    for span in spans {
        let first = span.first.max(next);
        if first > span.last { continue; }
        count += span.last - first + 1;
        for row in (first..=span.last).take(6usize.saturating_sub(names.len())) {
            if let Some((_, name)) = copied.document.content_at(ContentKind::Animation, row) {
                names.push(format!("{} · {name}", row + 1));
            }
        }
        next = span.last.saturating_add(1);
    }
    let source = copied.origin.strip_prefix(&copied.root).unwrap_or(&copied.origin)
        .to_string_lossy().replace('\\', "/");
    CopyInfo { names, count, source, draft }
}

fn preview_content(
    state: &mut AnimationEditorState,
    path: &Path,
    document: &Arc<AnimationDocument>,
    row: usize,
) -> Result<(), &'static str> {
    let session = state.sessions.get(path).ok_or("动画来源已改变，请重新选择")?;
    if state.active.as_deref() != Some(path) || !Arc::ptr_eq(&session.document, document)
        || session.document.clips.get(row).is_none()
    {
        return Err("动画来源已改变，请重新选择");
    }
    if session.pose.is_some() || state.current().is_some_and(|current| current.pose.is_some()) {
        return Err("请先插入或还原临时姿势");
    }
    if session.source_changed {
        return Err("动作源已更新，请先处理当前草稿");
    }
    let duration = session.metadata.durations.get(row).copied().unwrap_or(0.0);
    let name = session.document.clips[row].name.clone();
    // 行号对应当前草稿中的片段位置，不是可能因删除而变化的磁盘动画序号。
    state.stop_rig_preview();
    state.sessions.get_mut(path).expect("已核对当前动画会话").select_clip(row);
    state.weight_rest = None;
    state.playing = duration > 0.0;
    // 在同一来源的编辑态切片段仍保留保存权限；只读预览不会隐式进入编辑态。
    state.select_current_clip();
    state.status = if state.playing {
        format!("已选择「{name}」，开始播放")
    } else {
        "该动画没有可播放时长".into()
    };
    Ok(())
}

fn queue_paste(
    state: &mut AnimationEditorState,
    source: Copied,
    adapt: bool,
) -> Result<(), String> {
    if state.busy() {
        return Err("请等待当前动画任务完成".into());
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
        adapt,
    }));
    state.playing = false;
    state.changed();
    Ok(())
}

fn input(
    mut contexts: ParamSet<(AnimationContext, Option<ResMut<InputFocus>>)>,
    mut panel: ResMut<State>,
    mut state: ResMut<AnimationEditorState>,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    buttons: Query<(&Button, &EditorButtonClick), Changed<EditorButtonClick>>,
    body: Query<&RelativeCursorPosition, With<Body>>,
    mut fields: Query<(Entity, &mut EditableText), With<OutputName>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
) {
    let (available, focused) = {
        let c = contexts.p0();
        (
            c.available(&preview, &media)
                && media.active(c.host.tab)
                && !c.host.weights_own_viewport
                && !c.guard.blocked()
                && !c.host.scene_dragging
                && (panel.pending_drop.is_some() || c.host.selected_asset == preview.selected_path),
            c.text_input_focused(),
        )
    };
    if !available || state.busy() {
        return;
    }
    let Some(path) = state.active.clone() else {
        return;
    };
    let Some(doc) = state.sessions.get(&path).map(|s| s.document.clone()) else {
        return;
    };
    if panel.path.as_ref() != Some(&path)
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
        .is_some_and(|(target, _)| target == &path)
    {
        let (_, source) = panel.pending_drop.take().unwrap();
        panel.show_feedback = true;
        if let Err(error) = queue_paste(&mut state, source, false) {
            state.status = error;
            state.changed();
        }
        return;
    }
    let keys = keys.as_deref();
    let ctrl = keys.is_some_and(|k| k.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
    let shift = keys.is_some_and(|k| k.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
    let mut action = buttons
        .iter()
        .find(|(_, c)| c.is_clicked())
        .map(|(b, _)| *b);
    if action.is_none() && panel.open && !focused && ctrl && body.iter().any(|b| b.cursor_over()) {
        if keys.is_some_and(|k| k.just_pressed(KeyCode::KeyC)) {
            action = Some(Button::Copy);
        }
        if keys.is_some_and(|k| k.just_pressed(KeyCode::KeyV)) {
            action = Some(Button::Paste);
        }
        if keys.is_some_and(|k| k.just_pressed(KeyCode::KeyA)) && doc.content_count(panel.kind) > 0
        {
            let kind = panel.kind;
            panel.spans.retain(|s| s.kind != kind);
            panel.spans.push(ContentSpan {
                kind,
                first: 0,
                last: doc.content_count(kind) - 1,
            });
        }
    }
    let Some(action) = action else {
        return;
    };
    state.mouse_owned = true;
    if matches!(
        action,
        Button::Copy
            | Button::Paste
            | Button::Adapt
            | Button::Export
            | Button::Confirm
            | Button::Overwrite
    ) {
        panel.show_feedback = true;
    }
    match action {
        Button::Open => panel.open = !panel.open,
        Button::Kind(kind) => {
            panel.kind = kind;
            panel.page = 0;
            panel.anchor = None;
        }
        Button::Row(i) => {
            let row = panel.page * ROWS + i;
            if row < doc.content_count(panel.kind) {
                panel.select(row, ctrl, shift);
                if panel.kind == ContentKind::Animation && !ctrl && !shift {
                    panel.show_feedback = true;
                    if let Err(error) = preview_content(&mut state, &path, &doc, row) {
                        state.status = error.into();
                    }
                }
                if panel.slots_open && panel.kind == ContentKind::Node {
                    panel.slot_node = (doc.material_slot_count(row) > 0).then_some(row);
                    panel.slot_page = 0;
                    panel.active_slot = None;
                }
            }
        }
        Button::Slots | Button::Slot(_) | Button::SlotsNext | Button::SlotsPrevious | Button::Undo | Button::Redo | Button::Save =>
            material::action(action, &doc, &mut panel, &mut state),
        Button::Previous => panel.page = panel.page.saturating_sub(1),
        Button::Next => {
            panel.page =
                (panel.page + 1).min(doc.content_count(panel.kind).saturating_sub(1) / ROWS)
        }
        Button::Copy if state.current().is_some_and(|session| session.pose.is_some())
            || state.sessions.get(&path).is_some_and(|session| session.pose.is_some()) => {
                state.status = "请先插入或还原临时姿势".into();
            }
        Button::Copy => match panel.freeze() {
            Some(copied) => {
                panel.copied_info = Some(copy_info(&copied, state.sessions.get(&path).is_some_and(|session| session.dirty())));
                panel.copied = Some(copied);
                state.status = "已复制所选动画，打开目标 GLB 后粘贴".into();
            }
            None => state.status = "请先选择一个或多个动画片段".into(),
        },
        Button::Paste | Button::Adapt => {
            let result = panel
                .copied
                .clone()
                .filter(|c| c.root == panel.root)
                .ok_or_else(|| "请先从来源 GLB 复制动作".to_owned())
                .and_then(|c| queue_paste(&mut state, c, action == Button::Adapt));
            if let Err(error) = result {
                state.status = error;
            }
        }
        Button::Export => {
            if panel.spans.is_empty() {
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
            let name = edit.value().to_string();
            let root = panel.root.clone();
            let spans = panel.spans.clone();
            let overwrite = state
                .export_overwrite
                .take()
                .filter(|(source, _, _)| {
                    action == Button::Overwrite
                        && std::sync::Weak::ptr_eq(source, &Arc::downgrade(&doc))
                })
                .map(|(_, path, baseline)| (path, baseline));
            let generation = state
                .model_generation
                .as_ref()
                .filter(|(p, _)| p == &path)
                .map(|(_, g)| *g);
            state.selection_written = false;
            let ticket = Arc::downgrade(state.composition_ticket.insert(Arc::new(())));
            state.work = Some(Work {
                path,
                generation,
                saving: true,
                task: IoTaskPool::get().spawn(async move {
                    TaskResult::Exported(export(&root, &name, doc, spans, overwrite, ticket))
                }),
            });
            panel.exporting = true;
            if let Some(mut f) = contexts.p1() {
                f.clear();
            }
        }
        Button::Cancel | Button::Confirm | Button::Overwrite => {
            panel.export = false;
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
        let mut panel = State {
            shown: Some(Arc::new(document)),
            path: Some(path),
            root,
            ..default()
        };
        panel.select(0, false, false);
        panel.select(5, true, true); // Ctrl+Shift 包含已选的第 1 行。
        panel.select(7, true, false);
        let frozen = panel.freeze().expect("动画选区可复制");
        panel.kind = ContentKind::Node;
        panel.select(0, true, false);
        assert!(panel.freeze().is_none(), "跨类别选区不能当成整组动画复制");
        let info = copy_info(&frozen, true);
        assert_eq!(info.count, 7);
        assert_eq!(info.names.len(), 6);
        assert_eq!(info.names[0], "1 · 挥剑");
        assert_eq!(info.names[1], "2 · 待机");
        assert_eq!(info.source, "动作/来源.glb");
        assert!(info.draft);
    }

    #[test]
    fn content_preview_uses_current_row_and_preserves_editing_and_pose() {
        let path = PathBuf::from("assets/来源.glb");
        let mut document = test_document();
        document.clips[1].source_index = 17; // 会话稳定 ID 不等于当前显示行号。
        let session = Session::new(document);
        let document = session.document.clone();
        let mut state = AnimationEditorState { active: Some(path.clone()), visible: true, ..default() };
        state.sessions.insert(path.clone(), session);
        assert!(state.select_current_clip());
        assert!(state.enter_animation_edit());
        preview_content(&mut state, &path, &document, 1).expect("播放第二个显示行");
        assert_eq!(state.active_clip(), 1);
        assert!(state.playing);
        assert!(state.editable());
        assert!(state.can_edit_selected());
        state.playing = false;
        state.current_mut().unwrap().set_pose(0, Transform::from_xyz(1.0, 0.0, 0.0), PoseProperty::Translation);
        assert!(preview_content(&mut state, &path, &document, 0).unwrap_err().contains("临时姿势"));
        assert_eq!(state.active_clip(), 1);
        assert!(state.current().unwrap().pose.is_some());
        assert!(!state.playing);
        state.current_mut().unwrap().pose = None;
        state.current_mut().unwrap().source_changed = true;
        assert!(preview_content(&mut state, &path, &document, 0).unwrap_err().contains("已更新"));
        assert_eq!(state.active_clip(), 1);
    }
}
