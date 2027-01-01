//! 可编辑的节点变换和形态权重通道；源 JSON/BIN 只读共享，撤销不会复制模型二进制。

pub use feathrise_editor_animation_data::data::{Channel, Clip, Keyframe, Node, PreviewJoint};
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf, sync::Arc};

#[derive(Clone, Debug)]
pub struct AnimationDocument {
    pub clips: Vec<Clip>,
    pub nodes: Vec<Node>,
    /// 不支持的通道保留在源文件中，界面必须向作者显示具体原因。
    pub warnings: Vec<String>,
    pub read_only: bool,
    /// 同一作者来源的编辑与保存共享身份；重新解析即换代，节点索引不能跨代复用。
    pub source_identity: Arc<()>,
    /// 记录初次读取的原始通道数，包含作者不支持的通道；保存后仍保留撤销新增轨道的边界。
    pub(super) preserved_channel_counts: Vec<usize>,
    /// 只有显式片段事务可以删除磁盘既有动作。
    pub(super) removed_clips: BTreeSet<usize>,
    /// 尚不在本次磁盘版本中的复制或恢复片段，只共享各自的原片段，不持有旧模型 BIN。
    pub(super) retained_clips: BTreeMap<usize, Arc<RetainedClip>>,
    /// 只记录显式时长变更，未编辑的片段保留原 JSON。
    pub(super) clip_durations: BTreeMap<usize, super::clip_timing::DurationField>,
    pub(super) materials: super::material_slots::MaterialDraft,
    /// 仅存明确修改的节点，None 表示从源文件删除该限制。
    pub(super) joint_limits: BTreeMap<usize, Option<super::JointLimit>>,
    /// 结构草稿会生成新的 JSON/BIN；冲突核验始终沿用上次读取或实际保存的磁盘字节。
    pub(super) structure_disk: Option<Arc<[u8]>>,
    /// 后台读取时一次冻结原件与外链版本，恢复采用帧只比较摘要，不遍历模型。
    pub(super) disk_identity: Option<(String, String)>,
    pub(super) source: Arc<Source>,
}

/// 删除、复制和还原一条片段只记录受影响的曲线及原 JSON 片段。
#[derive(Clone, Debug)]
pub struct ClipSnapshot {
    pub clip: Arc<Clip>,
    pub(super) retained: Option<Arc<RetainedClip>>,
    /// 尚未保存的新片段没有原 JSON，复制和删除历史也必须带走结束帧。
    pub(super) duration: Option<super::clip_timing::DurationField>,
    pub(super) preserved_channels: usize,
}

impl ClipSnapshot {
    /// 新生成的片段没有磁盘通道与原 JSON，试播只共享曲线所有权。
    pub fn generated(clip: Arc<Clip>) -> Self {
        Self { clip, duration: None, retained: None, preserved_channels: 0 }
    }
}

#[derive(Clone, Debug)]
pub(super) struct RetainedClip {
    pub(super) original: Clip,
    pub(super) animation: Value,
}

#[derive(Clone, Debug)]
pub(super) struct Source {
    pub path: PathBuf,
    /// 最近一次解码的只读基线。未编码的网格版本只从 structure 读取。
    pub bytes: Arc<[u8]>,
    pub structure: Arc<super::GlbStructure>,
    pub deferred_geometry: bool,
    // 打开时缺失的外链图片可只读查看，但不能冒充完整事务快照。
    pub external_complete: bool,
    #[cfg(test)]
    pub buffers: Vec<Arc<[u8]>>,
    // 只改资源编号时复用解码基线。可编辑曲线仍属于各自的文档版本。
    pub original_clips: Arc<[Clip]>,
    pub morph_nodes: Vec<Option<super::morph::MorphNode>>,
    pub preview_joints: Arc<[PreviewJoint]>,
    /// 动画预览可拾取挂点，但权重、IK 和骨骼编号只使用 preview_joints。
    pub preview_markers: Arc<[PreviewJoint]>,
    pub joint_slots: std::collections::HashMap<usize, usize>,
    pub bone_collections: super::bone_collections::BoneCollections,
    pub rig: super::RigDefinition,
    pub rest_parents: Vec<bevy::math::Mat4>,
    pub animation_nodes: Vec<usize>,
}

/// 动画索引与结构共享同一份 JSON、BIN 和外链。只读访问不能改动已进入历史的快照。
impl std::ops::Deref for Source {
    type Target = super::GlbStructure;
    fn deref(&self) -> &Self::Target { &self.structure }
}

#[derive(Clone, Debug)]
pub(super) struct Chunk {
    pub kind: u32,
    pub bytes: Arc<[u8]>,
}
