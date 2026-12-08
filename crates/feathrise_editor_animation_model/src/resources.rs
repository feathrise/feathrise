//! 动画草稿、轻量关键帧历史和单任务背压；完整文档的复制与修改均在后台完成。

use super::{
    constants::CHANNEL_SLOTS,
    data::*,
    types::*,
};
use bevy::{prelude::*, tasks::Task, world_serialization::WorldAsset};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
pub use feathrise_editor_core::animation_timeline::{ChannelTree, ChannelTreeRow};
use feathrise_editor_core::animation_timeline::TreeState;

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
    pub root: Option<Entity>,
    pub generation: Option<u64>,
}

/// 历史只保存被编辑的关键帧，避免每次修改都保留整个动作文件。
#[derive(Clone)]
pub enum Edit {
    /// 本会话新建的片段仍有独立稳定身份。
    AppendClip(Arc<Clip>),
    /// 一次资源粘贴产生的所有片段共用一次撤销，原文档只由现有后台保存事务发布。
    ImportClips { position: usize, clips: Arc<[Clip]> },
    MaterialSlot(super::data::MaterialChange),
    /// 结构操作与同文件内的动画和材质共用历史；大文件版本只在后台生成。
    Structure { before: Arc<AnimationDocument>, after: Arc<AnimationDocument> },
    /// 共用网格事务只改变指定节点的图元，撤销/重做仍沿用完整文档历史。
    MeshGeometry { before: Arc<AnimationDocument>, after: Arc<AnimationDocument>, node: usize },
    RenameClip {
        clip: usize,
        id: usize,
        before: String,
        after: String,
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
            Self::MaterialSlot(_) | Self::Structure { .. } | Self::MeshGeometry { .. } => (0, 0), // 文件编辑保留当前动画选区。
            Self::AppendClip(clip) => (clip.source_index, 0),
            Self::ImportClips { position, .. } => (*position, 0),
            Self::RenameClip { clip, .. } => (*clip, 0),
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
        match self {
            Self::MaterialSlot(edit) => doc.apply_material(edit, forward).map(|_| None),
            Self::Structure { before, after } | Self::MeshGeometry { before, after, .. } => {
                let snapshot = if forward { after } else { before };
                let mut next = (**snapshot).clone();
                next.follow_structure_disk(doc);
                *doc = next;
                Ok(None)
            }
            Self::ImportClips { position, clips } => {
                if forward {
                    for (offset, clip) in clips.iter().enumerate() { doc.insert_clip(position + offset, clip, None)?; }
                } else {
                    for (offset, clip) in clips.iter().enumerate().rev() { doc.remove_clip(position + offset, clip.source_index)?; }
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
                    change.apply_scene_duration(doc, id, forward);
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

pub struct Session {
    pub document: Arc<AnimationDocument>,
    /// 时间轴是文件工作区的可收起面板，不影响同一源文件的草稿和其他编辑能力。
    pub timeline_open: bool,
    pub metadata: Metadata,
    pub clip: usize,
    pub channel: Option<usize>,
    pub key: Option<usize>,
    pub position: f32,
    pub page: usize,
    pub history: Vec<Edit>,
    pub cursor: usize,
    pub saved_cursor: Option<usize>,
    pub source_changed: bool,
    /// 模型代变化先复验磁盘字节，只有确认不同才让脏会话持续显示冲突。
    pub external_change_confirmed: bool,
    pub last_used: u64,
    pub window_start: f32,
    pub window_span: f32,
    /// 当前视口实际可显示的通道行数，供翻页与按钮状态共用。
    pub page_size: usize,
    pub selected_node: Option<usize>,
    /// 角色和场景共用同一份树投影，按片段保留折叠状态。
    tree: TreeState,
    pub selected: KeySelection,
    pub pose: Option<PoseDraft>,
    pub model_path: Option<String>,
    pub retarget_model: bool,
}

impl Session {
    fn action_edit<'a>(&'a self, action: &'a PendingAction) -> Option<&'a Edit> {
        match action {
            PendingAction::Edit(edit) => Some(edit),
            PendingAction::Undo => self.history.get(self.cursor.checked_sub(1)?),
            PendingAction::Redo => self.history.get(self.cursor),
            _ => None,
        }
    }

    pub fn material_action(&self, action: &PendingAction) -> bool {
        matches!(self.action_edit(action), Some(Edit::MaterialSlot(_)))
            || matches!(action, PendingAction::Save) && self.document.has_material_draft() && self.dirty()
    }

    pub fn structure_action(&self, action: &PendingAction) -> bool {
        matches!(self.action_edit(action), Some(Edit::Structure { .. } | Edit::MeshGeometry { .. }))
            || matches!(action, PendingAction::Save) && self.document.has_structure_draft() && self.dirty()
    }

    pub fn tree_len(&self) -> usize {
        self.metadata.channel_trees.get(self.clip)
            .map_or(0, |tree| self.tree.len(self.clip, tree))
    }

    /// 仅投影可见槽；分组计数预先构建，折叠和定位不扫描整份动画。
    pub fn visible_tree_rows(&self) -> Vec<ChannelTreeRow> {
        let Some(tree) = self.metadata.channel_trees.get(self.clip) else { return Vec::new(); };
        self.tree.rows(self.clip, tree, self.page, self.page_size)
    }

    pub fn visible_channels(&self) -> Vec<Option<usize>> {
        self.visible_tree_rows().into_iter().map(|row| match row {
            ChannelTreeRow::Channel(index) => Some(index),
            ChannelTreeRow::Group { .. } => None,
        }).collect()
    }

    pub fn toggle_group(&mut self, node: usize) {
        let Some(tree) = self.metadata.channel_trees.get(self.clip) else { return; };
        self.tree.toggle(self.clip, tree, node);
        self.page = self.page.min(self.tree_len().saturating_sub(1));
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
            self.channel = Some(channel);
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
        self.key = None;
        self.selected.0.clear();
    }

    pub fn locate_node(&mut self, node: usize) {
        if let Some(tree) = self.metadata.channel_trees.get(self.clip)
            && let Some(row) = self.tree.locate(self.clip, tree, node)
        {
            self.page = row;
        }
    }

    pub fn set_pose(&mut self, node: usize, transform: Transform, property: PoseProperty) -> bool {
        self.pose.get_or_insert_default().set(node, transform, property)
    }
    pub fn select_clip(&mut self, clip: usize) {
        // 撤销唯一新片段后仍可保留文件会话和重做历史。
        let clip = clip.min(self.document.clips.len().saturating_sub(1));
        self.clip = clip;
        let first_track = self.document.clips.get(clip).and_then(|clip| clip.channels.first());
        self.channel = first_track.map(|_| 0);
        self.selected_node = first_track.map(|track| track.node)
            .or_else(|| self.metadata.bones.get(clip)?.first().copied());
        self.key = None;
        self.position = 0.0;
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
    pub fn new(document: AnimationDocument) -> Self {
        let metadata = Metadata::new(&document);
        let window_span = metadata
            .durations
            .first()
            .copied()
            .unwrap_or(1.0)
            .max(1.0 / 30.0);
        let selected_node = metadata
            .bones
            .first()
            .and_then(|bones| bones.first())
            .copied();
        let channel = selected_node.and_then(|node| metadata.channels_by_node.first()?.get(&node)?.first().copied());
        Self {
            document: Arc::new(document),
            timeline_open: false,
            metadata,
            clip: 0,
            channel,
            key: None,
            position: 0.0,
            page: 0,
            history: Vec::new(),
            cursor: 0,
            saved_cursor: Some(0),
            source_changed: false,
            external_change_confirmed: false,
            last_used: 0,
            window_start: 0.0,
            window_span,
            page_size: CHANNEL_SLOTS,
            selected_node,
            tree: TreeState::default(),
            selected: KeySelection::default(),
            pose: None,
            model_path: None,
            retarget_model: false,
        }
    }
    pub fn dirty(&self) -> bool {
        self.pose.is_some() || self.saved_cursor != Some(self.cursor)
    }
}

pub struct Metadata {
    pub durations: Vec<f32>,
    pub bones: Vec<Vec<usize>>,
    pub channels_by_node: Vec<HashMap<usize, Vec<usize>>>,
    pub channel_trees: Vec<ChannelTree>,
}

impl Metadata {
    pub fn new(document: &AnimationDocument) -> Self {
        let joints = document.skin_preview_topology();
        Self {
            bones: document
                .clips
                .iter()
                .map(|clip| {
                    let mut nodes: Vec<_> = clip.channels.iter().map(|c| c.node)
                        .chain(joints.iter().map(|joint| joint.node)).collect();
                    nodes.sort_unstable_by(|a, b| document.nodes[*a].name.cmp(&document.nodes[*b].name).then(a.cmp(b)));
                    nodes.dedup();
                    nodes
                })
                .collect(),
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
            channel_trees: document.clips.iter().map(|clip| {
                ChannelTree::with_nodes(clip.channels.iter().enumerate().map(|(index, channel)| (channel.node, index)),
                    joints.iter().map(|joint| joint.node))
            }).collect(),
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
pub enum SelectionOutput {
    Written(PathBuf),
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

pub enum TaskResult {
    ModelEdit { owner: ModelEditOwner, expected: Arc<AnimationDocument>, result: Box<TaskResult> },
    /// 另存副本保留当前文档的保存游标、历史和磁盘基线。
    Exported(Result<SelectionOutput, String>),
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
    },
    Save {
        result: Result<AnimationDocument, String>,
        published: bool,
        origin: Option<super::host::GlbSaveOrigin>,
    },
}

/// 与工程关闭回执分开认领，连续两次保存同一文件各有独立发布身份。
pub struct GlbPublication {
    pub sequence: u64,
    pub origin: super::host::GlbSaveOrigin,
}
pub struct Work {
    pub path: PathBuf,
    /// 同路径热更新也会换代；旧校验/读取不得清掉请求启动后的新变更标记。
    pub generation: Option<u64>,
    pub saving: bool, // 只读试玩门必须区分GLB写入与同槽的读取/编辑任务，不猜诊断文案。
    pub task: Task<TaskResult>,
}

/// 单份待释放所有权；不在采用帧析构旧曲线、旧历史或迟到读取的大文件二进制。
pub enum Retired {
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

#[derive(Resource)]
pub struct AnimationEditorState {
    /// 原保存结果按源路径冻结，工程收尾不能借当前可见状态栏推断隐藏源的成功。
    pub project_save_receipt: Option<(PathBuf, Result<(), String>)>,
    /// 单个后台写入槽发布的磁盘变更，由宿主恰好消费一次。
    pub glb_publication: Option<GlbPublication>,
    pub glb_publication_sequence: u64,
    /// 几何草稿沿用动画后台事务，交给编辑器底栏显示一次真实结果。
    pub structure_feedback: Option<String>,
    /// 等待表面投影认领的几何历史；前后身份不能由同路径文件替代。
    pub mesh_geometry_transition: Option<MeshGeometryTransition>,
    /// 仅限当前内容修订的另存覆盖确认，含作者实际看到的目标磁盘摘要。
    pub export_overwrite: Option<(std::sync::Weak<AnimationDocument>, PathBuf, String)>,
    /// 本轮组合的唯一授权，切工程、文件或目标热更立即撤销；后台发布仅持弱引用。
    pub composition_ticket: Option<Arc<()>>,
    pub selection_written: bool,
    pub active: Option<PathBuf>,
    pub sessions: HashMap<PathBuf, Session>,
    pub work: Option<Work>,
    pub retired: Option<Retired>,
    pub pending: Option<PendingAction>,
    pub pending_model: Option<PendingModelAction>,
    pub visible: bool,
    pub playing: bool,
    pub looping: bool,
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
            glb_publication: None,
            glb_publication_sequence: 0,
            structure_feedback: None,
            mesh_geometry_transition: None,
            export_overwrite: None,
            composition_ticket: None,
            selection_written: false,
            active: None,
            sessions: HashMap::new(),
            work: None,
            retired: None,
            pending: None,
            pending_model: None,
            visible: false,
            playing: false,
            looping: true,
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
    /// 动画源GLB写入仍占原工作槽；未保存姿态、读取和CPU编辑不阻止按磁盘版本试玩。
    pub fn saved_play_pending(&self) -> bool {
        matches!(self.pending, Some(PendingAction::Save))
            || self.pending_model.as_ref().is_some_and(|request| request.action == ModelDocumentAction::Save)
            || self.work.as_ref().is_some_and(|work| work.saving)
    }

    /// 动画源会话可在切换资产后继续留存；只读全部会话与原任务槽。
    pub fn exit_blocker(&self) -> Option<&'static str> {
        if self.busy() || self.drag.is_some() || self.timeline_held || self.pose_mouse_owned {
            return Some("动画保存、编辑或手势尚未完成");
        }
        self.sessions.values().any(|session| session.dirty())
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
            && self
                .current()
                .is_some_and(|session| !session.document.clips.is_empty())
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

    /// 直接打开和角色动作共用同一缓存上限；取出的旧会话仍由后台释放。
    pub fn make_room_for_session(&mut self, path: &Path) -> Result<Option<Session>, &'static str> {
        if self.sessions.len() < 32 || self.sessions.contains_key(path) {
            return Ok(None);
        }
        let oldest = self.sessions.iter()
            .filter(|(_, session)| !session.dirty())
            .min_by_key(|(_, session)| session.last_used)
            .map(|(path, _)| path.clone())
            .ok_or("已有32份未保存动画草稿，请先保存其中一份再打开其他动画")?;
        Ok(self.sessions.remove(&oldest))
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
        }
        if self.playing || published.is_some() {
            self.playing = false;
            self.changed(); // 失效尚未发布的候选姿态，保留此刻已显示的帧。
        }
    }
    pub fn editable(&self) -> bool {
        self.editing_animation()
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
    pub fn busy(&self) -> bool {
        self.work.is_some() || self.retired.is_some() || self.pending.is_some() || self.pending_model.is_some()
    }

    /// 独立 GLB 网格和形态键提交同一个文档任务，完成后由普通历史更新及保存流程接管。
    pub fn queue_structure_edit(
        &mut self,
        source: &Path,
        edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, None, None, None, move |structure| { edit(structure)?; Ok(true) })
    }

    /// 拾取和蒙皮处理使用冻结的文档版本，不能把迟到结果套在另一份同路径草稿上。
    pub fn queue_structure_edit_from(
        &mut self,
        source: &Path,
        expected: &Arc<AnimationDocument>,
        edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, Some(expected), None, None, move |structure| { edit(structure)?; Ok(true) })
    }

    /// 仅当操作实际改变数据时才创建草稿和历史。
    pub fn queue_structure_edit_if_changed(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, Some(expected), None, None, edit)
    }

    /// 明确记录并验证单节点几何事务，供完整模型保持原实体时换代表面。
    pub fn queue_mesh_geometry_edit(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>, node: usize,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.mesh_geometry_transition.is_some() {
            return Err("正在更新上一次网格操作的画面，请稍候".into());
        }
        self.queue_structure_edit_checked(source, Some(expected), None, Some(node), edit)
    }

    /// 作者网格使用同一文件历史和节点投影，几何与半毫米配方必须同时更新。
    pub fn queue_author_mesh_edit(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>, node: usize, id: String,
        before: feathrise_scene_content::ScenePlacementAssetTarget,
        after: feathrise_scene_content::ScenePlacementAssetTarget,
        validate_source: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        if self.mesh_geometry_transition.is_some() {
            return Err("正在更新上一次网格操作的画面，请稍候".into());
        }
        self.queue_document_edit_checked(source, Some(expected), None, Some(node), move |document| {
            validate_source()?;
            document.edit_author_mesh_if_changed(node, &id, &before, &after)
        })
    }

    /// 权重使用可见模型的源文档，而不是同屏可能不同文件的动作源。
    pub fn queue_model_structure_edit_from(
        &mut self,
        source: &Path,
        expected: &Arc<AnimationDocument>,
        owner: ModelEditOwner,
        edit: impl FnOnce(&mut GlbStructure) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_structure_edit_checked(source, Some(expected), Some(owner), None, move |structure| { edit(structure)?; Ok(true) })
    }

    pub fn queue_model_document_action(
        &mut self, source: &Path, expected: &Arc<AnimationDocument>, owner: ModelEditOwner,
        action: ModelDocumentAction,
    ) -> Result<(), String> {
        if self.busy() || self.active.as_deref() != Some(source)
            || self.model_generation.as_ref().is_none_or(|(path, generation)| path != source || *generation != owner.generation)
        { return Err("模型文档尚未就绪，请等待当前操作完成".into()); }
        let session = self.sessions.get(source).ok_or("模型文档尚未加载")?;
        if !Arc::ptr_eq(&session.document, expected) || session.source_changed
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
        geometry_node: Option<usize>,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        self.queue_document_edit_checked(source, expected, owner, geometry_node, move |before| {
            if let Some(node) = geometry_node { before.edit_mesh_structure_if_changed(node, edit) }
            else { before.edit_structure_if_changed(edit) }
        })
    }

    fn queue_document_edit_checked(
        &mut self,
        source: &Path,
        expected: Option<&Arc<AnimationDocument>>,
        owner: Option<ModelEditOwner>,
        geometry_node: Option<usize>,
        edit: impl FnOnce(&AnimationDocument) -> Result<Option<AnimationDocument>, String> + Send + 'static,
    ) -> Result<(), String> {
        let current_source = if let Some(owner) = owner {
            self.active.as_deref() == Some(source)
                && self.model_generation.as_ref().is_some_and(|(path, generation)| path == source && *generation == owner.generation)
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
        if session.document.read_only || session.source_changed || session.pose.is_some() {
            return Err("请先处理当前只读状态、外部文件更新或临时姿势".into());
        }
        let before = session.document.clone();
        let generation = self.model_generation.as_ref().filter(|(path, _)| path == source).map(|(_, id)| *id);
        self.playing = false;
        self.work = Some(Work {
            path: source.to_owned(), generation, saving: false,
            task: bevy::tasks::AsyncComputeTaskPool::get().spawn(async move {
                let expected = before.clone();
                let candidate = edit(&before);
                let result = match candidate {
                    Ok(Some(document)) => {
                        if let Some(node) = geometry_node {
                            let verified = before.encode().and_then(|old| document.encode().and_then(|new|
                                GlbStructure::verify_mesh_geometry_transition(&old, &new, node)));
                            if let Err(error) = verified {
                                let result = TaskResult::StructureRejected(error);
                                return if let Some(owner) = owner {
                                    TaskResult::ModelEdit { owner, expected, result: Box::new(result) }
                                } else { result };
                            }
                        }
                        let after = Arc::new(document);
                        let history = if let Some(node) = geometry_node {
                            Edit::MeshGeometry { before, after: after.clone(), node }
                        } else { Edit::Structure { before, after: after.clone() } };
                        TaskResult::Edit {
                            document: Ok(((*after).clone(), Some(Metadata::new(&after)))),
                            action: PendingAction::Edit(history),
                            key: None, target: (0, 0), selection: None,
                        }
                    }
                    Ok(None) => TaskResult::StructureUnchanged,
                    Err(error) => TaskResult::StructureRejected(error),
                };
                if let Some(owner) = owner {
                    TaskResult::ModelEdit { owner, expected, result: Box::new(result) }
                } else {
                    result
                }
            }),
        });
        self.status = "正在准备 GLB 结构草稿".into();
        Ok(())
    }
    pub fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1).max(1);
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
        session.channel = None;
        session.key = None;
        session.selected.0.clear();
        self.changed();
    }
    pub fn seek(&mut self, position: f32) {
        if !position.is_finite() {
            return;
        }
        if let Some(session) = self.current_mut() {
            if session.pose.is_some() {
                return;
            } // 未插帧姿势必须显式插入或还原，避免时间切换静默丢稿。
            let duration = session
                .metadata
                .durations
                .get(session.clip)
                .copied()
                .unwrap_or(0.0);
            session.position = position.clamp(
                0.0,
                duration.max(session.window_start + session.window_span),
            );
        }
    }
    /// 片段和姿势属性只提供作者字段，轨道与关键帧由公共面板读取当前文档。
    pub fn view(&self) -> AnimationView {
        let mut view = AnimationView {
            visible: self.visible,
            binding: self.revision,
            status: self.status.clone(),
            looping: self.looping,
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
        view.visible &= !session.document.clips.is_empty() || self.editing_animation();
        view.editable = self.editable();
        if session.source_changed {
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
        let Some(clip) = session.document.clips.get(session.clip) else {
            return view;
        };
        view.clip_name = clip.name.clone();
        view.clip_source_index = clip.source_index;
        view.duration = session.metadata.durations[session.clip];
        if let Some(channel) = session.channel.and_then(|i| clip.channels.get(i)) {
            view.interpolation = channel.interpolation.clone();
            view.key_time = session
                .key
                .and_then(|i| channel.keys.get(i))
                .map(|k| k.time);
            view.key_values = channel.sample(session.position);
            if let Some(pose) = session.pose.as_ref().and_then(|draft| draft.get(channel.node)) {
                let pose = pose.transform;
                view.key_values = match channel.path.as_str() {
                    "rotation" => pose.rotation.to_array().to_vec(),
                    "translation" => pose.translation.to_array().to_vec(),
                    "scale" => pose.scale.to_array().to_vec(),
                    _ => view.key_values,
                };
            }
            if channel.path == "rotation" && view.key_values.len() == 4 {
                let (x, y, z) = Quat::from_array(view.key_values.as_slice().try_into().unwrap())
                    .normalize()
                    .to_euler(EulerRot::XYZ);
                view.key_values = vec![x.to_degrees(), y.to_degrees(), z.to_degrees()];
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
