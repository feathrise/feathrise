//! 当前场景定位真实摆放，其他场景定位主文件引用节点。两者共用树展开、版本核对和真实行激活。
use super::*;
use bevy::{ecs::system::SystemParam, input_focus::InputFocus, text::EditableText,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready}};
use feathrise_editor_core::{EditorTextInputGuard, PresetWorkspaceState, PresetWorkspaceTab, SceneEditorNumericScrubMouseGuard};
use feathrise_editor_documents_model::{
    project_search::{LocateMissingAsset, MissingAssetIssue, MissingAssetReport, MissingAssetStatus, MissingSourceVersion},
    components::DocumentSource, session::DocumentState, ui_layout::input_pending,
};
use feathrise_editor_project_browser_model::file_operations::FileEntryStamp;
use crate::{
    resources::EditorAssetCatalog,
    ui::{asset_preview::{AnimationEditorState, AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, opening},
        input_ownership::EditorModals, scene_documents::{SceneDocuments, SceneMeshGate, activate_tab}},
};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

#[derive(Resource, Clone)]
struct Request {
    scene: SceneId,
    ticket: u64,
    row: usize,
    rows: Weak<[MissingAssetIssue]>,
    document: Option<Arc<()>>,
}

pub(super) struct Location {
    request: Request,
    target: Target,
    checking: Option<Verification>,
}

enum Target { Scene(u64), File(u64) }

#[cfg(feature = "validation")]
impl TreeReveal {
    /// 只读原定位链。验收超时要区分切换场景、等待行池、核对来源和真实行点击。
    pub(crate) fn issue_stage(&self, world: &World) -> &'static str {
        if world.contains_resource::<Request>() { return "scene"; }
        if self.source.as_ref().is_some_and(|s| s.issue.is_some()) { return "file"; }
        if let Some(request) = self.pending.as_ref().filter(|p| p.issue.is_some()) {
            return if request.inner.is_some() { "row" } else { "entries" };
        }
        if self.activation.as_ref().is_some_and(|(_, p)| p.issue.is_some()) { return "source"; }
        if self.search_click.is_some() { "click" } else { "idle" }
    }
}

#[derive(SystemParam)]
pub(super) struct Context<'w, 's> {
    report: Option<ResMut<'w, MissingAssetReport>>,
    documents: Option<Res<'w, DocumentState>>,
    catalog: Option<Res<'w, EditorAssetCatalog>>,
    session: Option<Res<'w, EditorAuthoringSession>>,
    scenes: Option<Res<'w, SceneDocuments>>,
    mouse: Option<Res<'w, ButtonInput<MouseButton>>>,
    guard: Option<Res<'w, SceneEditorNumericScrubMouseGuard>>,
    ime: Option<Res<'w, EditorTextInputGuard>>,
    focus: Option<Res<'w, InputFocus>>,
    inputs: Query<'w, 's, &'static EditableText>,
    sources: Query<'w, 's, (&'static DocumentSource, &'static EditableText)>,
    window: Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
    modals: EditorModals<'w>,
    mesh: SceneMeshGate<'w>,
}

fn checked<'a>(report: &'a MissingAssetReport, files: &DocumentState, catalog: &EditorAssetCatalog,
    ticket: u64, row: usize) -> Option<&'a MissingAssetIssue> {
    if report.ticket != ticket || !report.locatable(row)
        || report.root != files.root || report.context != catalog.hosted_source.as_ref().map(|s| s.0) { return None; }
    report.rows.get(row)
}

impl Context<'_, '_> {
    fn checked(&self, ticket: u64, row: usize) -> Option<&MissingAssetIssue> {
        checked(self.report.as_deref()?, self.documents.as_deref()?, self.catalog.as_deref()?, ticket, row)
    }

    fn identity(&self, scene: &SceneId) -> Option<&Arc<()>> {
        self.scenes.as_ref()?.sessions.identity(scene)
    }

    fn blocked(&self, editor: &SceneEditorState) -> bool {
        self.modals.blocks_scene_edit(editor) || editor.save_requested
            || self.window.iter().any(|window| !window.focused)
            || self.mouse.as_ref().is_some_and(|m| m.get_pressed().next().is_some())
            || self.ime.as_ref().is_some_and(|ime| ime.block_shortcuts)
            // 其他隐藏表单的回绑定不是用户输入，只保护焦点及仍绑定的中央文档。
            || self.focus.as_ref().and_then(|f| f.get()).and_then(|e| self.inputs.get(e).ok()).is_some_and(input_pending)
            || self.sources.iter().any(|(source, text)| source.key.is_some() && input_pending(text))
            || self.scenes.as_ref().is_some_and(|scenes| scenes.closing.is_some() || scenes.close_requested.is_some())
            || self.session.as_ref().is_some_and(|s| s.saving || s.preset_delete_pending() || self.mesh.pending(s))
    }

    fn interrupted(&self, editor: &SceneEditorState) -> bool {
        // 普通行允许同帧按下再松开，此时按键集合已空。只撤销等待中的定位，保留面板自己的松开帧。
        self.blocked(editor) || self.guard.as_ref().is_some_and(|guard| guard.blocked())
            || self.mouse.as_ref().is_some_and(|mouse| mouse.get_just_pressed().next().is_some())
    }

    fn stale(&mut self, editor: &mut SceneEditorState) {
        // 只从刚核过 ticket、工程和行集合的调用点到达。另一次复查的回执绝不能被旧任务染成过期。
        if let Some(report) = &mut self.report { report.status = MissingAssetStatus::Stale; }
        editor.status = "场景引用已改变或无法定位，请在问题面板查看来源并复查。".into();
    }
}

impl Request {
    fn issue<'a>(&self, context: &'a Context) -> Option<&'a MissingAssetIssue> {
        let report = context.report.as_deref()?;
        if !self.rows.ptr_eq(&Arc::downgrade(&report.rows)) { return None; }
        context.checked(self.ticket, self.row)
    }

    fn same_document(&self, context: &Context) -> bool {
        self.document.as_ref().is_none_or(|before| context.identity(&self.scene).is_some_and(|now| Arc::ptr_eq(before, now)))
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, request.run_if(resource_exists::<Messages<LocateMissingAsset>>)
        .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
        .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, advance.run_if(resource_exists::<Request>)
            .after(super::super::refresh_gltf_browser_cache).before(prepare).in_set(SceneEditorSystemSet::Tasks));
}

fn request(
    mut requests: MessageReader<LocateMissingAsset>, mut commands: Commands,
    mut queued: Local<Option<(Request, Option<SceneId>, Option<u64>)>>,
    mut access: ParamSet<(Context, Option<ResMut<AnimationEditorState>>)>,
    mut editor: ResMut<SceneEditorState>, mut workspace: Option<ResMut<PresetWorkspaceState>>,
    mut reveal: ResMut<TreeReveal>, mut sidebar: ResMut<SceneEditorSidebarState>,
    mut media: ResMut<AssetPreviewWorkspace>, preview: Res<AssetPreviewState>,
    navigation: Res<AssetPreviewNavigation>,
) {
    // SceneMeshGate 要读动画历史。先核输入和来源，再进入原文件打开事务修改动画意图。
    let mut context = access.p0();
    let next = context.report.as_deref().and_then(|r| r.latest_location(requests.read()));
    // 等目录、滚动和核对磁盘期间，用户的下一次输入立即取代旧动作。不能等输入结束再补点。
    let pending = reveal.source.as_ref().and_then(|source| source.issue.as_ref())
        .or_else(|| reveal.pending.as_ref()?.issue.as_ref())
        .or_else(|| reveal.activation.as_ref()?.1.issue.as_ref());
    if next.is_some() || pending.is_some_and(|p| p.request.issue(&context).is_none()
        || !p.request.same_document(&context) || context.interrupted(&editor)) {
        *queued = None;
        commands.remove_resource::<Request>();
        if reveal.source.as_ref().is_some_and(|s| s.issue.is_some()) { reveal.cancel_source(); }
        if reveal.pending.as_ref().is_some_and(|p| p.issue.is_some()) { reveal.pending = None; }
        if reveal.activation.as_ref().is_some_and(|(_, p)| p.issue.is_some()) { reveal.activation = None; }
    }
    let Some(report) = context.report.as_deref() else { requests.clear(); *queued = None; return; };
    if let Some(&LocateMissingAsset { ticket, row }) = next {
        let Some(issue) = context.checked(ticket, row) else { return };
        let Some(scene) = issue.scene.as_ref().and_then(|s| s.scene_id.as_ref())
            .and_then(|s| SceneId::parse(s).ok()) else { return };
        if context.blocked(&editor) {
            editor.status = "请先完成当前输入，再定位场景问题".into();
            return;
        }
        // 浮窗按钮松开帧仍属于面板。只预约下一帧一次，拒绝穿过后来的模态、输入法或真实拖动。
        let request = Request {
            document: context.identity(&scene).cloned(), scene, ticket, row,
            rows: Arc::downgrade(&report.rows),
        };
        *queued = Some((request, editor.selected_scene_id.clone(), workspace.as_ref().map(|w| w.ui_revision)));
        return;
    }
    let Some((request, from, tab)) = queued.take() else { return };
    if request.issue(&context).is_none() || editor.selected_scene_id != from
        || workspace.as_ref().map(|w| w.ui_revision) != tab { return; }
    if !request.same_document(&context) { context.stale(&mut editor); return; }
    if context.interrupted(&editor) {
        editor.status = "请先完成当前输入，再定位场景问题".into();
        return;
    }
    if editor.selected_scene_id.as_ref() == Some(&request.scene) {
        if let Some(workspace) = workspace.as_deref_mut() && workspace.active_tab != PresetWorkspaceTab::Scene {
            activate_tab(&request.scene, &mut editor, workspace);
        }
        commands.insert_resource(request);
    } else if let (Some(files), Some(workspace), Some(issue)) =
        (context.documents.as_deref(), workspace.as_deref_mut(), request.issue(&context)) {
        // 缺件可能阻止正式首载。只揭示发布该引用的主文件节点，不切换世界或伪造摆放选区。
        let root = files.asset_root().to_owned();
        let path = issue.source.clone();
        if files.file_writes.blocks(&root.join(&path)) {
            editor.status = "场景引用已改变或无法定位，请在问题面板查看来源并复查。".into();
            return;
        }
        let mut animation = access.p1();
        if dirty(&root, &path, animation.as_deref()) {
            editor.status = "场景引用已改变或无法定位，请在问题面板查看来源并复查。".into();
            return;
        }
        let tab = match opening::open_media(&mut media, workspace, &path, &preview, &navigation, animation.as_deref_mut()) {
            Ok(tab) => tab,
            Err(reason) => { editor.status = reason; return; }
        };
        sidebar.reveal_asset_properties();
        sidebar.navigator = crate::ui::sidebars::EditorNavigatorTab::SceneTree;
        reveal.open_source(&root, &path, tab, None, false, None);
        editor.selected_asset = Some(path);
        let location = Location { request, target: Target::File(tab), checking: None };
        reveal.source.as_mut().unwrap().issue = Some(location);
    }
}

fn advance(mut commands: Commands, pending: Res<Request>, mut context: Context,
    mut editor: ResMut<SceneEditorState>, mut sidebar: ResMut<SceneEditorSidebarState>,
    browser: Res<EditorGltfBrowserState>, mut reveal: ResMut<TreeReveal>) {
    let Some(issue) = pending.issue(&context).filter(|_| !context.interrupted(&editor)) else {
        commands.remove_resource::<Request>();
        return;
    };
    let draft = context.session.as_ref().and_then(|s| s.draft.as_ref());
    if editor.selected_scene_id.as_ref() != Some(&pending.scene)
        || !draft.is_some_and(|d| d.scene_id == pending.scene) {
        commands.remove_resource::<Request>();
        return;
    }
    if !pending.same_document(&context) {
        context.stale(&mut editor);
        commands.remove_resource::<Request>();
        return;
    }
    if !browser.document_selection_ready(&pending.scene) { return; }
    commands.remove_resource::<Request>();
    let draft = draft.unwrap();
    let session = context.session.as_ref().unwrap();
    let id = issue.scene.as_ref().and_then(|s| s.placement_id.as_deref());
    // 磁盘检查不代替草稿。实际文件、摆放 ID 和对应字段三者必须仍然一致。
    let found = id.and_then(|id| browser.placement_record_index(id, session.placement_structure_revision))
        .and_then(|i| draft.placements.placements.get(i))
        .filter(|r| Some(r.id.as_str()) == id && draft.placements_path() == issue.source && match issue.field.as_str() {
            "/asset_path" => r.asset_path == issue.path,
            "/asset_target/animation_controller" => r.asset_target.animation_controller() == Some(issue.path.as_str()),
            _ => false,
        });
    let Some(record) = found else {
        context.stale(&mut editor);
        return;
    };
    sidebar.navigator = crate::ui::sidebars::EditorNavigatorTab::SceneTree;
    reveal.find(Some(pending.scene.clone()), TreeTarget::Placement { id: record.id.clone(), mesh: None });
    if let Some(request) = reveal.pending.as_mut() {
        let ticket = Request { document: context.identity(&pending.scene).cloned(), ..pending.clone() };
        request.issue = Some(Location { request: ticket, target: Target::Scene(session.revision), checking: None });
    }
}

struct Verification {
    task: Task<bool>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Verification {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

/// 与项目搜索只比对首个 JSON 块（含填充），不读取 BIN。摘要计算完成后重验路径对应的实际文件。
async fn current_file(root: PathBuf, source: String, version: MissingSourceVersion, cancel: Arc<AtomicBool>) -> Result<bool, String> {
    use feathrise_editor_scene_files::content::{open_asset, read_json_file};
    let mut file = open_asset(&root, &source)?;
    let before = file.metadata().map_err(|e| e.to_string())?;
    let stamp = FileEntryStamp::from_metadata(Some(&before));
    let bytes = read_json_file(&mut file, &cancel)?;
    drop(file);
    // 公共目录读取也接受纯文本 glTF。裸 JSON 即使字节相同也不能顶替原来的场景 GLB。
    if before.len() == bytes.len() as u64 { return Ok(false); }
    let digest = AsyncComputeTaskPool::get().spawn(async move { MissingSourceVersion::scene_json(&bytes) }).await;
    if digest != version || cancel.load(Ordering::Acquire) { return Ok(false); }
    let after = open_asset(&root, &source)?.metadata().map_err(|e| e.to_string())?;
    Ok(stamp.matches(&after) && before.modified().ok() == after.modified().ok() && before.len() == after.len())
}

fn dirty(root: &Path, path: &str, animation: Option<&AnimationEditorState>) -> bool {
    animation.is_some_and(|a| a.sessions.get(&root.join(path)).is_some_and(|s| s.dirty()))
}

impl Location {
    /// 磁盘可能已换版而同名文件标签还在用旧目录。核对发布目录摘要和原摆放 ID，不能只比行号。
    pub(super) fn file_row(&self, index: &crate::ui::gltf_browser::content::Index) -> Option<usize> {
        let rows = self.request.rows.upgrade()?;
        let issue = rows.get(self.request.row)?;
        let MissingSourceVersion::SceneGlb(hash) = issue.version else { return None; };
        let reference = issue.scene.as_ref()?;
        if !index.disk_summary.as_ref()?.matches_json(&hash)
            || index.node_info(reference.node)?.placement_id.as_ref()? != reference.placement_id.as_ref()? {
            return None;
        }
        index.node_row(reference.node)
    }

    pub(super) fn owns_file(&self, context: &Context, view: &TreeView, browser: &EditorGltfBrowserState) -> bool {
        let Target::File(tab) = self.target else { return true; };
        let Some(issue) = self.request.issue(context) else { return false; };
        let files = context.documents.as_deref().unwrap();
        view.owns_source_tab(files.asset_root(), &issue.source, tab)
            && !files.file_writes.blocks(&files.asset_root().join(&issue.source))
            && !dirty(files.asset_root(), &issue.source, view.animation.as_deref())
            && view.ready_index(browser).and_then(|index| self.file_row(index)).is_some()
    }

    /// 展开、滚动和虚拟行生成可能跨帧。等真正准备激活时再核一次来源，等待时仍可被新选择替代。
    pub(super) fn adoptable(&mut self, context: &mut Context, editor: &mut SceneEditorState) -> Option<bool> {
        let Some(issue) = self.request.issue(context) else { return Some(false) };
        if context.interrupted(editor)
            || matches!(self.target, Target::Scene(_)) && editor.selected_scene_id.as_ref() != Some(&self.request.scene) {
            editor.status = "当前输入或场景已更换，请重新定位场景问题".into();
            return Some(false);
        }
        if !self.request.same_document(context) || matches!(self.target, Target::Scene(revision) if !context.session.as_ref().is_some_and(|session|
            revision == session.revision && session.draft.as_ref().is_some_and(|draft| draft.scene_id == self.request.scene)))
        {
            context.stale(editor);
            return Some(false);
        }
        if let Some(check) = &mut self.checking {
            let valid = check_ready(&mut check.task)?;
            if !valid { context.stale(editor); }
            return Some(valid);
        }
        let root = context.report.as_ref().unwrap().root.clone();
        let source = issue.source.clone();
        let version = issue.version;
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let task = IoTaskPool::get().spawn(async move { current_file(root, source, version, signal).await.unwrap_or(false) });
        self.checking = Some(Verification { task, cancel });
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{ecs::system::SystemState, tasks::TaskPool};
    use feathrise_editor_documents_model::project_search::SceneReference;
    use feathrise_editor_assets::glb_metadata::{split_json, write_json_prefix};
    use std::{fs, time::{Duration, Instant}};

    fn fixture() -> App {
        let mut app = App::new();
        let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let scene = draft.scene_id.clone();
        let documents = DocumentState::default();
        let report = MissingAssetReport {
            ticket: 7, root: documents.root.clone(), status: MissingAssetStatus::Complete,
            rows: Arc::from([MissingAssetIssue {
                source: "scene.glb".into(), version: MissingSourceVersion::scene_json(b"{}"),
                path: "models/gate.glb".into(), reason: "文件缺失", field: "/asset_path".into(),
                line: 1, column: 1, stale: false, scene: Some(SceneReference {
                    scene_id: Some(scene.0.clone()), node: 1, placement_id: Some("gate".into()),
                }),
            }]),
            ..default()
        };
        app.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene), ..default() })
            .insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() })
            .insert_resource(PresetWorkspaceState { active_tab: PresetWorkspaceTab::AssetPreview, ..default() })
            .insert_resource(documents).insert_resource(report).init_resource::<EditorAssetCatalog>()
            .init_resource::<TreeReveal>().init_resource::<EditorTextInputGuard>()
            .init_resource::<SceneEditorSidebarState>().init_resource::<AssetPreviewWorkspace>()
            .init_resource::<AssetPreviewState>().init_resource::<AssetPreviewNavigation>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>().init_resource::<ButtonInput<MouseButton>>()
            .add_message::<LocateMissingAsset>().add_systems(Update, request);
        app
    }

    fn release(app: &mut App) {
        let mut guard = app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>();
        guard.floating_panel_hovered = true;
        guard.advance(true, true, false);
        guard.advance(false, false, true);
        app.world_mut().write_message(LocateMissingAsset { ticket: 7, row: 0 });
        app.update();
        assert!(!app.world().contains_resource::<Request>());
        let mut guard = app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>();
        guard.floating_panel_hovered = false;
        guard.advance(false, false, false);
    }

    #[test]
    fn diagnostic_release_waits_one_quiet_frame_then_reactivates_the_open_scene() {
        let mut app = fixture();
        release(&mut app);
        assert_eq!(app.world().resource::<PresetWorkspaceState>().active_tab, PresetWorkspaceTab::AssetPreview);
        app.update();
        assert!(app.world().contains_resource::<Request>());
        assert_eq!(app.world().resource::<PresetWorkspaceState>().active_tab, PresetWorkspaceTab::Scene);
        assert!(app.world().resource::<SceneEditorState>().pending_scene_transition.is_none());
    }

    #[test]
    fn a_text_target_supersedes_a_queued_or_loading_scene_from_the_same_check() {
        for started in [false, true] {
            let mut app = fixture();
            {
                let mut report = app.world_mut().resource_mut::<MissingAssetReport>();
                let scene = report.rows[0].clone();
                let text = MissingAssetIssue { source: "gate.json".into(), scene: None,
                    version: MissingSourceVersion::Disk([0; 32]), ..scene.clone() };
                report.rows = Arc::from([scene, text]);
            }
            release(&mut app);
            if started {
                app.update();
                assert!(app.world().contains_resource::<Request>());
            }
            app.world_mut().write_message(LocateMissingAsset { ticket: 7, row: 1 });
            app.update();
            app.update();
            assert!(!app.world().contains_resource::<Request>());
            if !started {
                assert_eq!(app.world().resource::<PresetWorkspaceState>().active_tab, PresetWorkspaceTab::AssetPreview);
            }
        }
    }

    #[test]
    fn late_location_cannot_mask_a_current_click_or_delay_the_quiet_frame() {
        let mut app = fixture();
        for (ticket, row) in [(7, 1), (7, 0), (6, 0)] {
            app.world_mut().write_message(LocateMissingAsset { ticket, row });
        }
        app.update();
        assert!(!app.world().contains_resource::<Request>());
        app.world_mut().write_message(LocateMissingAsset { ticket: 6, row: 0 });
        app.update();
        let request = app.world().resource::<Request>();
        assert_eq!((request.ticket, request.row), (7, 0));
        assert_eq!(app.world().resource::<PresetWorkspaceState>().active_tab, PresetWorkspaceTab::Scene);
    }

    #[test]
    fn missing_model_opens_the_exact_source_node_without_starting_a_scene_transition() {
        let mut app = fixture();
        app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = None;
        let path = "scenes/yard #1/scene.glb";
        Arc::make_mut(&mut app.world_mut().resource_mut::<MissingAssetReport>().rows)[0].source = path.into();
        release(&mut app);
        app.update();
        let editor = app.world().resource::<SceneEditorState>();
        assert!(editor.pending_scene_transition.is_none() && editor.selected_scene_id.is_none());
        assert_eq!(editor.selected_asset.as_deref(), Some(path));
        let source = app.world().resource::<TreeReveal>().source.as_ref().unwrap();
        assert_eq!(source.path, path);
        assert_eq!(source.issue.as_ref().unwrap().request.row, 0);
        assert_eq!(source.tab, app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id);
    }

    #[test]
    fn file_node_requires_the_original_directory_digest_and_placement() {
        let json = |id: &str, asset: &str| serde_json::to_vec(&serde_json::json!({
            "scenes":[{"nodes":[0,1]}],
            "nodes":[{"name":"同名"},{"name":"同名","extras":{"feathrise_id":id,"asset_path":asset}}]
        })).unwrap();
        let decode = |bytes: &[u8]| crate::ui::gltf_browser::content::decode(bytes, &AtomicBool::new(false)).unwrap();
        let bytes = json("gate", "models/gate.glb");
        let mut app = fixture();
        app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = None;
        Arc::make_mut(&mut app.world_mut().resource_mut::<MissingAssetReport>().rows)[0].version =
            MissingSourceVersion::scene_json(&bytes);
        release(&mut app);
        app.update();
        let location = app.world().resource::<TreeReveal>().source.as_ref().unwrap().issue.as_ref().unwrap();
        let mut index = decode(&bytes);
        assert_eq!(location.file_row(&index).unwrap(), index.node_row(1).unwrap());
        assert!(location.file_row(&decode(&json("gate", "models/yard.glb"))).is_none());
        let mut other = decode(&json("other", "models/gate.glb"));
        other.disk_summary = index.disk_summary.take();
        assert!(location.file_row(&other).is_none());
    }

    #[test]
    fn input_or_another_check_cancels_an_unfinished_file_reveal_permanently() {
        for interruption in 0..5 {
            let mut app = fixture();
            app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = None;
            release(&mut app);
            app.update();
            assert!(app.world().resource::<TreeReveal>().source.is_some());
            match interruption {
                0 => app.world_mut().resource_mut::<MissingAssetReport>().ticket += 1,
                1 => app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = true,
                4 => { app.world_mut().spawn((Window { focused: false, ..default() }, bevy::window::PrimaryWindow)); }
                _ => {
                    let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
                    mouse.press(MouseButton::Left);
                    if interruption == 3 { mouse.release(MouseButton::Left); }
                }
            }
            app.update();
            app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release_all();
            app.update();
            assert!(app.world().resource::<TreeReveal>().source.is_none());
        }
    }

    #[test]
    fn interrupted_or_superseded_location_cannot_open_later() {
        for interruption in 0..5 {
            let mut app = fixture();
            release(&mut app);
            match interruption {
                0 => app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = true,
                1 => app.world_mut().resource_mut::<SceneEditorState>().new_scene_dialog_open = true,
                2 => app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(true, true, false),
                3 => app.world_mut().resource_mut::<MissingAssetReport>().ticket += 1,
                _ => app.world_mut().resource_mut::<PresetWorkspaceState>().activate(PresetWorkspaceTab::AssetPreview),
            }
            app.update();
            app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
            app.world_mut().resource_mut::<SceneEditorState>().new_scene_dialog_open = false;
            app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(false, false, false);
            app.update();
            assert!(!app.world().contains_resource::<Request>());
            assert_eq!(app.world().resource::<PresetWorkspaceState>().active_tab, PresetWorkspaceTab::AssetPreview);
        }
    }

    #[test]
    fn same_size_json_change_at_activation_marks_only_the_original_report_stale() {
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        IoTaskPool::get_or_init(TaskPool::new);
        let root = std::env::temp_dir().join(format!("feathrise-locate-{}", bevy::asset::uuid::Uuid::new_v4().simple()));
        fs::create_dir(&root).unwrap();
        let path = root.join("scene.glb");
        let write = |name: &str| {
            let mut bytes = Vec::new();
            write_json_prefix(&mut bytes, &serde_json::json!({"asset":{"version":"2.0"},"nodes":[{"name":name}]}), 0).unwrap();
            fs::write(&path, &bytes).unwrap();
            MissingSourceVersion::scene_json(split_json(&bytes).unwrap().0)
        };
        let version = write("gate-A");
        let mut app = fixture();
        app.world_mut().resource_mut::<DocumentState>().root = root.clone();
        {
            let mut report = app.world_mut().resource_mut::<MissingAssetReport>();
            report.root = root.clone();
            Arc::make_mut(&mut report.rows)[0].version = version;
        }
        release(&mut app);
        app.update();
        let request = app.world_mut().remove_resource::<Request>().unwrap();
        let mut state = SystemState::<(Context<'static, 'static>, ResMut<'static, SceneEditorState>)>::new(app.world_mut());
        let poll = |app: &mut App, state: &mut SystemState<(Context<'static, 'static>, ResMut<'static, SceneEditorState>)>, location: &mut Location| {
            let (mut context, mut editor) = state.get_mut(app.world_mut()).unwrap();
            location.adoptable(&mut context, &mut editor)
        };
        for valid in [true, false] {
            let mut location = Location { request: request.clone(), target: Target::Scene(0), checking: None };
            if !valid { write("gate-B"); }
            assert_eq!(poll(&mut app, &mut state, &mut location), None);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(actual) = poll(&mut app, &mut state, &mut location) {
                    assert_eq!(actual, valid);
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
        }
        assert_eq!(app.world().resource::<MissingAssetReport>().status, MissingAssetStatus::Stale);
        app.world_mut().resource_mut::<MissingAssetReport>().status = MissingAssetStatus::Complete;
        let mut late = Location { request, target: Target::File(1), checking: None };
        assert_eq!(poll(&mut app, &mut state, &mut late), None);
        app.world_mut().resource_mut::<MissingAssetReport>().ticket += 1;
        assert_eq!(poll(&mut app, &mut state, &mut late), Some(false));
        assert_eq!(app.world().resource::<MissingAssetReport>().status, MissingAssetStatus::Complete);
        drop(late);
        let _ = fs::remove_dir_all(root);
    }
}
