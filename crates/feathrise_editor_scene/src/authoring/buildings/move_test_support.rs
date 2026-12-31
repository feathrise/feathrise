//! 移动手柄跨域回归夹具：使用真实已有建筑校验系统，仅允许延迟采用后台结果。

use super::{
    index::current_identity, resources::BuildingAuthoringState, types::BuildingSpatialIndex,
    validation,
};
use crate::authoring::EditorAuthoringSession;
use crate::ui::building_presets::BuildingPresetEditorState;
use crate::viewport::placement_move::handle_placement_move;
use bevy::prelude::*;
use feathrise_scene_content::{
    BUILDING_PRESET_SCHEMA_VERSION, BuildingPresetCatalogAsset, BuildingPresetDescriptor,
    BuildingPresetRegistry, ResolvedBuildingPresetCatalog,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Resource, Default)]
struct ValidationPollingEnabled(bool);

pub(crate) fn install_existing_edit_validator(app: &mut App, preset: BuildingPresetDescriptor) {
    let registry = BuildingPresetRegistry {
        catalog: Handle::default(),
        revision: 1,
        resolved: ResolvedBuildingPresetCatalog::build(&BuildingPresetCatalogAsset {
            schema_version: BUILDING_PRESET_SCHEMA_VERSION,
            presets: vec![preset],
        })
        .unwrap(),
        last_error: None,
    };
    let identity =
        current_identity(app.world().resource::<EditorAuthoringSession>(), &registry).unwrap();
    app.insert_resource(registry)
        .insert_resource(feathrise_editor_building::FOUNDATIONS)
        .insert_resource(BuildingAuthoringState {
            active_identity: Some(identity),
            active_index: Some(Arc::new(BuildingSpatialIndex::default())),
            ..default()
        })
        .init_resource::<BuildingPresetEditorState>()
        .init_resource::<crate::resources::SceneCursorHit>()
        .init_resource::<ValidationPollingEnabled>()
        .add_systems(
            Update,
            (
                validation::poll_validation
                    .run_if(|enabled: Res<ValidationPollingEnabled>| enabled.0),
                validation::request_existing_edit,
            )
                .chain()
                .after(handle_placement_move)
                .before(crate::ui::placement_transform::apply_selected_placement_relocation), // 重定位意图与正式入口一样留到下一帧受理。
        ); // 请求在手柄松手后受理，采用仍走完整原子校验门。
}

pub(crate) fn poll_finished_edit_validation(app: &mut App) {
    let task = app
        .world()
        .resource::<BuildingAuthoringState>()
        .validation_task
        .as_ref()
        .expect("松手后未受理建筑校验请求");
    // 夹具等待真实后台任务，保留回执给生产采用系统；并行用例调度无需在固定帧数内结束。
    let deadline = Instant::now() + Duration::from_secs(5);
    while !task.is_finished() {
        assert!(Instant::now() < deadline, "建筑后台校验任务未在五秒内完成");
        std::thread::sleep(Duration::from_millis(1));
    }

    app.world_mut().resource_mut::<ValidationPollingEnabled>().0 = true;
    app.update(); // 原校验系统采用结果。
    app.update(); // 下一帧手柄按当前权威位置结束预览。
}
