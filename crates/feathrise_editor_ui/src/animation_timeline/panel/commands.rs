//! 场景和模型时间轴共用一次命令执行。文档负责寻找真实轨道、保管选区和提交作者事务。

use super::{Action, Command, PanelState, RowId, Viewport, step_to_key};
use feathrise_editor_core::{EditorShortcutAction, animation_timeline::KeySelection};

/// 每条命令都读取最新播放头，避免同一帧连续操作用旧面板投影覆盖上一次结果。
#[derive(Clone, Copy)]
pub struct Playback {
    pub position: f64,
    pub duration: f32,
    pub playing: bool,
    pub fps: u32,
}

pub trait TimelineDocument {
    type Key;
    fn busy(&self) -> bool;
    fn can_seek(&self) -> bool { true }
    fn editable(&self) -> bool;
    fn playback(&self) -> Playback;
    fn set_playhead(&mut self, seconds: f64, playing: bool);
    fn viewport(&self) -> Viewport;
    fn set_viewport(&mut self, viewport: Viewport, fps: Option<u32>);
    fn set_groups_expanded(&mut self, expanded: bool);
    fn set_speed(&mut self, speed: f32);
    fn active_tracks(&self) -> impl Iterator<Item = (RowId, &[Self::Key])>;
    fn time(key: &Self::Key) -> f32;

    /// 公共层负责增删区间。文档将面板行号解析成对象的局部通道，按需更新树选中项。
    fn clear_selection(&mut self);
    fn update_selection(&mut self, track: usize, update: impl FnOnce(&mut KeySelection, usize));
    fn selection_changed(&mut self, _key: Option<(usize, usize)>) {}
    fn select_row(&mut self, _row: RowId, _disclosure: bool) {}
    fn shortcut(&mut self, _action: EditorShortcutAction) {}
    fn move_keys(&mut self, delta: f32);
    fn edit(&mut self, action: Action);
}

/// 播放从末尾回到首帧，暂停落到最近一帧。非面板的播放入口也走同一套规则。
pub fn toggle_playback(doc: &mut impl TimelineDocument) {
    let Playback { position, duration, playing, fps } = doc.playback();
    if duration <= 0.0 { return; }
    let fps = f64::from(fps.max(1));
    let seconds = if playing { ((position * fps).round() / fps).min(f64::from(duration)) }
        else if position >= f64::from(duration) { 0.0 } else { position };
    doc.set_playhead(seconds, !playing);
}

fn select_key(doc: &mut impl TimelineDocument, track: usize, index: usize, time: f32, additive: bool, selected: bool) {
    // 按下已选中的键准备拖动时保留整组选区。跳键则始终改为单选。
    if additive || !selected {
        if !additive { doc.clear_selection(); }
        doc.update_selection(track, |selection, channel| {
            if additive { selection.toggle(channel, time); }
            else { *selection = KeySelection::single(channel, time); }
        });
    }
    doc.selection_changed(Some((track, index)));
    doc.set_playhead(f64::from(time), false);
}

/// 宿主在进入前校验来源和片段身份。布局同步不触碰作者历史，写入由各文档的后台事务完成。
pub fn apply_command<D: TimelineDocument>(doc: &mut D, panel: Option<&PanelState>, command: &Command) {
    use Action::*;
    // 同一帧前面的命令可能已经开始播放或产生临时姿势，投影通过后再核对实时文档。
    let seek = panel.is_none_or(|p| p.can_seek) && doc.can_seek();
    let edit = seek && panel.is_none_or(|p| p.editable) && doc.editable();
    let keys = |id| panel?.rows.iter().find(|row| row.id == id && row.selectable)?.keys.as_deref();
    match command {
        Command::SetViewport(viewport) => doc.set_viewport(*viewport, None),
        Command::DocumentShortcut(action) if panel.is_some_and(|p| p.shared_document_commands) => doc.shortcut(*action),
        _ if doc.busy() => {}
        Command::SetFps(fps) if *fps > 0 => {
            let mut viewport = doc.viewport();
            viewport.sanitize(doc.playback().duration, *fps);
            doc.set_viewport(viewport, Some(*fps));
        }
        Command::SetSpeed(speed) if speed.is_finite() && *speed > 0.0 => doc.set_speed(*speed),
        Command::SelectRow { row, disclosure, .. } => doc.select_row(*row, *disclosure),
        Command::Seek(time) if seek && time.is_finite() => doc.set_playhead(f64::from(*time), false),
        Command::PickKey { row: RowId::Track(track), index, time, additive } if edit => {
            let Some(keys) = keys(RowId::Track(*track)) else { return; };
            if *index < keys.len() && keys.time(*index) == *time {
                select_key(doc, *track, *index, *time, *additive, keys.selected(*index));
            }
        }
        Command::SelectRange { rows, start, end, additive } if edit && start.is_finite() && end.is_finite() => {
            let (start, end) = (start.min(*end), start.max(*end));
            if !additive { doc.clear_selection(); }
            for &row in rows {
                if let RowId::Track(track) = row && keys(row).is_some_and(|keys| !keys.visible(start, end).is_empty()) {
                    doc.update_selection(track, |selection, channel| selection.0.push((channel, start, end)));
                }
            }
            doc.selection_changed(None);
        }
        Command::MoveKeys(delta) if edit && delta.is_finite() && *delta != 0.0 => doc.move_keys(*delta),
        Command::Action(action) if panel.is_none_or(|p| p.enabled(*action)) => match action {
            Play if seek => toggle_playback(doc),
            CollapseAll | ExpandAll => {
                // 整体开合后从首行查看结果。选区、播放头和时间轴横向缩放均沿用原值。
                doc.set_groups_expanded(*action == ExpandAll);
                doc.set_viewport(Viewport { page: 0, ..doc.viewport() }, None);
            }
            PreviousKey | NextKey if seek => {
                let mut viewport = doc.viewport();
                let hit = step_to_key(*action == NextKey, doc.playback().position as f32, &mut viewport, doc.active_tracks(), D::time);
                if let Some((RowId::Track(track), index, time)) = hit {
                    doc.set_viewport(viewport, None);
                    select_key(doc, track, index, time, false, false);
                }
            }
            InsertKey | DeleteKeys | Paste if edit => doc.edit(*action),
            Copy | Undo | Redo | PlaybackMode => doc.edit(*action),
            _ => {}
        },
        _ => {}
    }
}
