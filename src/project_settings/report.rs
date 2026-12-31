//! 工程设置的清单与图标发布事实。只借用原单槽任务的冻结版本，不读盘、不提交表单。
use super::ProjectSettingsState;
use crate::project::metadata::{IconEdit, MetadataSnapshot, Publication};
use bevy::prelude::{DetectChangesMut, Local, Res, ResMut, World};
use feathrise_editor_domain_api::project_save::SavePlanRequest;
use feathrise_editor_core::save_report::{SaveDocument, SaveFile, SaveKind, SaveOwner, SaveState};
use std::sync::Arc;

/// 工程设置可在非模态清单旁继续编辑。只唤醒原清单，不额外生成保存目标。
pub(super) fn notify_plan(
    state: Res<ProjectSettingsState>,
    request: Option<ResMut<SavePlanRequest>>,
    mut previous: Local<(u64, bool)>,
) {
    let stamp = (state.draft_revision, state.work.is_some());
    if *previous != stamp {
        *previous = stamp;
        if let Some(mut request) = request.filter(|request| request.details || request.closing) {
            request.set_changed();
        }
    }
}

pub(crate) fn planned_files(world: &World, id: u64) -> Vec<SaveFile> {
    let Some(state) = world.get_resource::<ProjectSettingsState>().filter(|state| id == 0 && state.dirty())
        else { return Vec::new(); };
    state.snapshot.as_ref().map_or_else(Vec::new, |snapshot| state.files(snapshot, 0))
}

pub(crate) fn latest_files(world: &World) -> Option<&Arc<[SaveFile]>> {
    world.get_resource::<ProjectSettingsState>()?.save_files.as_ref()
}

impl ProjectSettingsState {
    fn files(&self, snapshot: &MetadataSnapshot, ticket: u64) -> Vec<SaveFile> {
        let document = SaveDocument {
            kind: SaveKind::Settings,
            key: "0".into(),
            owner: SaveOwner::Project,
            revision: self.draft_revision,
            ticket,
        };
        let mut rows = vec![SaveFile::planned(document.clone(), snapshot.target(&self.project), "工程清单")];
        // 恢复默认只撤销清单引用，不删除旧图标。选图的原路径更不能作为写入目标。
        if matches!(self.icon, IconEdit::Import(_)) && let Some(target) = &self.import_target {
            rows.push(SaveFile::planned(document, target.clone(), "工程图标"));
        }
        rows
    }

    pub(super) fn begin_files(&mut self, snapshot: &MetadataSnapshot) {
        let ticket = self.save_files.as_ref().map_or(1, |rows| rows[0].document.ticket.wrapping_add(1).max(1));
        let mut files = self.files(snapshot, ticket);
        for row in &mut files { row.state = SaveState::Running; }
        self.save_files = Some(files.into());
    }

    pub(super) fn finish_files(&mut self, publication: Publication, error: Option<&str>, preview_error: Option<&str>) {
        let Some(submitted) = &self.save_files else { return; };
        let mut descriptor = submitted[0].clone();
        descriptor.state = publication.descriptor;
        descriptor.detail = error.map(str::to_owned);
        let mut rows = vec![descriptor];
        // 保存时重读源图，可能与当初预览不同。只把本次实际生成的摘要目标列作发布或复用。
        if let Some((target, state)) = publication.icon {
            let mut icon = SaveFile::planned(rows[0].document.clone(), target, "工程图标");
            icon.state = state;
            if matches!(state, SaveState::Failed | SaveState::Conflict) {
                icon.detail = error.map(str::to_owned);
            } else if let Some(error) = preview_error {
                if state == SaveState::Written { icon.state = SaveState::PendingAdoption; }
                icon.detail = Some(error.into());
            }
            rows.push(icon);
        } else if let Some(planned) = submitted.get(1) {
            let mut skipped = planned.clone();
            skipped.state = SaveState::Skipped;
            rows.push(skipped);
        }
        self.save_files = Some(rows.into());
    }
}

#[test]
fn open_save_plan_tracks_settings_rename_icon_and_discard() {
    use crate::project::{self, metadata};
    use feathrise_editor_domain_api::project_save::SavePlan;
    let fixture = metadata::Fixture::new(feathrise_project::LEGACY_DESCRIPTOR_FILE_NAME,
        br#"{"format":1,"id":"files","name":"old","cargo_manifest":"Cargo.toml","package":"fixture","asset_roots":["assets"]}"#);
    let mut state = ProjectSettingsState::new(project::open(&fixture.0).unwrap());
    state.snapshot = Some(metadata::read(&state.project).unwrap());
    state.name = "old".into();
    let mut app = bevy::prelude::App::new();
    app.insert_resource(state);
    feathrise_editor_scene::standalone::install_project_save_sources(&mut app);
    super::systems::install_save_adapter(&mut app);
    app.world_mut().resource_mut::<SavePlanRequest>().details = true;
    app.update();
    assert!(app.world().resource::<SavePlan>().is_empty());
    let target = fixture.0.join("icon.png");
    for (name, icon, count) in [("new", false, 1), ("new", true, 2), ("old", false, 0)] {
        let mut state = app.world_mut().resource_mut::<ProjectSettingsState>();
        state.name = name.into();
        state.icon = if icon { IconEdit::Import("selected.png".into()) } else { IconEdit::Keep };
        state.import_target = icon.then(|| target.clone());
        state.changed();
        app.update();
        let plan = app.world().resource::<SavePlan>();
        assert_eq!(plan.len(), count);
        if icon { assert_eq!(plan.get(1).unwrap().path, target); }
    }
}

#[test]
fn author_files_follow_the_frozen_revision_and_real_icon_then_keep_conflicting_draft() {
    use super::{IconPicker, ProjectSettingsPresentation, ProjectSettingsSaved, systems};
    use crate::project::{self, metadata};
    use bevy::prelude::{App, Assets, Image, MinimalPlugins, Update};
    use feathrise_editor_domain_api::project_save::author;
    use std::{fs, time::{Duration, Instant}};

    let filename = feathrise_project::LEGACY_DESCRIPTOR_FILE_NAME;
    let source = br#"{"format":1,"id":"files","name":"old","cargo_manifest":"Cargo.toml","package":"fixture","asset_roots":["assets"]}"#;
    let fixture = metadata::Fixture::new(filename, source);
    let project = project::open(&fixture.0).unwrap();
    let descriptor = project.root.join(filename);
    let selected = project.root.join("selected.png");
    fs::write(&selected, include_bytes!("../../assets/icons/editor/tree_file.png")).unwrap();
    let mut state = ProjectSettingsState::new(project);
    state.snapshot = Some(metadata::read(&state.project).unwrap());
    state.name = "saved".into();
    state.icon = IconEdit::Import(selected.clone());
    state.import_target = metadata::preview_import(&state.project, &selected).unwrap().1;
    state.changed();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(state)
        .insert_non_send(IconPicker::default())
        .init_resource::<ProjectSettingsPresentation>()
        .init_resource::<Assets<Image>>()
        .add_message::<ProjectSettingsSaved>()
        .add_systems(Update, systems::poll);
    systems::install_save_adapter(&mut app);
    let adapter = author(app.world(), "feathrise.project-settings").unwrap();
    let files = adapter.files.unwrap();
    let finish = |app: &mut App| {
        let start = Instant::now();
        loop {
            app.update();
            match (adapter.poll)(app.world(), 0) {
                Ok(false) => {
                    assert!(start.elapsed() < Duration::from_secs(10));
                    std::thread::yield_now();
                }
                result => return result,
            }
        }
    };
    assert!((files.latest)(app.world()).is_none());
    assert!((files.planned)(app.world(), 1).is_empty());
    let plan = (files.planned)(app.world(), 0);
    assert_eq!(plan.len(), 2);
    assert_eq!(plan[0].path, descriptor);
    assert_ne!(plan[1].path, selected);
    assert_eq!(plan[0].document.ticket, 0);
    // 原图在选定后变化，必须记录保存时新摘要，而非把预览目标误报为已写入。
    let actual = include_bytes!("../../assets/icons/editor/tree_folder.png");
    fs::write(&selected, actual).unwrap();
    (adapter.request)(app.world_mut(), 0).unwrap();
    let running = (files.latest)(app.world()).unwrap().clone();
    assert!(running.iter().all(|file| file.state == SaveState::Running));
    assert_eq!(running[0].document.revision, plan[0].document.revision);
    assert!(finish(&mut app).unwrap());
    let saved = (files.latest)(app.world()).unwrap().clone();
    assert!(!Arc::ptr_eq(&running, &saved));
    assert!(Arc::ptr_eq(&saved, (files.latest)(app.world()).unwrap()));
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().all(|file| file.state == SaveState::Written && file.document == running[0].document));
    assert_eq!(saved[0].document.revision, app.world().resource::<ProjectSettingsState>().draft_revision);
    assert_eq!(saved[0].path, descriptor);
    assert_ne!(saved[1].path, plan[1].path);
    assert!(!plan[1].path.exists());
    assert_eq!(fs::read(&saved[1].path).unwrap(), actual.as_slice());
    assert!((files.planned)(app.world(), 0).is_empty());

    let mut state = app.world_mut().resource_mut::<ProjectSettingsState>();
    state.name = "draft".into();
    state.changed();
    fs::write(&descriptor, source).unwrap();
    (adapter.request)(app.world_mut(), 0).unwrap();
    let failure = finish(&mut app).unwrap_err();
    let failed = (files.latest)(app.world()).unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].state, SaveState::Conflict);
    assert_eq!(failed[0].detail.as_ref(), Some(&failure));
    assert_ne!(failed[0].document.ticket, saved[0].document.ticket);
    assert_ne!(failed[0].document.revision, saved[0].document.revision);
    assert_eq!((files.planned)(app.world(), 0)[0].document.revision, failed[0].document.revision);
    assert_eq!(app.world().resource::<ProjectSettingsState>().name, "draft");
    assert_eq!(fs::read(descriptor).unwrap(), source.as_slice());
}
