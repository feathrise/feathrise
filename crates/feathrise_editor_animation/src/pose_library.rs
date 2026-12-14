//! 工程姿势库。原 GLB 只接收作者明确应用的姿势键，浏览、命名和删除只更新工程作者资料。

use super::{
    components::LibraryAction,
    data::AnimationDocument,
    preview::sampled_pose,
    resources::{AnimationEditorState, PendingAction},
    types::{Command, PoseDraft},
};
use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
};
use feathrise_editor_assets::files::{atomic_create, destination_hash, replace_confirmed};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
struct Catalog {
    entries: Vec<(String, Arc<Value>)>,
    baseline: Option<String>,
}

enum Operation {
    Load,
    Store(
        String,
        Arc<AnimationDocument>,
        usize,
        f32,
        Option<PoseDraft>,
    ),
    Rename(String),
    Delete,
}

#[derive(Resource, Default)]
pub(super) struct PoseLibrary {
    root: Option<PathBuf>,
    catalog: Catalog,
    selected: usize,
    pub confirming: bool,
    #[cfg(feature = "validation")]
    completed: u64,
    task: Option<Task<(Catalog, Result<usize, String>)>>,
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
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(Self::default());
        }
        let baseline = destination_hash(path)?;
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        let mut value: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("姿势库格式错误：{e}"))?;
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
            Operation::Store(mut name, document, clip, time, draft) => {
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
                let clip = document.clips.get(clip).ok_or("片段已变化")?;
                let local = sampled_pose(&document.nodes, &clip.channels, time, draft.as_ref());
                entries.push((name, Arc::new(document.capture_pose(&local)?)));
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
        let bytes =
            serde_json::to_vec(&json!({"version":1, "poses":rows})).map_err(|e| e.to_string())?;
        let checked = || destination(root).map(|_| ());
        match &self.baseline {
            Some(baseline) => replace_confirmed(&path, &bytes, baseline, checked)?,
            None => atomic_create(&path, &bytes, checked)?,
        }
        self.baseline = Some(destination_hash(&path)?);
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

    pub fn summary(&self) -> String {
        if self.task.is_some() {
            return "正在读写姿势库…".into();
        }
        self.catalog.entries.get(self.selected).map_or_else(
            || "暂无姿势".into(),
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
            && self.root.is_some()
            && match action {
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
            (catalog, result)
        }));
    }

    pub fn operate(&mut self, state: &mut AnimationEditorState, action: LibraryAction, name: &str) {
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
        let confirmed = std::mem::take(&mut self.confirming);
        match action {
            Previous => self.selected -= 1,
            Next => self.selected += 1,
            Apply => {
                let pose = self.catalog.entries[self.selected].1.clone();
                state.pending = Some(PendingAction::Command(Command::ApplyStoredPose {
                    clip: session.clip,
                    time: session.position,
                    pose,
                }));
                state.playing = false;
            }
            Save => {
                self.start(Operation::Store(
                    name.trim().into(),
                    session.document.clone(),
                    session.clip,
                    session.position,
                    session.pose.clone(),
                ));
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

pub(super) fn poll(mut library: ResMut<PoseLibrary>, mut state: ResMut<AnimationEditorState>) {
    if let Some((catalog, result)) = library.task.as_mut().and_then(check_ready) {
        library.task = None;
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
        state.changed();
    }
    if !state.editable() || !state.current().is_some_and(|s| s.show_pose_library) {
        if library.confirming {
            library.confirming = false;
        }
        return;
    }
    if library.root.is_none()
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
        data::tests::{TemporaryDirectory, test_scene},
        drive,
        editor_tests::{app_context, queue},
        kinematics_tests::legs,
        resources::Session,
        types::PoseProperty,
    };
    use feathrise_editor_animation_model::host::AnimationHost;

    #[test]
    fn pose_library_rename_reload_and_delete_do_not_overwrite_a_concurrent_writer() {
        let root = TemporaryDirectory::new();
        let mut catalog = Catalog::default();
        let store = || Operation::Store("蹲下".into(), legs().into(), 0, 0.37, None);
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
                Operation::Store("屈膝".into(), source.into(), 0, 0.37, Some(draft)),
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
        library.operate(&mut state, LibraryAction::Apply, "");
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
