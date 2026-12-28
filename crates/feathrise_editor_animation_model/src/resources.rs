//! 动画草稿、轻量关键帧历史和单任务背压；完整文档的复制与修改均在后台完成。

use super::{
    constants::CHANNEL_SLOTS,
    data::*,
    types::*,
};
use bevy::{prelude::*, tasks::Task, world_serialization::WorldAsset};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
pub use feathrise_editor_core::animation_timeline::{ChannelTree, ChannelTreeRow};
use feathrise_editor_core::animation_timeline::{KeyingTracks, PlaybackMode, TreeState};

mod quality;
mod transfer;
pub use transfer::{LocalDocumentOutcome, TransferFile, TransferWork};
pub use quality::{QualityFinding, QualityKind, QualityReport};

#[derive(Resource, Default)]
pub struct PoseInputState {
    pub gesture: Option<PoseGesture>,
    pub pick: Option<PosePick>,
}

pub struct PosePick {
    pub source: PathBuf,
    /// 工具退出后只撤销修订票据；树上另选了内容也要丢弃迟到的骨骼命中。
    pub revisions: Option<(u64, u64)>,
    pub task: Task<Option<usize>>,
}

/// 只在已验证的单节点网格历史生效后发布；旧根保持可见直到新图元就绪。
#[derive(Clone)]
pub struct MeshGeometryTransition {
    pub source: PathBuf,
    pub before: Arc<AnimationDocument>,
    pub after: Arc<AnimationDocument>,
    pub node: usize,
    pub entity: Option<Entity>,
    pub tab: Option<u64>,
    pub root: Option<Entity>,
    pub generation: Option<u64>,
}

/// 文件通知只说明原画面需要重验，不等同于已经发现真实 Mesh 冲突。
/// 文档、工程、标签和历史游标始终对应完成后台编辑时的那次确认。
pub struct MeshGeometryRevalidation {
    pub before: Arc<AnimationDocument>,
    pub after: Arc<AnimationDocument>,
    pub project: super::host::AnimationProjectIdentity,
    pub target: MeshGeometryTarget,
    pub scene: Option<Handle<WorldAsset>>,
    pub source_was_clean: bool,
    pub node: usize,
    pub cursor: usize,
    pub prior_cursor: usize,
    pub result_cursor: usize,
}

/// 唯一后台几何任务只认领启动时的作者版本和实际来源。
pub struct MeshGeometryWork {
    pub source: PathBuf,
    pub before: Arc<AnimationDocument>,
    pub node: usize,
    pub target: MeshGeometryWorkTarget,
}

/// 来源冲突时允许修改作者历史，但不能凭它认领任何画面实体。
pub enum MeshGeometryWorkTarget {
    Surface {
        displayed_before: Arc<AnimationDocument>,
        target: MeshGeometryTarget,
        session: Arc<()>,
        project: super::host::AnimationProjectIdentity,
        cursor: usize,
    },
    ConflictedHistory {
        session: Arc<()>,
        project: super::host::AnimationProjectIdentity,
        tab: u64,
        cursor: usize,
        forward: bool,
        target: Arc<AnimationDocument>,
    },
}

/// 只有纯几何能沿用已显示的图元组。两类操作都绑定原工程与同一作者会话。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshCommitKind { Geometry, Surface }

#[derive(Clone, Copy)]
pub struct MeshGeometryTarget {
    pub tab: u64,
    pub entity: Entity,
    pub root: Entity,
    pub generation: u64,
}

/// 结构历史属于同一文档。权重延续问题帧身份，清理需在跨越原编号时复查场景。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureOrigin { General, Weights, ObjectImport, MaterialImport, BatchRename, ClipCopies, Cleanup(CleanupScope) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CleanupScope {
    id: u64,
    mesh: Option<usize>,
    material: Option<usize>,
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

/// 控制器表单随文件标签保存。后台结构换代或撤销后，旧节点选择不能覆盖新约束。
#[derive(Default)]
pub struct RigControls {
    pub open: bool,
    pub index: usize,
    pub draft: Option<RigDraft>,
    /// 新约束可能只填写了一端，尚不能构造成 RigConstraint，也要在切页后保留。
    pub new_constraint_edited: bool,
    /// 身体碰撞体由本模型全部弹簧共用。只保留当前行草稿，选骨时不复制整份配方。
    pub editing_colliders: bool,
    pub collider_index: usize,
    pub collider_draft: Option<BodyCollider>,
}

/// 两端可分别从视口和时间轴选取。只有填妥后才组成文档中的 RigConstraint。
#[derive(Clone, Copy)]
pub struct RigDraft {
    pub index: Option<usize>,
    pub node: Option<usize>,
    pub target: Option<usize>,
    pub enabled: bool,
    pub weight: f32,
    pub kind: RigKind,
}

pub struct Session {
    pub document: Arc<AnimationDocument>,
    /// 同路径关闭重开是新会话，迟到的作者历史不能认领新会话。
    pub identity: Arc<()>,
    // 文件回执分帧退休时只消费旧会话，不能认领同路径后来建立的身份。
    inserted: u64,
    /// 真实显示网格已被外部改写；草稿历史可继续，画面须另行取得完整来源证明。
    pub mesh_visual_conflict: bool,
    /// 文件或实例换代期间完成的确认编辑；重新比较真实来源前不得发布画面。
    pub mesh_visual_revalidation: Option<MeshGeometryRevalidation>,
    /// 仅单图元完成重验时保留原根；未证明完整根前不能自动用草稿整根覆盖它。
    pub mesh_local_recovery: bool,
    /// 时间轴是文件工作区的可收起面板，不影响同一源文件的草稿和其他编辑能力。
    pub timeline_open: bool,
    /// 跨标签悬停只恢复作者展开过的图元页。弱版本随会话失效，不能让旧节点号绑定到重载文件。
    pub material_target: Option<(AnimationDocumentVersion, super::data::MaterialSlot)>,
    /// 从树或文件选择器明确选过的片段随原会话保留。重新读取文件时不会继承旧选择。
    pub(crate) selected_clip: Option<usize>,
    pub metadata: Metadata,
    pub clip: usize,
    /// 当前节点的完整插帧集合。channel 只标识插值、属性与曲线所用的主通道。
    pub keying_tracks: KeyingTracks,
    pub channel: Option<usize>,
    pub key: Option<usize>,
    pub position: f32,
    pub elapsed: f64,
    pub page: usize,
    pub history: Vec<Edit>,
    // 从已保存版本到当前版本经过的清理，每项只存累计变号边界，不复制文档和资源清单。
    cleanup_steps: Vec<CleanupScope>,
    pub cursor: usize,
    pub saved_cursor: Option<usize>,
    /// 需要复核发布许可的文档操作每次只记一个版本号。普通编辑不改动这组标记，撤销和重做无需回扫整份历史。
    transfer_versions: Vec<u64>,
    transfer_depth: usize,
    saved_transfer: Option<u64>,
    /// 只有原 GLB 保存事务采用了回读文档，才为本文件记录请求和确切版本。
    disk_save: Option<(u64, AnimationDocumentVersion)>,
    pub source_changed: bool,
    /// 模型代变化先复验磁盘字节，只有确认不同才让脏会话持续显示冲突。
    pub external_change_confirmed: bool,
    pub window_start: f32,
    pub window_span: f32,
    /// 当前视口实际可显示的通道行数，供翻页与按钮状态共用。
    pub page_size: usize,
    pub selected_node: Option<usize>,
    /// 角色和场景共用同一份树投影，按片段保留折叠状态。
    tree: TreeState,
    pub selected: KeySelection,
    pub pose: Option<PoseDraft>,
    /// 仅属于当前文件和动作，锁脚起点先标记，确认结束帧后才生成一条通道历史。
    pub ik_enabled: bool,
    pub show_skeleton_tools: bool,
    pub show_pose_library: bool,
    pub show_motion_path: bool,
    /// 0 关闭洋葱皮，正数表示相邻姿势与播放头相隔多少帧。
    pub onion_frames: u32,
    pub show_joint_limit: bool,
    pub rig_controls: RigControls,
    pub foot_start: Option<FootAnchor>,
    /// 仅作为本片段的工具输入，提交烘焙前不改曲线或写入文档历史。
    pub foot_stride: Option<f32>,
    pub model_path: Option<String>,
    pub retarget_model: bool,
}

impl Session {
    /// 任务发布时文档内容由工作区接管，历史保留候选原 Arc。仅此回执可以迁移该笔操作的选区。
    pub fn adopted_mesh_edit(&self, candidate: &Arc<AnimationDocument>) -> bool {
        self.document.same_geometry_source(candidate)
            && self.cursor.checked_sub(1).and_then(|i| self.history.get(i)).is_some_and(|edit|
                matches!(edit, Edit::MeshGeometry { after, .. } | Edit::Structure { after, .. }
                    if Arc::ptr_eq(after, candidate)))
    }

    fn action_edit<'a>(&'a self, action: &'a PendingAction) -> Option<&'a Edit> {
        match action {
            PendingAction::Edit(edit) => Some(edit),
            PendingAction::Undo => self.history.get(self.cursor.checked_sub(1)?),
            PendingAction::Redo => self.history.get(self.cursor),
            _ => None,
        }
    }

    /// 单体目录按当前文档的明确实例和图元寻址。历史中的 Mesh0 可能仍由另一节点使用。
    pub fn projected_material_slot(&self, mesh: usize, primitive: usize) -> Option<super::data::MaterialSlot> {
        let (version, slot) = self.material_target.as_ref()?;
        (version.matches(self) && slot.primitive == primitive
            && self.document.disk_mesh_index(slot.node) == Some(mesh)
            && self.document.slot_material(*slot).is_some()).then_some(*slot)
    }

    pub fn material_action(&self, action: &PendingAction) -> bool {
        matches!(self.action_edit(action), Some(Edit::MaterialSlot(_)
            | Edit::Structure { origin: StructureOrigin::MaterialImport, .. }))
            || matches!(action, PendingAction::Save) && self.document.has_material_draft() && self.dirty()
    }

    /// 仅相邻的跨文件导入属于文件级动作历史。普通曲线、生成动作和文件内复制仍归时间轴。
    pub fn import_action(&self, action: &PendingAction) -> bool {
        matches!(self.action_edit(action), Some(Edit::AppendClips { cross_file:true, .. }))
    }

    /// 采用导入或批量修改时才推进。剪断重做分支后，即使游标相同，新编辑也有独立身份。
    pub fn record_transfer(&mut self, action: &PendingAction) {
        match action {
            PendingAction::Edit(_) => {
                self.transfer_versions.truncate(self.transfer_depth);
                self.transfer_versions.push(next_animation_revision());
                self.transfer_depth += 1;
            }
            PendingAction::Undo => self.transfer_depth -= 1,
            PendingAction::Redo => self.transfer_depth += 1,
            _ => unreachable!(),
        }
    }

    fn active_transfer(&self) -> Option<u64> {
        self.transfer_depth.checked_sub(1).map(|i| self.transfer_versions[i])
    }

    pub fn transfer_dirty(&self) -> bool {
        self.saved_transfer != self.active_transfer()
    }

    pub fn mark_transfers_saved(&mut self) {
        self.saved_transfer = self.active_transfer();
    }

    pub fn structure_action(&self, action: &PendingAction) -> bool {
        matches!(self.action_edit(action), Some(Edit::Structure { .. } | Edit::MeshGeometry { .. }))
            || matches!(action, PendingAction::Save) && self.document.has_structure_draft() && self.dirty()
    }

    pub fn mesh_geometry_node(&self, action: &PendingAction) -> Option<usize> {
        match self.action_edit(action)? { Edit::MeshGeometry { node, .. } => Some(*node), _ => None }
    }

    /// 冲突期间仅允许对已有网格历史做撤销或重做，不授权新的几何写入。
    pub fn conflicted_mesh_history(&self, action: &PendingAction) -> bool {
        self.mesh_visual_needs_proof() && matches!(action, PendingAction::Undo | PendingAction::Redo)
            && self.mesh_geometry_node(action).is_some()
    }

    pub fn mesh_visual_needs_proof(&self) -> bool {
        self.mesh_visual_conflict || self.mesh_visual_revalidation.is_some()
    }

    pub fn tree_len(&self) -> usize {
        self.metadata.channel_trees.get(self.clip).map_or(0, |tree| self.tree.len(self.clip, tree) + self.event_row_count())
    }

    fn event_row_count(&self) -> usize {
        usize::from(self.document.clips.get(self.clip).is_some_and(|clip| !clip.events.is_empty()))
    }

    /// 仅投影可见槽；分组计数预先构建，折叠和定位不扫描整份动画。
    pub fn visible_tree_rows(&self) -> Vec<ChannelTreeRow> {
        let Some(tree) = self.metadata.channel_trees.get(self.clip) else { return Vec::new(); };
        let offset = self.event_row_count();
        self.tree.rows(self.clip, tree, self.page.saturating_sub(offset),
            self.page_size.saturating_sub(offset.saturating_sub(self.page)))
    }

    pub fn visible_channels(&self) -> Vec<Option<usize>> {
        let event = (self.page == 0 && self.page_size > 0 && self.event_row_count() > 0).then_some(None);
        event.into_iter().chain(self.visible_tree_rows().into_iter().map(|row| match row {
            ChannelTreeRow::Channel(index) => Some(index),
            ChannelTreeRow::Group { .. } => None,
        })).collect()
    }

    pub fn toggle_group(&mut self, node: usize) {
        let Some(tree) = self.metadata.channel_trees.get(self.clip) else { return; };
        self.tree.toggle(self.clip, tree, node);
        self.page = self.page.min(self.tree_len().saturating_sub(1));
    }

    pub fn set_groups_expanded(&mut self, expanded: bool) {
        self.tree.set_all_expanded(self.clip, expanded);
    }

    /// 后台发布了新的通道索引后，不能沿用旧树的折叠偏移。
    pub fn reset_channel_tree(&mut self) -> TreeState {
        let previous = std::mem::take(&mut self.tree);
        self.page = self.page.min(self.tree_len().saturating_sub(1));
        previous
    }
    pub fn select_node(&mut self, node: usize) {
        self.select_channel_row(node, None);
        self.locate_node(node);
    }

    /// 优先定位工具对应的 TRS 通道。缺轨时数字框沿用本骨骼已选通道，手柄仍可摆姿势并首次建轨。
    pub fn select_tool_channel(&mut self, tool: PoseTool) {
        let Some(path) = PoseProperty::for_tool(tool).map(PoseProperty::path) else { return; };
        if let Some(indices) = self.selected_node.and_then(|node| self.metadata.channels_by_node.get(self.clip)?.get(&node))
            && let Some(channel) = indices.iter().copied().find(|&i| self.document.clips[self.clip].channels[i].path == path)
        {
            self.keying_tracks.focus(&mut self.channel, Some(channel));
            self.key = None;
        }
    }

    /// 通道区点名称只变更编辑目标。只有从视口或属性栏定位时才展开并滚动到该骨骼。
    pub fn select_channel_row(&mut self, node: usize, channel: Option<usize>) {
        if node >= self.document.nodes.len() {
            return;
        }
        self.selected_node = Some(node);
        self.channel = channel.or_else(|| self
            .metadata
            .channels_by_node
            .get(self.clip)
            .and_then(|map| map.get(&node))
            .and_then(|v| {
                v.iter()
                    .copied()
                    .find(|i| self.document.clips[self.clip].channels[*i].path == "rotation")
                    .or_else(|| v.first().copied())
            }));
        self.keying_tracks = KeyingTracks::new(self.channel);
        self.key = None;
        self.selected.0.clear();
    }

    pub fn locate_node(&mut self, node: usize) {
        if let Some(tree) = self.metadata.channel_trees.get(self.clip)
            && let Some(row) = self.tree.locate(self.clip, tree, node)
        {
            // 首屏容得下目标骨骼和首条通道时，也保留它所属的父对象。
            let row = row + self.event_row_count();
            self.page = if self.metadata.joints.contains(&node) && row + 1 < self.page_size { 0 } else { row };
        }
    }

    pub fn set_pose(&mut self, node: usize, mut transform: Transform, property: PoseProperty) -> bool {
        if self.document.bone_locked(node) { return false; }
        // 手柄、属性栏与 IK 都经此处，保证临时姿势与最终写入关节键的方向一致。
        if property == PoseProperty::Rotation || self.pose.as_ref().and_then(|p| p.get(node))
            .is_some_and(|p| p.contains(PoseProperty::Rotation)) {
            transform.rotation = self.document.constrain_rotation(node, transform.rotation);
        }
        self.pose.get_or_insert_default().set(node, transform, property)
    }
    pub fn select_clip(&mut self, clip: usize) {
        self.foot_start = None;
        self.foot_stride = None;
        self.ik_enabled = false;
        // 撤销唯一新片段后仍可保留文件会话和重做历史。
        let clip = clip.min(self.document.clips.len().saturating_sub(1));
        self.clip = clip;
        let first_track = self.document.clips.get(clip).and_then(|clip| clip.channels.first());
        self.channel = first_track.map(|_| 0);
        self.keying_tracks = KeyingTracks::new(self.channel);
        self.selected_node = first_track.map(|track| track.node)
            .or_else(|| self.metadata.channel_trees.get(clip)?.adjacent(None, true));
        self.key = None;
        self.position = 0.0;
        self.elapsed = 0.0;
        self.page = 0;
        self.selected = KeySelection::default();
        self.window_start = 0.0;
        self.window_span = self.metadata.durations.get(clip).copied().unwrap_or(1.0).max(1.0 / 30.0);
    }
    pub fn clip_from_source(&self, index: usize) -> Option<usize> {
        // 删除并保存会压缩磁盘数组。目录仍传磁盘序号，再由会话映射到稳定片段。
        let id = self.document.clip_id_from_disk_index(index)?;
        self.document.clip_position(id)
    }
    pub fn new(mut document: AnimationDocument) -> Self {
        let mut clips = std::mem::take(&mut document.clips);
        for clip in &mut clips { document.prepare_material_channels(&[], &mut clip.channels); }
        document.clips = clips;
        let metadata = Metadata::new(&document);
        let window_span = metadata
            .durations
            .first()
            .copied()
            .unwrap_or(1.0)
            .max(1.0 / 30.0);
        let selected_node = metadata.channel_trees.first().and_then(|tree| tree.adjacent(None, true));
        let channel = selected_node.and_then(|node| metadata.channels_by_node.first()?.get(&node)?.first().copied());
        Self {
            document: Arc::new(document),
            identity: Arc::new(()),
            inserted: 0,
            mesh_visual_conflict: false,
            mesh_visual_revalidation: None,
            mesh_local_recovery: false,
            timeline_open: false,
            material_target: None,
            selected_clip: None,
            metadata,
            clip: 0,
            keying_tracks: KeyingTracks::new(channel),
            channel,
            key: None,
            position: 0.0,
            elapsed: 0.0,
            page: 0,
            history: Vec::new(),
            cleanup_steps: Vec::new(),
            cursor: 0,
            saved_cursor: Some(0),
            transfer_versions: Vec::new(),
            transfer_depth: 0,
            saved_transfer: None,
            disk_save: None,
            source_changed: false,
            external_change_confirmed: false,
            window_start: 0.0,
            window_span,
            page_size: CHANNEL_SLOTS,
            selected_node,
            tree: TreeState::default(),
            selected: KeySelection::default(),
            pose: None,
            ik_enabled: false,
            show_skeleton_tools: false,
            show_pose_library: false,
            show_motion_path: false,
            onion_frames: 0,
            show_joint_limit: false,
            rig_controls: RigControls::default(),
            foot_start: None,
            foot_stride: None,
            model_path: None,
            retarget_model: false,
        }
    }
    pub fn dirty(&self) -> bool {
        self.pose.is_some() || self.saved_cursor != Some(self.cursor)
    }

    pub fn record_disk_save(&mut self, request: u64) {
        self.cleanup_steps.clear();
        self.disk_save = Some((request, AnimationDocumentVersion::capture(self)));
    }

    pub fn adopted_disk_save(&self) -> Option<(u64, &Arc<[u8]>)> {
        let (id, version) = self.disk_save.as_ref()?;
        (!self.dirty() && version.matches(self)).then(|| (*id, self.document.disk_bytes()))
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

pub enum PendingAction {
    Command(super::types::Command),
    Edit(Edit),
    Undo,
    Redo,
    Save,
    Reload,
}
#[derive(Debug)]
pub struct SelectionReceipt {
    pub path: PathBuf,
    pub digest: String,
    pub resources: usize,
    pub clips: usize,
    pub readback_error: Option<String>,
}

/// 预检与确认绑定同一对文档。规划结果只存行身份与决策，试播和提交共用工作槽。
pub struct ImportProposal {
    pub transfer: Arc<TransferWork>,
    pub source: Arc<AnimationDocument>,
    pub rows: Arc<[ContentSpan]>,
    pub plan: Arc<ClipImportPlan>,
}

pub enum SelectionOutput {
    Written(SelectionReceipt),
    ConfirmOverwrite { path: PathBuf, baseline: String },
}

/// 蒙皮编辑在模型与动作分源时仍提交到模型文件；后台结果必须认领同一个完整画布根。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelEditOwner {
    pub tab: u64,
    pub root: Entity,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelDocumentAction { Save, Undo, Redo }

/// 顶栏权重命令保留模型来源，即使当前时间轴正在编辑另一个动作文件。
pub struct PendingModelAction {
    pub source: PathBuf,
    pub expected: Arc<AnimationDocument>,
    pub owner: ModelEditOwner,
    pub action: ModelDocumentAction,
}

/// 资源报告在后台排好展示顺序。主帧只按页号读取当前资源及一处使用者。
pub struct DependencyReport {
    pub data: GlbDependencies,
    pub rows: Vec<usize>,
    pub selected: usize,
}

/// 检查、体检与清理共用同一个工作槽，清理只在用户确认时移交已预览的文档。
pub enum InspectionReport {
    Dependencies(DependencyReport),
    Cleanup(CleanupReview),
}

pub struct CleanupReview {
    pub preview: GlbCleanupPreview,
    pub impact: Arc<CleanupImpact>,
}

/// 场景扫描只借用文件名和首个变号边界，不能把大文档或清单留在主帧释放。
pub struct CleanupImpact {
    pub source: String,
    // 紧凑重排保持原顺序。从首个删除项起，原编号一定删除或前移。
    pub first_mesh: Option<usize>,
    pub first_material: Option<usize>,
}

/// 场景宿主按原摆放检查预算核对已打开的草稿与历史，只持有本次预览的弱引用。
#[derive(Resource, Default)]
pub struct CleanupReferences {
    pub review: std::sync::Weak<CleanupImpact>,
    pub result: Option<Result<(), String>>,
}

/// 组合保存和清理历史共用版本、回执及取消许可。未重排资源时只查同源场景草稿。
pub struct CleanupGate {
    pub source_only: bool,
    pub path: PathBuf,
    pub origin: Option<super::host::GlbSaveOrigin>,
    pub version: AnimationDocumentVersion,
    pub impact: Arc<CleanupImpact>,
    pub submitted: bool,
    pub rejection: Option<String>,
}

impl Session {
    // 跨过同一笔历史两次就回到上一编号空间。分支截断后也能保留与磁盘之间尚未抵消的变化。
    fn cleanup_push(&self, mut step: CleanupScope) -> Option<CleanupScope> {
        if let Some(last) = self.cleanup_steps.last() {
            if last.id == step.id { return None; }
            step.mesh = step.mesh.into_iter().chain(last.mesh).min();
            step.material = step.material.into_iter().chain(last.material).min();
        }
        Some(step)
    }

    pub fn record_cleanup(&mut self, step: CleanupScope) {
        if let Some(next) = self.cleanup_push(step) {
            self.cleanup_steps.push(next);
        } else {
            self.cleanup_steps.pop();
        }
    }

    pub fn cleanup_gate(&self, path: &Path, origin: Option<&super::host::GlbSaveOrigin>,
        history: Option<CleanupScope>) -> Option<CleanupGate> {
        let scope = match history {
            Some(step) => self.cleanup_push(step).or_else(|| self.cleanup_steps.iter().rev().nth(1).copied()),
            None => self.cleanup_steps.last().copied(),
        };
        // 撤销抵消了清理时无需检查。组合稿写回原件前仍须核对停放场景。
        if scope.is_none() && (history.is_some() || !self.transfer_dirty()) { return None; }
        Some(CleanupGate {
            source_only: scope.is_none(),
            path: path.to_owned(), origin: origin.cloned(), version: AnimationDocumentVersion::capture(self),
            impact: Arc::new(CleanupImpact {
                source: origin.map_or_else(String::new, |o| o.relative.clone()),
                first_mesh: scope.and_then(|step| step.mesh), first_material: scope.and_then(|step| step.material),
            }),
            submitted: false, rejection: None,
        })
    }
}

pub enum TaskResult {
    Dependencies(Result<InspectionReport, String>),
    /// 预检只产生待作者确认的名称列表，不能写入历史或推进草稿游标。
    RenamePreview { rows: Vec<ContentRename>, changed: bool, first_conflict: Option<usize> },
    Quality(Result<QualityReport, String>),
    MixPreview { snapshot: ClipSnapshot, duration: f32, events: Arc<[EventSlot]>, motion: Option<Arc<RootMotionClips>> },
    ModelEdit { owner: ModelEditOwner, expected: Arc<AnimationDocument>, origin: StructureOrigin,
        pose: Option<super::preview::WeightPoseTicket>, result: Box<TaskResult> },
    /// 另存副本保留当前文档的保存游标、历史和磁盘基线。
    Exported(Result<SelectionOutput, String>),
    ImportPlanned(Result<ImportProposal, String>),
    ImportPreview(Result<ClipImportPreview, String>),
    Copied(Result<Arc<super::types::Clipboard>, String>),
    Load(Result<Session, String>),
    /// `None` 表示已复验缓存的同一文件，继续沿用作者草稿和历史。
    RigLoad { ticket: u64, result: Result<Option<Session>, String> },
    Unchanged,
    DirtySourceChanged,
    Released,
    StructureRejected(String),
    /// 数据没有变化时不创建文档版本或撤销记录。
    StructureUnchanged,
    Edit {
        /// 材质事务复用现有轨道索引；只有曲线或片段编辑才返回新的元数据。
        document: Result<(AnimationDocument, Option<Metadata>), String>,
        action: PendingAction,
        key: Option<usize>,
        target: (usize, usize),
        selection: Option<KeySelection>,
        /// 后台检测结果随同编辑一起采用，取消或换代时不得提前报告成功。
        feedback: Option<String>,
    },
    Save {
        result: Result<AnimationDocument, String>,
        published: bool,
        origin: Option<super::host::GlbSaveOrigin>,
    },
}

/// 保存回执和分帧盘点都只认可同一份会话、文档及历史游标。
#[derive(Clone, Debug)]
pub struct AnimationDocumentVersion {
    identity: std::sync::Weak<()>,
    pub document: std::sync::Weak<AnimationDocument>,
    pub cursor: usize,
}

impl AnimationDocumentVersion {
    pub fn capture(session: &Session) -> Self {
        Self {
            identity: Arc::downgrade(&session.identity),
            document: Arc::downgrade(&session.document),
            cursor: session.cursor,
        }
    }

    pub fn matches(&self, session: &Session) -> bool {
        self.same_session(session)
            && std::ptr::eq(self.document.as_ptr(), Arc::as_ptr(&session.document))
            && self.cursor == session.cursor
    }

    pub fn same_session(&self, session: &Session) -> bool {
        std::ptr::eq(self.identity.as_ptr(), Arc::as_ptr(&session.identity))
    }
}

impl PartialEq for AnimationDocumentVersion {
    fn eq(&self, other: &Self) -> bool {
        self.identity.ptr_eq(&other.identity) && self.document.ptr_eq(&other.document) && self.cursor == other.cursor
    }
}
impl Eq for AnimationDocumentVersion {}

/// 与工程关闭回执分开认领，连续两次保存同一文件各有独立发布身份。
pub struct GlbPublication {
    pub sequence: u64,
    pub origin: super::host::GlbSaveOrigin,
}
pub struct RigBake {
    /// 根运动可在尚无片段的目标上试播，发布时改查临时片段和双文件身份。
    pub root_motion: bool,
    pub version: AnimationDocumentVersion,
    pub clip: usize,
    /// 检查与修复可由场景或侧栏的时间轴授权。根运动另允许绑定同一文档的动画标签。
    pub requires_asset_tab: bool,
    pub cancel_notice: &'static str,
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
}

/// 来源与目标各有作者会话。外部动作停放期间仍须校验其原始会话和文档版本。
pub struct RootMotionInput {
    pub contacts: Option<crate::retarget::contact::ContactRequest>,
    pub source: PathBuf,
    pub version: AnimationDocumentVersion,
    pub fps: u32,
    pub generation: Option<u64>,
    pub timeline_was_open: bool,
}

/// 整批转换全部通过后，才将作者点中的那一行交给公共时间轴，确认仍提交同一批曲线。
pub struct ClipImportPreview {
    pub row: usize,
    pub edit: Edit,
    pub snapshot: ClipSnapshot,
    pub duration: f32,
    pub events: Arc<[EventSlot]>,
}

pub struct ClipImportTrial {
    pub transfer: Arc<TransferWork>,
    pub row: usize,
    pub edit: Edit,
    pub timeline_was_open: bool,
}

/// 临时片段共用目标文档、播放区与发布身份。只有分层组合才有可编辑的层。
pub struct MixDraft {
    pub motion: Option<RootMotionInput>,
    pub import: Option<ClipImportTrial>,
    pub version: AnimationDocumentVersion,
    pub source: PathBuf,
    pub source_revision: u64,
    pub clip: usize,
    pub layers: Arc<Vec<MixLayer>>,
    pub index: usize,
    pub preview: Option<MixPreview>,
}

pub struct QualityPreview {
    pub index: usize,
    pub binding: u64,
    /// 仅供当前修复姿势试看。不能写入 Session.pose 或制造未保存标记。
    pub draft: PoseDraft,
    pub published: bool,
}

pub struct MixPreview {
    pub motion: Option<Arc<RootMotionClips>>,
    pub snapshot: ClipSnapshot,
    pub events: Arc<[EventSlot]>,
    pub duration: f32,
    pub previous_view: (f32, f32, f32, usize),
}

pub struct Work {
    pub path: PathBuf,
    /// 同路径热更新也会换代；旧校验/读取不得清掉请求启动后的新变更标记。
    pub generation: Option<u64>,
    pub task: Task<TaskResult>,
}

/// 预约保存时只有会话身份。原件开始写入后绑定唯一请求，另存所选不产生原件回执。
pub struct DocumentSaveWait {
    source: PathBuf,
    version: AnimationDocumentVersion,
    request: SaveRequest,
}

enum SaveRequest {
    Queued { previous: u64 },
    Writing { id: u64 },
}

impl DocumentSaveWait {
    pub fn adopted(&self, state: &AnimationEditorState) -> bool {
        let Some(session) = state.sessions.get(&self.source) else { return false; };
        let Some((receipt, _)) = session.adopted_disk_save() else { return false; };
        self.version.same_session(session) && !session.source_changed && match self.request {
            // 若保存已在两次轮询之间完成，必须取得预约之后的新回执。
            SaveRequest::Queued { previous } => receipt != previous && receipt == state.save_request_id,
            SaveRequest::Writing { id } => receipt == id,
        }
    }
}

/// 单份待释放所有权；不在采用帧析构旧曲线、旧历史或迟到读取的大文件二进制。
pub enum Retired {
    RenameRows(Vec<ContentRename>),
    Mix(MixDraft),
    Clipboard(Arc<super::types::Clipboard>),
    Session(Session),
    Document {
        document: Arc<AnimationDocument>,
        metadata: Option<Metadata>,
        history: Vec<Edit>,
        tree: Option<TreeState>,
    },
    Result(TaskResult),
    #[cfg(any(test, feature = "runtime_test_support"))]
    ReleaseProbe(Box<dyn FnOnce() + Send + Sync>),
}

impl Retired {
    /// 只由唯一计算任务调用；显式消费各类所有权，最后一个 Arc 也在后台归还。
    pub fn release(self) {
        match self {
            Self::RenameRows(rows) => drop(rows),
            Self::Mix(draft) => drop(draft),
            Self::Clipboard(value) => drop(value),
            Self::Session(session) => drop(session),
            Self::Document {
                document,
                metadata,
                history,
                tree,
            } => {
                drop(document);
                drop(metadata);
                drop(history);
                drop(tree);
            }
            Self::Result(result) => drop(result),
            #[cfg(any(test, feature = "runtime_test_support"))]
            Self::ReleaseProbe(probe) => probe(),
        }
    }
}

/// 已发布的人形动作帧。播放请求或动作来源换代后，旧书签不能恢复到新容器。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeightFrame {
    source_revision: u64,
    binding_request: u64,
    clip: usize,
    pub time: f32,
}

/// 有序键支持分帧检查，所有可写借用经过同一入口。
#[derive(Default)]
pub struct AnimationSessions {
    entries: BTreeMap<PathBuf, Session>,
    // &mut 借用独占整张表。换键前结算上一键，读索引时叠加最后一键的即时状态。
    borrowed: Option<PathBuf>,
    drafts: BTreeMap<PathBuf, IndexedDraft>,
    #[cfg(windows)]
    source_aliases: BTreeMap<String, std::collections::BTreeSet<PathBuf>>,
    revision: u64,
    inserted: u64,
    cache_after: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationDraftRevision {
    settled: u64,
    pending: Option<(PathBuf, Option<IndexedDraft>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IndexedDraft {
    version: AnimationDocumentVersion,
    pose: bool,
}

impl IndexedDraft {
    fn capture(session: &Session) -> Self {
        Self { version: AnimationDocumentVersion::capture(session), pose: session.pose.is_some() }
    }
}

/// 会话表被替换时也不能让新的来源继承旧文件回执或关闭盘点的代次。
fn next_animation_revision() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static VERSION: AtomicU64 = AtomicU64::new(1);
    VERSION.fetch_add(1, Ordering::Relaxed)
}

impl std::ops::Deref for AnimationSessions {
    type Target = BTreeMap<PathBuf, Session>;

    fn deref(&self) -> &Self::Target { &self.entries }
}

impl AnimationSessions {
    fn changed_draft(&self, path: &Path) -> Option<Option<&Session>> {
        let current = self.entries.get(path).filter(|session| session.dirty());
        match (self.drafts.get(path), current) {
            (None, None) => None,
            (Some(draft), Some(session)) if draft.version.matches(session) && draft.pose == session.pose.is_some() => None,
            _ => Some(current),
        }
    }

    fn reclassify(&mut self, path: &Path) {
        match self.changed_draft(path) {
            Some(Some(session)) => {
                let draft = IndexedDraft::capture(session);
                self.drafts.insert(path.to_owned(), draft);
            }
            Some(None) => { self.drafts.remove(path); }
            None => return,
        }
        self.revision = next_animation_revision();
    }

    fn settle(&mut self) {
        if let Some(path) = self.borrowed.take() { self.reclassify(&path); }
    }

    pub fn get_mut(&mut self, path: &Path) -> Option<&mut Session> {
        if self.borrowed.as_deref() != Some(path) {
            self.settle();
            self.borrowed = Some(path.to_owned());
        }
        self.entries.get_mut(path)
    }

    pub fn insert(&mut self, path: PathBuf, mut session: Session) -> Option<Session> {
        self.settle();
        self.inserted = next_animation_revision();
        session.inserted = self.inserted;
        let previous = self.entries.insert(path.clone(), session);
        #[cfg(windows)]
        if previous.is_none() {
            self.source_aliases.entry(feathrise_scene_content::authoring_io::asset_path_collision_key(&path))
                .or_default().insert(path.clone());
        }
        self.reclassify(&path);
        previous
    }

    pub fn remove(&mut self, path: &Path) -> Option<Session> {
        self.settle();
        let previous = self.entries.remove(path);
        #[cfg(windows)]
        if previous.is_some() {
            let key = feathrise_scene_content::authoring_io::asset_path_collision_key(path);
            if let Some(paths) = self.source_aliases.get_mut(&key) {
                paths.remove(path);
                if paths.is_empty() { self.source_aliases.remove(&key); }
            }
        }
        self.reclassify(path);
        previous
    }

    pub fn insertion_generation(&self) -> u64 { self.inserted }

    pub fn file_source_reopened(&self, path: &Path, generation: u64) -> bool {
        self.entries.get(path).is_some_and(|session| session.inserted > generation)
    }

    pub fn retire_file_source(&mut self, path: &Path, generation: u64) -> Option<Session> {
        if self.entries.get(path).is_some_and(|session| !session.dirty() && session.inserted <= generation) {
            self.remove(path)
        } else {
            None
        }
    }

    fn pending_draft(&self) -> Option<(&Path, Option<&Session>)> {
        let path = self.borrowed.as_deref()?;
        self.changed_draft(path).map(|session| (path, session))
    }

    /// 编辑同一脏来源也会撤销关闭盘点的信用。播放、选择与滚动不更改文档版本。
    pub fn draft_revision(&self) -> AnimationDraftRevision {
        AnimationDraftRevision {
            settled: self.revision,
            pending: self.pending_draft().map(|(path, session)| (path.to_owned(), session.map(IndexedDraft::capture))),
        }
    }

    pub fn draft_count(&self) -> usize {
        let indexed = self.drafts.len();
        match self.pending_draft() {
            Some((_, None)) => indexed - 1,
            Some((path, Some(_))) if !self.drafts.contains_key(path) => indexed + 1,
            _ => indexed,
        }
    }

    pub fn next_draft(&self, after: Option<&Path>) -> Option<(&Path, bool)> {
        use std::ops::Bound::{Excluded, Unbounded};
        let pending = self.pending_draft();
        let indexed = self.drafts.range::<Path, _>((after.map_or(Unbounded, Excluded), Unbounded))
            .find(|(path, _)| pending.is_none_or(|(edited, _)| path.as_path() != edited))
            .map(|(path, draft)| (path.as_path(), draft.pose));
        let pending = pending.and_then(|(path, session)|
            (after.is_none_or(|after| after < path)).then_some((path, session?.pose.is_some())));
        match (indexed, pending) {
            (Some(indexed), Some(pending)) => Some(if indexed.0 < pending.0 { indexed } else { pending }),
            (indexed, pending) => indexed.or(pending),
        }
    }

    /// 干净与脏文档共用来源索引。Windows 文件窗口的大小写、普通及长路径都查到同一组会话。
    pub fn source_sessions(&self, path: &Path) -> impl Iterator<Item = (&Path, &Session)> {
        #[cfg(windows)]
        {
            let key = feathrise_scene_content::authoring_io::asset_path_collision_key(path);
            self.source_aliases.get(&key).into_iter().flatten()
                .filter_map(|path| self.get(path).map(|session| (path.as_path(), session)))
        }
        #[cfg(not(windows))]
        self.get_key_value(path).map(|(path, session)| (path.as_path(), session)).into_iter()
    }

    pub fn source_drafts(&self, path: &Path) -> impl Iterator<Item = (&Path, &Session)> {
        self.source_sessions(path).filter(|(_, session)| session.dirty())
    }
}


/// 关闭或文件预检从下一个路径继续。已扫描前段新增草稿时重新核对整次意图。
#[derive(Default)]
pub struct AnimationDraftScan {
    revision: Option<AnimationDraftRevision>,
    after: Option<PathBuf>,
}

impl AnimationDraftScan {
    /// Some(true) 为命中，Some(false) 为当前草稿集合完整无命中，None 继续下一帧。
    pub fn matches(&mut self, sessions: &AnimationSessions, mut matches: impl FnMut(&Path) -> bool) -> Option<bool> {
        let revision = sessions.draft_revision();
        if self.revision.as_ref() != Some(&revision) {
            self.revision = Some(revision);
            self.after = None;
        }
        for _ in 0..16 {
            let Some((path, _)) = sessions.next_draft(self.after.as_deref()) else { return Some(false); };
            if matches(path) { return Some(true); }
            self.after = Some(path.to_owned());
        }
        None
    }
}


#[derive(Resource)]
pub struct AnimationEditorState {
    /// 原保存结果按源路径冻结，工程收尾不能借当前可见状态栏推断隐藏源的成功。
    pub project_save_receipt: Option<(PathBuf, Result<(), String>)>,
    /// 同一路径可以连续保存，外部交接只认领自己发起且已采用的版本。
    pub save_request_id: u64,
    /// 单槽保存只冻结轻量来源；成功后才发布已核验的精确前后文档身份。
    pub pending_saved_document: Option<AnimationDocumentVersion>,
    pub cleanup_gate: Option<CleanupGate>,
    pub saved_document_transition: Option<(std::sync::Weak<AnimationDocument>, std::sync::Weak<AnimationDocument>)>,
    /// 单个后台写入槽发布的磁盘变更，由宿主恰好消费一次。
    pub glb_publication: Option<GlbPublication>,
    pub glb_publication_sequence: u64,
    /// 几何草稿沿用动画后台事务，交给编辑器底栏显示一次真实结果。
    pub structure_feedback: Option<String>,
    /// 等待表面投影认领的几何历史；前后身份不能由同路径文件替代。
    pub mesh_geometry_transition: Option<MeshGeometryTransition>,
    /// 与 work 单槽同生共死，确认、撤销和重做分别冻结自己的实例身份。
    pub mesh_geometry_work: Option<MeshGeometryWork>,
    /// 仅限当前内容修订的另存覆盖确认，含作者实际看到的目标磁盘摘要。
    pub export_overwrite: Option<(std::sync::Weak<AnimationDocument>, PathBuf, String)>,
    /// 本轮组合的唯一授权，切工程、文件或目标热更立即撤销；后台发布仅持弱引用。
    pub composition_ticket: Option<Arc<()>>,
    /// 单槽任务完成后交给选区面板复核版本；未通过复核的回执不能显示。
    pub ready_dependencies: Option<Result<InspectionReport, String>>,
    /// 结构复制比动画粘贴额外核对目标标签与实时来源，直到原任务槽归还。
    pub transfer_work: Option<Arc<TransferWork>>,
    /// 仅列出预览、目标、实时拖源及发布路径中的冲突，不在每帧重扫所有独立会话。
    pub transfer_blocked: Vec<PathBuf>,
    /// 本文件命令另有明确选区。回执按本轮任务身份认领，不能根据状态栏文字推断成功。
    pub local_edit: Option<(StructureOrigin, u64)>,
    pub local_receipt: Option<(std::sync::Weak<TransferWork>, LocalDocumentOutcome)>,
    /// 保存任务仅持弱许可。工程或草稿换代后，下一次原子替换尝试必须停止。
    pub transfer_save: Option<(super::host::AnimationProjectIdentity, Arc<()>)>,
    pub rig_bake: Option<RigBake>,
    pub mix: Option<MixDraft>,
    /// 报告与单键校正预览不属于草稿。只有明确确认的修复副本进入文档历史。
    pub quality: Option<QualityReport>,
    pub quality_preview: Option<QualityPreview>,
    /// 所选另存的写入目标可以与其作者源不同，两个入口都核对真正的目标。
    pub composition_output: Option<PathBuf>,
    pub selection_written: bool,
    pub selection_receipt: Option<SelectionReceipt>,
    pub export_selection: Option<u64>,
    pub export_guard: Option<Arc<TransferWork>>,
    /// 等宿主确认目标没有与场景源或整理中的文件重叠，再启动后台发布。
    pub export_pending: Option<(Arc<[ContentSpan]>, PathBuf, Option<(PathBuf, String)>)>,
    pub ready_import: Option<ImportProposal>,
    pub active: Option<PathBuf>,
    pub sessions: AnimationSessions,
    pub work: Option<Work>,
    /// 移动回执先于动画读取回执时，仍占用原任务槽，读取结果完成后才后台退休。
    pub moved_during_read: bool,
    pub retired: Option<Retired>,
    pub pending: Option<PendingAction>,
    pub pending_model: Option<PendingModelAction>,
    /// 宿主按共同文件键发布写入限制；读模型和动作不受影响。
    pub write_reserved_sources: Vec<PathBuf>,
    pub write_source_key: fn(&Path) -> PathBuf,
    pub visible: bool,
    pub playing: bool,
    pub playback: PlaybackMode,
    pub fps: u32,
    pub speed: f32,
    pub revision: u64,
    pub source_revision: u64,
    pub status: String,
    pub failed: Option<PathBuf>,
    pub mouse_owned: bool,
    pub wheel_owned: bool,
    pub drag: Option<(Entity, PathBuf, u64)>,
    pub model_generation: Option<(PathBuf, u64)>,
    /// 公共时间轴在按住期间持有输入；关闭、文件整理和姿势手柄共用这个发布状态。
    pub timeline_held: bool,
    pub clipboard: Option<Arc<super::types::Clipboard>>,
    /// 本帧由时间轴接收的快捷键及动作源代，供宿主沿顶栏文档命令分派。
    pub timeline_document_command: Option<(u64, feathrise_editor_core::EditorShortcutAction)>,
    pub auto_key: bool,
    /// 权重通道上当前编辑的形态键下标。
    pub morph_component: usize,
    pub pose_tool: PoseTool,
    pub pose_mouse_owned: bool,
    pub pose_revision: u64,
    pub model_status: String,
    pub model_binding_revision: u64,
    pub rig_preview: Option<super::request::RigPreviewRequest>,
    /// 内嵌动作复用真实模型播放，写入由独立的显式动画编辑态授权。
    pub embedded_motion: bool,
    pub weight_rest: Option<WeightFrame>,
    /// 普通 GLB 的显式目录动作等待原打开流程发布文件会话，连续点击仅保留末次意图。
    pub directory_pick: Option<super::request::DirectoryPick>,
    pub edit_mode: super::edit_mode::AnimationEditMode,
}

impl Default for AnimationEditorState {
    fn default() -> Self {
        Self {
            project_save_receipt: None,
            save_request_id: 0,
            pending_saved_document: None,
            cleanup_gate: None,
            saved_document_transition: None,
            glb_publication: None,
            glb_publication_sequence: 0,
            structure_feedback: None,
            mesh_geometry_transition: None,
            mesh_geometry_work: None,
            export_overwrite: None,
            composition_ticket: None,
            ready_dependencies: None,
            transfer_work: None,
            transfer_blocked: Vec::new(),
            local_edit: None,
            local_receipt: None,
            transfer_save: None,
            rig_bake: None,
            mix: None,
            quality: None,
            quality_preview: None,
            composition_output: None,
            selection_written: false,
            selection_receipt: None,
            export_selection: None,
            export_guard: None,
            export_pending: None,
            ready_import: None,
            active: None,
            sessions: AnimationSessions::default(),
            work: None,
            moved_during_read: false,
            retired: None,
            pending: None,
            pending_model: None,
            write_reserved_sources: Vec::new(),
            write_source_key: Path::to_path_buf,
            visible: false,
            playing: false,
            playback: PlaybackMode::Loop,
            fps: 30,
            speed: 1.0,
            revision: 1,
            source_revision: 1,
            status: String::new(),
            failed: None,
            mouse_owned: false,
            wheel_owned: false,
            drag: None,
            model_generation: None,
            timeline_held: false,
            clipboard: None,
            timeline_document_command: None,
            auto_key: true,
            morph_component: 0,
            pose_tool: PoseTool::Move,
            pose_mouse_owned: false,
            pose_revision: 0,
            model_status: String::new(),
            model_binding_revision: 0,
            rig_preview: None,
            embedded_motion: false,
            weight_rest: None,
            directory_pick: None,
            edit_mode: Default::default(),
        }
    }
}

impl AnimationEditorState {
    pub fn begin_document_save(&mut self, version: AnimationDocumentVersion) {
        self.save_request_id = next_animation_revision();
        self.project_save_receipt = None;
        self.pending_saved_document = Some(version);
        self.saved_document_transition = None;
    }

    pub fn source_write_reserved(&self, path: &Path) -> bool {
        !self.write_reserved_sources.is_empty() && self.write_reserved_sources.contains(&(self.write_source_key)(path))
    }

    /// 切换标签和关闭旧预览可能同帧发生。只保护发起修复的文件会话，不能借当前标签推断归属。
    pub fn previewing_quality(&self, source: &Path) -> bool {
        self.quality_preview.is_some() && self.quality.as_ref().is_some_and(|report|
            self.sessions.get(source).is_some_and(|s| report.version.same_session(s)))
    }

    /// 预览仍需动画编辑权限才能显示和取消。写入、历史与保存另在接单和启动时共用此检查。
    pub fn source_write_blocker(&self, source: &Path) -> Option<&'static str> {
        if self.source_write_reserved(source) { Some("此 GLB 正在 Blender 中编辑") }
        else if self.previewing_quality(source) { Some("请先确认或取消缩放修复预览") }
        else { None }
    }

    pub fn cleanup_write_blocker(&self, source: &Path) -> Option<&'static str> {
        self.source_write_blocker(source).or_else(|| {
            // 只查文件已有的别名索引，不能让另一份脏会话继续保存重排前的数字引用。
            self.sessions.source_drafts(source).any(|(path, _)| path != source)
                .then_some("请先完成当前源 GLB 的保存或文件操作")
        })
    }

    /// 编辑交接和工程文件服务沿用同一在途盘点，其他源不受当前文件影响。
    pub fn has_source_work(&self, matches: impl Fn(&Path) -> bool) -> bool {
        self.work.as_ref().is_some_and(|work| matches(&work.path))
            || self.cleanup_gate.as_ref().is_some_and(|gate| matches(&gate.path))
            || self.ready_import.as_ref().is_some_and(|p| matches(&p.transfer.target.path)
                || p.transfer.live_source.as_ref().is_some_and(|f| matches(&f.path)))
            || self.transfer_work.as_ref().is_some_and(|t|
                matches(&t.target.path) || t.live_source.as_ref().is_some_and(|s| matches(&s.path)))
            || self.composition_output.as_deref().is_some_and(&matches)
            || self.pending_model.as_ref().is_some_and(|pending| matches(&pending.source))
            || self.mesh_geometry_work.as_ref().is_some_and(|work| matches(&work.source))
            || self.mesh_geometry_transition.as_ref().is_some_and(|work| matches(&work.source))
            || self.drag.as_ref().is_some_and(|(_, source, _)| matches(source))
            || (self.pending.is_some() || self.timeline_held || self.pose_mouse_owned)
                && self.source().is_some_and(matches)
    }

    /// 只有 begin_document_save 冻结了原件版本。另存所选共用任务槽，写的是独立输出文件。
    pub fn saving_source(&self) -> Option<&Path> {
        self.pending_saved_document.as_ref()?;
        self.work.as_ref().map(|work| work.path.as_path())
            .or_else(|| self.cleanup_gate.as_ref().map(|gate| gate.path.as_path()))
    }

    pub fn requested_save_source(&self) -> Option<&Path> {
        self.saving_source()
            .or_else(|| self.pending_model.as_ref().filter(|r| r.action == ModelDocumentAction::Save)
                .map(|request| request.source.as_path()))
            .or_else(|| matches!(self.pending, Some(PendingAction::Save)).then(|| self.source()).flatten())
    }

    /// 从网格预约、文档队列到正式写入只能跟随同一会话，重开同名文件不能接管旧请求。
    pub fn track_document_save(&self, wait: &mut Option<DocumentSaveWait>, source: &Path) -> bool {
        let Some(session) = self.sessions.get(source) else { return false; };
        let wait = wait.get_or_insert_with(|| DocumentSaveWait {
            source: source.to_owned(), version: AnimationDocumentVersion::capture(session),
            request: SaveRequest::Queued { previous: self.save_request_id },
        });
        if wait.source != source || !wait.version.same_session(session) { return false; }
        let writing = self.saving_source() == Some(source);
        if let SaveRequest::Writing { id } = wait.request {
            return writing && id == self.save_request_id;
        }
        if writing { wait.request = SaveRequest::Writing { id: self.save_request_id }; }
        true
    }

    pub fn saved_play_pending(&self) -> bool {
        self.requested_save_source().is_some()
    }

    /// 动画源会话可在切换资产后继续留存；只读全部会话与原任务槽。
    pub fn exit_blocker(&self) -> Option<&'static str> {
        if self.busy() || self.drag.is_some() || self.timeline_held || self.pose_mouse_owned {
            return Some("动画保存、编辑或手势尚未完成");
        }
        self.sessions.next_draft(None).is_some()
            .then_some("存在未保存的动画草稿或姿态，请先使用原动画保存或取消操作收口")
    }

    /// 角色视口和动画源分开持有身份，请求复验完成前禁止采用同路径旧文档。
    pub fn author_path(&self) -> Option<&Path> {
        if let Some(request) = &self.rig_preview {
            return request.ready.then_some(request.source.as_path());
        }
        self.active.as_deref()
    }

    pub fn current(&self) -> Option<&Session> {
        self.sessions.get(self.author_path()?)
    }
    pub fn current_mut(&mut self) -> Option<&mut Session> {
        let path = match &self.rig_preview {
            Some(request) if request.ready => &request.source,
            Some(_) => return None,
            None => self.active.as_ref()?,
        };
        self.sessions.get_mut(path)
    }
    pub fn active_document(&self) -> Option<&AnimationDocument> {
        self.current().map(|s| s.document.as_ref())
    }
    pub fn document_snapshot(&self) -> Option<Arc<AnimationDocument>> {
        self.current().map(|s| s.document.clone())
    }
    pub fn active_clip(&self) -> usize {
        self.current().map_or(0, |s| s.clip)
    }
    pub fn position(&self) -> f32 {
        self.current().map_or(0.0, |s| s.position)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn source_revision(&self) -> u64 {
        self.source_revision
    }
    pub fn source(&self) -> Option<&Path> {
        self.rig_preview.as_ref().map(|request| request.source.as_path()).or(self.active.as_deref())
    }
    pub fn visible(&self) -> bool {
        self.visible
            && (self.mix_preview().is_some() || self.current().is_some_and(|session| !session.document.clips.is_empty()))
    }
    pub fn retargeting(&self) -> bool {
        self.in_place_rig_preview()
            || self.current().is_some_and(|session| session.retarget_model && session.model_path.is_some())
    }
    pub fn in_place_rig_preview(&self) -> bool {
        self.rig_preview.is_some()
    }

    pub fn preview_model_path(&self) -> Option<&str> {
        if let Some(request) = &self.rig_preview {
            return Some(request.request.model_path.as_str());
        }
        self.current()?.model_path.as_deref()
    }

    /// 实际文件回执只失效已确认删除的源，以及事务启动前存在的会话。
    pub fn file_sources_removed(&mut self, generation: u64, removed: impl Fn(&Path) -> bool) {
        if self.work.as_ref().is_some_and(|work| removed(&work.path)) {
            self.moved_during_read = true;
        }
        let removed_session = |path: &Path| removed(path) && !self.sessions.file_source_reopened(path, generation);
        let stop_rig = self.rig_preview.as_ref().is_some_and(|request| removed_session(&request.source));
        let active = self.active.clone().filter(|path| removed_session(path));
        let input = self.mix.as_ref().and_then(|d| d.motion.as_ref());
        let removed_motion = input.filter(|m| removed_session(&m.source)).map(|m| m.source.clone());
        let removed_weapon = match input.and_then(|m| m.contacts.as_ref()) {
            Some(crate::retarget::contact::ContactRequest::Sword { path, .. }) if removed_session(path) => Some(path.clone()),
            _ => None,
        };
        for path in [removed_motion, removed_weapon].into_iter().flatten() {
            if let Some(session) = self.sessions.get_mut(&path) {
                session.source_changed = true;
                session.external_change_confirmed = false;
            }
        }
        if stop_rig { self.stop_rig_preview(); }
        if let Some(active) = active {
            if let Some(session) = self.sessions.get_mut(&active) {
                session.source_changed = true;
                session.external_change_confirmed = true;
            }
            self.failed = Some(active);
            self.playing = false;
            self.status = "源 GLB 文件已移动或删除，请重新打开模型".into();
            self.changed();
        }
    }

    /// 缓存目标只回收确实关闭的干净来源。仍打开的历史与已确认草稿可以超过目标。
    pub fn take_closed_cached_session(&mut self, media: &super::media::AssetPreviewWorkspace,
        asset_root: &Path) -> Option<Session> {
        use std::ops::Bound::{Excluded, Unbounded};
        const CACHE_TARGET: usize = 32;
        if self.sessions.len() <= CACHE_TARGET { return None; }
        let after = self.sessions.cache_after.as_deref().map_or(Unbounded, Excluded);
        let mut batch = self.sessions.range::<Path, _>((after, Unbounded)).take(8);
        let mut next = None;
        let mut retire = false;
        for (path, session) in &mut batch {
            next = Some(path);
            if session.dirty() { continue; }
            let open = path.strip_prefix(asset_root).ok().is_some_and(|relative|
                media.tabs().any(|tab| Path::new(&tab.path) == relative));
            if !open && self.source() != Some(path.as_path())
                && self.active.as_ref() != Some(path)
                && self.directory_pick.as_ref().is_none_or(|request| request.source != *path)
                && self.mix.as_ref().and_then(|d| d.motion.as_ref()).is_none_or(|input| {
                    input.source != *path && !matches!(&input.contacts,
                        Some(crate::retarget::contact::ContactRequest::Sword { path: weapon, .. }) if weapon == path)
                })
            {
                retire = true;
                break;
            }
        }
        // 只记路径，不持有草稿正文。路径移除或重开后由下一次实时视图重新判断。
        let next = next.cloned();
        self.sessions.cache_after.clone_from(&next);
        if retire {
            self.sessions.remove(next.as_deref()?)
        } else {
            None
        }
    }

    pub fn reset_rig_playback(&mut self) {
        self.playing = false;
        self.weight_rest = None;
        self.drag = None;
        self.timeline_held = false;
        self.pending = None;
        self.status.clear();
        self.model_status.clear();
        self.source_revision = self.source_revision.wrapping_add(1).max(1);
        self.model_binding_revision = self.model_binding_revision.wrapping_add(1);
        self.changed();
    }
    pub fn stop_rig_preview(&mut self) {
        if self.rig_preview.take().is_some() {
            self.reset_rig_playback();
        }
    }

    pub fn weight_motion_active(&self) -> bool {
        !self.weight_rest_active()
            && (self.in_place_rig_preview() || (self.visible && (self.embedded_motion || self.playing)))
    }

    pub fn weight_frame(&self, time: f32) -> Option<WeightFrame> {
        if !time.is_finite() || time < 0.0 || !self.visible
            || !(self.in_place_rig_preview() || self.embedded_motion)
        {
            return None;
        }
        let session = self.current()?;
        Some(WeightFrame {
            source_revision: self.source_revision,
            binding_request: self.model_binding_revision,
            // 片段增删会压紧列表，书签随动作的稳定身份失效或保留。
            clip: session.document.clips.get(session.clip)?.source_index,
            time,
        })
    }

    pub fn matches_weight_frame(&self, frame: WeightFrame) -> bool {
        !self.playing && self.weight_frame(self.position()) == Some(frame)
    }

    /// 仅用于已确认的权重事务交接：来源和片段不变时，允许静置意图跟随新绑定请求。
    /// 调用方仍须核验事务、磁盘来源和新容器；这个方法不证明新姿态已经显示。
    pub fn rebind_weight_frame(&self, frame: WeightFrame) -> Option<WeightFrame> {
        let session = self.current()?;
        if self.playing || self.source_revision != frame.source_revision
            || session.source_changed || session.document.clips.get(session.clip)?.source_index != frame.clip
            || session.pose.is_some() && session.position != frame.time
        { return None; }
        Some(WeightFrame { binding_request: self.model_binding_revision, ..frame })
    }

    pub fn weight_rest_active(&self) -> bool {
        self.weight_rest.is_some_and(|frame| self.matches_weight_frame(frame))
    }

    pub fn show_weight_rest(&mut self, frame: WeightFrame) -> bool {
        if !self.matches_weight_frame(frame) {
            return false;
        }
        self.weight_rest = Some(frame);
        true
    }

    pub fn resume_weight_frame(&mut self, frame: WeightFrame) -> bool {
        if self.weight_rest != Some(frame) {
            return false;
        }
        self.weight_rest = None;
        self.matches_weight_frame(frame)
    }

    pub fn weight_rest_pose(&mut self, published: Option<f32>) {
        self.stop_rig_preview();
        self.pause_weight_comparison(published.filter(|_| self.embedded_motion));
        if self.embedded_motion {
            // 同文件仍由动画编辑器持有，返回时继续查看刚才实际显示的动作帧。
            self.weight_rest = self.weight_frame(self.position());
        }
    }

    pub fn pause_weight_comparison(&mut self, published: Option<f32>) {
        if let Some(time) = published.filter(|time| time.is_finite() && *time >= 0.0)
            && let Some(session) = self.current_mut().filter(|session| session.pose.is_none())
        {
            // 冻结已显示的精确时间；普通 seek 的可视区上限只约束交互定位。
            session.position = time;
            session.elapsed = f64::from(time);
        }
        if self.playing || published.is_some() {
            self.playing = false;
            self.changed(); // 失效尚未发布的候选姿态，保留此刻已显示的帧。
        }
    }
    /// 同帧切换标签时，修复预览可能仍持有武器。接单、发布和确认都必须核对同一份原件。
    pub fn check_contact_input(&self, request: &crate::retarget::contact::ContactRequest) -> Result<(), &'static str> {
        if let crate::retarget::contact::ContactRequest::Sword { path, document, version, .. } = request {
            if let Some(reason) = self.source_write_blocker(path) { return Err(reason); }
            if !self.sessions.get(path).is_some_and(|weapon| !weapon.source_changed && weapon.pose.is_none()
                && version.matches(weapon) && Arc::ptr_eq(&weapon.document, document)) {
                return Err("武器已变化，请重新指定");
            }
        }
        Ok(())
    }

    pub fn trial_draft(&self) -> Option<&MixDraft> {
        let draft = self.mix.as_ref()?;
        let session = self.current()?;
        if draft.source_revision != self.source_revision || draft.clip != session.clip
            || !draft.version.matches(session) || session.source_changed || self.retargeting()
        {
            return None;
        }
        if let Some(input) = &draft.import {
            return (session.timeline_open && self.can_create_clip() && session.model_path.is_none()
                && !session.mesh_visual_needs_proof() && input.transfer.target.version.matches(session)
                && !input.transfer.cancel.load(std::sync::atomic::Ordering::Acquire)).then_some(draft);
        }
        let Some(input) = &draft.motion else { return self.editing_animation().then_some(draft); };
        let source = self.sessions.get(&input.source)?;
        if let Some(request) = &input.contacts { self.check_contact_input(request).ok()?; }
        // 试播、确认和后台回执复核同一对源与目标，允许空目标试播首个动作。
        (session.timeline_open && self.can_create_clip() && self.fps == input.fps
            && session.model_path.is_none() && !session.mesh_visual_needs_proof()
            && input.generation == self.model_generation.as_ref().map(|(_, generation)| *generation)
            && input.version.matches(source) && !source.source_changed && source.pose.is_none()
            && self.source_write_blocker(&input.source).is_none()).then_some(draft)
    }

    pub fn mix_draft(&self) -> Option<&MixDraft> {
        self.trial_draft().filter(|draft| draft.motion.is_none() && draft.import.is_none())
    }

    pub fn mix_preview(&self) -> Option<&ClipSnapshot> {
        Some(&self.trial_draft()?.preview.as_ref()?.snapshot)
    }

    pub fn playback_duration(&self) -> f32 {
        self.trial_draft().and_then(|draft| draft.preview.as_ref().map(|p| p.duration))
            .or_else(|| self.current().and_then(|s| s.metadata.durations.get(s.clip).copied())).unwrap_or_default()
    }

    pub fn editable(&self) -> bool {
        self.editing_animation() && self.mix_preview().is_none() && self.quality_preview.is_none()
    }
    pub fn owns_mouse(&self) -> bool {
        self.mouse_owned || self.drag.is_some() || self.timeline_held || self.pose_mouse_owned
    }
    pub fn owns_wheel(&self) -> bool {
        self.visible && (self.wheel_owned || self.owns_mouse())
    }
    pub fn has_unsaved_draft(&self, root: &Path, path: &str) -> bool {
        self.sessions
            .get(&root.join(path))
            .is_some_and(Session::dirty)
    }
    /// 已确认几何任务仍在入历史时保护标签；不提前更改保存游标或伪造 dirty。
    pub fn has_pending_geometry(&self, root: &Path, path: &str) -> bool {
        let source = root.join(path);
        self.mesh_geometry_work.as_ref().is_some_and(|work| work.source == source)
            || self.mesh_geometry_transition.as_ref().is_some_and(|transition| transition.source == source)
            || self.pending.as_ref().is_some_and(|action| self.source() == Some(source.as_path())
                && self.sessions.get(&source).is_some_and(|session| session.mesh_geometry_node(action).is_some()))
            || self.pending_model.as_ref().is_some_and(|request| request.source == source
                && self.sessions.get(&source).is_some_and(|session| match request.action {
                    ModelDocumentAction::Undo => session.mesh_geometry_node(&PendingAction::Undo).is_some(),
                    ModelDocumentAction::Redo => session.mesh_geometry_node(&PendingAction::Redo).is_some(),
                    ModelDocumentAction::Save => false,
                }))
    }
    /// 待确认方案从后台交回时就占用文档。只有方案自身和它的试播允许在此期间操作。
    pub fn busy(&self) -> bool {
        self.ready_import.is_some() || self.task_busy()
    }

    pub fn task_busy(&self) -> bool {
        self.export_pending.is_some()
            || self.work.is_some() || self.cleanup_gate.is_some() || self.retired.is_some()
            || self.pending.is_some() || self.pending_model.is_some()
    }

    pub fn playback_busy(&self) -> bool {
        self.task_busy() || self.ready_import.is_some() && self.mix_preview().is_none()
    }

    /// 独立 GLB 网格和形态键提交同一个文档任务，完成后由普通历史更新及保存流程接管。
    pub fn queue_structure_edit(
        &mut self,
        source: &Path,
        edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, None, None, StructureOrigin::General, move |structure| { edit(structure)?; Ok(true) })
    }

    /// 拾取和蒙皮处理使用冻结的文档版本，不能把迟到结果套在另一份同路径草稿上。
    pub fn queue_structure_edit_from(
        &mut self,
        source: &Path,
        expected: &Arc<AnimationDocument>,
        edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, Some(expected), None, StructureOrigin::General, move |structure| { edit(structure)?; Ok(true) })
    }

    /// 仅当操作实际改变数据时才创建草稿和历史。
    pub fn queue_structure_edit_if_changed(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, Some(expected), None, StructureOrigin::General, edit)
    }

    /// 清理确认只移交已展示的候选。与网格提交共用结构历史及文档工作槽。
    pub fn queue_prepared_cleanup(&mut self, source: &Path, expected: &Arc<AnimationDocument>,
        after: Arc<AnimationDocument>, impact: &CleanupImpact) -> Result<(), String> {
        if !Self::prepared_structure_matches(expected, &after) {
            return Err("清理预览已过期，请重新检查未使用资源".into());
        }
        let scope = CleanupScope { id: next_animation_revision(), mesh: impact.first_mesh, material: impact.first_material };
        self.queue_document_edit_checked(source, Some(expected), None, None, StructureOrigin::Cleanup(scope),
            None, move |_| Ok(Some(after)))?;
        self.composition_ticket = Some(Arc::new(()));
        Ok(())
    }

    fn prepared_structure_matches(expected: &AnimationDocument, after: &AnimationDocument) -> bool {
        !after.read_only && after.has_structure_draft() && after.source_path() == expected.source_path()
            && Arc::ptr_eq(&expected.source_identity, &after.source_identity)
            && Arc::ptr_eq(expected.disk_bytes(), after.disk_bytes())
    }

    /// 确认采用画布已验证的同一候选。路径、会话、保存基线与原文档身份均不得跨版本套用。
    pub fn queue_prepared_mesh_edit(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>, node: usize,
        kind: MeshCommitKind, target: MeshGeometryTarget, project: &super::host::AnimationProjectIdentity,
        after: Arc<AnimationDocument>,
        check_source: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        if !Self::prepared_structure_matches(expected, &after) {
            return Err("网格预览不属于当前文档或保存基线，请重新开始编辑".into());
        }
        let apply = move |_: &AnimationDocument| {
            check_source()?;
            Ok(Some(after))
        };
        if self.mesh_geometry_transition.is_some() {
            return Err("正在更新上一次网格操作的画面，请稍候".into());
        }
        // 已显示候选可以在切走标签后进入原会话的历史。代次变化仍不得向新实例发布。
        if !source.starts_with(&project.asset_root) || source != expected.source_path() {
            return Err("网格目标不属于当前工程或文档".into());
        }
        let session = self.sessions.get(source).ok_or("GLB 文档尚未加载")?;
        let (session_identity, cursor) = (session.identity.clone(), session.cursor);
        self.queue_document_edit_checked(source, Some(expected), None, Some((node, kind)), StructureOrigin::General, None, apply)?;
        self.mesh_geometry_work = Some(MeshGeometryWork { source: source.to_owned(), before: expected.clone(),
            node, target: MeshGeometryWorkTarget::Surface { displayed_before: expected.clone(), target,
                session: session_identity, project: project.clone(), cursor } });
        Ok(())
    }

    /// 权重使用可见模型的源文档，而不是同屏可能不同文件的动作源。
    pub fn queue_model_structure_edit_from(
        &mut self,
        source: &Path,
        expected: &Arc<AnimationDocument>,
        owner: ModelEditOwner,
        edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_model_structure_edit_if_changed(source, expected, owner, move |structure| { edit(structure)?; Ok(true) })
    }

    /// 同一模型代次下只提交实际改变的属性，重复应用部件设置不能制造空的撤销记录。
    pub fn queue_model_structure_edit_if_changed(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>, owner: ModelEditOwner,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, Some(expected), Some(owner), StructureOrigin::General, edit)
    }

    /// 权重和其他结构编辑共用原单槽与历史，来源标记只用于安全识别自己的撤销重做。
    pub fn queue_model_weight_edit_from(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>, owner: ModelEditOwner,
        pose: Option<super::preview::WeightPoseTicket>,
        edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_document_edit_checked(source, Some(expected), Some(owner), None, StructureOrigin::Weights, pose,
            move |before| Ok(before.edit_structure_if_changed(|structure| { edit(structure)?; Ok(true) })?.map(Arc::new)))
    }

    pub fn queue_model_document_action(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>, owner: ModelEditOwner,
        action: ModelDocumentAction,
    ) -> Result<(), String> {
        if let Some(reason) = self.source_write_blocker(source) { return Err(reason.into()); }
        if self.busy() || self.active.as_deref() != Some(source)
            || self.model_generation.as_ref().is_none_or(|(path, generation)| path != source || *generation != owner.generation)
        { return Err("模型文档尚未就绪，请等待当前操作完成".into()); }
        let session = self.sessions.get(source).ok_or("模型文档尚未加载")?;
        let conflict_history = match action {
            ModelDocumentAction::Undo => session.conflicted_mesh_history(&PendingAction::Undo),
            ModelDocumentAction::Redo => session.conflicted_mesh_history(&PendingAction::Redo),
            ModelDocumentAction::Save => false,
        };
        if !Arc::ptr_eq(&session.document, expected) || session.source_changed && !conflict_history
            || session.document.read_only || session.pose.is_some()
        { return Err("模型文档已变化或存在临时姿势，请先处理后重试".into()); }
        let allowed = match action {
            ModelDocumentAction::Save => session.dirty(),
            ModelDocumentAction::Undo => session.cursor > 0,
            ModelDocumentAction::Redo => session.cursor < session.history.len(),
        };
        if !allowed { return Err("当前模型没有对应的文档操作".into()); }
        self.pending_model = Some(PendingModelAction { source: source.to_owned(), expected: expected.clone(), owner, action });
        Ok(())
    }

    fn queue_structure_edit_checked(
        &mut self,
        source: &Path,
        expected: Option<&Arc<AnimationDocument>>,
        owner: Option<ModelEditOwner>,
        origin: StructureOrigin,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_document_edit_checked(source, expected, owner, None, origin, None,
            move |before| Ok(before.edit_structure_if_changed(edit)?.map(Arc::new)))
    }

    fn queue_document_edit_checked(
        &mut self,
        source: &Path,
        expected: Option<&Arc<AnimationDocument>>,
        owner: Option<ModelEditOwner>,
        mesh: Option<(usize, MeshCommitKind)>,
        origin: StructureOrigin,
        pose: Option<super::preview::WeightPoseTicket>,
        edit: impl FnOnce(&AnimationDocument) -> Result<Option<Arc<AnimationDocument>>, String> + Send + 'static,
    ) -> Result<(), String> {
        let geometry_node = mesh.and_then(|(node, kind)| (kind == MeshCommitKind::Geometry).then_some(node));
        let cleanup_path = matches!(origin, StructureOrigin::Cleanup(_)).then(|| source.to_owned());
        self.queue_document_job(source, expected, owner, mesh.is_some(), move |before| async move {
            let expected = before.clone();
            let candidate = edit(&before);
            let result = match candidate {
                Ok(Some(after)) => {
                    if let Some(node) = geometry_node {
                        let verified = before.structure_snapshot().and_then(|old| {
                            let new = after.structure_snapshot()?;
                            old.verify_mesh_geometry_change(&new, node)
                        });
                        if let Err(error) = verified {
                            let result = TaskResult::StructureRejected(error);
                            return if let Some(owner) = owner {
                                TaskResult::ModelEdit { owner, expected, origin, pose, result: Box::new(result) }
                            } else { result };
                        }
                    }
                    let history = if let Some(node) = geometry_node {
                        Edit::MeshGeometry { before, after: after.clone(), node }
                    } else { Edit::Structure { before, after: after.clone(), origin } };
                    let document = ((*after).clone(), Some(Metadata::new(&after)));
                    // 确认可能晚于预览很久。最后一步转交 IO 池复核原件和冻结外链，不在输入帧读盘。
                    let document = if let Some(path) = cleanup_path {
                        let baseline = expected.clone();
                        match bevy::tasks::IoTaskPool::get().spawn(async move {
                            baseline.disk_unchanged(&path)
                        }).await {
                            Ok(true) => Ok(document),
                            Ok(false) => Err("GLB 或外链已变化，未应用清理".into()),
                            Err(error) => Err(error),
                        }
                    } else { Ok(document) };
                    TaskResult::Edit {
                        document,
                        action: PendingAction::Edit(history),
                        key: None, target: (0, 0), selection: None, feedback: None,
                    }
                }
                Ok(None) => TaskResult::StructureUnchanged,
                Err(error) => TaskResult::StructureRejected(error),
            };
            if let Some(owner) = owner {
                TaskResult::ModelEdit { owner, expected, origin, pose, result: Box::new(result) }
            } else {
                result
            }
        })?;
        self.status = "正在准备 GLB 结构草稿".into();
        Ok(())
    }

    /// 只读预检和正式结构修改共用同一个可写性检查、会话快照与工作槽。
    fn queue_document_job<Fut: std::future::Future<Output = TaskResult> + Send + 'static>(
        &mut self, source: &Path, expected: Option<&Arc<AnimationDocument>>, owner: Option<ModelEditOwner>,
        mesh: bool, job: impl FnOnce(Arc<AnimationDocument>) -> Fut + Send + 'static,
    ) -> Result<(), String> {
        if let Some(reason) = self.source_write_blocker(source) { return Err(reason.into()); }
        let current_source = if let Some(owner) = owner {
            self.active.as_deref() == Some(source)
                && self.model_generation.as_ref().is_some_and(|(path, generation)| path == source && *generation == owner.generation)
        } else if mesh {
            // 唯一入口已冻结文档与目标。即使作者切到另一标签，仍需核对下方实际会话的 Arc。
            expected.is_some_and(|document| document.source_path() == source)
        } else {
            self.author_path() == Some(source)
        };
        if self.busy() || !current_source {
            return Err("GLB 文档尚未就绪，请等当前操作完成".into());
        }
        let session = self.sessions.get(source).ok_or("GLB 文档尚未加载")?;
        if expected.is_some_and(|expected| !Arc::ptr_eq(expected, &session.document)) {
            return Err("GLB 草稿已变化，请重新读取当前模型".into());
        }
        if session.document.read_only || session.source_changed || session.mesh_visual_revalidation.is_some() || session.pose.is_some() {
            return Err("请先处理当前只读状态、外部文件更新或临时姿势".into());
        }
        let before = session.document.clone();
        let generation = self.model_generation.as_ref().filter(|(path, _)| path == source).map(|(_, id)| *id);
        self.playing = false;
        self.work = Some(Work {
            path: source.to_owned(), generation,
            task: bevy::tasks::AsyncComputeTaskPool::get().spawn(job(before)),
        });
        Ok(())
    }
    pub fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1).max(1);
    }

    /// 自动插帧是工作台的操作偏好，切换场景和模型时跟随同一个复选框。
    pub fn toggle_auto_key(&mut self) {
        self.auto_key = !self.auto_key;
        self.changed();
    }

    /// 属性栏把参考坐标换算为局部姿势后提交，只给实际变化的属性建轨。
    pub fn edit_pose(&mut self, node: usize, before: Transform, after: Transform) {
        if before == after || !self.editable() || self.busy() { return; }
        let Some(session) = self.current_mut() else { return; };
        if session.document.clips.get(session.clip).is_none() || !session.document.can_animate_node(node) { return; }
        if session.document.bone_locked(node) {
            self.status = BONE_LOCKED.into();
            return;
        }
        if session.selected_node != Some(node) { session.select_node(node); }
        for (changed, property) in [
            (after.translation != before.translation, PoseProperty::Translation),
            (after.rotation != before.rotation, PoseProperty::Rotation),
            (after.scale != before.scale, PoseProperty::Scale),
        ] {
            if changed { session.set_pose(node, after, property); }
        }
        self.playing = false;
        self.changed();
        if self.auto_key { self.insert_pose(); }
    }

    /// 时间轴、手柄和属性栏共用同一份临时姿势，整组键只生成一条历史。
    pub fn insert_pose(&mut self) { self.insert_keys(true); }

    pub fn insert_keys(&mut self, whole_pose: bool) {
        use super::types::Command;
        let Some(session) = self.current() else { return; };
        let (clip, time) = (session.clip, session.position);
        let command = if let Some(draft) = &session.pose {
            if !whole_pose { return; }
            Command::Pose { clip, time, draft: draft.clone() }
        } else {
            let Some(indices) = session.selected_node.and_then(|node| session.metadata.channels_by_node.get(clip)?.get(&node))
                else { return; };
            let tracks: Vec<_> = indices.iter().copied().filter(|&row| {
                let channel = &session.document.clips[clip].channels[row];
                // 按精确秒值跳过已有键，混合选择仍可给缺键的通道插帧。
                session.keying_tracks.captures(row, whole_pose, PoseProperty::from_path(&channel.path).is_some())
                    && channel.key_at(time).is_none()
            }).collect();
            if tracks.is_empty() {
                self.status = "没有待插入的通道，请选择通道或修改已有关键帧".into();
                return;
            }
            Command::InsertKeys { clip, time, tracks, whole_pose }
        };
        self.pending = Some(PendingAction::Command(command));
    }

    pub fn select_pose_node(&mut self, node: usize) {
        let tool = self.pose_tool;
        if let Some(session) = self.current_mut() {
            session.select_node(node);
            session.select_tool_channel(tool);
            self.changed();
        }
    }

    /// 查看无变换的数据行时释放手柄和轨道输入，同一帧已积累的各骨骼姿势仍可插入或还原。
    pub fn clear_pose_node(&mut self) {
        let Some(session) = self.current_mut() else { return; };
        if session.selected_node.take().is_none() { return; }
        session.keying_tracks.focus(&mut session.channel, None);
        session.key = None;
        session.selected.0.clear();
        self.changed();
    }
    pub fn seek(&mut self, position: f32) {
        if !position.is_finite() {
            return;
        }
        let duration = self.playback_duration();
        if let Some(session) = self.current_mut() {
            if session.pose.is_some() {
                return;
            } // 未插帧姿势必须显式插入或还原，避免时间切换静默丢稿。
            session.position = position.clamp(
                0.0,
                duration.max(session.window_start + session.window_span),
            );
            session.elapsed = f64::from(session.position);
        }
    }
    /// 片段和姿势属性只提供作者字段，轨道与关键帧由公共面板读取当前文档。
    pub fn view(&self) -> AnimationView {
        let mut view = AnimationView {
            visible: self.visible,
            binding: self.revision,
            status: self.status.clone(),
            playback: self.playback,
            fps: self.fps,
            speed: self.speed,
            busy: self.busy(),
            auto_key: self.auto_key,
            pose_tool: self.pose_tool,
            model_status: self.model_status.clone(),
            ..Default::default()
        };
        let Some(session) = self.current() else {
            return view;
        };
        view.visible &= !session.document.clips.is_empty() || self.editing_animation() || self.mix_preview().is_some();
        view.editable = self.editable();
        if session.mesh_visual_conflict {
            view.status = "原网格已被外部修改；作者历史保留，画面等待重新核验".to_owned();
        } else if session.mesh_visual_revalidation.is_some() {
            view.status = "正在重新核对文件与原网格；已确认的草稿和历史已保留".to_owned();
        } else if session.source_changed {
            view.status = "源文件已更新；当前草稿保留，保存或撤销修改后可重新载入".to_owned();
        }
        if let Some(warning) = session.document.warnings.first() {
            view.status = format!(
                "{} · {}条通道提示：{warning}",
                view.status,
                session.document.warnings.len()
            );
        }
        view.dirty = session.dirty();
        view.can_undo = session.cursor > 0;
        view.can_redo = session.cursor < session.history.len();
        view.clip_index = session.clip;
        view.clip_count = session.document.clips.len();
        view.selected_channel = session.channel;
        view.bone_name = session
            .selected_node
            .and_then(|i| session.document.nodes.get(i))
            .map_or(String::new(), |n| n.name.clone());
        view.pose_dirty = session.pose.is_some();
        view.pose_bones = session.pose.as_ref().map_or(0, PoseDraft::len);
        view.model_path = self.preview_model_path().map(str::to_owned);
        view.duration = self.playback_duration();
        view.position = session.position;
        let trial = self.mix_preview();
        let Some(clip) = session.document.clips.get(session.clip).or_else(|| trial.map(|p| p.clip.as_ref())) else {
            return view;
        };
        view.clip_name = trial.map_or_else(|| clip.name.clone(), |p| format!("试播 · {}", p.clip.name));
        view.clip_source_index = clip.source_index;
        if let Some(channel) = session.channel.and_then(|i| clip.channels.get(i)) {
            view.interpolation = channel.interpolation.clone();
            view.key_time = session
                .key
                .and_then(|i| channel.keys.get(i))
                .map(|k| k.time);
            // 变换由属性栏读取已发布的姿势，数值栏只采样当前选中的权重或材质。
            if channel.path == "weights" || channel.is_material() {
                view.key_values = session.document.channel_value(channel, session.position);
            }
        }
        view
    }
}

#[derive(Resource, Default)]
pub struct BindingState {
    pub identity: Option<BindingIdentity>,
    pub task: Option<(
        Option<BindingIdentity>,
        Task<Result<Option<SkeletonMapping>, String>>,
    )>,
    pub retired: RetiredModels,
    pub mapping: Option<SkeletonMapping>,
    pub banks: [ModelBank; 2],
    pub handle: Option<Handle<WorldAsset>>,
    pub retiring: bool,
    pub failed: bool,
    pub revision: u64,
    pub active: bool,
}

impl BindingState {
    pub fn embedded(&self) -> bool {
        // 内嵌模型失败时原作者会话继续发布自己的骨架姿态，直到有效模型代可重新绑定。
        !self.retiring && !self.failed
            && self.identity.as_ref().is_some_and(|identity| identity.embedded_generation.is_some())
    }

    pub fn weight_roots(&self, path: &str) -> [Option<Entity>; 2] {
        if !self.retiring && self.identity.as_ref().is_some_and(|id| id.model == path) {
            [self.banks[0].root, self.banks[1].root]
        } else {
            [None, None]
        }
    }
}

impl BindingState {
    pub fn hide(&mut self, commands: &mut Commands) {
        for bank in &self.banks {
            if let Some(root) = bank.root {
                commands.entity(root).try_insert(Visibility::Hidden);
            }
        }
        self.active = false;
    }
    pub fn ready(&self) -> bool {
        self.mapping.is_some()
            && !self.failed
            && !self.retiring
            && self.banks.iter().all(|b| b.scanned)
    }
    pub fn node(&self, bank: usize, node: usize) -> Option<Entity> {
        self.banks[bank].nodes.get(&node).copied()
    }
    pub fn model_node(&self, bank: usize, node: usize) -> Option<Entity> {
        if self.embedded() { self.node(bank, node) }
        else { self.banks[bank].model_nodes.get(&node).copied() }
    }
    pub fn publish(&mut self, commands: &mut Commands, bank: usize) {
        if !self.ready() {
            return;
        }
        for (i, b) in self.banks.iter().enumerate() {
            if let Some(root) = b.root {
                commands.entity(root).try_insert(if i == bank {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
            }
        }
        self.active = true;
    }
}

#[cfg(test)]
mod session_cache_tests {
    use super::*;
    use crate::data::tests::test_document;

    #[test]
    fn cleanup_recheck_follows_the_saved_version_across_multiple_steps_and_branches() {
        let mut session = Session::new(test_document());
        let path = Path::new("models/a.glb");
        let first = CleanupScope { id: 1, mesh: Some(7), material: None };
        let second = CleanupScope { id: 2, mesh: Some(3), material: Some(1) };
        assert!(session.cleanup_gate(path, None, None).is_none());
        session.record_cleanup(first);
        session.record_cleanup(second);
        let both = session.cleanup_gate(path, None, None).unwrap().impact;
        assert_eq!((both.first_mesh, both.first_material), (Some(3), Some(1)));
        let back = session.cleanup_gate(path, None, Some(second)).unwrap().impact;
        assert_eq!((back.first_mesh, back.first_material), (Some(7), None));
        session.record_cleanup(second);
        assert!(session.cleanup_gate(path, None, Some(first)).is_none());
        session.record_disk_save(1);
        assert!(session.cleanup_gate(path, None, None).is_none());
        session.record_cleanup(first); // 保存后撤销，接着在旧版本上另起分支。
        session.record_cleanup(CleanupScope { id: 3, mesh: Some(9), material: Some(5) });
        let branch = session.cleanup_gate(path, None, None).unwrap().impact;
        assert_eq!((branch.first_mesh, branch.first_material), (Some(7), Some(5)));
    }

    #[test]
    fn mesh_receipt_requires_the_exact_candidate_at_the_current_history_cursor() {
        let mut session = Session::new(test_document());
        let geometry = Arc::new((*session.document).clone());
        let surface = Arc::new((*geometry).clone());
        session.history.push(Edit::MeshGeometry {
            before: session.document.clone(), after: geometry.clone(), node: 0,
        });
        session.history.push(Edit::Structure {
            before: geometry.clone(), after: surface.clone(), origin: StructureOrigin::General,
        });
        assert!(!session.adopted_mesh_edit(&geometry));
        session.cursor = 1;
        assert!(session.adopted_mesh_edit(&geometry));
        assert!(!session.adopted_mesh_edit(&surface));
        session.cursor = 2;
        assert!(session.adopted_mesh_edit(&surface));
        assert!(!session.adopted_mesh_edit(&geometry));
        session.document = Arc::new(test_document());
        assert!(!session.adopted_mesh_edit(&surface), "历史游标相同也不能把选区带给重打开的文档");
    }

    #[test]
    fn dirty_revision_rechecks_the_same_cursor_and_ignores_playback() {
        let path = PathBuf::from("assets/author.glb");
        let mut sessions = AnimationSessions::default();
        let mut session = Session::new(test_document());
        session.cursor = 1;
        sessions.insert(path.clone(), session);
        let confirmed = sessions.draft_revision();
        {
            let session = sessions.get_mut(&path).unwrap();
            session.cursor = 0; // 撤销到保存游标后立即确认另一笔，期间没有系统读取过这份草稿。
            assert!(!session.dirty());
            session.document = Arc::new(test_document());
            session.cursor = 1;
        }
        let updated = sessions.draft_revision();
        assert_ne!(confirmed, updated);
        assert_eq!(sessions.draft_count(), 1);
        for frame in 1..4 {
            sessions.get_mut(&path).unwrap().position = frame as f32;
            assert_eq!(sessions.draft_revision(), updated);
        }
    }
}
