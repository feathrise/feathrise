//! 动作组合只维护一个绑定当前 GLB 的临时表单。试播不接管文档，确认才插入一份新动作。
use super::{
    components::{MixAction, MixField},
    data::{ClipSnapshot, MixLayer},
    resources::{AnimationDocumentVersion, AnimationEditorState, ClipImportPreview, ClipImportTrial, Edit, MixDraft,
        MixPreview, PendingAction, Retired, TaskResult, TransferWork},
    types::{BakeTarget, Command},
};
use feathrise_editor_ui::{animation_timeline::{self, short_node_name, panel::{KeyStyle, PanelKeys, PanelRow, RowId}},
    localization::EditorLocale};
use std::sync::{Arc, atomic::AtomicBool};

#[cfg(test)]
mod tests;

impl MixField {
    pub(super) fn spec(self) -> (&'static str, f32, f32, f32, u8) {
        let label = match self {
            Self::Start => "开始秒", Self::Duration => "长度秒", Self::InPoint => "入点秒",
            Self::OutPoint => "出点秒", Self::Speed => "速度", Self::Weight => "层权重",
            Self::FadeIn => "淡入秒", Self::FadeOut => "淡出秒",
        };
        (label, 0.01, 0., if self == Self::Weight { 1. } else { f32::MAX }, 3)
    }

    fn field(self, layer: &mut MixLayer) -> &mut f32 {
        match self {
            Self::Start => &mut layer.start, Self::Duration => &mut layer.duration,
            Self::InPoint => &mut layer.in_point, Self::OutPoint => &mut layer.out_point,
            Self::Speed => &mut layer.speed, Self::Weight => &mut layer.weight,
            Self::FadeIn => &mut layer.fade_in, Self::FadeOut => &mut layer.fade_out,
        }
    }

    pub(super) fn value(self, draft: &MixDraft) -> f32 {
        let mut layer = draft.layers[draft.index];
        *self.field(&mut layer)
    }
}

/// 试播时显示各层真实起止区间，原通道的菱形不能冒充组合后的关键帧。
struct Span(MixLayer);

impl PanelKeys for Span {
    fn len(&self) -> usize { 1 }
    fn time(&self, _: usize) -> f32 { self.0.start }
    fn end(&self, _: usize) -> f32 { self.0.end() }
    fn selected(&self, _: usize) -> bool { false }
    fn overlapping(&self, time: f32) -> Option<usize> {
        (self.0.start < time && time < self.0.end()).then_some(0)
    }
    fn style(&self, _: usize) -> Option<KeyStyle<'_>> {
        Some(KeyStyle { label: format!("{:.2}× · {:.0}%", self.0.speed, self.0.weight * 100.).into(),
            color: animation_timeline::ACCENT, width: 9. })
    }
}

pub(super) fn layer_row(s: &super::resources::Session, draft: &MixDraft, index: usize) -> PanelRow {
    let layer = draft.layers[index];
    let source = &s.document.clips[s.document.clip_position(layer.clip_id).unwrap()];
    PanelRow { id: RowId::Group(index), selectable: false, selected: index == draft.index,
        expanded: None, nested: false, label: format!("{} · {}", index+1, source.name),
        keys: Some(Arc::new(Span(layer))) }
}

pub(super) fn numeric(state: &mut AnimationEditorState, field: MixField, value: f32) {
    if !value.is_finite() || !enabled(state, MixAction::Loop) { return; }
    let draft = state.mix.as_mut().unwrap();
    let layer = &mut Arc::make_mut(&mut draft.layers)[draft.index];
    // 首次裁剪或变速时长度随源区间变化。作者手改长度（循环/停留）后保持显式值。
    let natural = layer.speed > 0. && layer.duration == (layer.out_point - layer.in_point) / layer.speed;
    *field.field(layer) = value;
    if natural && matches!(field, MixField::InPoint | MixField::OutPoint | MixField::Speed)
        && layer.out_point > layer.in_point && layer.speed > 0.
    {
        layer.duration = (layer.out_point - layer.in_point) / layer.speed;
    }
    state.changed();
}

pub(super) fn open(state: &mut AnimationEditorState) {
    if state.busy() || !state.editable() || state.retargeting() || state.mix.is_some() { return; }
    let Some(s) = state.current().filter(|s| !s.source_changed && s.pose.is_none()) else { return; };
    let Some(clip) = s.document.clips.get(s.clip) else { return; };
    let layer = MixLayer::new(clip.source_index, s.metadata.durations[s.clip]);
    state.mix = Some(MixDraft {
        motion: None,
        import: None,
        version: AnimationDocumentVersion::capture(s), clip: s.clip, source_revision: state.source_revision,
        source: state.author_path().unwrap().to_owned(), layers: Arc::new(vec![layer]), index: 0, preview: None,
    });
    state.playing = false;
    state.status = "从下到上叠加动作。选骨后可限制到其子树，入点和出点取原动作秒数。".into();
    state.changed();
}

pub(super) fn enabled(state: &AnimationEditorState, op: MixAction) -> bool {
    use MixAction::*;
    let Some(d) = state.mix_draft() else { return false; };
    let s = state.current().unwrap();
    if state.busy() || !state.visible { return false; }
    if op == Close { return true; }
    if s.pose.is_some() { return false; }
    if d.preview.is_some() { return matches!(op, Preview | Bake); }
    match op {
        Bake => false,
        Lower | Previous => d.index > 0,
        Raise | Next => d.index + 1 < d.layers.len(),
        PreviousSource | NextSource => s.document.clips.len() > 1,
        Remove => d.layers.len() > 1,
        Mask => s.selected_node.is_some(),
        Invert | FullBody => d.layers[d.index].root.is_some(),
        _ => true,
    }
}

pub(super) fn label(op: MixAction, preview: bool) -> &'static str {
    use MixAction::*;
    match op {
        Previous => "上一层", Next => "下一层", Add => "添加层", Remove => "删除层",
        Raise => "提高层级", Lower => "降低层级", PreviousSource => "前一来源", NextSource => "后一来源",
        Loop => "循环", Mask => "遮罩选中骨", Invert => "反选遮罩", FullBody => "全身",
        Preview if preview => "返回调整", Preview => "预览组合", Bake => "烘焙组合", Close => "关闭组合",
    }
}

pub(super) fn summary(state: &AnimationEditorState, locale: EditorLocale) -> String {
    let Some(d) = state.mix_draft() else { return String::new(); };
    let doc = &state.current().unwrap().document;
    let layer = d.layers[d.index];
    let name = &doc.clips[doc.clip_position(layer.clip_id).unwrap()].name;
    let mask = layer.root.map_or(locale.editor_label("全身"), |i| short_node_name(&doc.nodes[i].name));
    format!("{}/{}  {name} · {mask}  [{:.3} – {:.3} s]", d.index + 1, d.layers.len(), layer.start, layer.end())
}

/// 时长扫描和事件排序随后台任务完成，采用帧只交接只读候选。
pub(super) fn candidate(snapshot: ClipSnapshot, motion: Option<Arc<crate::types::RootMotionClips>>) -> TaskResult {
    TaskResult::MixPreview {
        duration: snapshot.clip.duration(), events: super::resources::EventSlot::ordered(&snapshot.clip.events),
        snapshot, motion,
    }
}

/// 试播绑定活动目标的真实版本，不打开来源会话。允许在带骨架且还没有片段的模型上核对第一个动作。
pub(super) fn publish_clip_preview(state: &mut AnimationEditorState, preview: ClipImportPreview, transfer: Arc<TransferWork>) {
    let target = &transfer.target;
    let current = state.current().filter(|s| state.mix.is_none() && state.can_create_clip()
        && state.author_path() == Some(target.path.as_path()) && target.version.matches(s)
        && !state.retargeting() && !s.source_changed && !s.mesh_visual_needs_proof() && s.model_path.is_none()
        && !transfer.cancel.load(std::sync::atomic::Ordering::Acquire));
    let Some(session) = current else {
        state.retired = Some(Retired::Result(TaskResult::ImportPreview(Ok(preview))));
        state.status = "试播目标已变化，请在当前 GLB 重新选择动作".into();
        return;
    };
    let ClipImportPreview { row, edit, snapshot, duration, events } = preview;
    state.mix = Some(MixDraft {
        version: target.version.clone(), source: target.path.clone(), clip: session.clip,
        source_revision: state.source_revision, index: 0, layers: Arc::default(), motion: None, preview: None,
        import: Some(ClipImportTrial { transfer, row, edit, timeline_was_open: session.timeline_open }),
    });
    state.current_mut().expect("已确认目标会话").timeline_open = true;
    state.model_binding_revision = state.model_binding_revision.wrapping_add(1);
    publish(state, snapshot, duration, events, None);
    state.changed();
}

/// 归还显示区后可在当前帧确认。试播专用快照交给公共回收槽，原文档任务槽留给确认和磁盘核验。
pub(super) fn take_clip_preview(state: &mut AnimationEditorState,
    retirement: &mut feathrise_editor_core::retirement::AuthoringRetirement) -> Option<(Arc<TransferWork>, Edit)> {
    let trial = state.trial_draft()?.import.as_ref()?;
    let result = (trial.transfer.clone(), trial.edit.clone());
    let draft = state.mix.take()?;
    restore_view(state, &draft);
    retirement.push(draft);
    state.changed();
    Some(result)
}

/// 只替换公共播放头和视区。原选区、轨道、文件基线和撤销游标继续归源片段。
pub(super) fn publish(state: &mut AnimationEditorState, snapshot: ClipSnapshot, duration: f32,
    events: Arc<[super::resources::EventSlot]>, motion: Option<Arc<crate::types::RootMotionClips>>) {
    if state.trial_draft().is_none_or(|draft| draft.motion.is_some() != motion.is_some()) {
        state.retired = Some(Retired::Result(TaskResult::MixPreview { snapshot, duration, events, motion }));
        return;
    }
    let s = state.current_mut().unwrap();
    let previous_view = (s.position, s.window_start, s.window_span, s.page);
    s.position = 0.;
    s.elapsed = 0.;
    s.window_start = 0.;
    s.window_span = duration;
    s.page = 0;
    state.status = if state.mix.as_ref().is_some_and(|draft| draft.import.is_some()) {
        format!("正在目标模型试播「{}」，确认后导入整批动作", snapshot.clip.name)
    } else if let Some(clips) = &motion {
        clips.trial_status(&snapshot.clip)
    } else { "正在试播组合。可拖动播放头检查结果，烘焙组合后在当前 GLB 新增独立动作。".into() };
    state.mix.as_mut().unwrap().preview = Some(MixPreview { snapshot, duration, events, previous_view, motion });
    state.playing = true;
}

fn restore_view(state: &mut AnimationEditorState, draft: &MixDraft) {
    if let Some(s) = state.sessions.get_mut(&draft.source)
        && draft.version.matches(s) && s.clip == draft.clip
    {
        if draft.motion.as_ref().is_some_and(|input| !input.timeline_was_open)
            || draft.import.as_ref().is_some_and(|input| !input.timeline_was_open)
        {
            s.timeline_open = false;
        }
        let Some(preview) = &draft.preview else { return; };
        (s.position, s.window_start, s.window_span, s.page) = preview.previous_view;
        s.elapsed = f64::from(s.position);
        if state.source_revision == draft.source_revision { state.playing = false; }
    }
}

pub(super) fn dismiss(state: &mut AnimationEditorState) {
    if let Some(draft) = state.mix.take() {
        restore_view(state, &draft);
        state.retired = Some(Retired::Mix(draft));
        state.changed();
    }
}

pub(super) fn operate(state: &mut AnimationEditorState, op: MixAction) {
    use MixAction::*;
    if !enabled(state, op) { return; }
    if op == Close {
        dismiss(state);
        state.status = "已关闭动作组合，源动作保留".into();
        return;
    }
    state.playing = false;
    let mut d = state.mix.take().unwrap();
    let s = state.current().unwrap();
    let layers = Arc::make_mut(&mut d.layers);
    match op {
        Preview | Bake => {
            restore_view(state, &d);
            let target = if let Some(p) = d.preview.take() {
                if op == Preview {
                    state.retired = Some(Retired::Result(TaskResult::MixPreview { snapshot: p.snapshot, duration: p.duration, events: p.events, motion: p.motion }));
                    state.mix = Some(d);
                    state.status = "已返回组合设置".into();
                    state.changed();
                    return;
                }
                state.status = "正在将组合烘焙为独立动作，按 Esc 取消".into();
                BakeTarget::ConfirmMix(p.snapshot)
            } else {
                state.status = "正在准备组合试播，按 Esc 取消".into();
                BakeTarget::PreviewMix(d.layers.clone())
            };
            state.pending = Some(PendingAction::Command(Command::Bake {
                expected: state.current().unwrap().document.clone(), clip: d.clip, fps: state.fps,
                cancel: Arc::new(AtomicBool::new(false)), target,
            }));
        }
        Previous | Next | Raise | Lower => {
            let to = if matches!(op, Previous | Lower) { d.index - 1 } else { d.index + 1 };
            if matches!(op, Raise | Lower) { layers.swap(d.index, to); }
            d.index = to;
        }
        Add | PreviousSource | NextSource => {
            let count = s.document.clips.len();
            let position = s.document.clip_position(layers[d.index].clip_id).unwrap();
            let to = (position + if op == PreviousSource { count - 1 } else { 1 }) % count;
            let source = MixLayer::new(s.document.clips[to].source_index, s.metadata.durations[to]);
            if op == Add {
                d.index = layers.len();
                layers.push(source);
            } else {
                let layer = &mut layers[d.index];
                *layer = MixLayer { start: layer.start, root: layer.root, inverted: layer.inverted, ..source };
            }
        }
        Remove => { layers.remove(d.index); d.index = d.index.min(layers.len() - 1); }
        Loop => layers[d.index].looping ^= true,
        Mask => { layers[d.index].root = s.selected_node; layers[d.index].inverted = false; }
        Invert => layers[d.index].inverted ^= true,
        FullBody => { layers[d.index].root = None; layers[d.index].inverted = false; }
        Close => unreachable!(),
    }
    state.mix = Some(d);
    state.changed();
}
