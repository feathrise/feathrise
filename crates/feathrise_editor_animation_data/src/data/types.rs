//! 动画、标准通道和预览关节的纯数据。片段编号与标准通道编号各自独立。

use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub name: String,
    pub channels: Vec<Channel>,
    /// 通知属于动作本身。复制、跨文件粘贴和烘焙都随片段走，原序用于区分同一时刻的多个事件。
    pub events: Arc<[super::AnimationEventMarker]>,
    /// 载入时取 GLB 数组索引，编辑会话内保持稳定，磁盘按此顺序紧凑编号。
    pub source_index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub node: usize,
    pub path: String,
    pub node_name: String,
    pub interpolation: String,
    pub keys: Vec<Keyframe>,
    /// 原通道序号不随界面排序变化，未知通道、共享 sampler 及其他片段因此保持完整。
    pub(super) source_index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Keyframe {
    pub time: f32,
    pub value: Vec<f32>,
    /// glTF 三次样条的切线单位为每秒导数，移动关键帧不得按帧率缩放这些值。
    pub in_tangent: Vec<f32>,
    pub out_tangent: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// 节点沿用 glTF 索引，父级指向同一骨架列表中的位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewJoint {
    pub node: usize,
    pub parent: Option<usize>,
    pub socket: bool,
}

impl Channel {
    /// 从原轨或草稿中已预留的槽构建通道。只读轨可能留下编号空洞，不能按可见行重新编号。
    pub fn from_source(
        source_index: usize,
        node: usize,
        node_name: String,
        path: &str,
        interpolation: &str,
        keys: Vec<Keyframe>,
    ) -> Self {
        Self { source_index, node, node_name, path: path.into(), interpolation: interpolation.into(), keys }
    }

    /// 保存和重建基线时按原轨定位。只有追加到片段时才为新建的标准通道分配编号。
    pub fn source_index(&self) -> usize { self.source_index }

    /// 先生成可编辑的标准变换曲线。写入片段时再绑定目标节点并分配真实通道序号。
    pub fn transform(path: &str, keys: Vec<Keyframe>) -> Self {
        Self::from_source(0, 0, String::new(), path, "LINEAR", keys)
    }
}

impl Clip {
    /// 用普通 GLB 变换通道承载其他编辑入口产生的关键帧。
    pub fn push_transform_channel(
        &mut self,
        node: usize,
        node_name: &str,
        path: &'static str,
        keys: Vec<Keyframe>,
    ) -> Result<(), String> {
        let channel = Channel { node, node_name: node_name.into(), ..Channel::transform(path, keys) };
        self.push_existing_channel(channel)
    }

    pub fn push_existing_channel(&mut self, mut channel: Channel) -> Result<(), String> {
        channel.validate()?;
        if !channel.is_material() {
            channel.source_index = self.next_standard_index()?;
        }
        self.channels.push(channel);
        Ok(())
    }

    /// 材质行写在 extras 中，不能占用下一条 glTF 变换或形态键通道的编号。
    pub fn next_standard_index(&self) -> Result<usize, String> {
        let Some(last) = self.standard_channels().next_back() else { return Ok(0); };
        last.source_index.checked_add(1).ok_or_else(|| "标准通道编号溢出".into())
    }

    pub fn duration(&self) -> f32 {
        self.channels
            .iter()
            .filter_map(|channel| channel.keys.last())
            .map(|key| key.time)
            .fold(0.0, f32::max)
    }
}
