//! 控制器的工具栏、关系行和独立弹框标记，只供本库输入、表现与显式验收使用。
use super::types::{MixFilter, RowPlayback, RuleKind, TransitionFilter};
use bevy::prelude::*;
use feathrise_character::character_animation::{GroupBlend, GroupMask, LayerKind, Mask};

#[derive(Component)]
pub(super) struct Panel;
#[derive(Component)]
pub(super) struct StateList;
#[derive(Component)]
pub(super) struct TransitionList;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(super) enum AuthorToolbar { States, Rules }
#[derive(Component)]
pub(super) struct AuthorWorkspace;
#[derive(Component)]
pub(super) struct RouteLabels;
#[derive(Component)]
pub(super) struct RelationRow(pub LayerKind, pub String);
#[derive(Component)]
pub(super) struct PreviewSection;
#[derive(Component)]
pub(super) struct ListScroll;
#[derive(Component)]
pub(super) struct GroupMemberCard;
#[derive(Component)]
pub(super) struct PreviewControls;
#[derive(Component)]
pub(super) struct CancelPreviewRequest;
#[derive(Component)]
pub(super) struct Notice;
#[derive(Component)]
pub(super) struct CurrentStatus;
#[derive(Component)]
pub(super) struct ActiveRules;
#[derive(Component)]
pub(super) struct RuleRow;
#[derive(Component)]
pub(super) struct StateStatus {
    pub kind: LayerKind,
    pub state: String,
    pub entry: bool,
    pub has_clip: bool,
    pub playback: (Entity, RowPlayback),
}
#[derive(Component)]
pub(super) struct DialogOverlay;
#[derive(Component)]
pub(super) struct DialogBody;
#[derive(Component)]
pub(super) struct DialogFrame;
#[derive(Component)]
pub(super) struct DialogNotice;
#[derive(Component)]
pub(super) struct DialogSlots { pub header: Entity, pub body: Entity, pub footer: Entity }

#[derive(Component, Clone, PartialEq, Eq)]
pub(super) enum Action {
    Graph(super::graph::GraphAction),
    NewState, EditState, DeleteState, NewRule, EditRule, DeleteRule,
    RuleKind(RuleKind), Mix(LayerKind, String), MoveMix(bool), PlayMembers, BlendSpace(bool), DirectionalBlend,
    AxisParameter(String), DirectionParameter(String),
    TransitionFilter(TransitionFilter), MixFilter(MixFilter),
    AddToGroup, GroupDestination(Option<(LayerKind, String)>), MemberMask(usize, GroupMask), MemberBlend(usize, GroupBlend),
    MemberLoop(usize), MemberDescendants(usize), MemberInvert(usize), RemoveMember(usize),
    State(LayerKind, String), LayerPlayback(LayerKind, String), Edge(LayerKind, String), Target(LayerKind, String),
    TargetChoice(String), Confirm, Cancel, ToggleLoop, ToggleInitial,
    StateMask(Mask),
    Clip, ClearClip, PickModel, Playback, PreviewInputs, CancelRequest, Step,
    AddCondition, RemoveCondition(usize), ChooseCondition(usize),
    ConditionState(usize, LayerKind, String), ConditionTest(usize), Blend(bool), AfterEnd,
    InputActivity(LayerKind, String), InputBool(String), InputFloat(String), InputTrigger(String),
}

#[derive(Component, Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Field { GraphName, GraphFactor, Name, Seconds, ActionWeight, UpperBodyRoot, MemberWeight(usize), MemberBones(usize),
    AxisParameter, AxisThreshold(usize), DirectionParameter, AxisDegrees(usize), SyncGroup, LeftFoot(usize), RightFoot(usize),
    Threshold(usize), TestValue(String) }
