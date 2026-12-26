//! 仅控制器持有当前状态、规则、独立草稿和播放请求。全局工具栏只读取操作资格。

use super::types::*;
use bevy::prelude::*;
use feathrise_editor_file_manager_model::types::ProjectMotionTarget;
use feathrise_character::character_animation::{
    ControllerAsset, ControllerDefinition, LayerKind, State as AnimationState, StateGroup, Value,
};
use std::{collections::HashMap, sync::Arc};

#[derive(Resource)]
pub(super) struct Studio {
    pub key: Option<Identity>,
    pub visual_revision: u64,
    pub definition: Option<Arc<ControllerDefinition>>,
    pub asset: Handle<ControllerAsset>,
    pub job: Option<Job>,
    pub selected: Option<Selection>,
    pub selected_states: Vec<(LayerKind, String)>,
    pub selection_anchor: Option<(LayerKind, String)>,
    pub layer: LayerKind,
    pub source: Option<String>,
    pub dialog: Option<Dialog>,
    pub dialog_key: Option<Identity>,
    pub close_dialog_after_commit: bool,
    pub selection_after_commit: Option<(LayerKind, Selection)>,
    pub clip_target: Option<(String, ProjectMotionTarget)>,
    pub clip_picker_seen: bool,
    pub model_picker: Option<(Identity, u64)>,
    pub notice: String,
    pub values: HashMap<String, Value>,
    pub activities: HashMap<(LayerKind, String), bool>,
    pub parameters_revision: u64,
    pub trigger: Option<String>,
    pub step: bool,
    pub playing: bool,
    pub stopped_layers: [bool; 2],
    pub preview_started: bool,
    pub rule_target: Option<String>,
    pub action_target: Option<String>,
    pub preview_layer: LayerKind,
    pub overlays: Vec<(LayerKind, String)>,
    pub restart_revision: u64,
    pub rule_kind: RuleKind,
    pub transition_filter: TransitionFilter,
    pub mix_filter: MixFilter,
    /// 最后选中的作者状态也是筛选参照；查看入边规则不能把它偷偷改成规则的源状态。
    pub filter_state: Option<(LayerKind, String)>,
    pub playback_revision: u64,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            key: None,
            visual_revision: 0,
            definition: None,
            asset: default(),
            job: None,
            selected: None,
            selected_states: Vec::new(),
            selection_anchor: None,
            layer: LayerKind::Base,
            source: None,
            dialog: None,
            dialog_key: None,
            close_dialog_after_commit: false,
            selection_after_commit: None,
            clip_target: None,
            clip_picker_seen: false,
            model_picker: None,
            notice: String::new(),
            values: default(),
            activities: default(),
            parameters_revision: 0,
            trigger: None,
            step: false,
            // 入口状态先作为静止预览，只有用户点击播放后才开始计时。
            playing: false,
            stopped_layers: [false; 2],
            preview_started: false,
            rule_target: None,
            action_target: None,
            preview_layer: LayerKind::Base,
            overlays: Vec::new(),
            restart_revision: 0,
            rule_kind: RuleKind::Transition,
            transition_filter: TransitionFilter::All,
            mix_filter: MixFilter::All,
            filter_state: None,
            playback_revision: 0,
        }
    }
}

/// 控制器的私有播放回执。相机、场景实例和模型代次仍由原资产预览管理。
#[derive(Resource, Default)]
pub(super) struct Playback {
    pub rig: Option<Entity>,
    pub player: Option<Entity>,
    pub generation: Option<u64>,
    pub inputs: Option<(u64, u64, bool)>,
    pub applied_activities: Vec<(LayerKind, String)>,
    pub asset: Handle<ControllerAsset>,
    pub notice: Option<String>,
}

impl Studio {
    pub(super) fn redraw(&mut self) { self.visual_revision = self.visual_revision.wrapping_add(1); }

    pub(super) fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.clip_target.is_some() || self.model_picker.is_some()
    }

    pub(super) fn set_playing(&mut self, playing: bool) {
        if self.playing != playing {
            self.playing = playing;
            self.redraw();
        }
    }

    /// 联播与普通点播共享主体请求和成员列表。规则本身不占状态行，也不拥有播放时钟。
    pub(super) fn play_members(&mut self, kind: LayerKind, id: &str, overlays: Vec<(LayerKind, String)>) {
        if self.preview_layer != kind || self.overlays != overlays {
            self.preview_layer = kind;
            self.overlays = overlays;
            self.playback_revision = self.playback_revision.wrapping_add(1);
        }
        self.set_layer_stopped(if kind == LayerKind::Action { LayerKind::Base } else { LayerKind::Action }, true);
        self.set_layer_stopped(kind, false);
        self.set_rule_target(Some(id));
        self.preview_started = true;
        self.set_playing(true);
        self.notice.clear();
        self.redraw();
    }

    pub(super) fn layer_stopped(&self, kind: LayerKind) -> bool {
        self.stopped_layers[usize::from(kind == LayerKind::Action)]
    }

    pub(super) fn set_layer_stopped(&mut self, kind: LayerKind, stopped: bool) {
        let current = &mut self.stopped_layers[usize::from(kind == LayerKind::Action)];
        if *current != stopped {
            *current = stopped;
            // 仅刷新实时输入和反馈，保留状态选择、图资产以及正在播放的节点。
            self.playback_revision = self.playback_revision.wrapping_add(1);
        }
    }

    pub(super) fn preview_target(&self) -> Option<&str> {
        if self.preview_layer == LayerKind::Action { self.action_target.as_deref() }
        else { self.rule_target.as_deref() }
    }

    pub(super) fn set_rule_target(&mut self, target: Option<&str>) {
        // 普通点播沿用切换规则；Ctrl 加入的状态单独记录，不改变主体的请求和时间。
        let current = if self.preview_layer == LayerKind::Action { &mut self.action_target } else { &mut self.rule_target };
        if current.as_deref() != target {
            *current = target.map(str::to_owned);
            self.playback_revision = self.playback_revision.wrapping_add(1);
            self.redraw();
        }
    }

    pub(super) fn select(&mut self, selected: Selection) {
        let mut changed = self.selected.as_ref() != Some(&selected);
        // 查看规则不改变播放请求；源状态只负责作者列表的上下文。
        if let Selection::State(id) = &selected {
            self.source = Some(id.clone());
            let current = Some((self.layer, id.clone()));
            changed |= self.filter_state != current;
            self.filter_state = current;
            let states = self.definition.as_ref().and_then(|doc| doc.state(self.layer, id))
                .map(|_| vec![(self.layer, id.clone())]).unwrap_or_default();
            changed |= self.selected_states != states;
            self.selected_states = states;
            self.selection_anchor = self.selected_states.first().cloned();
        }
        if changed {
            self.selected = Some(selected);
            self.redraw();
        }
    }

    pub(super) fn layer(&self) -> Option<&feathrise_character::character_animation::Layer> {
        self.definition.as_ref()?.layers.iter().find(|layer| layer.kind == self.layer)
    }

    pub(super) fn author_state(&self) -> Option<(LayerKind, &AnimationState)> {
        let (kind, id) = self.filter_state.as_ref()?;
        self.definition.as_ref()?.state(*kind, id).map(|state| (*kind, state))
    }

    fn source_target(&self) -> Option<(&str, &str)> {
        let definition = self.definition.as_ref()?;
        let id = self.source.as_deref().filter(|id| definition.state(self.layer, id).is_some())
            .or_else(|| self.layer().and_then(|layer| layer.states.iter().find(|state| state.id == layer.initial).or_else(|| layer.states.first())).map(|state| state.id.as_str()))?;
        definition.state(self.layer, id).map(|state| (id, state.name.as_str()))
    }

    pub(super) fn transition_visible(&self, kind: LayerKind, edge: &feathrise_character::character_animation::Transition) -> bool {
        if self.transition_filter == TransitionFilter::All { return true; }
        self.filter_state.as_ref().is_some_and(|(current_kind, id)| *current_kind == kind && match self.transition_filter {
            TransitionFilter::Source => edge.from == *id,
            TransitionFilter::Target => edge.targets.contains(id),
            TransitionFilter::All => true,
        })
    }

    pub(super) fn mix_visible(&self, rule: &StateGroup) -> bool {
        self.mix_filter == MixFilter::All || self.filter_state.as_ref().is_some_and(|(kind, id)|
            rule.members.iter().any(|member| member.layer == *kind && member.state == *id))
    }

    pub(super) fn selected_mix(&self) -> Option<(usize, &StateGroup)> {
        let Selection::Mix(kind, id) = self.selected.as_ref()? else { return None; };
        self.definition.as_ref()?.groups.iter().enumerate().find(|(_, rule)| rule.layer == *kind && rule.id == *id)
    }

    pub(super) fn reconcile_selection(&mut self) {
        let source = self.source_target().map(|(id, _)| id.to_owned());
        let valid = match self.selected.as_ref() {
            Some(Selection::State(id)) => source.as_ref() == Some(id),
            Some(Selection::Edge(id)) => self.layer().is_some_and(|layer| {
                layer.transitions.iter().any(|edge| edge.id == *id && source.as_ref() == Some(&edge.from))
            }),
            Some(Selection::Mix(..)) => self.selected_mix().is_some(),
            None => false,
        };
        // 删除或撤销当前项后回到仍存在的源状态，缺失时采用该层默认状态。
        if !valid {
            self.selected = source.clone().map(Selection::State);
        }
        self.source = source;
        let definition = self.definition.as_deref();
        if self.filter_state.as_ref().is_none_or(|(kind, id)| !definition.is_some_and(|doc| doc.state(*kind, id).is_some())) {
            self.filter_state = self.source.as_ref().map(|id| (self.layer, id.clone()));
        }
        self.selected_states.retain(|(kind, id)| definition.is_some_and(|doc| doc.state(*kind, id).is_some()));
        self.overlays.retain(|(kind, id)| definition.is_some_and(|doc| doc.state(*kind, id).is_some()));
        for (action, target) in [(false, &mut self.rule_target), (true, &mut self.action_target)] {
            if target.as_ref().is_some_and(|id| !definition.is_some_and(|definition| definition.layers.iter().any(|layer| {
                (layer.kind == LayerKind::Action) == action && definition.target_name(layer.kind, id).is_some()
            }))) {
                *target = None;
                self.playback_revision = self.playback_revision.wrapping_add(1);
            }
        }
    }
}
