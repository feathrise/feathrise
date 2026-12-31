//! 状态详情和关闭确认共用每页文件投影。这里只读，继续由原按钮和快捷键提交。
use super::{EditorStatusBarState, inputs::StatusInputs};
use crate::{
    authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::{asset_preview::{documents::DocumentCommands, weights::WeightCommands},
        surface_preset_editor::SurfacePresetEditorState, water_preset_editor::WaterPresetEditorState},
};
use bevy::prelude::*;
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab, editor_project_paths};
use feathrise_editor_domain_api::project_save::{
    ProjectSaveReport, SaveFile, SaveKind, SaveOperation, SavePlan, SavePlanRequest, SaveScope, SaveState,
};
use feathrise_editor_project_browser_model::file_operations::platform_path;
use feathrise_editor_ui::localization::EditorLocale;
use feathrise_editor_workbench::status_bar::file_receipts::ITEMS_PER_PAGE;
use std::{fmt::Write, path::Path};

pub(super) fn request(
    request: Option<ResMut<SavePlanRequest>>,
    status: Res<EditorStatusBarState>,
    editor: Res<SceneEditorState>,
    session: Option<Res<EditorAuthoringSession>>,
    workspace: Option<Res<PresetWorkspaceState>>,
    documents: DocumentCommands,
    weights: WeightCommands,
    surface: Option<Res<SurfacePresetEditorState>>,
    water: Option<Res<WaterPresetEditorState>>,
) {
    let Some(mut request) = request else { return };
    let details = status.popup_open && status.save_list;
    if request.details != details { request.details = details; }
    if !details { return; }

    // 普通文件、演出和独立模型沿用顶栏的命中顺序，不能因为后台场景也脏就标成保存场景。
    let tab = workspace.as_ref().map_or(PresetWorkspaceTab::Scene, |tabs| tabs.active_tab);
    let preset = match tab {
        PresetWorkspaceTab::Water(id) => Some(("water", id)),
        PresetWorkspaceTab::Surface(id) => Some(("surface", id)),
        PresetWorkspaceTab::Vegetation(id) => Some(("vegetation", id)),
        PresetWorkspaceTab::Building(id) => Some(("building", id)),
        _ => None,
    };
    let id;
    let source;
    let focus = if let PresetWorkspaceTab::Domain("feathrise.project-settings", 0) = tab {
        // 宿主用资料草稿的实际修订通知请求变化，身份与表单重绑互不影响。
        Some((SaveKind::Settings, Path::new("0"), request.revision))
    } else if let Some((domain, tab)) = preset {
        id = tab.to_string();
        // 水体和地表允许原地修改字段，不必重建中央工作区。
        let revision = match domain {
            "water" => water.as_ref().map(|state| state.tab_revision().0),
            "surface" => surface.as_ref().map(|state| state.ui_revision),
            _ => None,
        }.or_else(|| workspace.as_ref().map(|tabs| tabs.ui_revision)).unwrap_or_default();
        Some((SaveKind::Preset(domain), Path::new(&id), revision))
    } else if let Some(key) = documents.save_key() {
        Some(key)
    } else if let Some(path) = weights.save_path() {
        source = path;
        Some((SaveKind::Animation, source.as_path(), 0))
    } else if tab == PresetWorkspaceTab::Scene {
        Some((SaveKind::Scene,
            Path::new(editor.selected_scene_id.as_ref().map_or("", |map| map.as_str())),
            session.as_ref().map_or(0, |s| s.revision)))
    } else { None };
    if let Some((kind, key, revision)) = focus {
        if request.current.as_ref().is_none_or(|(k, path)| *k != kind || path != key)
            || request.revision != revision
        {
            request.current = Some((kind, key.to_owned()));
            request.revision = revision;
        }
    } else if request.current.is_some() {
        request.current = None;
    }
}

#[test]
fn open_save_plan_tracks_preset_edits_in_the_same_tab() {
    let mut app = App::new();
    crate::standalone::project_close::install(&mut app);
    app.init_resource::<EditorStatusBarState>().init_resource::<SceneEditorState>()
        .init_resource::<SurfacePresetEditorState>().init_resource::<PresetWorkspaceState>()
        .add_systems(PostUpdate, request);
    let mut status = app.world_mut().resource_mut::<EditorStatusBarState>();
    status.popup_open = true;
    status.save_list = true;
    app.world_mut().resource_mut::<PresetWorkspaceState>().activate(PresetWorkspaceTab::Surface(7));
    app.update();
    let before = app.world().resource::<SavePlan>().revision;
    app.world_mut().resource_mut::<SurfacePresetEditorState>().touch_ui();
    app.update();
    let plan = app.world().resource::<SavePlan>();
    assert_ne!(plan.revision, before);
    assert_eq!(plan.current, Some((SaveKind::Preset("surface"), "7".into())));
}

pub(super) fn show(
    inputs: &StatusInputs,
    state: &mut EditorStatusBarState,
    locale: EditorLocale,
    locale_changed: bool,
) {
    if !state.detail_dirty && !locale_changed
        && !inputs.save_plan.as_ref().is_some_and(|plan| plan.is_changed())
        && !inputs.save_report.as_ref().is_some_and(|report| report.is_changed())
    { return; }
    let (plan, report) = (inputs.save_plan.as_deref(), inputs.save_report.as_deref());
    let count = plan.map_or(0, SavePlan::len) + report.map_or(0, ProjectSaveReport::len);
    let version = report.map_or(0, ProjectSaveReport::revision);
    let (page, _) = state.file_receipt.save_page(version, count);
    let detail = save_file_page(locale, plan, report, page, false);
    if state.detail != detail {
        state.detail = detail;
        state.copy_result.clear();
    }
    state.detail_dirty = false;
}

/// 工程关闭只展示本次“全部”范围，不把另一个标签的单次保存成功当成关闭授权。
pub fn save_file_page(
    locale: EditorLocale,
    plan: Option<&SavePlan>,
    report: Option<&ProjectSaveReport>,
    page: usize,
    closing: bool,
) -> String {
    let Some(plan) = plan else { return locale.text("save.list.preparing").into() };
    let report = report.filter(|r| !closing || r.scope() == SaveScope::Project);
    let results = report.map_or(0, ProjectSaveReport::len);
    let count = plan.len() + results;
    let pages = count.div_ceil(ITEMS_PER_PAGE).max(1);
    let page = page.min(pages - 1);
    let mut text = if pages > 1 {
        locale.format("save.list.page", &[("page", (page + 1).to_string()), ("pages", pages.to_string())])
    } else { String::new() };
    if report.is_some_and(ProjectSaveReport::stopped_before_dispatch) {
        line(&mut text, locale.text("save.list.not_started"));
    }
    if plan.pending { line(&mut text, locale.text("save.list.preparing")); }
    if let Some(blocked) = &plan.blocked { line(&mut text, &locale.editor_notice(blocked)); }
    if page == 0 && !plan.other_drafts.is_empty() {
        line(&mut text, locale.text("save.list.no_path"));
        for draft in &plan.other_drafts { line(&mut text, &locale.editor_notice(draft)); }
    }
    if count == 0 && text.is_empty() { return locale.text("save.list.empty").into(); }
    let start = page * ITEMS_PER_PAGE;
    let root = editor_project_paths().map(|project| project.project_root());
    for index in start..count.min(start + ITEMS_PER_PAGE) {
        if index < results {
            let report = report.unwrap();
            if index == start {
                line(&mut text, locale.text(match report.scope() {
                    SaveScope::Project => "save.list.project_result",
                    SaveScope::Documents => "save.list.documents_result",
                    SaveScope::Current => "save.list.current_result",
                }));
            }
            if let Some(row) = report.get(index) {
                let key = if row.state == SaveState::PendingAdoption && row.detail.is_some() {
                    "save.list.not_adopted"
                } else { state_key(row.state) };
                write_row(&mut text, locale, &row, locale.text(key), root);
            }
        } else if let Some(row) = plan.get(index - results) {
            if index == start || index == results {
                if index > start { text.push('\n'); }
                line(&mut text, locale.text(if closing { "save.list.all" } else { "save.list.plan" }));
            }
            let label = match row.state {
                SaveState::Planned if closing => "save.list.includes",
                SaveState::Planned if plan.is_current(row) => "save.list.current",
                SaveState::Planned => "save.list.others",
                state => state_key(state),
            };
            write_row(&mut text, locale, row, locale.text(label), root);
        }
    }
    text
}

fn line(text: &mut String, value: &str) {
    if !text.is_empty() { text.push('\n'); }
    text.push_str(value);
}

fn write_row(text: &mut String, locale: EditorLocale, row: &SaveFile, label: &str, root: Option<&Path>) {
    // Windows 工程根和保存目标可能只有一方带长路径前缀。只缩短明确的子路径，诊断原文不参与替换。
    let path = platform_path(&row.path);
    let display = if row.path.components().any(|part| part == std::path::Component::ParentDir) {
        row.path.as_path()
    } else {
        root.filter(|root| root.is_absolute()).and_then(|root| path.strip_prefix(platform_path(root)).ok())
            .filter(|relative| !relative.as_os_str().is_empty()).unwrap_or(&path)
    };
    let _ = write!(text, "\n{label} · {} · {}", locale.editor_label(row.reason), display.display());
    if row.operation == SaveOperation::Delete {
        let _ = write!(text, " ({})", locale.text("save.list.delete"));
    }
    if let Some(detail) = &row.detail { let _ = write!(text, "\n  {}", locale.editor_notice(detail)); }
}

#[cfg(windows)]
#[test]
fn save_file_rows_shorten_only_project_children_and_keep_original_diagnostics() {
    use feathrise_editor_core::save_report::{SaveDocument, SaveOwner};
    let doc = SaveDocument { kind: SaveKind::Scene, key: "scene".into(), owner: SaveOwner::Project, revision: 1, ticket: 2 };
    let detail = r"IO error: D:\Projects\Demo\assets\scene.glb";
    for (root, target, expected) in [
        (r"\\?\D:\Projects\Demo", r"D:\Projects\Demo\assets\scene.glb", r"assets\scene.glb"),
        (r"D:\Projects\Demo", r"\\?\D:\Projects\Demo\assets\scene.glb", r"assets\scene.glb"),
        (r"\\?\UNC\host\share\Demo", r"\\host\share\Demo\assets\a.glb", r"assets\a.glb"),
        (r"\\?\D:\Projects\Demo", r"D:\Projects\Demo2\a.glb", r"D:\Projects\Demo2\a.glb"),
        (r"\\?\D:\Projects\Demo", r"D:\Projects\Demo", r"D:\Projects\Demo"),
        (r"D:\Projects\Demo", r"D:\Projects\Demo\..\a.glb", r"D:\Projects\Demo\..\a.glb"),
    ] {
        let mut row = SaveFile::planned(doc.clone(), target.into(), "场景清单");
        row.detail = Some(detail.into());
        for locale in [EditorLocale::Chinese, EditorLocale::English] {
            let mut text = String::new();
            write_row(&mut text, locale, &row, "!", Some(Path::new(root)));
            assert!(text.ends_with(&format!(" · {expected}\n  {detail}")), "{text}");
        }
    }
}

fn state_key(state: SaveState) -> &'static str {
    match state {
        SaveState::Planned => "save.list.includes",
        SaveState::Running => "status.task.saving",
        SaveState::Written => "save.list.written",
        SaveState::PendingAdoption => "save.list.pending",
        SaveState::Unchanged => "save.list.unchanged",
        SaveState::Conflict => "save.list.conflict",
        SaveState::Skipped => "save.list.skipped",
        SaveState::Failed => "save.list.failed",
        SaveState::RolledBack => "save.list.rollback",
        SaveState::Uncertain => "save.list.uncertain",
    }
}
