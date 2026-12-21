//! 场景时间轴对外只公布当前有效的轨道索引和可见行。后台任务由动画插件持有。

use super::keys::{Channel, Tracks};
use bevy::prelude::*;
use feathrise_editor_core::animation_timeline::{ChannelTree, ChannelTreeRow, TreeState, Viewport};
use feathrise_editor_ui::animation_timeline::panel::RowId;
use std::sync::Arc;

pub const FPS: u32 = 30;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BuildTimeline;

pub struct TimelineRequest {
    pub identity: Identity,
    pub tracks: Tracks,
    pub duration: f32,
    pub fps: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Binding {
    pub node: usize,
    pub placement: String,
    pub channel: Option<Channel>,
    pub expanded: bool,
}

#[derive(Clone)]
pub struct Identity {
    pub source: Arc<()>,
    pub scene: feathrise_scene_content::SceneId,
    pub clip: String,
    pub structure: u64,
    pub placements: u64,
    pub unkeyed: Option<(String, bool)>,
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source) && self.scene == other.scene && self.clip == other.clip
            && self.structure == other.structure && self.placements == other.placements && self.unkeyed == other.unkeyed
    }
}

pub struct Index {
    pub identity: Identity,
    pub placements: Vec<String>,
    pub tree: ChannelTree,
}

impl Index {
    pub fn placement(&self, node: usize) -> Option<&str> {
        self.placements.get(node).map(String::as_str)
    }
}

#[derive(Resource)]
pub struct SceneTimeline {
    pub viewport: Viewport,
    pub duration: f32,
    pub state: TreeState,
    pub wanted: Option<Identity>,
    pub request: Option<TimelineRequest>,
    pub index: Option<Index>,
    pub input_identity: Option<(Arc<()>, feathrise_scene_content::SceneId, String, u64)>,
    pub input_generation: u64,
}

impl Default for SceneTimeline {
    fn default() -> Self {
        Self { viewport: Viewport::new(2.0, FPS), duration: 2.0, state: TreeState::default(),
            wanted: None, index: None, request: None,
            input_identity: None, input_generation: 0 }
    }
}

impl SceneTimeline {
    pub fn current(&self) -> Option<&Index> {
        self.index.as_ref().filter(|index| self.wanted.as_ref() == Some(&index.identity))
    }

    pub fn len(&self) -> usize {
        self.current().map_or(0, |index| self.state.len(0, &index.tree))
    }

    pub fn rows(&self) -> Vec<ChannelTreeRow> {
        self.current().map_or_else(Vec::new, |index| {
            self.state.rows(0, &index.tree, self.viewport.page, self.viewport.page_size)
        })
    }

    pub fn bindings(&self) -> Vec<Binding> {
        self.rows().into_iter().filter_map(|row| {
            let (node, channel, expanded) = match row {
                ChannelTreeRow::Group { node, expanded } => (node, None, expanded),
                ChannelTreeRow::Channel(value) =>
                    (value / Channel::COUNT, Some(Channel::ALL[value % Channel::COUNT]), false),
            };
            Some(Binding { node, placement: self.placement(node)?.to_owned(), channel, expanded })
        }).collect()
    }

    #[cfg(feature = "validation")]
    pub fn scroll_direction(&self, placement: &str, channel: Option<Channel>) -> Option<f32> {
        let index = self.current()?;
        let node = index.placements.iter().position(|id| id == placement)?;
        let rank = |n, c: Option<Channel>| (n, c.map_or(0, |c| c.index() + 1));
        let target = rank(node, channel);
        let rows = self.bindings();
        let first = rows.first()?;
        if target < rank(first.node, first.channel) { return Some(1.0); }
        let last = rows.last()?;
        (target > rank(last.node, last.channel)).then_some(-1.0)
    }

    pub fn placement(&self, node: usize) -> Option<&str> { self.current()?.placement(node) }

    pub fn toggle(&mut self, node: usize) {
        if let Some(index) = self.index.as_ref().filter(|index| self.wanted.as_ref() == Some(&index.identity)) {
            self.state.toggle(0, &index.tree, node);
            self.viewport.clamp_page(self.state.len(0, &index.tree));
        }
    }

    /// 同一面板按奇数绑定场景、偶数绑定模型。切文档或修订使旧捕获失效，选轨道和定位不换代。
    pub fn bind(&mut self, source: Option<(Arc<()>, feathrise_scene_content::SceneId, String, u64)>) -> Option<u64> {
        let same = match (&self.input_identity, &source) {
            (Some((old, a, b, c)), Some((new, x, y, z))) => Arc::ptr_eq(old, new) && (a, b, c) == (x, y, z),
            (None, None) => true, _ => false,
        };
        if !same { self.input_generation = self.input_generation.wrapping_add(2) | 1; self.input_identity = source; }
        self.input_identity.as_ref().map(|_| self.input_generation)
    }

}

pub fn row_id(index: usize, channel: Option<Channel>) -> RowId {
    channel.map_or(RowId::Group(index), |channel| RowId::Track(index * Channel::COUNT + channel.index()))
}
