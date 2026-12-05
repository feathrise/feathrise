//! 场景视口下的剧情演出工作台。轨道和右栏属性共用原文件会话及历史。
mod binding;
mod controls;
mod drag;
mod model;
mod policy;
mod preview;
mod scene_animation;
mod thumbnails;
#[cfg(test)]
mod tests;
#[cfg(feature = "validation")]
pub(crate) mod validation;
mod view;
use super::DocumentState;
use crate::{
    resources::SceneEditorState,
    ui::{
        sidebars::SceneEditorSidebarState,
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
    },
};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_scene_content::SceneId;
use model::{Edit, Form, Item, Kind, Lane, Prepared, Timeline};
use std::sync::Arc;

pub(crate) fn is_path(path: &str) -> bool {
    path.len()
        .checked_sub(".cinematic.json".len())
        .and_then(|i| path.get(i..))
        .is_some_and(|s| s.eq_ignore_ascii_case(".cinematic.json"))
}
pub use preview::{CinematicPreview, CinematicPreviewFrame};
pub(crate) use preview::apply as apply_preview;
pub(crate) use view::{dock, properties_page};
pub(super) const FORM_NOTICE: &str = "演出表单有未应用的输入，请先新增、更新选中、应用设置或放弃输入";
#[derive(Message)]
pub(crate) struct PickCinematicClip {
    pub target: crate::ui::file_manager::ProjectMotionTarget,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    path: String,
    generation: u64,
    revision: u64,
}
impl Identity {
    pub(super) fn matches(&self, doc: &super::types::Document) -> bool {
        self.path == doc.path && self.generation == doc.generation && self.revision == doc.revision
    }
}
struct Job {
    key: Identity,
    task: Task<Result<Prepared, String>>,
    editing: bool,
}
#[derive(Default)]
struct FormDraft {
    lane: Lane,
    kind: Kind,
    selection: Option<Item>,
    selected_marker: usize,
    form: Form,
    baseline: Form,
    baseline_kind: Kind,
    settings: bool,
    control_camera: bool,
    control_player: bool,
    policy: policy::Policy,
    policy_changed: bool,
}
#[derive(Resource, Default)]
pub(crate) struct Studio {
    key: Option<Identity>,
    timeline: Option<Arc<Timeline>>,
    job: Option<Job>,
    notice: String,
    cursor: f32,
    playing: bool,
    sampling: bool,
    previewing: bool,
    draft: FormDraft,
    drag_preview: Option<drag::Preview>,
    // 只停放有未应用输入的表单，跟着文档代次及修订复用原文档会话的上限。
    parked: Vec<(Identity, FormDraft, f32)>,
    form_revision: u64,
    rendered_form: Option<u64>,
    pending_text: bool,
}
impl Studio {
    fn refresh(&mut self) {
        self.form_revision = self.form_revision.wrapping_add(1);
    }
    fn seek(&mut self, time: f32) {
        if let Some(t) = &self.timeline {
            self.cursor = time.clamp(0., t.film.duration);
            self.playing = false;
            // 定位可采样物件和字幕；只有显式试播才接管构图相机。
            self.sampling = true;
            // 选中条目的时间是待编辑属性。只给尚未手调时间的新条目跟随播放头。
            let d = &mut self.draft;
            if !self.pending_text && !d.settings && d.selection.is_none() && d.form.at == d.baseline.at {
                let at = format!("{:.3}", self.cursor);
                if d.form.at != at {
                    d.form.at.clone_from(&at);
                    d.baseline.at = at;
                    self.refresh();
                }
            }
        }
    }
    fn cancel_drag(&mut self) {
        if let Some(preview) = self.drag_preview.take() {
            self.seek(preview.original);
        }
    }
    fn select(&mut self, lane: Lane, item: Option<Item>) {
        self.draft = FormDraft { lane, selection: item, ..default() };
        if let (Some(t), Some(item)) = (&self.timeline, item) {
            let (form, kind) = Form::from_item(&t.film, item);
            self.notice = t.label(item).into_owned();
            self.cursor = form.at.parse().unwrap_or(self.cursor);
            self.draft.form = form;
            self.draft.kind = kind;
            self.sampling = true;
            self.playing = false;
        } else {
            self.draft.form = Form {
                at: self.cursor.to_string(),
                ..default()
            };
            self.draft.kind = match lane {
                Lane::Animation => Kind::SceneAnimation,
                Lane::Dialogue => Kind::Subtitle,
                _ => Kind::Pose,
            };
            if lane != Lane::Actor {
                self.draft.form.target.clear();
            }
        }
        self.reset_form_baseline();
    }
    fn reset_form_baseline(&mut self) {
        self.draft.baseline = self.draft.form.clone();
        self.draft.baseline_kind = self.draft.kind;
        self.draft.policy_changed = false;
        self.refresh();
    }
    fn has_form_edits(&self) -> bool {
        let d = &self.draft;
        d.form != d.baseline
            || d.selection.is_some() && d.kind != d.baseline_kind
            || d.settings && (d.policy_changed || self.timeline.as_ref().is_some_and(|t|
                d.control_camera != t.film.control_camera || d.control_player != t.film.control_player))
    }
    fn busy(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.editing)
    }
    fn protect_form(&self, docs: &mut DocumentState) {
        let Some(key) = &self.key else { return; };
        let pending = self.pending_text || self.has_form_edits() || self.busy();
        if let Some(index) = docs.cinematic_forms.iter().position(|input| input == key) {
            if !pending { docs.cinematic_forms.swap_remove(index); }
        } else if pending {
            docs.cinematic_forms.push(key.clone());
        }
    }
    fn park_form(&mut self, docs: &mut DocumentState) {
        self.pending_text = false;
        self.protect_form(docs);
        if let Some(key) = &self.key
            && self.has_form_edits() && docs.documents.iter().any(|doc| key.matches(doc))
        {
            self.parked.push((key.clone(), std::mem::take(&mut self.draft), self.cursor));
        }
        self.rendered_form = None;
    }
}
/// 打开的演出跟随进入时的场景，文件会话仍由文档缓存按路径持有。
pub(super) struct SceneCinematic {
    pub(super) scene: SceneId,
    pub(super) path: String,
}

impl DocumentState {
    pub(crate) fn cinematic_in_scene(&self, editor: &SceneEditorState, tab: PresetWorkspaceTab) -> bool {
        tab == PresetWorkspaceTab::Scene && current_scene(editor).is_some_and(|scene|
            self.cinematic.as_ref().is_some_and(|target| &target.scene == scene))
    }
}

fn current_scene(editor: &SceneEditorState) -> Option<&SceneId> {
    editor.selected_scene_id.as_ref().filter(|_| editor.open && !editor.close_requested
        && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none())
}

/// 场景树、资产栏与工程文件共用打开入口，留在原场景工作区并复用文档加载槽。
pub(crate) fn open_file(
    path: String,
    docs: &mut DocumentState,
    workspace: &mut VegetationPresetEditorState,
    editor: &SceneEditorState,
    sidebar: Option<&mut SceneEditorSidebarState>,
) -> Result<(), String> {
    let scene = current_scene(editor).ok_or("请先进入要编辑演出的场景")?.clone();
    let previous = docs.cinematic.take();
    if let Err(error) = docs.reserve_slot(&path) {
        docs.cinematic = previous;
        return Err(error);
    }
    if docs.active.as_deref() == Some(&path) && docs.current().is_none() && !docs.is_loading(&path) {
        docs.request_load(path.clone()); // 再次打开可重试上次读取失败的资产。
    }
    docs.cinematic = Some(SceneCinematic { scene, path });
    if workspace.active_tab != PresetWorkspaceTab::Scene {
        workspace.active_tab = PresetWorkspaceTab::Scene;
        workspace.touch_ui();
    }
    if let Some(sidebar) = sidebar { sidebar.reveal_cinematic_properties(); }
    Ok(())
}

pub(super) fn in_scene(documents: &DocumentState) -> bool {
    !documents.in_center() && documents.cinematic.as_ref().is_some_and(|target|
        documents.active.as_deref() == Some(&target.path))
}

fn active(doc: &DocumentState) -> Option<Identity> {
    let d = in_scene(doc).then(|| doc.current()).flatten()?;
    Some(Identity {
        path: d.path.clone(),
        generation: d.generation,
        revision: d.revision,
    })
}

/// 显式试播期间，原场景相机由演出取样接管。
pub(crate) fn locks_viewport(studio: &Studio, documents: &DocumentState) -> bool {
    studio.previewing && in_scene(documents)
}
fn start(s: &mut Studio, documents: &DocumentState, edit: Option<Edit>) -> Result<(), String> {
    let d = documents.current().ok_or("等待演出加载")?;
    let key = active(documents).ok_or("当前演出已经改变")?;
    if s.job.is_some() {
        return Err("正在处理上一笔演出编辑，请稍候".into());
    }
    if edit.is_some()
        && (s.key.as_ref() != Some(&key)
            || s.timeline.is_none()
            || documents.file_change_pending(&d.path)
            || documents.is_loading(&d.path))
    {
        return Err("文件正在变更，待当前修订载入后再编辑".into());
    }
    let source = d.source.clone();
    let crlf = d.disk.crlf;
    let editing = edit.is_some();
    s.job = Some(Job {
        key,
        editing,
        task: AsyncComputeTaskPool::get().spawn(async move { model::prepare(source, edit, crlf) }),
    });
    Ok(())
}
fn sync(
    mut s: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    time: Res<Time<Real>>,
) {
    let key = editor.open.then(|| active(&docs)).flatten();
    if s.key.is_some() && s.key != key {
        s.park_form(&mut docs);
        s.key = None;
        s.timeline = None;
        s.drag_preview = None;
        s.notice.clear();
        s.sampling = false;
        s.previewing = false;
        s.playing = false;
    }
    if let Some(job) = s.job.as_mut()
        && let Some(reply) = check_ready(&mut job.task)
    {
        let job = s.job.take().unwrap();
        if let Some(index) = docs.documents.iter().position(|d| job.key.matches(d)) {
            let document = &mut docs.documents[index];
            match reply {
                Ok(mut prepared) => {
                    // 已确认的后台编辑即使切走也归入原文件；仅当前修订可发布 UI 与世界预览。
                    if let Some((source, pages)) = prepared.text.take() {
                        document.replace_content(source, pages, default());
                    }
                    let revision = document.revision;
                    if job.editing {
                        s.parked.retain(|(key, _, _)| *key != job.key);
                        docs.cinematic_forms.retain(|key| *key != job.key);
                    }
                    if key.as_ref() == Some(&job.key) {
                        let same = s.key.as_ref().is_some_and(|old| {
                            old.path == job.key.path && old.generation == job.key.generation
                        });
                        s.key = Some(Identity {
                            revision,
                            ..job.key
                        });
                        s.timeline = Some(prepared.timeline);
                        s.drag_preview = None;
                        if !same {
                            s.cursor = 0.;
                            s.sampling = false;
                            s.previewing = false;
                            s.playing = false;
                        }
                        let lane = if same { s.draft.lane } else { Lane::Camera };
                        // 拖动后的键可能跨过另一个键。只采用后台新修订明确回传的选择。
                        if let Some((lane, index, item)) = prepared.moved {
                            s.select(lane, Some(item));
                            s.draft.selected_marker = index;
                        } else {
                            s.select(lane, None);
                            s.notice.clear();
                        }
                        if let Some(i) = s.parked.iter().position(|(key, _, _)| Some(key) == s.key.as_ref()) {
                            let (_, draft, cursor) = s.parked.swap_remove(i);
                            s.draft = draft;
                            s.cursor = cursor;
                            s.refresh();
                        }
                    }
                }
                Err(e) => {
                    if job.editing && key.as_ref() != Some(&job.key) && !s.parked.iter().any(|(key, _, _)| *key == job.key) {
                        docs.cinematic_forms.retain(|key| *key != job.key);
                    }
                    if key.as_ref() == Some(&job.key) {
                        s.cancel_drag();
                        s.notice = e;
                        if !job.editing {
                            s.key = Some(job.key);
                            s.timeline = None;
                        }
                    }
                }
            }
        }
    }
    let key = editor.open.then(|| active(&docs)).flatten();
    if s.key != key && s.job.is_none() {
        s.parked.retain(|(key, _, _)| docs.documents.iter().any(|doc| key.matches(doc)));
        if key.is_some() {
            let _ = start(&mut s, &docs, None);
        } else {
            s.key = None;
            s.timeline = None;
        }
    }
    let docs = &mut *docs;
    docs.cinematic_forms.retain(|key| docs.documents.iter().any(|doc| key.matches(doc)));
    if s.playing
        && let Some(t) = &s.timeline
    {
        let end = t.film.duration;
        s.cursor = (s.cursor + time.delta_secs()).min(end);
        if s.cursor >= end {
            s.playing = false;
        }
    }
}
pub(super) fn install(app: &mut App) {
    use crate::SceneEditorSystemSet;
    use feathrise_editor_ui::animation_timeline::TimelineViewInputSet;
    app.init_resource::<Studio>()
        .init_resource::<feathrise_editor_core::animation_timeline::DockLayout>()
        .add_message::<PickCinematicClip>()
        .add_message::<feathrise_editor_documents_model::cinematic_export::OpenCinematicExport>()
        .add_systems(Update, controls::capture_input
            .after(bevy::text::apply_text_edits)
            .before(SceneEditorSystemSet::Input))
        .add_systems(Update, drag::prepare
            .in_set(TimelineViewInputSet::Prepare)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(
            Update,
            (
                drag::apply.in_set(TimelineViewInputSet::Apply),
                controls::input,
                controls::picker,
                scene_animation::picker,
            )
                .chain()
                .before(super::interaction::actions)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            sync.after(super::session::drive_tasks)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            (view::mount, view::display, view::form, policy::display)
                .chain()
                .after(super::presentation::sync)
                .in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(PostUpdate, view::dock_target.after(bevy::ui::UiSystems::PostLayout));
    preview::install(app);
    thumbnails::install(app);
    binding::install(app);
}
