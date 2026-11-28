//! 角色状态与过渡规则沿用文件会话的修订、撤销、保存和关闭事务。

mod edit;
mod preview;
mod types;
mod view;
#[cfg(test)]
mod tests;
#[cfg(feature = "validation")]
pub(crate) mod validation;

use super::{DocumentState, types::ViewMode};
use crate::SceneEditorSystemSet;
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_scene::character_animation::{
    Condition, ControllerAsset, ControllerDefinition, LayerKind, State as AnimationState, Value,
};
use std::{collections::HashMap, sync::Arc};
use types::{Dialog, GroupDraft, GroupMemberDraft, PreviewInputs, RuleDraft, RuleKind, StateDraft, TargetDraft, TransitionFilter, MixFilter};

pub(crate) use preview::ControllerPreviewRequest;
pub(crate) use view::ControllerPreviewHost;

#[derive(Message)]
pub struct OpenAnimationController {
    /// 当前工程资产根内的相对路径。
    pub path: String,
}

#[derive(Message)]
pub(crate) struct PickControllerClip {
    pub target: crate::ui::file_manager::ProjectMotionTarget,
    pub path: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    path: String,
    generation: u64,
    revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Selection {
    State(String),
    Edge(String),
    Mix(String),
}

fn state_conditions(definition: &ControllerDefinition) -> impl Iterator<Item = (LayerKind, &str)> {
    definition.layers.iter().flat_map(|layer| &layer.transitions)
        .flat_map(|rule| &rule.conditions)
        .filter_map(|condition| match condition {
            Condition::State { layer, state, .. } => Some((*layer, state.as_str())),
            Condition::Parameter { .. } => None,
        })
}

struct Prepared {
    definition: Arc<ControllerDefinition>,
    asset: ControllerAsset,
    text: Option<(Arc<str>, Vec<Arc<str>>)>,
}

struct Job {
    key: Identity,
    editing: bool,
    result: Task<Result<Prepared, String>>,
}

#[derive(Resource)]
pub(crate) struct Studio {
    key: Option<Identity>,
    visual_revision: u64,
    definition: Option<Arc<ControllerDefinition>>,
    asset: Handle<ControllerAsset>,
    job: Option<Job>,
    selected: Option<Selection>,
    selected_states: Vec<(LayerKind, String)>,
    selection_anchor: Option<(LayerKind, String)>,
    layer: LayerKind,
    source: Option<String>,
    dialog: Option<Dialog>,
    dialog_key: Option<Identity>,
    close_dialog_after_commit: bool,
    selection_after_commit: Option<(LayerKind, Selection)>,
    clip_target: Option<(String, crate::ui::file_manager::ProjectMotionTarget)>,
    clip_picker_seen: bool,
    model_picker: Option<(Identity, u64)>,
    notice: String,
    values: HashMap<String, Value>,
    activities: HashMap<(LayerKind, String), bool>,
    parameters_revision: u64,
    trigger: Option<String>,
    step: bool,
    playing: bool,
    stopped_layers: [bool; 2],
    preview_started: bool,
    rule_target: Option<String>,
    action_target: Option<String>,
    preview_layer: LayerKind,
    overlays: Vec<(LayerKind, String)>,
    restart_revision: u64,
    rule_kind: RuleKind,
    transition_filter: TransitionFilter,
    mix_filter: MixFilter,
    /// 最后选中的作者状态也是筛选参照；查看入边规则不能把它偷偷改成规则的源状态。
    filter_state: Option<(LayerKind, String)>,
    playback_revision: u64,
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

impl Studio {
    fn redraw(&mut self) { self.visual_revision = self.visual_revision.wrapping_add(1); }

    pub(crate) fn command_busy(&self) -> bool { self.job.is_some() }

    pub(crate) fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.clip_target.is_some() || self.model_picker.is_some()
    }

    fn set_playing(&mut self, playing: bool) {
        if self.playing != playing {
            self.playing = playing;
            self.redraw();
        }
    }

    fn layer_stopped(&self, kind: LayerKind) -> bool {
        self.stopped_layers[usize::from(kind == LayerKind::Action)]
    }

    fn set_layer_stopped(&mut self, kind: LayerKind, stopped: bool) {
        let current = &mut self.stopped_layers[usize::from(kind == LayerKind::Action)];
        if *current != stopped {
            *current = stopped;
            // 仅刷新实时输入和反馈，保留状态选择、图资产以及正在播放的节点。
            self.playback_revision = self.playback_revision.wrapping_add(1);
        }
    }

    fn preview_target(&self) -> Option<&str> {
        if self.preview_layer == LayerKind::Action { self.action_target.as_deref() }
        else { self.rule_target.as_deref() }
    }

    fn set_rule_target(&mut self, target: Option<&str>) {
        // 普通点播沿用切换规则；Ctrl 加入的状态单独记录，不改变主体的请求和时间。
        let current = if self.preview_layer == LayerKind::Action { &mut self.action_target } else { &mut self.rule_target };
        if current.as_deref() != target {
            *current = target.map(str::to_owned);
            self.playback_revision = self.playback_revision.wrapping_add(1);
            self.redraw();
        }
    }

    fn select(&mut self, selected: Selection) {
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

    fn layer(&self) -> Option<&feathrise_scene::character_animation::Layer> {
        self.definition.as_ref()?.layers.iter().find(|layer| layer.kind == self.layer)
    }

    fn author_state(&self) -> Option<(LayerKind, &AnimationState)> {
        let (kind, id) = self.filter_state.as_ref()?;
        self.definition.as_ref()?.state(*kind, id).map(|state| (*kind, state))
    }

    fn source_target(&self) -> Option<(&str, &str)> {
        let definition = self.definition.as_ref()?;
        let id = self.source.as_deref().filter(|id| definition.state(self.layer, id).is_some())
            .or_else(|| self.layer().and_then(|layer| layer.states.iter().find(|state| state.id == layer.initial).or_else(|| layer.states.first())).map(|state| state.id.as_str()))?;
        definition.state(self.layer, id).map(|state| (id, state.name.as_str()))
    }

    fn transition_visible(&self, kind: LayerKind, edge: &feathrise_scene::character_animation::Transition) -> bool {
        if self.transition_filter == TransitionFilter::All { return true; }
        self.filter_state.as_ref().is_some_and(|(current_kind, id)| *current_kind == kind && match self.transition_filter {
            TransitionFilter::Source => edge.from == *id,
            TransitionFilter::Target => edge.targets.contains(id),
            TransitionFilter::All => true,
        })
    }

    fn mix_visible(&self, rule: &feathrise_scene::character_animation::StateGroup) -> bool {
        self.mix_filter == MixFilter::All || self.filter_state.as_ref().is_some_and(|(kind, id)|
            rule.members.iter().any(|member| member.layer == *kind && member.state == *id))
    }

    fn reconcile_selection(&mut self) {
        let source = self.source_target().map(|(id, _)| id.to_owned());
        let valid = match self.selected.as_ref() {
            Some(Selection::State(id)) => source.as_ref() == Some(id),
            Some(Selection::Edge(id)) => self.layer().is_some_and(|layer| {
                layer.transitions.iter().any(|edge| edge.id == *id && source.as_ref() == Some(&edge.from))
            }),
            Some(Selection::Mix(id)) => self.definition.as_ref().is_some_and(|doc| doc.groups.iter().any(|rule| rule.id == *id)),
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

pub(crate) fn is_path(path: &str) -> bool {
    path.get(path.len().saturating_sub(".animation_controller.json".len())..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".animation_controller.json"))
}

pub(super) fn owns_document(path: &str, mode: ViewMode) -> bool {
    is_path(path) && mode == ViewMode::Preview
}

/// 右侧属性正文按文档身份切换；尚未选择模型时也必须保留预览入口。
pub(crate) fn owns_active_document(documents: &DocumentState) -> bool {
    documents.in_center() && documents.current().is_some_and(|doc| owns_document(&doc.path, doc.mode))
}

fn active(documents: &DocumentState) -> Option<Identity> {
    let doc = documents.current().filter(|doc| {
        documents.in_center() && owns_document(&doc.path, doc.mode)
    })?;
    Some(Identity { path: doc.path.clone(), generation: doc.generation, revision: doc.revision })
}

fn open(
    mut requests: MessageReader<OpenAnimationController>,
    mut documents: ResMut<DocumentState>,
    mut workspace: ResMut<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>,
    mut editor: ResMut<crate::resources::SceneEditorState>,
) {
    let Some(request) = requests.read().last() else { return; };
    if !editor.open || editor.close_requested { return; }
    let path = &request.path;
    if !is_path(path) || path.contains(['\\', ':'])
        || std::path::Path::new(path).components().any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        editor.status = "动画控制器需要当前工程内的 .animation_controller.json 相对路径".into();
        return;
    }
    match documents.expand(path.clone(), &mut workspace) {
        Ok(()) => editor.selected_asset = Some(path.clone()),
        Err(error) => editor.status = error,
    }
}

fn start(studio: &mut Studio, documents: &DocumentState, edit: Option<edit::Edit>) -> Result<(), String> {
    let key = active(documents).ok_or("动画控制器标签已切换")?;
    let document = documents.current().ok_or("等待动画控制器载入")?;
    if studio.job.is_some() {
        return Err("正在处理上一笔动画控制器修改".into());
    }
    if edit.is_some() && (studio.key.as_ref() != Some(&key)
        || documents.file_change_pending(&key.path) || documents.is_loading(&key.path))
    {
        return Err("文件正在变更，待当前修订载入后再编辑".into());
    }
    let source = document.source.clone();
    let crlf = document.disk.crlf;
    let editing = edit.is_some();
    let result = AsyncComputeTaskPool::get().spawn(async move {
        let original = source;
        let mut definition: ControllerDefinition = serde_json::from_str(&original).map_err(|error| error.to_string())?;
        let text = if let Some(edit) = edit {
            edit.apply(&mut definition)?;
            let mut source = serde_json::to_string_pretty(&definition).map_err(|error| error.to_string())?;
            source.push('\n');
            if source.as_str() == original.as_ref() { None } else {
                let disk = if crlf { source.replace('\n', "\r\n") } else { source.clone() };
                Some((Arc::from(source), super::io::source_pages(&disk)))
            }
        } else {
            None
        };
        let asset = ControllerAsset::new_for_preview(definition.clone())?;
        Ok(Prepared { definition: Arc::new(definition), asset, text })
    });
    studio.job = Some(Job { key, editing, result });
    Ok(())
}

fn sync(
    mut studio: ResMut<Studio>,
    mut documents: ResMut<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    mut assets: ResMut<Assets<ControllerAsset>>,
) {
    let current = editor.open.then(|| active(&documents)).flatten();
    if let Some(job) = studio.job.as_mut()
        && let Some(reply) = check_ready(&mut job.result)
    {
        let job = studio.job.take().unwrap();
        // 关闭弹框和更新选择只属于本次确认；过期结果也要消费对应标记。
        let close_dialog = std::mem::take(&mut studio.close_dialog_after_commit);
        let next_selection = studio.selection_after_commit.take();
        if let Some(document) = documents.documents.iter_mut().find(|doc| {
            doc.path == job.key.path && doc.generation == job.key.generation && doc.revision == job.key.revision
        }) {
            match reply {
                Ok(mut prepared) => {
                    // 切走标签时仍提交已确认的编辑，只把当前修订的预览交给共享播放器。
                    if let Some((source, pages)) = prepared.text.take() {
                        document.replace_content(source, pages, default());
                    }
                    if current.as_ref() == Some(&job.key) {
                        studio.key = Some(Identity { revision: document.revision, ..job.key });
                        studio.values.retain(|id, value| prepared.definition.parameters.iter()
                            .any(|parameter| &parameter.id == id
                                && std::mem::discriminant(&parameter.default) == std::mem::discriminant(value)));
                        studio.parameters_revision = studio.parameters_revision.wrapping_add(1);
                        studio.activities.retain(|(layer, id), _| state_conditions(&prepared.definition)
                            .any(|(kind, state)| kind == *layer && state == id.as_str()));
                        studio.definition = Some(prepared.definition);
                        studio.asset = assets.add(prepared.asset);
                        if job.editing {
                            if let Some((kind, selected)) = next_selection {
                                studio.layer = kind;
                                studio.select(selected);
                            }
                            if close_dialog {
                                studio.dialog = None;
                                studio.dialog_key = None;
                            }
                        } else if studio.dialog_key.as_ref().is_some_and(|key| Some(key) != studio.key.as_ref()) {
                            // 外部修订替换文件后不把旧草稿提交到新定义，重新打开可取得新身份。
                            studio.dialog = None;
                            studio.dialog_key = None;
                            studio.clip_target = None;
                        }
                        if studio.layer().is_none() {
                            studio.layer = studio.definition.as_ref().and_then(|definition| definition.layers.first())
                                .map_or(LayerKind::Base, |layer| layer.kind);
                            studio.source = None;
                            studio.selected = None;
                        }
                        studio.reconcile_selection();
                        studio.notice.clear();
                    }
                }
                Err(error) if current.as_ref() == Some(&job.key) => {
                    studio.notice = error;
                    if !job.editing {
                        // 外部文件或源码的坏修订可修复，原有效预览继续留在同文件会话。
                        studio.key = Some(job.key);
                    }
                }
                Err(_) => {}
            }
            studio.redraw();
        }
    }
    let current = editor.open.then(|| active(&documents)).flatten();
    let switched = current.as_ref().zip(studio.key.as_ref())
        .is_none_or(|(now, old)| now.path != old.path || now.generation != old.generation);
    if switched && studio.key.is_some() {
        studio.key = None;
        studio.definition = None;
        studio.asset = default();
        studio.selected = None;
        studio.selected_states.clear();
        studio.selection_anchor = None;
        studio.layer = LayerKind::Base;
        studio.source = None;
        studio.dialog = None;
        studio.dialog_key = None;
        studio.close_dialog_after_commit = false;
        studio.selection_after_commit = None;
        studio.clip_target = None;
        studio.clip_picker_seen = false;
        studio.model_picker = None;
        studio.values.clear();
        studio.activities.clear();
        studio.parameters_revision = studio.parameters_revision.wrapping_add(1);
        studio.trigger = None;
        studio.step = false;
        studio.playing = false;
        studio.stopped_layers = [false; 2];
        studio.preview_started = false;
        studio.rule_target = None;
        studio.action_target = None;
        studio.preview_layer = LayerKind::Base;
        studio.overlays.clear();
        studio.restart_revision = 0;
        studio.rule_kind = RuleKind::Transition;
        studio.transition_filter = TransitionFilter::All;
        studio.mix_filter = MixFilter::All;
        studio.filter_state = None;
        studio.redraw();
    }
    if current.is_some() && current != studio.key && studio.job.is_none() {
        let _ = start(&mut studio, &documents, None);
    }
}

pub(super) fn pending_edit(world: &World) -> bool {
    world.get_resource::<Studio>().and_then(|studio| studio.job.as_ref()).is_some_and(|job| job.editing)
}

pub(super) fn install(app: &mut App) {
    use feathrise_scene::character_animation::AnimationControllerPlugin;
    if !app.is_plugin_added::<AnimationControllerPlugin>() {
        app.add_plugins(AnimationControllerPlugin);
    }
    app.init_resource::<Studio>()
        .init_resource::<preview::ControllerPreviewRequest>()
        .add_message::<OpenAnimationController>()
        .add_message::<PickControllerClip>()
        .add_systems(Update, open.before(super::session::sync_selection).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, (view::preview_controls, view::input, view::picks).chain()
            .before(super::interaction::actions).in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, sync.after(super::session::drive_tasks).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, (view::mount, view::present, view::present_preview_toolbar, preview::apply, view::feedback).chain()
            .after(super::presentation::sync).in_set(SceneEditorSystemSet::Presentation));
}
