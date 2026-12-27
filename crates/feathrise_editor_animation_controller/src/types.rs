//! 作者弹框持有独立草稿；确定后才提交一笔原文档事务，取消不会产生历史。

use bevy::tasks::Task;
use feathrise_character::character_animation::{ClipRef, Condition, ControllerAsset, ControllerDefinition, LayerKind, Mask, Value};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    pub path: String,
    pub tab: Option<u64>,
    pub generation: u64,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Selection {
    State(String),
    Edge(String),
    // 旧控制器只要求同层 ID 唯一。查看规则不能改变状态列表的当前层。
    Mix(LayerKind, String),
}

pub(super) struct Prepared {
    pub definition: Arc<ControllerDefinition>,
    pub asset: ControllerAsset,
    pub text: Option<(Arc<str>, Vec<Arc<str>>)>,
}

pub(super) struct Job {
    pub key: Identity,
    pub editing: bool,
    pub result: Task<Result<Prepared, String>>,
}

#[derive(Clone)]
pub(super) struct StateDraft {
    pub kind: LayerKind,
    pub id: String,
    pub existing: bool,
    pub name: String,
    pub clip: Option<ClipRef>,
    pub looping: bool,
    pub initial: bool,
    pub mask: Mask,
    pub action_weight: String,
    pub upper_body_root: String,
}

#[derive(Clone)]
pub(super) struct RuleDraft {
    pub kind: LayerKind,
    pub id: String,
    pub existing: bool,
    pub from: String,
    pub conditions: Vec<Condition>,
    pub blend: bool,
    pub seconds: String,
    pub exit_on_finish: bool,
    pub choosing_condition: Option<usize>,
}

#[derive(Clone)]
pub(super) struct TargetDraft {
    pub kind: LayerKind,
    pub edge: String,
    pub targets: Vec<String>,
}

#[derive(Clone, PartialEq)]
pub(super) struct PreviewInputs {
    pub values: HashMap<String, Value>,
    pub activities: HashMap<(LayerKind, String), bool>,
    pub trigger: Option<String>,
}

#[derive(Clone)]
pub(super) enum Dialog {
    Group(GroupDraft),
    State(StateDraft),
    Rule(RuleDraft),
    Target(TargetDraft),
    Inputs(PreviewInputs),
}

#[derive(Clone)]
pub(super) struct GroupMemberDraft {
    pub member: feathrise_character::character_animation::GroupMember,
    pub weight: String,
    /// 随成员一起增删，不随排序或临时切回固定权重而错位。
    pub threshold: String,
    pub degrees: String,
    pub left_foot: String,
    pub right_foot: String,
    pub bones: String,
}

#[derive(Clone)]
pub(super) struct GroupDraft {
    pub kind: LayerKind,
    pub id: String,
    pub existing: bool,
    pub name: String,
    pub upper_body_root: String,
    pub graph: super::graph::GraphDraft,
    pub mode: BlendMode,
    pub parameter: String,
    pub direction_parameter: String,
    pub sync_group: String,
    pub members: Vec<GroupMemberDraft>,
    /// 多选只作为配置成员；规则自身不拥有播放入口或播放时间。
    pub additions: Vec<feathrise_character::character_animation::GroupMember>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlendMode { Fixed, Linear, Directional }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RuleKind { #[default] Transition, Mixing }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum TransitionFilter { #[default] All, Source, Target }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum MixFilter { #[default] All, Contains }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowPlayback { Play, Stop }
