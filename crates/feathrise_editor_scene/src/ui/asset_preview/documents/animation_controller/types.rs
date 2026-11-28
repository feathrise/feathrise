//! 作者弹框持有独立草稿；确定后才提交一笔原文档事务，取消不会产生历史。

use feathrise_scene::character_animation::{ClipRef, Condition, LayerKind, Mask, Value};
use std::collections::HashMap;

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
    pub member: feathrise_scene::character_animation::GroupMember,
    pub weight: String,
    pub bones: String,
}

#[derive(Clone)]
pub(super) struct GroupDraft {
    pub kind: LayerKind,
    pub id: String,
    pub existing: bool,
    pub name: String,
    pub upper_body_root: String,
    pub members: Vec<GroupMemberDraft>,
    /// 多选只作为配置成员；规则自身不拥有播放入口或播放时间。
    pub additions: Vec<feathrise_scene::character_animation::GroupMember>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RuleKind { #[default] Transition, Mixing }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum TransitionFilter { #[default] All, Source, Target }

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum MixFilter { #[default] All, Contains }
