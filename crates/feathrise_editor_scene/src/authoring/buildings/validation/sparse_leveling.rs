//! 单栋Clipmap整平的IO/CPU流水；原作者源只读，完整候选交给原建筑采用门。
use super::*;
use crate::authoring::sparse_terrain::SparseTerrainAuthorLease;
use bevy::tasks::{IoTaskPool, Task};
use std::sync::Arc;

/// IO读取与纯CPU平台规划串行复用原建筑任务槽，不额外排队或并行编辑作者源。
pub(super) fn start(
    foundations: BuildingFoundations,
    mut result: BuildingValidationResult,
    index: Arc<BuildingSpatialIndex>,
    bounds: Rect,
    mut lease: SparseTerrainAuthorLease,
    snapshot: feathrise_scene::ClipmapGroundSnapshot,
) -> Task<BuildingValidationTaskOutput> {
    result.sparse_leveling = None; // 等待标记只允许启动一次；IO/平台失败须回显错误，不能逐帧重试同一坏源。
    let source_footprint = super::super::terrain_coordinates::source_quad(result.request.terrain_frame.as_ref(), result.footprint);
    IoTaskPool::get().spawn(async move {
        let preparation =
            (foundations.grid_bounds)(lease.author.spec(), source_footprint).and_then(|(min, max, padding)| {
                lease.author.verify_source_version()?;
                let spec = lease.author.spec();
                let world_min = spec.grid_point_world(min[0], min[1]).unwrap();
                let world_max = spec.grid_point_world(max[0], max[1]).unwrap();
                if snapshot.session_crater_intersects_rect(
                    Vec2::new(world_min[0] as f32, world_min[1] as f32),
                    Vec2::new(world_max[0] as f32, world_max[1] as f32),
                )? {
                    return Err("整平范围存在运行时浅坑，不能将会话地形写入作者平台".into());
                }
                lease.author.prefetch_grid_rect(min, max)?;
                Ok((min, max, padding))
            });
        let Ok((min, max, padding)) = preparation else {
            result.outcome = Err(preparation.unwrap_err());
            return BuildingValidationTaskOutput {
                result,
                lease: Some(lease),
            };
        };
        AsyncComputeTaskPool::get()
            .spawn(async move {
                let outcome = validate_geometry(
                    &result.request,
                    result.footprint,
                    result.entrance_clearance,
                    &index,
                    bounds,
                    None,
                )
                .and_then(|()| (foundations.level_sparse)(&mut lease.author, source_footprint, (min, max, padding)));
                match outcome {
                    Ok((edit, platform_height)) => {
                        let platform_height = super::super::terrain_coordinates::world_height(result.request.terrain_frame.as_ref(), platform_height);
                        let root_y = platform_height
                            - result.request.preset.foundation.model_base_y
                                * result.request.scale[1];
                        let binding = result.request.terrain_frame.as_ref().map(|frame|
                            feathrise_scene_content::SceneTerrainBinding::capture(frame.id.clone(), frame.transform,
                                feathrise_scene_content::TerrainObjectTransform {
                                    translation:[result.request.world_xz.x,root_y,result.request.world_xz.y],
                                    yaw_degrees:result.request.yaw_degrees,scale:result.request.scale,
                                    ..Default::default()
                                })).transpose();
                        let terrain_binding = match binding {
                            Ok(binding) => binding,
                            Err(error) => {
                                result.outcome = Err(error);
                                return BuildingValidationTaskOutput { result, lease: Some(lease) };
                            }
                        };
                        result.outcome = Ok(ValidatedBuildingPlacement {
                            terrain_binding,
                            translation: Vec3::new(
                                result.request.world_xz.x,
                                root_y,
                                result.request.world_xz.y,
                            ),
                            minimum_ground: platform_height,
                            maximum_ground: platform_height,
                        });
                        result.sparse_leveling = Some(SparseBuildingLevelingState::Prepared(
                            Arc::new(SparseBuildingLevelingOutput { edit }),
                        ));
                    }
                    Err(error) => result.outcome = Err(error),
                }
                BuildingValidationTaskOutput {
                    result,
                    lease: Some(lease),
                }
            })
            .await
    })
}
