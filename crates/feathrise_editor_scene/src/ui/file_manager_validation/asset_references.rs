//! 在固定文件栏和同目录浮窗分别右键真实模型，核对原查询结果、承载窗口和 GPU 截图。

use super::{FileRow, REFERENCE_PRESET, Run, SOURCE_ASSET, assets, click, evidence, visible};
use crate::{
    asset_catalog::{EditorAssetCatalog, project_files::EditorProjectFileCatalog},
    components::SceneEditorAssetRow,
    ui::{asset_preview::AssetSearchState, file_manager::browser::{BrowserAction, BrowserButton},
        project_browser::{ProjectBrowserState, ProjectFileRow}},
};
use bevy::prelude::*;
use feathrise_editor_documents_model::search::components::{SearchAction, SearchBody};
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

pub(super) fn verify(world: &mut World, run: &mut Run, id: u64, sample: ReferenceSample) -> Result<bool, String> {
    let Some((hits, paths)) = world.resource::<AssetSearchState>().validation_result() else { return Ok(false); };
    let required: &[&str] = if sample == ReferenceSample::Unused { &[] }
        else { &[REFERENCE_PRESET, "scenes/引用场景甲/scene.glb", "scenes/引用场景乙/scene.glb"] };
    if hits != required.len() || paths.len() != required.len() || required.iter().any(|path| !paths.iter().any(|p| p == path)) {
        return Err(format!("右键文件的直接引用与夹具不一致：{hits} 处，{paths:?}"));
    }
    let summary = format!("{hits} 处直接引用 · {} 个文件", paths.len());
    if visible(world, |text: &Text| text.contains(sample.target()) && text.contains(&summary)).is_none() { return Ok(false); }
    if visible(world, |_: &SearchBody| true).is_none() || assets::inside::<SearchBody>(world, id) == (sample == ReferenceSample::Fixed) {
        return Err("共享引用结果未显示在发起右键的文件栏".into());
    }
    let (step, name) = match sample {
        ReferenceSample::Fixed => ("fixed_asset_references", "files-fixed-asset-references.png"),
        ReferenceSample::Floating => ("floating_asset_references", "files-floating-asset-references.png"),
        ReferenceSample::Unused => ("unused_asset_references", "files-unused-asset-references.png"),
    };
    let Some(shot) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(false); };
    run.screenshots.insert(name.into(), shot);
    run.steps.insert(step.into(), json!({"target": sample.target(), "hits": hits, "files": paths, "screenshot": name}));
    Ok(true)
}

pub(super) fn close(world: &mut World, run: &mut Run, window: Entity, id: u64, sample: ReferenceSample) -> bool {
    if run.click.is_none() && !world.resource::<AssetSearchState>().is_open() { return true; }
    if sample == ReferenceSample::Fixed {
        // 同目录浮窗也有搜索按钮，关闭固定栏时必须命中实际固定工具。
        let action = world.query_filtered::<(Entity, &SearchAction), Without<BrowserButton>>().iter(world)
            .find(|(_, action)| **action == SearchAction::Toggle).map(|(entity, _)| entity);
        click(world, &mut run.click, window, action);
    } else { assets::tool(world, run, window, id, BrowserAction::Search); }
    false
}
