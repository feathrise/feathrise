//! 每个工程只有一份资料草稿和一个后台请求。标签换页不会丢弃这份草稿。

use crate::{
    folder_picker::FolderPicker,
    project::{
        Project,
        metadata::{IconEdit, MetadataSnapshot, Publication},
    },
};
use bevy::{prelude::*, tasks::Task};
use feathrise_editor_core::{PresetWorkspaceTab, save_report::SaveFile};
use std::{path::PathBuf, sync::Arc};

#[derive(Resource, Default)]
pub(crate) struct ProjectSettingsPresentation {
    pub(crate) icon: Option<Handle<Image>>,
}

#[derive(Default)]
pub(super) struct IconPicker(pub Option<FolderPicker>);

pub(super) struct Loaded {
    pub snapshot: MetadataSnapshot,
    pub icon: Result<Option<Image>, String>,
}

pub(super) type PreviewResult = Result<(Image, Option<PathBuf>), String>;
pub(super) type SaveResult = (Result<(Project, Loaded), String>, Publication);

pub(super) enum Work {
    Read(Task<Result<Loaded, String>>),
    Preview(Task<PreviewResult>, PathBuf),
    Save(Task<SaveResult>),
}

#[derive(Resource)]
pub(super) struct ProjectSettingsState {
    pub project: Project,
    pub snapshot: Option<MetadataSnapshot>,
    pub name: String,
    pub description: String,
    pub icon: IconEdit,
    pub preview: Option<Handle<Image>>,
    pub work: Option<Work>,
    pub open: bool,
    pub return_tab: PresetWorkspaceTab,
    pub confirm_close: bool,
    pub allow_reload: bool,
    pub status: String,
    pub fields_revision: u64,
    // fields_revision 专用于输入框重新绑定，编辑修订不能触发重绑或重置光标。
    pub draft_revision: u64,
    pub import_target: Option<PathBuf>,
    pub save_files: Option<Arc<[SaveFile]>>,
}

impl ProjectSettingsState {
    pub fn new(project: Project) -> Self {
        Self {
            project,
            snapshot: None,
            name: String::new(),
            description: String::new(),
            icon: IconEdit::Keep,
            preview: None,
            work: None,
            open: false,
            return_tab: PresetWorkspaceTab::Scene,
            confirm_close: false,
            allow_reload: false,
            status: String::new(),
            fields_revision: 0,
            draft_revision: 0,
            import_target: None,
            save_files: None,
        }
    }

    pub fn dirty(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            self.name != snapshot.metadata.name
                || self.description != snapshot.metadata.description
                || !matches!(self.icon, IconEdit::Keep)
        })
    }

    pub fn changed(&mut self) {
        self.draft_revision = self.draft_revision.wrapping_add(1);
    }

    pub fn busy(&self, picker: &IconPicker) -> bool {
        self.work.is_some() || picker.0.is_some()
    }
}
