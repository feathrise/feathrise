//! 场景摆放、GLB 骨骼和剧情演出共用的时间轴。宿主提供轨道视图并接收带文档身份的编辑命令。

mod commands;
mod input;
pub use commands::{Playback, TimelineDocument, apply_command, toggle_playback};
mod layout;
mod presentation;
#[cfg(test)]
mod tests;
pub use layout::{operations, panel, playbar};

use bevy::prelude::*;
use feathrise_editor_core::{EditorShortcutAction, animation_timeline::Viewport};
use std::{borrow::Cow, ops::Range, sync::Arc};
use super::icons::Icon;

/// 场景和模型借用同一个动画面板。选区、历史和保存目标都属于各自文档。
#[derive(Component, Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Host { Animation, Cinematic }

impl Host {
    fn first_row_extra(self) -> f32 {
        if self == Self::Cinematic { 29.0 } else { 0.0 }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RowId { Group(usize), Track(usize), Events }

/// 持续条和命令仍通过同一个标记池显示。标签可以直接借用宿主的素材名称。
pub struct KeyStyle<'a> {
    pub label: Cow<'a, str>,
    pub color: Color,
    pub width: f32,
}

/// 原轨道的有序只读视图。二分命中访问真实键；分配给显示的菱形只与视口宽度有关。
pub trait PanelKeys: Send + Sync + 'static {
    fn len(&self) -> usize;
    fn time(&self, index: usize) -> f32;
    fn selected(&self, index: usize) -> bool;

    fn end(&self, index: usize) -> f32 { self.time(index) }
    fn overlapping(&self, _time: f32) -> Option<usize> { None }
    fn preferred(&self) -> Option<usize> { None }
    fn style(&self, _index: usize) -> Option<KeyStyle<'_>> { None }
    fn preview_time(&self, _index: usize) -> Option<f32> { None }

    fn is_empty(&self) -> bool { self.len() == 0 }

    fn partition(&self, time: f32, inclusive: bool) -> usize {
        let (mut left, mut right) = (0, self.len());
        while left < right {
            let mid = left + (right - left) / 2;
            let value = self.time(mid);
            if value < time || (inclusive && value == time) { left = mid + 1; }
            else { right = mid; }
        }
        left
    }

    fn visible(&self, start: f32, end: f32) -> Range<usize> {
        self.partition(start, false)..self.partition(end, true)
    }

    fn nearest(&self, time: f32, tolerance: f32) -> Option<usize> {
        let right = self.partition(time, false);
        let distance = |index| (self.time(index) - time).abs();
        [right.checked_sub(1), (right < self.len()).then_some(right)].into_iter().flatten()
            .filter(|&index| distance(index) <= tolerance)
            .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
    }
}

/// 在宿主选中的完整轨道上定位相邻键。场景可同时选中多个变换通道，折叠和翻页都不改变结果。
pub fn step_to_key<'a, Id, T: 'a>(
    forward: bool, position: f32, viewport: &mut Viewport,
    tracks: impl IntoIterator<Item = (Id, &'a [T])>, time_of: impl Fn(&T) -> f32,
) -> Option<(Id, usize, f32)> {
    let target = tracks.into_iter().filter_map(|(id, keys)| {
        let index = if forward { keys.partition_point(|key| time_of(key) <= position) }
            else { keys.partition_point(|key| time_of(key) < position).checked_sub(1)? };
        Some((id, index, time_of(keys.get(index)?)))
    }).min_by(|a, b| if forward { a.2.total_cmp(&b.2) } else { b.2.total_cmp(&a.2) })?;
    reveal_time(viewport, target.2);
    Some(target)
}

pub fn reveal_time(viewport: &mut Viewport, time: f32) {
    if !(viewport.start..=viewport.start + viewport.span).contains(&time) {
        viewport.start = (time - viewport.span * 0.5).max(0.0);
    }
}

#[derive(Clone)]
pub struct PanelRow {
    pub id: RowId,
    pub label: String,
    /// 同一父对象下的成员及其属性统一缩进一级，关键帧区不移动。
    pub nested: bool,
    pub expanded: Option<bool>,
    pub selected: bool,
    /// 锁定的对象仍可展开查看，名称和轨道不参与选中及批量修改。
    pub selectable: bool,
    pub keys: Option<Arc<dyn PanelKeys>>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Action {
    First, PreviousFrame, Play, NextFrame, Last, PlaybackMode, Fps, Speed,
    CollapseAll, ExpandAll, PreviousPage, NextPage, Fit, ZoomIn, ZoomOut, PreviousKey, NextKey,
    InsertKey, DeleteKeys, Copy, Paste, Undo, Redo,
}

impl Action {
    pub const ANIMATION: &[Self] = {
        use Action::*;
        &[First, PreviousFrame, Play, NextFrame, Last, PlaybackMode, Fps, Speed, CollapseAll, ExpandAll, PreviousPage, NextPage,
            Fit, ZoomIn, ZoomOut, PreviousKey, NextKey, InsertKey, DeleteKeys, Copy, Paste, Undo, Redo]
    };

    /// 场景和 GLB 的时间轴使用同一组图标与提示，原命令和键位由动作身份处理。
    pub fn icon(self) -> Option<(Icon, &'static str)> {
        Some(match self {
            Self::First => (Icon::First, "首帧"),
            Self::PreviousFrame => (Icon::PreviousFrame, "前帧"),
            Self::Play => (Icon::Play, "播放／暂停"),
            Self::NextFrame => (Icon::NextFrame, "后帧"),
            Self::Last => (Icon::Last, "末帧"),
            Self::ZoomIn => (Icon::ZoomIn, "放大时间轴"),
            Self::ZoomOut => (Icon::ZoomOut, "缩小时间轴"),
            _ => return None,
        })
    }

    /// 帧尺显示活动通道，插键按钮保留写入目标，翻页与跳键用紧凑图标。
    fn panel_icon(self, host: Host) -> Option<(Icon, &'static str)> {
        if host == Host::Animation {
            match self {
                Self::CollapseAll => return Some((Icon::CollapseAll, "折叠所有")),
                Self::ExpandAll => return Some((Icon::ExpandAll, "展开所有")),
                Self::PreviousPage => return Some((Icon::Up, "前通道")),
                Self::NextPage => return Some((Icon::Down, "后通道")),
                Self::PreviousKey => return Some((Icon::PreviousKey, "前键")),
                Self::NextKey => return Some((Icon::NextKey, "后键")),
                Self::DeleteKeys => return Some((Icon::DeleteKeys, "删除所选键")),
                Self::Copy => return Some((Icon::Copy, "复制")),
                Self::Paste => return Some((Icon::Paste, "粘贴")),
                _ => (),
            }
        }
        self.icon()
    }
}

/// 公共播放控件和宿主的骨骼、片段导航都由编辑器原悬浮提示系统显示名称。
#[derive(Component, Clone, Copy)]
pub struct IconHint(pub &'static str);

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Action(Action),
    DocumentShortcut(EditorShortcutAction),
    Seek(f32),
    SetFps(u32),
    SetSpeed(f32),
    SelectRow { row: RowId, disclosure: bool, additive: bool },
    PickKey { row: RowId, index: usize, time: f32, additive: bool },
    SelectRange { rows: Vec<RowId>, start: f32, end: f32, additive: bool },
    PreviewMove(Option<f32>),
    MoveKeys(f32),
    SetViewport(Viewport),
}

#[derive(Message, Clone, Debug)]
pub struct PanelInput {
    pub host: Host,
    pub identity: u64,
    pub command: Command,
}

/// 一帧的动画输入只读取一次。场景树在正式对象分发前借用目标，分发后两个文档走同一个命令执行器。
pub fn collect_animation_commands(mut events: MessageReader<PanelInput>, mut panels: Query<(&Host, &mut PanelState)>) {
    let Some((_, mut panel)) = panels.iter_mut().find(|(host, _)| **host == Host::Animation) else {
        events.clear();
        return;
    };
    panel.commands.clear();
    for event in events.read() {
        if event.host == Host::Animation && Some(event.identity) == panel.identity {
            panel.commands.push(event.command.clone());
        }
    }
}

/// 只投影可见行和能力；播放头与文档历史仍由宿主采用命令后更新。
#[derive(Component, Clone)]
#[require(DragPreview)]
pub struct PanelState {
    pub identity: Option<u64>,
    pub commands: Vec<Command>,
    pub viewport: Viewport,
    pub row_count: usize,
    pub rows: Vec<PanelRow>,
    /// 由宿主根据真实编辑目标提供名称与插键文案，折叠或滚出视区后仍指向原通道。
    pub active_channel: Option<(String, String)>,
    pub position: f32,
    pub duration: f32,
    pub fps: u32,
    pub speed: f32,
    pub playing: bool,
    pub playback_mode: &'static str,
    pub looping: bool,
    pub can_start: bool,
    pub can_seek: bool,
    pub editable: bool,
    pub allow_shortcuts: bool,
    /// 中央 GLB 文档通过全局命令提交保存与历史。
    pub shared_document_commands: bool,
    pub controls: Vec<(Action, bool)>,
    pub mouse_owned: bool,
    pub wheel_owned: bool,
    pub held: bool,
}

impl Default for PanelState {
    fn default() -> Self {
        Self { identity: None, commands: Vec::new(), viewport: Viewport::new(0.0, 30), row_count: 0, rows: Vec::new(), active_channel: None,
            position: 0.0, duration: 0.0, fps: 30, speed: 1.0, playing: false, playback_mode: "单次", looping: false,
            can_start: false, can_seek: true, editable: false, allow_shortcuts: false,
            shared_document_commands: false, controls: Vec::new(),
            mouse_owned: false, wheel_owned: false, held: false }
    }
}

impl PanelState {
    pub fn set_playback(&mut self, mode: feathrise_editor_core::animation_timeline::PlaybackMode) {
        self.looping = mode != feathrise_editor_core::animation_timeline::PlaybackMode::Once;
        self.playback_mode = mode.label();
    }

    pub fn enabled(&self, action: Action) -> bool {
        self.controls.iter().any(|&(id, enabled)| id == action && enabled)
    }

    /// 统一生成时间轴可用操作。文档只提供关键帧、剪贴板和撤销历史的可用性。
    pub fn animation_controls(&mut self, writing: bool, available: impl Fn(Action) -> bool) {
        use Action::*;
        self.controls.clear();
        for &action in Action::ANIMATION {
            let enabled = match action {
                First | PreviousFrame | NextFrame | Last => self.can_seek,
                Play => self.can_seek && self.duration > 0.0,
                PlaybackMode | Fps | Speed | Fit | ZoomIn | ZoomOut => self.can_start,
                CollapseAll | ExpandAll => self.can_start && self.row_count > 0,
                PreviousPage => self.can_start && self.viewport.page > 0,
                NextPage => self.can_start && self.viewport.page.saturating_add(self.viewport.page_size) < self.row_count,
                InsertKey | DeleteKeys | Paste if !writing => continue,
                _ => available(action),
            };
            if action != Copy || writing || enabled { self.controls.push((action, enabled)); }
        }
    }

    /// 逐帧、翻页及缩放都以当前实例的播放头和视区为准，宿主只采用计算好的目标。
    fn action_command(&self, action: Action) -> Option<Command> {
        use Action::*;
        if !self.enabled(action) { return None; }
        match action {
            Fps => Some(Command::SetFps(if self.fps == 30 { 60 } else { 30 })),
            Speed => Some(Command::SetSpeed(if self.speed < 0.75 { 1.0 } else if self.speed < 1.5 { 2.0 } else { 0.5 })),
            First | PreviousFrame | NextFrame | Last => {
                if !self.can_seek { return None; }
                let fps = self.fps.max(1) as f32;
                let seconds = match action {
                    First => 0.0,
                    Last => self.duration,
                    PreviousFrame => ((self.position * fps).round() - 1.0).max(0.0) / fps,
                    _ => ((self.position * fps).round() + 1.0) / fps,
                };
                Some(Command::Seek(seconds))
            }
            PreviousPage | NextPage | Fit | ZoomIn | ZoomOut => {
                let mut view = self.viewport;
                match action {
                    PreviousPage => view.page = view.page.saturating_sub(view.page_size),
                    NextPage => view.page = view.page.saturating_add(view.page_size),
                    Fit => view.fit(self.duration, self.fps),
                    _ => view.zoom(self.duration, self.fps, if action == ZoomIn { 1.0 } else { -1.0 }, 0.5),
                }
                view.clamp_page(self.row_count);
                Some(Command::SetViewport(view))
            }
            _ => Some(Command::Action(action)),
        }
    }
}

#[derive(Component, Clone, Copy)]
#[require(Target)]
pub struct Button(pub Action);
#[derive(Component, Clone, Copy, Default)]
pub struct Playbar;
#[derive(Component, Clone, Copy)]
#[require(Target)]
pub struct Lane(pub Option<usize>);
#[derive(Component, Clone, Copy)]
pub struct Row(pub usize);
#[derive(Component, Clone, Copy)]
#[require(Target)]
pub struct RowButton {
    pub slot: usize,
    pub row: Option<RowId>,
    pub disclosure: bool,
}
#[derive(Component, Clone, Copy)]
pub struct Marker {
    pub row: usize,
    pub row_id: Option<RowId>,
    pub slot: usize,
    pub index: Option<usize>,
    pub time: Option<f32>,
}

/// 控件复用实体时记录上一次实际呈现的身份，松手后可据此拒绝已改绑的旧操作。
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Target { identity: Option<u64>, row: Option<RowId> }

#[derive(Component, Default)]
struct DragPreview { delta: f32, area: Option<(usize, usize, f32, f32)>, holding: bool }

/// 分镜等宿主内容使用已布局且更新过绑定的公共标记。
#[derive(SystemSet, Clone, Debug, Eq, Hash, PartialEq)]
pub struct PanelPresentation;

pub(super) fn install(app: &mut App) {
    use feathrise_editor_core::SceneEditorSystemSet;
    use super::TimelineViewInputSet;

    app.add_message::<PanelInput>()
        .add_systems(Update, presentation::prepare_navigation
            .before(super::view_input::input).in_set(TimelineViewInputSet::Input))
        .add_systems(Update, (presentation::adopt_navigation, input::interact, collect_animation_commands).chain()
            .after(super::view_input::input).in_set(TimelineViewInputSet::Input)
            .in_set(SceneEditorSystemSet::Input))
        // 先提交折叠造成的行实体增删，再让控件绑定和写入交互状态。
        .add_systems(Update, (
            presentation::layout_rows,
            (presentation::controls, presentation::labels, presentation::lanes, presentation::markers),
        ).chain().after(TimelineViewInputSet::Apply).in_set(PanelPresentation));
}
