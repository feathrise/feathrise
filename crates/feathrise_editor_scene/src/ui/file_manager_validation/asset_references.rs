//! 从固定文件栏和浮窗打开同一个中央引用标签，核对实际查询、布局和截图。

use super::{FileManagerState, FileRow, FileTaskButton, REFERENCE_PRESET, Run, SOURCE_ASSET, click, evidence, visible};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    asset_catalog::{EditorAssetCatalog, project_files::EditorProjectFileCatalog},
    components::SceneEditorAssetRow,
    ui::{
        asset_preview::documents::{REFERENCES_TAB, ReferenceTabAction, ReferenceWorkspace},
        project_browser::{ProjectBrowserState, ProjectFileRow},
    },
};
use bevy::prelude::*;
use feathrise_editor_core::WorkspaceDomainState;
use feathrise_editor_domain_api::mounts::PresetWorkspaceEditorHost;
use feathrise_editor_documents_model::search::components::{ReferencePanel, SearchBody};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReferenceSample { Fixed, Floating, Unused }

impl ReferenceSample {
    fn target(self) -> &'static str {
        if self == Self::Unused { "整理来源/copy-me.txt" } else { SOURCE_ASSET }
    }
}

pub(super) fn open(world: &mut World, run: &mut Run, window: Entity, id: u64, sample: ReferenceSample) -> Result<bool, String> {
    let row = if sample != ReferenceSample::Fixed {
        let file = run.project.join("assets").join(sample.target());
        visible(world, |r: &FileRow| r.window == id && r.path.as_deref() == Some(file.as_path()))
    } else if !world.resource::<ProjectBrowserState>().assets_visible() {
        let index = world.resource::<EditorProjectFileCatalog>().entries.iter().position(|e| e.asset_path == "assets");
        let directory = index.and_then(|i| visible(world, |r: &ProjectFileRow| r.entry_index == Some(i)));
        click(world, &mut run.click, window, directory);
        return Ok(false);
    } else {
        let catalog = world.resource::<EditorAssetCatalog>();
        if catalog.is_loading() { return Ok(false); }
        let in_source = catalog.current_folder == "整理来源";
        let path = if in_source { SOURCE_ASSET } else { "整理来源" };
        let index = catalog.entries.iter().position(|entry| entry.asset_path == path);
        let row = index.and_then(|i| visible(world, |r: &SceneEditorAssetRow| r.entry_index == Some(i)));
        if !in_source { click(world, &mut run.click, window, row); return Ok(false); }
        row
    };
    super::click_file_menu_item(world, run, window, row, "查看引用", None)
}

pub(super) fn verify(world: &mut World, run: &mut Run, sample: ReferenceSample) -> Result<bool, String> {
    let Some((ticket, hits, paths)) = world.resource::<ReferenceWorkspace>().validation_result(sample.target()) else { return Ok(false); };
    let (step, name, previous) = match sample {
        ReferenceSample::Fixed => ("fixed_asset_references", "files-fixed-asset-references.png", None),
        ReferenceSample::Floating => ("floating_asset_references", "files-floating-asset-references.png", Some("fixed_asset_references")),
        ReferenceSample::Unused => ("unused_asset_references", "files-unused-asset-references.png", Some("floating_asset_references")),
    };
    if previous.is_some_and(|step| run.steps[step]["ticket"].as_u64() == Some(ticket)) { return Ok(false); }
    let required: &[&str] = if sample == ReferenceSample::Unused { &[] }
        else { &[REFERENCE_PRESET, "scenes/引用场景甲/scene.glb", "scenes/引用场景乙/scene.glb"] };
    if hits != required.len() || paths.len() != required.len() || required.iter().any(|path| !paths.iter().any(|p| p == path)) {
        return Err(format!("右键文件的直接引用与夹具不一致：{hits} 处，{paths:?}"));
    }
    let summary = format!("{hits} 处直接引用 · {} 个文件", paths.len());
    if visible(world, |text: &Text| text.contains(sample.target()) && text.contains(&summary)).is_none() { return Ok(false); }
    let Some(panel) = visible(world, |_: &ReferencePanel| true) else { return Ok(false); };
    if world.resource::<FileManagerState>().windows.iter().any(|window| !window.minimized) {
        return Err("文件浮窗仍覆盖中央引用结果".into());
    }
    if visible(world, |task: &FileTaskButton| Some(task.window) == run.source_window).is_none() {
        return Ok(false);
    }
    if world.resource::<PresetWorkspaceState>().active_tab != REFERENCES_TAB
        || !world.get::<ChildOf>(panel).is_some_and(|parent| world.get::<PresetWorkspaceEditorHost>(parent.parent()).is_some())
        || world.query::<&ReferenceTabAction>().iter(world).filter(|action| **action == ReferenceTabAction::Close).count() != 1
        || visible(world, |_: &SearchBody| true) != Some(panel)
    {
        return Err("引用结果没有独占一个中央工作区标签".into());
    }
    let Some(shot) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(false); };
    run.screenshots.insert(name.into(), shot);
    run.steps.insert(step.into(), json!({"target": sample.target(), "hits": hits, "files": paths,
        "ticket": ticket, "workspace_tab": true, "file_window_minimized": true, "screenshot": name}));
    Ok(true)
}

pub(super) fn close(world: &mut World, run: &mut Run, window: Entity) -> bool {
    if run.click.is_none() && !world.resource::<WorkspaceDomainState>().is_open(REFERENCES_TAB)
        && visible(world, |_: &ReferencePanel| true).is_none()
    {
        return true;
    }
    let tab = visible(world, |action: &ReferenceTabAction| *action == ReferenceTabAction::Close);
    click(world, &mut run.click, window, tab);
    false
}
