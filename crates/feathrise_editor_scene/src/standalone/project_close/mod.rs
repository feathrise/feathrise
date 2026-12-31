//! 场景及其挂载文档的保存适配。这里只发起原业务命令、采集草稿和确认正式回执。
pub(super) mod authors;
pub(super) mod guards;
mod presets;
mod report;
mod scenes;
mod snapshot;
#[cfg(test)]
mod tests;

use crate::{authoring::blender_mesh::PlacementCopyState, ui};
use bevy::prelude::*;
pub(crate) use feathrise_editor_domain_api::project_save::types;
pub use feathrise_editor_domain_api::project_save::{
    ProjectAuthorAdapter, ProjectAuthorAdapters, ProjectAuthorDocument, ProjectAuthorSnapshot,
    ProjectCloseSaveAdapters, ProjectCloseSnapshot, ProjectUnsavedDocuments,
};
use feathrise_editor_domain_api::project_save::{ProjectSaveSources, ProjectSaveStep};
use types::{SaveItem, SaveStage, SaveTarget};
use ui::asset_preview::animation::project_close::{AnimationCloseInventory, gather_inventory};

pub fn install(app: &mut App) {
    app.insert_resource(SOURCES)
        .init_resource::<AnimationCloseInventory>()
        .init_resource::<feathrise_editor_domain_api::project_save::SavePlanRequest>()
        .init_resource::<feathrise_editor_domain_api::project_save::ProjectSaveReport>()
        .add_message::<feathrise_editor_domain_api::project_save::SaveFilesObserved>()
        .add_systems(Last, (gather_inventory, report::refresh).chain().before(ProjectSaveStep));
}

pub const SOURCES: ProjectSaveSources = ProjectSaveSources {
    collect: snapshot::collect,
    planned: report::planned,
    request_plans: crate::authoring::save::request_plans,
    poll_plans: crate::authoring::save::poll_plans,
    start,
    poll,
    selected: scenes::selected,
    cancelled,
};

fn cancelled(world: &mut World) {
    if let Some(mut editor) = world.get_resource_mut::<crate::resources::SceneEditorState>() {
        let map = editor
            .selected_scene_id
            .as_ref()
            .map_or_else(|| "空工作台".into(), ToString::to_string);
        editor.status =
            format!("已取消后续保存；当前停留在{map}，全部草稿、场景标签和撤销历史仍保留");
    }
}

pub fn project_close_snapshot(world: &World) -> ProjectCloseSnapshot {
    let mut snapshot = project_document_snapshot(world);
    // 这份回执只撤销工程关闭授权。保存全部、应用代码和重新发起的预览仍按当前文档检查。
    if let Some(reason) = ui::scene_source_glb::confirmed_failure(world) {
        snapshot.blocked = Some(format!("已确认的网格或源 GLB 修改失败，{reason}"));
    } else if let Some(reason) = world.get_resource::<PlacementCopyState>().and_then(PlacementCopyState::close_failure) {
        snapshot.blocked = Some(reason);
    }
    snapshot
}

pub fn project_document_snapshot(world: &World) -> ProjectCloseSnapshot {
    let (mut snapshot, _) = snapshot::collect(world);
    snapshot.wait_for_inventory();
    snapshot
}

/// 宿主在展示失败并撤销本次关闭授权后消费回执；下次显式关闭无需重复阻挡。
pub fn take_scene_source_close_failure(world: &mut World) -> Option<String> {
    // 两种失败都撤回同一次关闭意图。仅消费已失败的副本，等待中的任务仍须完成。
    let copy = world.get_resource_mut::<PlacementCopyState>().and_then(|mut copy| {
        let reason = copy.close_failure()?;
        copy.set_close_waiting(false);
        Some(reason)
    });
    ui::scene_source_glb::take_confirmed_failure(world).or(copy)
}

/// 在发起关闭及确认动作时触发实际的 Blender 导出检查，取消后恢复普通回填。
pub fn prepare_project_close_exports(world: &mut World) {
    if let Some(mut session) =
        world.get_resource_mut::<crate::authoring::blender_mesh::BlenderMeshSession>()
    {
        session.prepare_close();
    }
    if let Some(mut copy) = world.get_resource_mut::<PlacementCopyState>() {
        copy.set_close_waiting(true);
    }
}

pub fn cancel_project_close_exports(world: &mut World) {
    if let Some(mut session) =
        world.get_resource_mut::<crate::authoring::blender_mesh::BlenderMeshSession>()
    {
        session.cancel_close();
    }
    if let Some(mut copy) = world.get_resource_mut::<PlacementCopyState>() {
        copy.set_close_waiting(false);
    }
}

/// 保留原F12语义：场景/环境草稿进入玩法；独立文档与预设样品仍保留草稿，不强制保存。
/// 只在一次 Play 意图时调用：复用原所有者的轻量文档枚举，不在稳定帧扫描全部标签。
pub fn embedded_play_blocker(world: &World) -> Option<String> {
    let (snapshot, items) = snapshot::collect(world);
    let external_dirty = world
        .get_resource::<crate::authoring::EditorAuthoringSession>()
        .and_then(|session| session.draft.as_ref())
        .is_some_and(|draft| draft.domain_dirty());
    snapshot.preview_blocker(&items, external_dirty)
}

fn start(world: &mut World, item: &SaveItem) -> Result<SaveStage, String> {
    match &item.target {
        SaveTarget::Scene(map) => return scenes::begin(world, Some(map)),
        SaveTarget::GlobalEnvironment => return scenes::begin(world, None),
        SaveTarget::Documents => ui::asset_preview::documents::project_close::request(world)?,
        SaveTarget::Animation(path) => {
            ui::asset_preview::animation::project_close::request(world, path)?
        }
        SaveTarget::Vegetation(id) => {
            ui::vegetation_preset_editor::project_close::request(world, *id)?
        }
        SaveTarget::Water(id) => ui::water_preset_editor::project_close::request(world, *id)?,
        SaveTarget::Building(id) => ui::building_presets::project_close::request(world, *id)?,
        target => presets::request(world, target)?,
    }
    Ok(SaveStage::Submitted { scene: None })
}

fn poll(
    world: &World,
    target: &SaveTarget,
    wait: Option<&feathrise_editor_scene_model::io::save::SceneSaveWait>,
) -> Result<bool, String> {
    match target {
        SaveTarget::Scene(map) => scenes::poll(world, Some(map), wait),
        SaveTarget::GlobalEnvironment => scenes::poll(world, None, wait),
        SaveTarget::Documents => ui::asset_preview::documents::project_close::poll(world),
        SaveTarget::Animation(path) => {
            ui::asset_preview::animation::project_close::poll(world, path)
        }
        SaveTarget::Vegetation(id) => ui::vegetation_preset_editor::project_close::poll(world, *id),
        SaveTarget::Water(id) => ui::water_preset_editor::project_close::poll(world, *id),
        SaveTarget::Building(id) => ui::building_presets::project_close::poll(world, *id),
        target => presets::poll(world, target),
    }
}
