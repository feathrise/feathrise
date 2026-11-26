//! 角色状态图沿用文件会话的修订、撤销、保存和关闭事务。

mod edit;
mod preview;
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
use feathrise_scene::character_animation::{ControllerAsset, ControllerDefinition, LayerKind, Value};
use std::{collections::HashMap, sync::Arc};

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
    Parameter(String),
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
struct Studio {
    key: Option<Identity>,
    visual_revision: u64,
    definition: Option<Arc<ControllerDefinition>>,
    asset: Handle<ControllerAsset>,
    job: Option<Job>,
    selected: Option<Selection>,
    layer: LayerKind,
    origin: Vec2,
    zoom: f32,
    gesture: Option<view::Gesture>,
    connection: Option<String>,
    clip_target: Option<(String, crate::ui::file_manager::ProjectMotionTarget)>,
    model_picker: Option<(Identity, u64)>,
    notice: String,
    values: HashMap<String, Value>,
    parameters_revision: u64,
    trigger: Option<String>,
    step: bool,
    playing: bool,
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
            layer: LayerKind::Movement,
            origin: Vec2::splat(24.0),
            zoom: 1.0,
            gesture: None,
            connection: None,
            clip_target: None,
            model_picker: None,
            notice: String::new(),
            values: default(),
            parameters_revision: 0,
            trigger: None,
            step: false,
            playing: false,
        }
    }
}

impl Studio {
    fn redraw(&mut self) { self.visual_revision = self.visual_revision.wrapping_add(1); }

    fn set_preview_value(&mut self, id: &str, value: Value) {
        if self.values.get(id) != Some(&value) {
            self.values.insert(id.to_owned(), value);
            self.parameters_revision = self.parameters_revision.wrapping_add(1);
        }
    }

    fn select(&mut self, selected: Selection) {
        if self.selected.as_ref() != Some(&selected) {
            self.selected = Some(selected);
            self.redraw();
        }
    }

    fn layer(&self) -> Option<&feathrise_scene::character_animation::Layer> {
        self.definition.as_ref()?.layers.iter().find(|layer| layer.kind == self.layer)
    }
}

pub(crate) fn is_path(path: &str) -> bool {
    path.get(path.len().saturating_sub(".animation_controller.json".len())..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".animation_controller.json"))
}

pub(super) fn owns_document(path: &str, mode: ViewMode) -> bool {
    is_path(path) && mode == ViewMode::Preview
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
        let asset = ControllerAsset::new(definition.clone())?;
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
                        studio.definition = Some(prepared.definition);
                        studio.asset = assets.add(prepared.asset);
                        if studio.layer().is_none() { studio.layer = LayerKind::Movement; }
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
        studio.connection = None;
        studio.gesture = None;
        studio.values.clear();
        studio.parameters_revision = studio.parameters_revision.wrapping_add(1);
        studio.trigger = None;
        studio.step = false;
        studio.playing = false;
        studio.origin = Vec2::splat(24.0);
        studio.zoom = 1.0;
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
        .add_systems(Update, (view::gestures, view::input, view::picks).chain()
            .before(super::interaction::actions).in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, sync.after(super::session::drive_tasks).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, (view::mount, view::present, preview::apply, view::feedback).chain()
            .after(super::presentation::sync).in_set(SceneEditorSystemSet::Presentation));
}
