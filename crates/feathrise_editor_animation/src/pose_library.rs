//! 工程姿势库。原 GLB 只接收作者明确应用的姿势键，浏览、命名和删除只更新工程作者资料。

use super::{
    components::LibraryAction,
    data::AnimationDocument,
    preview::sampled_pose,
    resources::{AnimationDocumentVersion, AnimationEditorState, PendingAction, Session},
    types::{Command, PoseDraft},
};
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
};
use feathrise_editor_animation_model::host::{AnimationHost, AnimationProjectIdentity};
use feathrise_editor_assets::files::{
    atomic_create, bytes_hash, destination_hash, edit_json_bytes, encode_json_bytes,
    read_json_for_edit, replace_confirmed,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
struct Catalog {
    entries: Vec<(String, Arc<Value>)>,
    baseline: Option<String>,
}

/// 另存姿势和复制共用同一份点击时快照。文档及已摆好的骨骼以 Arc 共享，
/// 仅在后台合并当前帧的曲线采样与尚未插帧的局部姿势。
struct PoseFrame {
    document: Arc<AnimationDocument>,
    clip: usize,
    time: f32,
    draft: Option<PoseDraft>,
}

impl PoseFrame {
    fn snapshot(session: &Session) -> Self {
        Self {
            document: session.document.clone(),
            clip: session.clip,
            time: session.position,
            draft: session.pose.clone(),
        }
    }

    fn capture(self) -> Result<Arc<Value>, String> {
        let clip = self.document.clips.get(self.clip).ok_or("片段已变化")?;
        let local = sampled_pose(
            &self.document.nodes,
            &clip.channels,
            self.time,
            self.draft.as_ref(),
        );
        self.document.capture_pose(&local).map(Arc::new)
    }
}

enum Operation {
    Load,
    Store(String, PoseFrame),
    Rename(String),
    Delete,
}

enum Completion {
    Catalog(Catalog, Result<usize, String>),
    Copy {
        project: AnimationProjectIdentity,
        source: PathBuf,
        version: AnimationDocumentVersion,
        result: Result<Arc<Value>, String>,
    },
    Retired,
}

#[derive(Resource, Default)]
pub(super) struct PoseLibrary {
    root: Option<PathBuf>,
    catalog: Catalog,
    selected: usize,
    pub confirming: bool,
    #[cfg(feature = "validation")]
    completed: u64,
    #[cfg(feature = "validation")]
    copies: u64,
    // 只包含骨架快照，不持有源 GLB。切换兼容动作或标签仍可用，跨工程代次不能粘贴。
    clipboard: Option<(AnimationProjectIdentity, Arc<Value>)>,
    task: Option<Task<Completion>>,
}

/// 只在后台核对实际目录。姿势名称是 JSON 中的数据，不参与拼接文件路径。
fn destination(root: &Path) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let parent = root.join(".feathrise");
    let path = parent.join("poses.json");
    for item in [&parent, &path] {
        if item.try_exists().map_err(|e| e.to_string())?
            && item.canonicalize().map_err(|e| e.to_string())? != *item
        {
            return Err("姿势库目录或文件不能经链接跳转".into());
        }
    }
    Ok(path)
}

impl Catalog {
    fn load(path: &Path) -> Result<Self, String> {
        let Some((mut value, bytes)) = read_json_for_edit::<Value>(path, "姿势库")? else {
            return Ok(Self::default());
        };
        let baseline = bytes_hash(&bytes);
        if value["version"] != 1 || baseline != destination_hash(path)? {
            return Err("姿势库版本不支持或内容已变化，请刷新".into());
        }
        let rows: Vec<(String, Value)> =
            serde_json::from_value(value["poses"].take()).map_err(|e| e.to_string())?;
        let mut names = HashSet::new();
        if rows
            .iter()
            .any(|(name, pose)| name.trim().is_empty() || !names.insert(name) || !pose.is_array())
        {
            return Err("姿势库包含重名、空名称或无效姿势".into());
        }
        Ok(Self {
            baseline: Some(baseline),
            entries: rows
                .into_iter()
                .map(|(name, pose)| (name, Arc::new(pose)))
                .collect(),
        })
    }

    fn execute(
        &mut self,
        root: &Path,
        selected: usize,
        operation: Operation,
    ) -> Result<usize, String> {
        let path = destination(root)?;
        if matches!(operation, Operation::Load) {
            *self = Self::load(&path)?;
            return Ok(selected.min(self.entries.len().saturating_sub(1)));
        }
        let mut entries = self.entries.clone();
        let selected = match operation {
            Operation::Load => unreachable!(),
            Operation::Store(mut name, frame) => {
                if name.is_empty() {
                    let names: HashSet<_> = entries.iter().map(|(name, _)| name.as_str()).collect();
                    name = (1..)
                        .map(|i| format!("姿势 {i}"))
                        .find(|s| !names.contains(s.as_str()))
                        .unwrap();
                }
                if entries.iter().any(|(n, _)| n == &name) {
                    return Err("已有同名姿势，请换一个名称".into());
                }
                entries.push((name, frame.capture()?));
                entries.len() - 1
            }
            Operation::Rename(name) => {
                if name.is_empty() || entries.iter().any(|(n, _)| n == &name) {
                    return Err("请填写未使用的姿势名".into());
                }
                entries.get_mut(selected).ok_or("未选择姿势")?.0 = name;
                selected
            }
            Operation::Delete => {
                if selected >= entries.len() {
                    return Err("未选择姿势".into());
                }
                entries.remove(selected);
                selected.min(entries.len().saturating_sub(1))
            }
        };
        // 保存前再次核对作者看到的磁盘版本，跨窗口重名或外部修改都不覆盖，失败时继续显示原列表。
        let rows: Vec<_> = entries
            .iter()
            .map(|(name, value)| (name, value.as_ref()))
            .collect();
        let checked = || destination(root).map(|_| ());
        let bytes = if let Some(baseline) = &self.baseline {
            // 仅替换姿势表。目录扩展和未触及的姿势词元仍来自点击时确认的那版文件。
            let (mut data, original) = read_json_for_edit::<Value>(&path, "姿势库")?.ok_or("姿势库已移除，请刷新")?;
            if bytes_hash(&original) != *baseline {
                return Err("姿势库内容已变化，请刷新".into());
            }
            data["poses"] = json!(rows);
            let bytes = edit_json_bytes(&path, &original, &data)?;
            replace_confirmed(&path, &bytes, baseline, checked)?;
            bytes
        } else {
            let bytes = encode_json_bytes(&path, &json!({"version":1, "poses":rows}))?;
            atomic_create(&path, &bytes, checked)?;
            bytes
        };
        // 不把提交之后别的作者刚写的版本登记成自己的下一次覆盖凭据。
        let written = bytes_hash(&bytes);
        if destination_hash(&path)? != written {
            return Err("姿势库保存后已变化，请刷新".into());
        }
        self.baseline = Some(written);
        self.entries = entries;
        Ok(selected)
    }
}

impl PoseLibrary {
    #[cfg(feature = "validation")]
    pub fn confirmed_entry(&self) -> Option<(u64, &str)> {
        Some((
            self.completed,
            self.catalog.entries.get(self.selected)?.0.as_str(),
        ))
    }

    #[cfg(feature = "validation")]
    pub fn copied_pose(&self) -> Option<(u64, usize)> {
        if self.task.is_some() {
            return None;
        }
        Some((self.copies, self.clipboard.as_ref()?.1.as_array()?.len()))
    }

    pub fn summary(&self, locale: feathrise_editor_ui::localization::EditorLocale) -> String {
        if self.task.is_some() {
            return locale.text("animation.pose.processing").into();
        }
        self.catalog.entries.get(self.selected).map_or_else(
            || locale.text("animation.pose.empty").into(),
            |(name, _)| {
                format!(
                    "{}/{}  {name}",
                    self.selected + 1,
                    self.catalog.entries.len()
                )
            },
        )
    }

    pub fn enabled(&self, action: LibraryAction, draft: bool) -> bool {
        use LibraryAction::*;
        self.task.is_none()
            && match action {
                Copy => true,
                Paste => !draft && self.clipboard.is_some(),
                _ if self.root.is_none() => false,
                Previous => self.selected > 0,
                Next => self.selected + 1 < self.catalog.entries.len(),
                Save | Refresh => true,
                Apply | Delete | Rename => {
                    self.selected < self.catalog.entries.len() && (action != Apply || !draft)
                }
            }
    }

    fn start(&mut self, operation: Operation) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut catalog = std::mem::take(&mut self.catalog);
        let selected = self.selected;
        self.task = Some(IoTaskPool::get().spawn(async move {
            let result = catalog.execute(&root, selected, operation);
            Completion::Catalog(catalog, result)
        }));
    }

    // 大骨架的 JSON 释放也会遍历所有节点，复用同一个后台槽，不能每次复制再派生游离任务。
    fn retire(&mut self, pose: Arc<Value>) {
        self.task = Some(AsyncComputeTaskPool::get().spawn(async move {
            drop(pose);
            Completion::Retired
        }));
    }

    pub fn operate(
        &mut self,
        state: &mut AnimationEditorState,
        action: LibraryAction,
        name: &str,
        project: Option<&AnimationProjectIdentity>,
    ) {
        use LibraryAction::*;
        let Some(session) = state.current() else {
            return;
        };
        if !state.editable()
            || state.retargeting()
            || state.busy()
            || !session.show_pose_library
            || !self.enabled(action, session.pose.is_some())
        {
            return;
        }
        let Some(source) = state.author_path() else {
            return;
        };
        if matches!(action, Copy | Paste) && project.and_then(|p| p.origin(source)).is_none() {
            state.status = "请在当前工程中打开可编辑的动作".into();
            return;
        }
        let confirmed = std::mem::take(&mut self.confirming);
        match action {
            Previous => self.selected -= 1,
            Next => self.selected += 1,
            Apply | Paste => {
                let pose = if action == Paste {
                    let Some((owner, pose)) = &self.clipboard else {
                        return;
                    };
                    if Some(owner) != project {
                        return;
                    }
                    pose.clone()
                } else {
                    self.catalog.entries[self.selected].1.clone()
                };
                // 和「应用插帧」共用后台节点映射、整组关键帧校验、历史以及显式保存。
                state.pending = Some(PendingAction::Command(Command::ApplyStoredPose {
                    clip: session.clip,
                    time: session.position,
                    pose,
                }));
                state.playing = false;
            }
            Save | Copy => {
                let frame = PoseFrame::snapshot(session);
                if action == Copy {
                    let project = project.expect("已核对工程来源").clone();
                    let version = AnimationDocumentVersion::capture(session);
                    let source = source.to_owned();
                    self.task = Some(AsyncComputeTaskPool::get().spawn(async move {
                        Completion::Copy {
                            project,
                            source,
                            version,
                            result: frame.capture(),
                        }
                    }));
                    state.status = "正在复制当前姿势".into();
                } else {
                    self.start(Operation::Store(name.trim().into(), frame));
                }
                state.playing = false;
            }
            Refresh => self.start(Operation::Load),
            Rename => self.start(Operation::Rename(name.trim().into())),
            Delete if confirmed => self.start(Operation::Delete),
            Delete => {
                self.confirming = true;
                state.status = "再次点击确认删除当前工程中的此姿势".into();
            }
        }
        state.changed();
    }
}

pub(super) fn poll(
    mut library: ResMut<PoseLibrary>,
    mut state: ResMut<AnimationEditorState>,
    host: Res<AnimationHost>,
) {
    let current = host.project_identity.as_ref();
    if let Some(completion) = library.task.as_mut().and_then(check_ready) {
        library.task = None;
        match completion {
            Completion::Catalog(catalog, result) => {
                library.catalog = catalog;
                match result {
                    Ok(index) => {
                        library.selected = index;
                        #[cfg(feature = "validation")]
                        {
                            library.completed += 1;
                        }
                        state.status = "工程姿势库已更新".into();
                    }
                    Err(error) => state.status = format!("姿势库：{error}"),
                }
            }
            Completion::Copy {
                project,
                source,
                version,
                result,
            } => {
                // 复制的是按下时的姿势，允许切换播放帧或动作。重开同名文件或工程后旧结果无权发布。
                let valid = Some(&project) == current
                    && state
                        .sessions
                        .get(&source)
                        .is_some_and(|s| version.matches(s));
                let active = state.author_path() == Some(source.as_path());
                match result {
                    Ok(pose) if valid => {
                        if let Some((_, old)) = library.clipboard.replace((project, pose)) {
                            library.retire(old);
                        }
                        #[cfg(feature = "validation")]
                        {
                            library.copies += 1;
                        }
                        if active {
                            state.status = "已复制姿势，定位到目标帧后粘贴".into();
                        }
                    }
                    Ok(stale) => library.retire(stale),
                    Err(error) if active && valid => {
                        state.status = format!("复制姿势失败，{error}")
                    }
                    Err(_) => {}
                }
            }
            Completion::Retired => {}
        }
        state.changed();
    }
    if library.task.is_none()
        && library
            .clipboard
            .as_ref()
            .is_some_and(|(owner, _)| Some(owner) != current)
        && let Some((_, expired)) = library.clipboard.take()
    {
        library.retire(expired);
        state.changed();
    }
    if !state.editable() || !state.current().is_some_and(|s| s.show_pose_library) {
        if library.confirming {
            library.confirming = false;
        }
        return;
    }
    if library.task.is_none()
        && library.root.is_none()
        && let Some(paths) = feathrise_editor_core::editor_project_paths()
    {
        library.root = Some(paths.project_root().to_owned());
        library.start(Operation::Load);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        components::{AnimationAction, AnimationButton},
        control,
        data::tests::{TemporaryDirectory, test_scene},
        drive,
        editor_tests::{app_context, queue},
        kinematics_tests::legs,
        types::PoseProperty,
    };
    use feathrise_editor_animation_model::media::AssetPreviewState;
    use feathrise_editor_ui::EditorButtonClick;
    use std::time::{Duration, Instant};

    fn activate(app: &mut App, name: &str, document: AnimationDocument, clip: usize) {
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        let path = host.asset_root.join(name);
        host.selected_asset = Some(name.into());
        app.world_mut()
            .resource_mut::<AssetPreviewState>()
            .selected_path = Some(name.into());
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let mut session = Session::new(document);
        session.select_clip(clip);
        session.show_pose_library = true;
        state.active = Some(path.clone());
        state.sessions.insert(path, session);
        assert!(state.select_current_clip() && state.enter_animation_edit());
    }

    fn clipboard_app(root: &Path) -> App {
        let (mut app, _, _) = app_context();
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.asset_root = root.into();
        host.project_identity = Some(AnimationProjectIdentity {
            asset_root: root.into(),
            context: Some(1),
        });
        app.insert_resource(PoseLibrary {
            root: Some(root.into()),
            ..default()
        })
        .add_systems(Update, (control::input, drive::drive, poll).chain());
        activate(&mut app, "source.glb", legs(), 0);
        app
    }

    // 实际按钮事件触发点按，不依赖姿势名输入框。只在测试调度器中等待后台任务结束。
    fn click(app: &mut App, operation: LibraryAction) {
        let binding = app.world().resource::<AnimationEditorState>().revision;
        let button = app
            .world_mut()
            .spawn((
                AnimationButton {
                    action: AnimationAction::Library(operation),
                    binding,
                },
                EditorButtonClick::triggered(),
            ))
            .id();
        app.update();
        app.world_mut().entity_mut(button).despawn();
        finish(app);
    }

    fn finish(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<PoseLibrary>().task.is_some()
            || app.world().resource::<AnimationEditorState>().busy()
        {
            assert!(Instant::now() < deadline, "姿势命令没有在测试时限内结束");
            app.update();
            std::thread::yield_now();
        }
    }

    #[test]
    fn pose_clipboard_captures_a_draft_without_saving_and_pastes_into_another_file_in_one_edit() {
        let root = TemporaryDirectory::new();
        let mut app = clipboard_app(&root.0);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.seek(0.37);
        let mut knee = state.current().unwrap().document.nodes[2].rest_transform();
        knee.rotation = Quat::from_rotation_x(0.75);
        state
            .current_mut()
            .unwrap()
            .set_pose(2, knee, PoseProperty::Rotation);
        let keys = Arc::new(crate::types::Clipboard {
            source: state.author_path().unwrap().into(),
            source_identity: Arc::new(()),
            origin: 0.37,
            keys: Vec::new(),
        });
        state.clipboard = Some(keys.clone());
        click(&mut app, LibraryAction::Copy);
        let library = app.world().resource::<PoseLibrary>();
        assert!(library.clipboard.is_some() && library.catalog.entries.is_empty());
        assert!(!root.0.join(".feathrise/poses.json").exists());
        assert!(!library.enabled(LibraryAction::Paste, true));
        click(&mut app, LibraryAction::Paste);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!(session.cursor, 0);
        assert_eq!(
            session.pose.as_ref().unwrap().get(2).unwrap().transform,
            knee
        );
        assert!(state.revert_temporary_pose());

        let mut target = legs();
        target.clips.push(target.create_clip().unwrap());
        activate(&mut app, "target.glb", target, 1);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.seek(0.5);
        let before = state.document_snapshot().unwrap();
        click(&mut app, LibraryAction::Paste);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert!(
            Arc::ptr_eq(state.clipboard.as_ref().unwrap(), &keys),
            "关键帧剪贴板应独立保留"
        );
        assert_eq!(session.cursor, 1, "{}", state.status);
        assert_eq!(session.document.clips[0].channels, before.clips[0].channels);
        let pose = sampled_pose(
            &session.document.nodes,
            &session.document.clips[1].channels,
            0.5,
            None,
        );
        assert!(pose[2].rotation.abs_diff_eq(knee.rotation, 1e-5));
        assert!(
            pose[0]
                .translation
                .abs_diff_eq(Vec3::new(0.11, 1.93, 0.02), 1e-5)
        );
        let pasted = session.document.clone();
        queue(&mut app, PendingAction::Undo);
        let current = |app: &App| {
            app.world()
                .resource::<AnimationEditorState>()
                .document_snapshot()
                .unwrap()
        };
        assert_eq!(current(&app).clips[1].channels, before.clips[1].channels);
        queue(&mut app, PendingAction::Redo);
        assert_eq!(current(&app).clips[1].channels, pasted.clips[1].channels);
    }

    #[test]
    fn pose_clipboard_errors_leave_both_the_previous_copy_and_the_target_unchanged() {
        let root = TemporaryDirectory::new();
        let mut app = clipboard_app(&root.0);
        click(&mut app, LibraryAction::Paste);
        assert_eq!(
            app.world()
                .resource::<AnimationEditorState>()
                .current()
                .unwrap()
                .cursor,
            0
        );
        click(&mut app, LibraryAction::Copy);
        let copied = |app: &App| {
            app.world()
                .resource::<PoseLibrary>()
                .clipboard
                .as_ref()
                .unwrap()
                .1
                .clone()
        };
        let original = copied(&app);
        app.world_mut()
            .resource_mut::<AnimationEditorState>()
            .current_mut()
            .unwrap()
            .set_pose(
                1,
                Transform::from_translation(Vec3::NAN),
                PoseProperty::Translation,
            );
        click(&mut app, LibraryAction::Copy);
        assert!(Arc::ptr_eq(&original, &copied(&app)));
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .status
                .contains("复制姿势失败")
        );
        assert!(
            app.world_mut()
                .resource_mut::<AnimationEditorState>()
                .revert_temporary_pose()
        );
        let mut different = test_scene(&json!({
            "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
            "nodes":[{"name":"OtherRoot"}], "skins":[{"joints":[0],"skeleton":0}]
        }));
        different.clips.push(different.create_clip().unwrap());
        activate(&mut app, "other.glb", different, 0);
        let before = app
            .world()
            .resource::<AnimationEditorState>()
            .document_snapshot()
            .unwrap();
        click(&mut app, LibraryAction::Paste);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.status.contains("Hips"), "{}", state.status);
        assert!(Arc::ptr_eq(&before, &state.current().unwrap().document));
        assert!(state.current().unwrap().history.is_empty());
        assert!(Arc::ptr_eq(&original, &copied(&app)));
    }

    #[test]
    fn pose_clipboard_rejects_a_late_copy_after_reopening_the_source_or_switching_project() {
        let root = TemporaryDirectory::new();
        let mut app = clipboard_app(&root.0);
        click(&mut app, LibraryAction::Copy);
        let original = app
            .world()
            .resource::<PoseLibrary>()
            .clipboard
            .as_ref()
            .unwrap()
            .1
            .clone();
        for change_project in [false, true] {
            // 在完成轮询前切换身份，即使后台计算已结束也不得认领旧结果。
            app.world_mut()
                .resource_scope(|world, mut library: Mut<PoseLibrary>| {
                    let project = world.resource::<AnimationHost>().project_identity.clone();
                    library.operate(
                        &mut world.resource_mut::<AnimationEditorState>(),
                        LibraryAction::Copy,
                        "",
                        project.as_ref(),
                    );
                    assert!(library.task.is_some() && !library.enabled(LibraryAction::Copy, false));
                });
            if change_project {
                app.world_mut()
                    .resource_mut::<AnimationHost>()
                    .project_identity
                    .as_mut()
                    .unwrap()
                    .context = Some(2);
            } else {
                activate(&mut app, "source.glb", legs(), 0);
            }
            finish(&mut app);
            let library = app.world().resource::<PoseLibrary>();
            if change_project {
                assert!(library.clipboard.is_none());
            } else {
                assert!(Arc::ptr_eq(
                    &original,
                    &library.clipboard.as_ref().unwrap().1
                ));
            }
        }
    }

    #[test]
    fn pose_rename_keeps_source_extensions_and_rejects_unknown_versions_or_duplicate_fields() {
        let root = TemporaryDirectory::new();
        let path = destination(&root.0).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let source = concat!(
            "\u{feff}", r#"{"version":1,"vendor":{"ticket":18446744073709551615999},"#,
            r#""poses":[["原名",[{"extra":18446744073709551615999}]]]}"#,
        );
        std::fs::write(&path, source).unwrap();
        let mut catalog = Catalog::load(&path).unwrap();
        catalog.execute(&root.0, 0, Operation::Rename("新名".into())).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with('\u{feff}'));
        assert_eq!(saved.matches("18446744073709551615999").count(), 2);
        assert_eq!(Catalog::load(&path).unwrap().entries[0].0, "新名");
        for invalid in [
            source.replace("\"version\":1", "\"version\":2"),
            source.replace("\"extra\":", r#""extra":1,"\u0065xtra":"#),
        ] {
            std::fs::write(&path, &invalid).unwrap();
            assert!(Catalog::load(&path).is_err());
            assert!(catalog.execute(&root.0, 0, Operation::Delete).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        }
    }

    #[test]
    fn pose_library_rename_reload_and_delete_do_not_overwrite_a_concurrent_writer() {
        let root = TemporaryDirectory::new();
        let mut catalog = Catalog::default();
        let store = || {
            Operation::Store(
                "蹲下".into(),
                PoseFrame {
                    document: legs().into(),
                    clip: 0,
                    time: 0.37,
                    draft: None,
                },
            )
        };
        catalog.execute(&root.0, 0, store()).unwrap();
        assert!(catalog.execute(&root.0, 0, store()).is_err());
        catalog
            .execute(&root.0, 0, Operation::Rename("落地".into()))
            .unwrap();
        let mut other = Catalog::default();
        other.execute(&root.0, 0, Operation::Load).unwrap();
        assert_eq!(other.entries[0].0, "落地");
        other.execute(&root.0, 0, store()).unwrap();
        assert!(catalog.execute(&root.0, 0, Operation::Delete).is_err());
        assert_eq!(catalog.entries.len(), 1);
        catalog.execute(&root.0, 0, Operation::Load).unwrap();
        assert_eq!(catalog.entries.len(), 2);
        catalog.execute(&root.0, 1, Operation::Delete).unwrap();
        assert_eq!(
            Catalog::load(&destination(&root.0).unwrap())
                .unwrap()
                .entries[0]
                .0,
            "落地"
        );
    }

    #[test]
    fn pose_library_applies_draft_to_another_clip_in_one_edit_and_survives_glb_reload() {
        let root = TemporaryDirectory::new();
        let path = root.0.join("animation-regression-alpha.glb");
        let mut source = legs();
        source.clips.push(source.create_clip().unwrap());
        std::fs::write(&path, source.encode().unwrap()).unwrap();
        let mut draft = PoseDraft::default();
        let mut knee = source.nodes[2].rest_transform();
        knee.rotation = Quat::from_rotation_x(0.75);
        draft.set(2, knee, PoseProperty::Rotation);
        let mut library = PoseLibrary {
            root: Some(root.0.clone()),
            ..default()
        };
        library
            .catalog
            .execute(
                &root.0,
                0,
                Operation::Store(
                    "屈膝".into(),
                    PoseFrame {
                        document: source.into(),
                        clip: 0,
                        time: 0.37,
                        draft: Some(draft),
                    },
                ),
            )
            .unwrap();
        library
            .catalog
            .execute(&root.0, 0, Operation::Load)
            .unwrap();
        let (mut app, _, _) = app_context();
        app.add_systems(Update, drive::drive);
        app.world_mut().resource_mut::<AnimationHost>().asset_root = root.0.clone();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.active = Some(path.clone());
        let mut session = Session::new(AnimationDocument::load(&path).unwrap());
        session.show_pose_library = true;
        session.select_clip(1);
        let before = session.document.clone();
        state.sessions.insert(path.clone(), session);
        state.select_current_clip();
        state.seek(0.5);
        library.operate(&mut state, LibraryAction::Apply, "", None);
        crate::editor_tests::run_until_idle(&mut app);
        let current = |app: &App| {
            app.world()
                .resource::<AnimationEditorState>()
                .document_snapshot()
                .unwrap()
        };
        assert_eq!(
            app.world()
                .resource::<AnimationEditorState>()
                .current()
                .unwrap()
                .cursor,
            1
        );
        assert_eq!(current(&app).clips[0].channels, before.clips[0].channels);
        queue(&mut app, PendingAction::Undo);
        assert_eq!(current(&app).clips[1].channels, before.clips[1].channels);
        queue(&mut app, PendingAction::Redo);
        queue(&mut app, PendingAction::Save);
        let saved = AnimationDocument::load(&path).unwrap();
        let local = sampled_pose(&saved.nodes, &saved.clips[1].channels, 0.5, None);
        assert!(local[2].rotation.abs_diff_eq(knee.rotation, 1e-5));
        assert!(
            local[0]
                .translation
                .abs_diff_eq(Vec3::new(0.11, 1.93, 0.02), 1e-5)
        );
    }

    #[test]
    fn pose_library_maps_reordered_nodes_and_rejects_ambiguous_or_different_bind_frames() {
        let model = |a: &str, b: &str, x: f32| {
            test_scene(&json!({
                "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
                "nodes":[{"name":"Root","children":[1,2]},{"name":a,"translation":[x,0.,0.]},{"name":b}]
            }))
        };
        let source = model("A", "B", 0.);
        let mut local: Vec<_> = source.nodes.iter().map(|n| n.rest_transform()).collect();
        local[1].translation = Vec3::Y;
        let data = source.capture_pose(&local).unwrap();
        assert_eq!(
            model("B", "A", 0.)
                .restore_pose(&data)
                .unwrap()
                .get(2)
                .unwrap()
                .transform
                .translation,
            Vec3::Y
        );
        assert!(model("A", "A", 0.).restore_pose(&data).is_err());
        assert!(model("A", "B", 1.).restore_pose(&data).is_err());
    }
}
