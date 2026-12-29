//! 同一 GLB 文档的可逆操作和轨道索引。所有写入都经过文档校验，任务槽和应用时机仍由上层拥有。

use super::{data::*, types::{ClipImportPlan, PoseProperty}};
use feathrise_editor_core::animation_timeline::ChannelTree;
use std::{collections::{HashMap, HashSet}, sync::Arc};

/// 结构历史属于同一文档。权重延续问题帧身份，清理需在跨越原编号时复查场景。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureOrigin { General, Weights, ObjectImport, MaterialImport, BatchRename, ClipCopies, Cleanup(CleanupScope) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanupScope {
    id: u64,
    mesh: Option<usize>,
    material: Option<usize>,
}

impl CleanupScope {
    /// 每次清理分配一次历史身份，同一笔撤销、重做继续携带原身份。
    pub fn new(id: u64, mesh: Option<usize>, material: Option<usize>) -> Self {
        Self { id, mesh, material }
    }

    pub fn first_mesh(self) -> Option<usize> { self.mesh }
    pub fn first_material(self) -> Option<usize> { self.material }

    /// 跨过同一笔历史两次就回到上一编号空间。分支截断后仍保留未抵消的变化。
    pub fn after(mut self, previous: Option<&Self>) -> Option<Self> {
        if let Some(last) = previous {
            if last.id == self.id { return None; }
            self.mesh = self.mesh.into_iter().chain(last.mesh).min();
            self.material = self.material.into_iter().chain(last.material).min();
        }
        Some(self)
    }
}

/// 历史只保存被编辑的关键帧，避免每次修改都保留整个动作文件。
#[derive(Clone)]
pub enum Edit {
    /// 本会话新建的片段仍有独立稳定身份。
    AppendClip(Arc<Clip>),
    /// 导入或生成的一组动作共用一次历史。生成后和手工新建一样打开时间轴。
    AppendClips {
        position: usize,
        // 试播只借用其中一项。共享整段曲线，避免为时间轴再深拷贝所有关键帧。
        clips: Arc<[Arc<Clip>]>,
        /// 仅记录本批已烘焙的追加项偏移，替换项由各自快照保存标记。
        baked: Arc<[usize]>,
        generated: bool,
        cross_file: bool,
        /// 作者指定的替换与追加共用一笔历史。只保留受影响槽位的前后快照。
        replacements: Arc<[(usize, ClipSnapshot, ClipSnapshot)]>,
        /// 仅试播期间保留。确认时核对同一份选择、适配和替换决定，进入正式历史前移除。
        review: Option<Arc<ClipImportPlan>>,
    },
    MaterialSlot(super::data::MaterialChange),
    /// 关节限制随节点保存，不改变已存在的键或当前动画选区。
    JointLimit {
        node: usize,
        before: Option<super::data::JointLimit>,
        after: Option<super::data::JointLimit>,
    },
    /// 结构操作与同文件内的动画和材质共用历史；大文件版本只在后台生成。
    Structure { before: Arc<AnimationDocument>, after: Arc<AnimationDocument>, origin: StructureOrigin },
    /// 共用网格事务只改变指定节点的图元，撤销/重做仍沿用完整文档历史。
    MeshGeometry { before: Arc<AnimationDocument>, after: Arc<AnimationDocument>, node: usize },
    RenameClip {
        clip: usize,
        id: usize,
        before: String,
        after: String,
    },
    /// 单个通知的增删改复用文件历史，未修改的事件和动画曲线不进入此条历史。
    Event {
        clip: usize,
        id: usize,
        index: usize,
        before: Option<AnimationEventMarker>,
        after: Option<AnimationEventMarker>,
    },
    /// 复制和删除共用一个可逆的片段槽位变更。
    ClipSlot {
        position: usize,
        snapshot: ClipSnapshot,
        insert_forward: bool,
    },
    /// 批量编辑在后台构造，每条受影响曲线保存修改前后值；主线程仅移动共享所有权。
    Channels {
        clip: usize,
        values: Arc<Vec<(usize, Vec<Keyframe>, Vec<Keyframe>)>>,
        duration: Option<ClipDurationChange>,
        /// 整组姿势的首条轨道由文件顺序决定；插帧、撤销和重做都保留作者正在操作的骨骼。
        preserve_pose_bone: bool,
        /// 新增的通道始终追加在现有末端，随本组姿势一起撤销。
        appended: Arc<[Channel]>,
        first_appended: usize,
    },
    Key {
        clip: usize,
        channel: usize,
        before: Option<Keyframe>,
        after: Option<Keyframe>,
    },
    Interpolation {
        clip: usize,
        channel: usize,
        before: String,
        after: String,
    },
}

impl Edit {
    pub fn target(&self) -> (usize, usize) {
        match self {
            Self::MaterialSlot(_) | Self::Structure { .. } | Self::MeshGeometry { .. } | Self::JointLimit { .. } => (0, 0), // 文件编辑保留当前动画选区。
            Self::AppendClip(clip) => (clip.source_index, 0),
            Self::AppendClips { position, replacements, .. } => (replacements.first().map_or(*position, |r| r.0), 0),
            Self::RenameClip { clip, .. } | Self::Event { clip, .. } => (*clip, 0),
            Self::ClipSlot { position, .. } => (*position, 0),
            Self::Channels { clip, values, first_appended, .. } => {
                (*clip, values.first().map_or(*first_appended, |v| v.0))
            }
            Self::Key { clip, channel, .. } | Self::Interpolation { clip, channel, .. } => {
                (*clip, *channel)
            }
        }
    }
    pub fn apply(
        &self,
        doc: &mut AnimationDocument,
        forward: bool,
    ) -> Result<Option<usize>, String> {
        // 时间轴、曲线、属性和整组姿势共用入口。先检查全部写入目标，避免锁定轨道只挡住半次多选编辑。
        if forward && !doc.bone_collections().is_empty() {
            let locked = |node, path: &str| PoseProperty::from_path(path).is_some() && doc.bone_locked(node);
            let locked_channel = |channel: &Channel| locked(channel.node, &channel.path);
            let blocked = match self {
                Self::JointLimit { node, .. } => doc.bone_locked(*node),
                Self::ClipSlot { position, insert_forward: false, .. } => doc.clips.get(*position)
                    .is_some_and(|clip| doc.clip_targets(clip).any(|(node, path)| locked(node, path))),
                Self::AppendClips { replacements, .. } => replacements.iter().any(|(position, _, after)| {
                    doc.clips.get(*position).is_some_and(|clip| doc.clip_targets(clip).any(|(node, path)| locked(node, path)))
                        || after.clip.channels.iter().any(locked_channel)
                }),
                Self::Key { clip, channel, .. } | Self::Interpolation { clip, channel, .. } =>
                    doc.clips.get(*clip).and_then(|clip| clip.channels.get(*channel)).is_some_and(locked_channel),
                Self::Channels { clip, values, appended, .. } => {
                    let channels = &doc.clips.get(*clip).ok_or("动作已改变")?.channels;
                    values.iter().filter_map(|(i, ..)| channels.get(*i)).chain(appended.iter()).any(locked_channel)
                }
                _ => false,
            };
            if blocked { return Err(BONE_LOCKED.into()); }
        }
        self.replay(doc, forward)
    }

    /// 已提交的历史恢复原文档，不能按当前集合锁再过滤关键帧。
    pub fn replay(&self, doc: &mut AnimationDocument, forward: bool) -> Result<Option<usize>, String> {
        let selected = self.apply_inner(doc, forward)?;
        // 删除、移动最后一帧也可能缩短动作。不能留下只能在编辑器看见、游戏永远播不到的事件。
        if matches!(self, Self::Key { .. } | Self::Channels { .. }) {
            let clip = &doc.clips[self.target().0];
            if !clip.events.is_empty() { validate_events(&clip.events, doc.clip_duration(clip))?; }
        }
        Ok(selected)
    }

    fn apply_inner(&self, doc: &mut AnimationDocument, forward: bool) -> Result<Option<usize>, String> {
        match self {
            Self::Event { clip, id, index, before, after } => {
                let (previous, next) = if forward { (before, after) } else { (after, before) };
                doc.edit_event(*clip, *id, *index, previous.as_ref(), next.as_ref())?;
                Ok(None)
            }
            Self::MaterialSlot(edit) => doc.apply_material(edit, forward).map(|_| None),
            Self::JointLimit { node, before, after } => {
                let (expected, value) = if forward { (before, after) } else { (after, before) };
                doc.set_joint_limit(*node, *expected, *value)?;
                Ok(None)
            }
            Self::Structure { before, after, .. } | Self::MeshGeometry { before, after, .. } => {
                let snapshot = if forward { after } else { before };
                let mut next = (**snapshot).clone();
                next.follow_structure_disk(doc);
                *doc = next;
                Ok(None)
            }
            Self::AppendClips { position, clips, baked, replacements, .. } => {
                // 先核对整个批次。保存后仍按稳定身份认领原槽，不按已压紧的磁盘数组索引猜测。
                let len = if forward { *position } else { position + clips.len() };
                if doc.clips.len() != len
                    || forward && (doc.clips.last().zip(clips.first()).is_some_and(|(old, first)| old.source_index >= first.source_index)
                        || clips.windows(2).any(|pair| pair[0].source_index >= pair[1].source_index))
                    || replacements.iter().any(|(row, before, after)| *row >= *position
                        || before.clip.source_index != after.clip.source_index
                        || doc.clips[*row].source_index != before.clip.source_index)
                    || !forward && doc.clips[*position..].iter().zip(clips.iter()).any(|(a, b)| a.source_index != b.source_index)
                {
                    return Err("动作批次或指定替换槽已变化，请重新选择".into());
                }
                if forward {
                    for (offset, clip) in clips.iter().enumerate() {
                        let snapshot = baked.binary_search(&offset).is_ok()
                            .then(|| ClipSnapshot::generated(clip.clone()).mark_baked()).transpose()?;
                        doc.insert_clip(position + offset, clip, snapshot.as_ref())?;
                    }
                } else {
                    for (offset, clip) in clips.iter().enumerate().rev() { doc.remove_clip(position + offset, clip.source_index)?; }
                }
                for (row, before, after) in replacements.iter() {
                    doc.replace_clip(*row, if forward { after } else { before });
                }
                Ok(None)
            }
            Self::AppendClip(clip) => {
                if forward {
                    doc.insert_clip(doc.clips.len(), clip, None)?;
                } else {
                    doc.remove_clip(doc.clips.len().saturating_sub(1), clip.source_index)?;
                }
                Ok(None)
            }
            Self::RenameClip { clip, id, before, after } => {
                let (expected, name) = if forward { (before, after) } else { (after, before) };
                let clip = doc.clips.get_mut(*clip)
                    .filter(|clip| clip.source_index == *id && clip.name == *expected)
                    .ok_or("动画片段名称已改变，请重新选择")?;
                clip.name.clone_from(name);
                Ok(None)
            }
            Self::ClipSlot { position, snapshot, insert_forward } => {
                if forward == *insert_forward {
                    doc.insert_clip(*position, &snapshot.clip, Some(snapshot))?;
                } else {
                    doc.remove_clip(*position, snapshot.clip.source_index)?;
                }
                Ok(None)
            }
            Self::Channels { clip, values, appended, first_appended, duration, .. } => {
                let clip = doc.clips.get_mut(*clip).ok_or("动作已改变")?;
                if !appended.is_empty() && if forward {
                    clip.channels.len() != *first_appended
                } else {
                    clip.channels.get(*first_appended..) != Some(appended.as_ref())
                } {
                    return Err("新增通道已改变，无法恢复整组姿势".into());
                }
                for (index, before, after) in values.iter() {
                    let channel = clip.channels.get_mut(*index).ok_or("通道已改变")?;
                    channel.keys = if forward {
                        after.clone()
                    } else {
                        before.clone()
                    };
                    channel.validate()?;
                }
                if !appended.is_empty() {
                    if forward {
                        clip.channels.extend(appended.iter().cloned());
                    } else {
                        clip.channels.truncate(*first_appended);
                    }
                }
                if let Some(change) = duration {
                    let id = clip.source_index;
                    change.apply_duration(doc, id, forward);
                }
                Ok(None)
            }
            Self::Key {
                clip,
                channel,
                before,
                after,
            } => {
                let channel = doc
                    .clips
                    .get_mut(*clip)
                    .and_then(|clip| clip.channels.get_mut(*channel))
                    .ok_or("动画通道已经改变，请重新选择")?;
                let (remove, insert) = if forward {
                    (before, after)
                } else {
                    (after, before)
                };
                let selected = if let Some(key) = insert {
                    if !key.time.is_finite()
                        || key.time < 0.0
                        || key.value.iter().any(|v| !v.is_finite())
                    {
                        return Err("关键帧时间和数值必须有限，时间不能为负".to_owned());
                    }
                    let mut key = key.clone();
                    if forward && channel.path == "rotation" {
                        let length = key.value.iter().map(|v| v * v).sum::<f32>().sqrt();
                        if !length.is_finite() || length < 1e-6 {
                            return Err("旋转四元数长度必须有效且不能全部为零".to_owned());
                        }
                        for value in &mut key.value {
                            *value /= length;
                        }
                    }
                    let index = if let Some(previous) = remove {
                        let index = channel
                            .keys
                            .binary_search_by(|item| item.time.total_cmp(&previous.time))
                            .map_err(|_| "关键帧已经改变，请重新选择")?;
                        let index = channel.move_key(index, key.time)?;
                        channel.keys[index] = key;
                        index
                    } else {
                        // 三次曲线的中途插键使用原曲线导数，避免仅插入一帧就改变整段轨迹。
                        if channel
                            .keys
                            .binary_search_by(|item| item.time.total_cmp(&key.time))
                            .is_ok()
                        {
                            return Err("目标时间已有关键帧，请编辑该帧或选择其他时间".to_owned());
                        }
                        let index = channel.insert_key(key.time, key.value.clone())?;
                        // 恢复历史必须使用原始完整切线；只有新插键的空切线标记允许重新求导。
                        if channel.interpolation != "CUBICSPLINE"
                            || (key.in_tangent.len() == key.value.len()
                                && key.out_tangent.len() == key.value.len())
                        {
                            channel.keys[index] = key;
                        }
                        index
                    };
                    Some(index)
                } else {
                    if let Some(previous) = remove {
                        let index = channel
                            .keys
                            .binary_search_by(|item| item.time.total_cmp(&previous.time))
                            .map_err(|_| "关键帧已经改变，请重新选择")?;
                        channel.delete_key(index)?;
                    }
                    None
                };
                channel.validate()?;
                Ok(selected)
            }
            Self::Interpolation {
                clip,
                channel,
                before,
                after,
            } => {
                let channel = doc
                    .clips
                    .get_mut(*clip)
                    .and_then(|clip| clip.channels.get_mut(*channel))
                    .ok_or("动画通道已经改变")?;
                channel.set_interpolation(if forward { after } else { before })?;
                channel.validate()?;
                Ok(None)
            }
        }
    }
}

/// 时间轴按起点显示，写入和撤销仍使用作者的原始序号。
pub struct EventSlot {
    pub source: usize,
    /// 截至本槽结束最晚的区间。点事件或短区间不能截断其下方的长区间。
    pub longest: usize,
}

impl EventSlot {
    /// 原片段和试播候选都在后台建立索引，视口平移只需一次二分。
    pub fn ordered(events: &[AnimationEventMarker]) -> Arc<[Self]> {
        let mut order: Vec<_> = (0..events.len()).map(|source| Self { source, longest: 0 }).collect();
        // 已校验为片段内的有限时间，正负零也要与 SDK 一样保留作者顺序。
        order.sort_by(|a, b| events[a.source].start.partial_cmp(&events[b.source].start).unwrap());
        let (mut longest, mut end) = (0, 0.);
        for (i, slot) in order.iter_mut().enumerate() {
            if let Some(stop) = events[slot.source].end && stop >= end {
                (longest, end) = (i, stop);
            }
            slot.longest = longest;
        }
        order.into()
    }
}

pub struct Metadata {
    pub durations: Vec<f32>,
    /// 按起点稳定排序的源事件编号。时间轴只二分可见区，同帧的事件仍可逐个查看。
    pub event_order: Vec<Arc<[EventSlot]>>,
    /// 同一片段可以同时含骨骼和普通节点。随文档建立索引，切换目标时不逐帧扫描骨架。
    pub joints: HashSet<usize>,
    pub channels_by_node: Vec<HashMap<usize, Vec<usize>>>,
    pub channel_trees: Vec<ChannelTree>,
}

impl Metadata {
    pub fn new(document: &AnimationDocument) -> Self {
        let joints = document.skin_preview_topology();
        let joint_nodes: HashSet<_> = joints.iter().map(|joint| joint.node).collect();
        // 只取整套骨骼共同的外层对象，不把骨骼之间的父子关系投影成多级树。
        // 无共同父对象时用节点范围外的行号作折叠标题，不能选中、插帧或写入源文件。
        let mut roots = joints.iter().filter(|joint| joint.parent.is_none())
            .map(|joint| document.nodes[joint.node].parent);
        let parent = roots.next().map(|first| {
            first.filter(|_| roots.all(|other| other == first)).unwrap_or(document.nodes.len())
        });
        let channel_trees = document.clips.iter().map(|clip| {
            let channels = clip.channels.iter().enumerate().map(|(index, channel)| (channel.node, index));
            if let Some(parent) = parent {
                // 保留片段中的骨骼顺序，未插帧的关节也能直接选中摆姿势。
                let animated = clip.channels.iter().map(|channel| channel.node).filter(|node| joint_nodes.contains(node));
                let section = std::iter::once(parent).chain(animated).chain(joints.iter().map(|joint| joint.node));
                ChannelTree::with_section(channels, section)
            } else {
                ChannelTree::new(channels)
            }
        }).collect();
        Self {
            joints: joint_nodes,
            channels_by_node: document
                .clips
                .iter()
                .map(|clip| {
                    let mut map: HashMap<usize, Vec<usize>> = HashMap::new();
                    for (i, c) in clip.channels.iter().enumerate() {
                        map.entry(c.node).or_default().push(i);
                    }
                    map
                })
                .collect(),
            channel_trees,
            event_order: document.clips.iter().map(|clip| EventSlot::ordered(&clip.events)).collect(),
            durations: document.clips.iter().map(|clip| document.clip_duration(clip)).collect(),
        }
    }
}
