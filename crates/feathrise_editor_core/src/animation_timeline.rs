//! 动画时间轴的通用视区、通道树与分隔条状态；宿主只适配作者数据，公共 UI 维护分隔条输入。

use std::collections::{HashMap, HashSet};
use bevy::prelude::Resource;

pub const ROW_HEIGHT: f32 = 29.0;
pub const DEFAULT_DOCK_HEIGHT: f32 = 280.0;
pub const SPLITTER_HEIGHT: f32 = 6.0;
const MIN_DOCK_HEIGHT: f32 = 96.0;

/// 场景把播放方式写入片段，模型仅在预览时使用。两者使用同一时钟、模式顺序和时间映射。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackMode {
    #[default]
    Once,
    Loop,
    PingPong,
}

impl PlaybackMode {
    pub fn next(self) -> Self {
        match self { Self::Once => Self::Loop, Self::Loop => Self::PingPong, Self::PingPong => Self::Once }
    }

    pub fn label(self) -> &'static str {
        match self { Self::Once => "单次", Self::Loop => "循环", Self::PingPong => "往返" }
    }

    pub fn time(self, elapsed: f64, duration: f32) -> f64 {
        if duration <= 0.0 { return 0.0; }
        let duration = f64::from(duration);
        match self {
            Self::Once => elapsed.clamp(0.0, duration),
            Self::Loop => elapsed.rem_euclid(duration),
            Self::PingPong => duration - (elapsed.rem_euclid(2.0 * duration) - duration).abs(),
        }
    }

    /// 往返经过片尾后仍需保留回程相位，不能只用屏幕上的帧号继续累加。
    pub fn advance(self, elapsed: &mut f64, delta: f64, duration: f32) -> (f64, bool) {
        *elapsed += delta;
        let position = self.time(*elapsed, duration);
        (position, duration <= 0.0 || self == Self::Once && position >= f64::from(duration))
    }
}

/// 时间闭区间描述选区，框选只需记录每条命中轨道的范围，选区规模与范围内的键数无关。
#[derive(Clone, Default, Debug, PartialEq)]
pub struct KeySelection(pub Vec<(usize, f32, f32)>);

impl KeySelection {
    pub fn contains(&self, channel: usize, time: f32) -> bool {
        self.0
            .iter()
            .any(|&(row, start, end)| row == channel && time >= start && time <= end)
    }
    pub fn single(channel: usize, time: f32) -> Self {
        Self(vec![(channel, time, time)])
    }
    pub fn toggle(&mut self, channel: usize, time: f32) {
        if self.contains(channel, time) {
            let old = std::mem::take(&mut self.0);
            for (row, start, end) in old {
                if row != channel || time < start || time > end {
                    self.0.push((row, start, end));
                } else {
                    if start < time {
                        self.0.push((row, start, time.next_down()));
                    }
                    if end > time {
                        self.0.push((row, time.next_up(), end));
                    }
                }
            }
        } else {
            self.0.push((channel, time, time));
        }
    }
}

/// 同一对象的插帧通道。主通道还供属性、插值与曲线使用，不能把它当成全部插帧目标。
#[derive(Clone, Debug, Default)]
pub struct KeyingTracks(Vec<usize>);

impl KeyingTracks {
    pub fn new(row: Option<usize>) -> Self { Self(row.into_iter().collect()) }
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ { self.0.iter().copied() }
    pub fn contains(&self, row: usize) -> bool { self.0.contains(&row) }

    /// 「插入关键帧」只捕获所选行。「插入姿势」在没有草稿时只采样位置、旋转和缩放。
    pub fn captures(&self, row: usize, whole_pose: bool, transform: bool) -> bool {
        if whole_pose { transform } else { self.contains(row) }
    }

    /// Ctrl 仅切换点到的行。取消主通道后，按通道顺序回退到仍选中的首行。
    pub fn select(&mut self, primary: &mut Option<usize>, row: usize, additive: bool) {
        if !additive { self.0.clear(); }
        match self.0.binary_search(&row) {
            Ok(index) => {
                self.0.remove(index);
                if *primary == Some(row) { *primary = self.0.first().copied(); }
            }
            Err(index) => {
                self.0.insert(index, row);
                *primary = Some(row);
            }
        }
    }

    /// 跳键只改变集合内的主通道。点到其他通道的菱形或更换对象时，重新确定插帧范围。
    pub fn focus(&mut self, primary: &mut Option<usize>, row: Option<usize>) {
        if !row.is_some_and(|row| self.contains(row)) {
            self.0.clear();
            self.0.extend(row);
        }
        *primary = row;
    }
}

/// 视区单位为秒；平移允许超过片段末尾，作者仍可在该处插入新键。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub start: f32,
    pub span: f32,
    pub page: usize,
    pub page_size: usize,
}

impl Viewport {
    pub fn new(duration: f32, fps: u32) -> Self {
        let mut viewport = Self { start: 0.0, span: 0.0, page: 0, page_size: 1 };
        viewport.fit(duration, fps);
        viewport
    }

    fn bounds(duration: f32, fps: u32) -> (f32, f32) {
        let minimum = 2.0 / fps.max(1) as f32;
        let duration = if duration.is_finite() && duration > 0.0 { duration } else { minimum };
        (minimum, duration.max(minimum))
    }

    pub fn sanitize(&mut self, duration: f32, fps: u32) {
        let (minimum, maximum) = Self::bounds(duration, fps);
        self.span = if self.span.is_finite() { self.span.clamp(minimum, maximum) } else { maximum };
        self.start = if self.start.is_finite() { self.start.max(0.0) } else { 0.0 };
    }

    pub fn zoom(&mut self, duration: f32, fps: u32, lines: f32, anchor: f32) {
        self.sanitize(duration, fps);
        if !lines.is_finite() || !anchor.is_finite() { return; }
        let (minimum, maximum) = Self::bounds(duration, fps);
        let previous = self.span;
        self.span = (self.span * (-lines * 0.2).clamp(-20.0, 20.0).exp()).clamp(minimum, maximum);
        let start = self.start + (previous - self.span) * anchor.clamp(0.0, 1.0);
        if start.is_finite() { self.start = start.max(0.0); }
    }

    pub fn pan(&mut self, duration: f32, fps: u32, delta_fraction: f32) {
        self.sanitize(duration, fps);
        let start = self.start + delta_fraction * self.span;
        if start.is_finite() { self.start = start.max(0.0); }
    }

    pub fn fit(&mut self, duration: f32, fps: u32) {
        self.start = 0.0;
        self.span = Self::bounds(duration, fps).1;
    }

    /// 修改结束帧时，完整帧尺跟随片段时长。手动放大的视区只在越界时调整，保留轨道滚动。
    pub fn resize_duration(&mut self, from: f32, to: f32, fps: u32) {
        let full = Self::bounds(to, fps).1;
        if self.span >= Self::bounds(from, fps).1.min(full) {
            self.fit(to, fps);
        } else {
            self.start = self.start.min(full - self.span);
        }
    }

    pub fn clamp_page(&mut self, row_count: usize) {
        self.page = self.page.min(row_count.saturating_sub(self.page_size.max(1)));
    }

    /// 鼠标滚轮正值向上，触摸板的不足一行位移保留到下一次事件。
    pub fn scroll(&mut self, wheel: f32, row_count: usize, remainder: &mut f32) {
        self.clamp_page(row_count);
        if !wheel.is_finite() { return; }
        let lines = f64::from(*remainder) + f64::from(wheel) * 3.0;
        *remainder = lines.fract() as f32;
        let maximum = row_count.saturating_sub(self.page_size.max(1)).min(isize::MAX as usize) as isize;
        self.page = (self.page.min(isize::MAX as usize) as isize)
            .saturating_sub(lines as isize).clamp(0, maximum) as usize;
    }
}

pub fn visible_rows(height: f32, capacity: usize) -> usize {
    if capacity == 0 { return 0; }
    if !height.is_finite() { return 1; }
    ((height / ROW_HEIGHT).floor() as usize).clamp(1, capacity)
}

/// 只计算完整可见行，保证滚动到末尾时最后一行不被视口裁切。
pub fn viewport_capacity(height: f32) -> usize {
    if !height.is_finite() || height <= 0.0 { return 1; }
    ((height / ROW_HEIGHT).floor() as usize).max(1)
}

#[derive(Clone, Debug)]
struct Group { node: usize, ordinal: usize, channels: Vec<usize> }

/// 每个节点仅构建一次分组索引；显示时只投影视口中的行。
#[derive(Clone, Debug, Default)]
pub struct ChannelTree {
    groups: Vec<Group>,
    ends: Vec<usize>,
    by_node: HashMap<usize, usize>,
    /// 首组是可整组折叠的对象，其后到此边界前的节点全部平级。边界外的普通对象独立显示。
    section_end: usize,
}

impl ChannelTree {
    pub fn new(channels: impl IntoIterator<Item = (usize, usize)>) -> Self {
        Self::with_section(channels, [])
    }

    /// 父对象和成员先占位，已有通道按节点归入原行，避免有关键帧的父对象重复出现。
    pub fn with_section(channels: impl IntoIterator<Item = (usize, usize)>, section: impl IntoIterator<Item = usize>) -> Self {
        let mut tree = Self::default();
        for node in section { tree.group_mut(node); }
        tree.section_end = tree.groups.len();
        for (node, channel) in channels {
            tree.group_mut(node).channels.push(channel);
        }
        let mut end = 0;
        tree.ends = tree.groups.iter().map(|group| {
            end += 1 + group.channels.len();
            end
        }).collect();
        tree
    }

    /// 上下切换沿通道栏的行序循环，跳过仅用于开合的骨架标题。折叠的骨骼仍能被定位。
    pub fn adjacent(&self, current: Option<usize>, next: bool) -> Option<usize> {
        let skip = usize::from(self.section_end > 1 && self.groups[0].channels.is_empty());
        let len = self.groups.len() - skip;
        if len == 0 { return None; }
        let offset = current.and_then(|node| self.by_node.get(&node)?.checked_sub(skip));
        let at = match offset {
            None if next => 0,
            None => len - 1,
            Some(_) if len == 1 => return None,
            Some(at) if next => (at + 1) % len,
            Some(at) => (at + len - 1) % len,
        };
        Some(self.groups[at + skip].node)
    }

    pub fn is_parent(&self, node: usize) -> bool {
        self.section_end > 1 && self.groups[0].node == node
    }

    fn group_mut(&mut self, node: usize) -> &mut Group {
        let index = *self.by_node.entry(node).or_insert_with(|| {
            let ordinal = self.groups.len();
            self.groups.push(Group { node, ordinal, channels: Vec::new() });
            ordinal
        });
        &mut self.groups[index]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelTreeRow {
    Group { node: usize, expanded: bool },
    Channel(usize),
}

/// 整体开合只更改当前片段的默认值。单独点箭头才记录例外，滚出视口的组也遵循同一默认值。
#[derive(Default)]
pub struct TreeState {
    clips: HashMap<usize, ClipFolds>,
}

#[derive(Default)]
struct ClipFolds {
    collapsed: bool,
    exceptions: HashSet<usize>,
    /// 稀疏 Fenwick 树只累计例外组的通道数，跳页和整体开合都无需遍历全部轨道。
    offsets: HashMap<usize, usize>,
}

impl ClipFolds {
    fn folded(&self, node: usize) -> bool {
        self.collapsed != self.exceptions.contains(&node)
    }

    fn prefix(&self, tree: &ChannelTree, groups: usize) -> usize {
        // 收起整组只留标题。成员各自的折叠记录继续保存在索引中，重新展开无需遍历骨骼。
        if groups > 0 && tree.section_end > 1 && self.folded(tree.groups[0].node) {
            if groups <= tree.section_end { return 1; }
            return 1 + self.group_rows(tree, groups) - self.group_rows(tree, tree.section_end);
        }
        self.group_rows(tree, groups)
    }

    fn group_rows(&self, tree: &ChannelTree, groups: usize) -> usize {
        let mut at = groups;
        let mut offset = 0;
        while at > 0 {
            offset += self.offsets.get(&at).copied().unwrap_or(0);
            at &= at - 1;
        }
        if self.collapsed { groups + offset }
        else { tree.ends.get(groups.wrapping_sub(1)).copied().unwrap_or(0).saturating_sub(offset) }
    }
}

impl TreeState {
    pub fn set_all_expanded(&mut self, clip: usize, expanded: bool) {
        self.clips.insert(clip, ClipFolds { collapsed: !expanded, ..Default::default() });
    }

    pub fn len(&self, clip: usize, tree: &ChannelTree) -> usize {
        self.clips.get(&clip).map_or_else(|| tree.ends.last().copied().unwrap_or(0),
            |folds| folds.prefix(tree, tree.groups.len()))
    }

    pub fn rows(&self, clip: usize, tree: &ChannelTree, page: usize, page_size: usize) -> Vec<ChannelTreeRow> {
        let initial = ClipFolds::default();
        let folds = self.clips.get(&clip).unwrap_or(&initial);
        let length = folds.prefix(tree, tree.groups.len());
        (page..length.min(page.saturating_add(page_size))).map(|row| {
            let group = tree.groups.partition_point(|group| folds.prefix(tree, group.ordinal + 1) <= row);
            let entry = &tree.groups[group];
            let offset = row - folds.prefix(tree, group);
            if offset == 0 {
                ChannelTreeRow::Group { node: entry.node, expanded: !folds.folded(entry.node) }
            } else {
                ChannelTreeRow::Channel(entry.channels[offset - 1])
            }
        }).collect()
    }

    pub fn toggle(&mut self, clip: usize, tree: &ChannelTree, node: usize) -> bool {
        let Some(&group) = tree.by_node.get(&node) else { return false; };
        let count = tree.groups[group].channels.len();
        if count == 0 && !tree.is_parent(node) { return false; }
        let folds = self.clips.entry(clip).or_default();
        let adding = folds.exceptions.insert(node);
        if !adding { folds.exceptions.remove(&node); }
        let mut at = group + 1;
        while at <= tree.groups.len() {
            let entry = folds.offsets.entry(at).or_default();
            if adding { *entry += count; } else { *entry -= count; }
            at += at & at.wrapping_neg();
        }
        true
    }

    pub fn locate(&mut self, clip: usize, tree: &ChannelTree, node: usize) -> Option<usize> {
        let group = *tree.by_node.get(&node)?;
        if 0 < group && group < tree.section_end && self.clips.get(&clip).is_some_and(|f| f.folded(tree.groups[0].node)) {
            self.toggle(clip, tree, tree.groups[0].node);
        }
        if self.clips.get(&clip).is_some_and(|folds| folds.folded(node)) { self.toggle(clip, tree, node); }
        Some(self.clips.entry(clip).or_default().prefix(tree, group))
    }

    /// 树索引换代时清空偏移，避免旧通道数污染新文档。
    pub fn reset(&mut self) {
        self.clips.clear();
    }
}

#[derive(Clone, Copy)]
struct DockDrag { owner: u64, origin_y: f32, origin_height: f32, origin_preferred: f32, scale: f32 }

/// 两种动画工作台共享高度偏好，拖动捕获仍按当前宿主身份隔离。
#[derive(Resource)]
pub struct DockLayout {
    pub preferred_height: f32,
    drag: Option<DockDrag>,
}

impl Default for DockLayout {
    fn default() -> Self { Self { preferred_height: DEFAULT_DOCK_HEIGHT, drag: None } }
}

impl DockLayout {
    fn bounds(available: f32) -> (f32, f32) {
        let available = (available - 12.0).max(0.0);
        let maximum = (available - (available * 0.42).min(200.0)).max(SPLITTER_HEIGHT);
        (MIN_DOCK_HEIGHT.min(maximum), maximum)
    }

    pub fn height(&self, available: f32) -> f32 {
        if !available.is_finite() || available <= 0.0 { return self.preferred_height; }
        let (minimum, maximum) = Self::bounds(available);
        self.preferred_height.clamp(minimum, maximum)
    }

    pub fn begin(&mut self, owner: u64, y: f32, height: f32, scale: f32) {
        if !y.is_finite() || !height.is_finite() || !scale.is_finite() || scale <= 0.0 { return; }
        self.drag = Some(DockDrag { owner, origin_y: y, origin_height: height,
            origin_preferred: self.preferred_height, scale });
    }

    pub fn update(&mut self, owner: u64, y: f32, scale: f32, available: f32, pressed: bool) -> bool {
        let Some(drag) = self.drag.filter(|drag| drag.owner == owner) else { return false; };
        if !y.is_finite() || !available.is_finite() || scale != drag.scale {
            self.drag = None;
            return false;
        }
        let delta = (drag.origin_y - y) * drag.scale;
        // 拖回原位或点击时保留原偏好，即使小窗口暂时压缩了显示高度。
        self.preferred_height = if delta == 0.0 { drag.origin_preferred } else {
            let (minimum, maximum) = Self::bounds(available);
            (drag.origin_height + delta).clamp(minimum, maximum)
        };
        if !pressed { self.drag = None; }
        true
    }

    pub fn owner(&self) -> Option<u64> { self.drag.map(|drag| drag.owner) }
    pub fn dragging(&self) -> bool { self.drag.is_some() }
    pub fn cancel(&mut self) { self.drag = None; }
    pub fn cancel_owner(&mut self, owner: u64) {
        if self.owner() == Some(owner) { self.cancel(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_selection_and_key_focus_share_the_same_tracks() {
        let (mut tracks, mut primary) = (KeyingTracks::default(), None);
        tracks.select(&mut primary, 4, false);
        tracks.select(&mut primary, 1, true);
        tracks.select(&mut primary, 3, true);
        assert_eq!(tracks.0, [1, 3, 4]);
        assert_eq!(primary, Some(3));
        tracks.select(&mut primary, 3, true);
        assert_eq!(primary, Some(1));
        tracks.focus(&mut primary, Some(4));
        assert_eq!((primary, tracks.0.as_slice()), (Some(4), &[1, 4][..]));
        tracks.select(&mut primary, 1, true);
        assert_eq!(primary, Some(4));
        tracks.select(&mut primary, 4, true);
        assert_eq!(primary, None);
        tracks.focus(&mut primary, Some(2));
        tracks.focus(&mut primary, Some(5));
        assert_eq!(tracks.0, [5]);
    }

    #[test]
    fn timeline_cycles_through_ping_pong_and_tracks_the_return_trip() {
        let mode = PlaybackMode::Once.next().next();
        assert_eq!(mode, PlaybackMode::PingPong);
        let mut elapsed = 0.0;
        assert_eq!(mode.advance(&mut elapsed, 2.5, 2.0), (1.5, false));
        assert_eq!(mode.advance(&mut elapsed, 0.5, 2.0), (1.0, false));
        assert_eq!(mode.next().advance(&mut elapsed, 0.5, 2.0), (2.0, true));
        assert_eq!(PlaybackMode::Loop.time(3.5, 2.0), 1.5);
        assert_eq!(mode.advance(&mut elapsed, 1.0, 0.0), (0.0, true));
    }

    #[test]
    fn node_navigation_follows_tree_order_including_unkeyed_members() {
        let tree = ChannelTree::with_section([(7, 0), (4, 1)], [99, 7, 1]);
        assert_eq!(tree.adjacent(None, true), Some(7));
        assert_eq!(tree.adjacent(Some(7), true), Some(1));
        assert_eq!(tree.adjacent(Some(7), false), Some(4));
        assert_eq!(tree.adjacent(Some(4), true), Some(7));
        assert_eq!(ChannelTree::new([(8, 1)]).adjacent(Some(8), true), None);
    }

    #[test]
    fn changing_end_frame_keeps_fit_or_preserves_manual_zoom() {
        let mut view = Viewport::new(2.0, 30);
        view.page = 3;
        view.resize_duration(2.0, 4.0, 30);
        assert_eq!((view.start, view.span, view.page), (0., 4., 3));
        view.span = 1.;
        view.start = 2.;
        view.resize_duration(4., 8., 30);
        assert_eq!((view.start, view.span), (2., 1.));
        view.resize_duration(8., 1.5, 30);
        assert_eq!((view.start, view.span), (0.5, 1.));
    }

    #[test]
    fn bounded_zoom_fit_and_scroll_restore_the_view() {
        let mut view = Viewport::new(2.0, 30);
        for _ in 0..200 { view.zoom(2.0, 30, -1.0, 0.5); }
        assert_eq!((view.start, view.span), (0.0, 2.0));
        for _ in 0..200 { view.zoom(2.0, 30, 1.0, 0.5); }
        assert!((view.span - 2.0 / 30.0).abs() < 1e-6);
        view.fit(2.0, 30);
        assert_eq!((view.start, view.span), (0.0, 2.0));
        view.page_size = 3;
        view.scroll(-1.0, 12, &mut 0.0);
        assert_eq!(view.page, 3);
        // 非整行高度按完整行分页，确保最后一行能完整滚入视口。
        assert_eq!(viewport_capacity(60.0), 2);
        assert_eq!(viewport_capacity(480.0), 16);
    }

    #[test]
    fn folded_groups_preserve_other_clips_and_locate_reopens() {
        let tree = ChannelTree::new([(1, 0), (1, 1), (2, 2), (2, 3)]);
        let mut state = TreeState::default();
        assert_eq!(state.len(0, &tree), 6);
        assert!(state.toggle(0, &tree, 1));
        assert_eq!(state.len(0, &tree), 4);
        assert_eq!(state.len(1, &tree), 6);
        assert_eq!(state.locate(0, &tree, 1), Some(0));
        assert_eq!(state.rows(0, &tree, 3, 2), vec![
            ChannelTreeRow::Group { node: 2, expanded: true }, ChannelTreeRow::Channel(2),
        ]);
    }

    #[test]
    fn section_keeps_its_own_tracks_and_independent_members_when_folded() {
        let tree = ChannelTree::with_section([(7, 0), (9, 1), (2, 2), (2, 3), (4, 4)], [9, 2, 3, 4]);
        let mut state = TreeState::default();
        let group = |node, expanded| ChannelTreeRow::Group { node, expanded };
        use ChannelTreeRow::Channel;
        assert_eq!(state.rows(0, &tree, 0, 10), [
            group(9, true), Channel(1), group(2, true), Channel(2), Channel(3),
            group(3, true), group(4, true), Channel(4), group(7, true), Channel(0),
        ]);
        assert!(state.toggle(0, &tree, 2));
        assert!(state.toggle(0, &tree, 9));
        assert_eq!(state.rows(0, &tree, 0, 10), [group(9, false), group(7, true), Channel(0)]);
        assert_eq!(state.locate(0, &tree, 7), Some(1));
        assert_eq!(state.len(0, &tree), 3);
        assert_eq!(state.len(1, &tree), 10);
        assert_eq!(state.locate(0, &tree, 4), Some(4));
        assert_eq!(state.rows(0, &tree, 2, 3), [group(2, false), group(3, true), group(4, true)]);
        assert!(state.toggle(0, &tree, 9));
        assert_eq!(state.locate(0, &tree, 2), Some(2));
        assert_eq!(state.len(0, &tree), 10);
    }

    #[test]
    fn bulk_disclosure_includes_offscreen_groups_and_preserves_other_clips() {
        let tree = ChannelTree::with_section([(0, 0), (1, 1), (1, 2), (2, 3), (4, 4)], [0, 1, 2, 3]);
        let mut state = TreeState::default();
        let group = |node, expanded| ChannelTreeRow::Group { node, expanded };
        use ChannelTreeRow::Channel;
        assert_eq!(state.locate(0, &tree, 2), Some(5));
        state.toggle(1, &tree, 1);
        state.set_all_expanded(0, false);
        assert_eq!(state.rows(0, &tree, 0, 3), [group(0, false), group(4, false)]);
        state.toggle(0, &tree, 0);
        assert_eq!(state.rows(0, &tree, 0, 6), [
            group(0, true), Channel(0), group(1, false), group(2, false), group(3, false), group(4, false),
        ]);
        state.toggle(0, &tree, 0);
        assert_eq!(state.locate(0, &tree, 2), Some(3));
        assert_eq!(state.rows(0, &tree, 2, 3), [group(1, false), group(2, true), Channel(3)]);
        state.set_all_expanded(0, true);
        assert_eq!(state.len(0, &tree), 10);
        assert_eq!(state.rows(0, &tree, 8, 2), [group(4, true), Channel(4)]);
        assert_eq!(state.len(1, &tree), 8);
    }

    #[test]
    fn dock_drag_is_owned_and_keeps_preference_when_returned() {
        let mut dock = DockLayout::default();
        dock.begin(2, 500.0, 200.0, 1.0);
        assert!(!dock.update(3, 400.0, 1.0, 800.0, true));
        assert_eq!(dock.owner(), Some(2));
        assert!(dock.update(2, 400.0, 1.0, 800.0, true));
        assert_eq!(dock.preferred_height, 300.0);
        assert!(dock.update(2, 500.0, 1.0, 800.0, false));
        assert_eq!(dock.preferred_height, 280.0);
        assert_eq!(dock.owner(), None);
    }

    #[test]
    fn short_windows_preserve_both_panes_and_preferred_height() {
        let mut dock = DockLayout::default();
        let preferred = dock.preferred_height;
        let short = dock.height(150.0);
        assert!(short > SPLITTER_HEIGHT && short < 150.0 && short < preferred);
        let compressed = dock.height(300.0);
        dock.begin(1, 240.0, compressed, 0.5);
        assert!(dock.update(1, 280.0, 0.5, 300.0, true));
        assert_eq!(dock.preferred_height, compressed - 20.0);
        assert!(dock.update(1, 240.0, 0.5, 300.0, false));
        assert_eq!(dock.preferred_height, preferred);
        assert_eq!(dock.height(720.0), preferred);
        dock.preferred_height = 2_000.0;
        assert!(720.0 - dock.height(720.0) >= 200.0);
    }
}
