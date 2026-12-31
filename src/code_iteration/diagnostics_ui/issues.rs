//! 各检查器持有原始结果，问题面板只保留已采用的 Arc 和当前页号。滚动、定位均不遍历工程。
use super::{components::*, resources::DiagnosticsOverlayState};
use super::super::{resources::CodeIterationState, types::CodeIterationPhase};
use bevy::prelude::*;
use crate::compiler_diagnostics::CompilerDiagnostic;
use feathrise_editor_animation::GlbHealth;
use feathrise_editor_animation_model::resources::HealthFile;
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_documents_model::project_search::{
    CheckMissingAssets, LocateMissingAsset, MissingAssetReport, MissingAssetStatus as Status, MissingSourceVersion,
};
use feathrise_editor_scene::workbench::WorkbenchModel;
use feathrise_editor_ui::{EditorButtonClick, localization::EditorLocale};
use std::sync::Arc;

mod save;

#[derive(Default)]
pub(super) struct Issues {
    missing: MissingAssetReport,
    health: Option<GlbHealth>,
    health_valid: bool,
    save: save::Failures,
    // 编译器收到源码更改时撤下旧的跳转许可。复验回执到达前仍可读到原文。
    code: Arc<Vec<CompilerDiagnostic>>,
    code_detached: bool,
    generation: u64,
    selected: Option<usize>,
    code_detail: Option<usize>,
    position: usize,
    changed: bool,
}

impl DiagnosticsOverlayState {
    pub(super) fn active_code<'a>(&self, state: &'a CodeIterationState) -> &'a [CompilerDiagnostic] {
        if self.issues.code_detached { &[] } else { &state.diagnostics }
    }

    pub(in crate::code_iteration) fn count(&self, state: &CodeIterationState) -> usize {
        let active = self.active_code(state);
        active.len() + self.issues.len(active.is_empty())
    }
}

impl Issues {
    fn len(&self, include_previous: bool) -> usize {
        self.missing.groups.len() + self.health.as_ref().map_or(0, GlbHealth::group_count)
            + self.save.len() + if include_previous { self.code.len() } else { 0 }
    }

    pub(super) fn select(&mut self, row: usize) {
        self.selected = Some(row);
        self.code_detail = None;
        self.position = 0;
        self.changed = true;
    }

    pub(super) fn select_code(&mut self, row: usize) {
        self.selected = None;
        self.code_detail = Some(row);
        self.changed = true;
    }

    pub(super) fn footer(&self, count: usize, locale: EditorLocale) -> String {
        let scope = match self.missing.status {
            Status::Idle => locale.text("issues.idle").into(),
            Status::Checking => locale.text("issues.checking").into(),
            Status::Complete if self.missing.checked_paths == 1 => locale.text("issues.complete.one").into(),
            Status::Complete => locale.format("issues.complete", &[("count", self.missing.checked_paths.to_string())]),
            Status::Incomplete => locale.format("issues.partial", &[("skipped", self.missing.skipped.to_string())]),
            Status::Cancelled => locale.editor_label("已取消").into(),
            Status::Failed => locale.editor_notice(&self.missing.error).into_owned(),
            Status::Stale => locale.text("issues.stale").into(),
        };
        if count == 1 { return locale.format("issues.summary.one", &[("scope", scope)]); }
        locale.format("issues.summary", &[("count", count.to_string()), ("scope", scope)])
    }

    fn group(&self, mut index: usize) -> Option<Group<'_>> {
        if let Some(rows) = self.missing.groups.get(index) { return Some(Group::Asset(&self.missing, rows)); }
        index = index.checked_sub(self.missing.groups.len())?;
        if let Some(h) = &self.health {
            if let Some((file, rows)) = h.group(index) { return Some(Group::Health(h, file, rows)); }
            index = index.checked_sub(h.group_count())?;
        }
        if let Some(save) = self.save.get(index) { return Some(Group::Save(save)); }
        self.code.get(index.checked_sub(self.save.len())?).map(|code| Group::Code(code, self.generation))
    }

    pub(super) fn caption(&self, index: usize, message: bool, locale: EditorLocale) -> String {
        let Some(group) = self.group(index) else { return String::new() };
        if message {
            use super::systems::summary;
            return match group {
                Group::Asset(r, rows) => summary(r.rows[rows[0]].physical_path()),
                Group::Health(_, file, rows) => summary(&locale.editor_notice(&file.report.data.issues[rows[0]].reason)),
                Group::Save(rows) => summary(&locale.editor_notice(&rows[0].detail)),
                Group::Code(code, _) => summary(&code.message),
            };
        }
        let heading = match group {
            Group::Asset(..) => locale.text("issues.missing").to_owned(),
            Group::Health(_, file, _) => format!("GLB · {}", file.path.file_name().unwrap_or_default().to_string_lossy()),
            Group::Save(rows) => locale.text(if rows.len() > 1 { "issues.save_group" } else { rows[0].heading }).to_owned(),
            Group::Code(_, generation) => locale.format("issues.code_old", &[("version", generation.to_string())]),
        };
        let count = if group.count() == 1 { locale.text("issues.where.one").to_owned() }
            else { locale.format("issues.where", &[("count", group.count().to_string())]) };
        // 混合组由原检查器将未核实位置稳定排在末尾。组摘要不假设第一处能代表整组。
        let stale = if group.stale(group.count() - 1) { locale.text("issues.stale") } else { "" };
        format!("{heading} · {count}  {stale}")
    }

    pub(super) fn action(&mut self, action: IssueAction, commands: &mut Commands) -> bool {
        if action == IssueAction::Recheck {
            if !self.missing.root.as_os_str().is_empty() && self.missing.status != Status::Checking {
                commands.write_message(CheckMissingAssets {
                    root: self.missing.root.clone(), context: self.missing.context,
                });
            }
            return false;
        }
        let Some(group) = self.selected.and_then(|index| self.group(index)) else { return false };
        let count = group.count();
        match action {
            IssueAction::Previous | IssueAction::Next if count > 1 => {
                self.position = (self.position + if action == IssueAction::Next { 1 } else { count - 1 }) % count;
                self.changed = true;
            }
            IssueAction::Locate if group.can_locate(self.position) => {
                match group {
                    Group::Asset(report, rows) => {
                        commands.write_message(LocateMissingAsset { ticket: report.ticket, row: rows[self.position] });
                    }
                    Group::Health(health, _, rows) => { commands.write_message(health.action(Some(rows[self.position]))); }
                    _ => return false,
                }
                return true;
            }
            IssueAction::Health if let Group::Health(health, file, _) = group && health.active(file) => {
                commands.write_message(health.action(None));
                return true;
            }
            _ => {}
        }
        false
    }
}

enum Group<'a> {
    Asset(&'a MissingAssetReport, &'a [usize]),
    Health(&'a GlbHealth, &'a HealthFile, &'a [usize]),
    Save(&'a [save::Failure]),
    Code(&'a CompilerDiagnostic, u64),
}

impl Group<'_> {
    fn count(&self) -> usize {
        match self {
            Self::Asset(_, rows) | Self::Health(_, _, rows) => rows.len(),
            Self::Save(rows) => rows.len(),
            Self::Code(..) => 1,
        }
    }

    fn stale(&self, at: usize) -> bool {
        match self {
            Self::Asset(report, rows) => report.rows[rows[at]].stale || !matches!(report.status, Status::Complete | Status::Incomplete),
            Self::Health(health, file, _) => !health.active(file),
            Self::Save(rows) => rows[at].stale,
            Self::Code(..) => true,
        }
    }

    fn can_locate(&self, at: usize) -> bool {
        !self.stale(at) && match self {
            Self::Asset(r, rows) => r.locatable(rows[at]),
            Self::Health(h, file, rows) => h.can_locate(file, rows[at]),
            _ => false,
        }
    }

    fn text(&self, at: usize, locale: EditorLocale) -> String {
        let mut title = locale.format("issues.owner", &[("index", (at + 1).to_string()), ("count", self.count().to_string())]);
        if self.stale(at) { title.push_str(&format!(" · {}", locale.text("issues.stale"))); }
        match self {
            Self::Asset(report, rows) => {
                let issue = &report.rows[rows[at]];
                let position = issue.scene.as_ref().map_or_else(|| format!("{}:{}", issue.line, issue.column),
                    |s| format!("{} · nodes[{}] · {}", s.scene_id.as_deref().unwrap_or(""), s.node, s.placement_id.as_deref().unwrap_or("")));
                let version = match issue.version {
                    MissingSourceVersion::Draft { generation, revision } => locale.format("issues.draft",
                        &[("generation", generation.to_string()), ("revision", revision.to_string())]),
                    MissingSourceVersion::Disk(hash) | MissingSourceVersion::SceneGlb(hash) =>
                        hash[..8].iter().map(|v| format!("{v:02x}")).collect(),
                };
                let version = if issue.stale { version } else {
                    locale.format("issues.version", &[("ticket", report.ticket.to_string()), ("version", version)])
                };
                format!("{title} · {version}\n{} · {position} {}\n{} · {}", issue.source, issue.field, issue.path, locale.editor_notice(issue.reason))
            }
            Self::Health(_, file, rows) => {
                let issue = &file.report.data.issues[rows[at]];
                let version = file.generation.map_or_else(|| "–".to_owned(), |id| id.to_string());
                format!("{title} · GLB {version}/{}\n{} · {}[{}]\n{}", file.cursor, file.path.display(), issue.owner.kind,
                    issue.owner.index, locale.editor_notice(&issue.reason))
            }
            Self::Save(rows) => rows[at].text(&title, locale),
            Self::Code(code, generation) => format!("{title} · #{generation}\n{}\n{}",
                super::systems::row_text(code, false, locale), code.message),
        }
    }
}

mod presentation;
pub(super) use presentation::{detail, observe};
