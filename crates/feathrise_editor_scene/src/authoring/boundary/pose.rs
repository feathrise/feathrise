//! 空气墙与公共网格记录之间的作者适配，保留单墙身份和历史。

use super::{helpers::validate_path_geometry, path_history::commit_path_change};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundaryPath, SceneBoundaryRole, SceneBoundarySurface,
    ScenePlacementAssetTarget, ScenePlacementRecord};

pub(crate) fn commit_geometry_change(
    session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState,
    index: usize,
    before: SceneBoundaryPath,
    after: SceneBoundaryPath,
    status: &str,
) -> Result<(), String> {
    let draft = session.draft.as_ref().ok_or("场景尚未就绪")?;
    let bounds = draft.manifest.world_bounds().ok_or("场景范围无效")?;
    validate_path_geometry(&after, &draft.scene_id, bounds)?;
    if after.points.len() > before.points.len()
        && draft.boundaries.as_ref().is_some_and(|doc| {
            doc.paths.iter().map(|path| path.points.len()).sum::<usize>().saturating_sub(before.points.len())
                + after.points.len() > feathrise_scene_content::MAX_SCENE_BOUNDARY_POINTS_TOTAL
        })
    {
        return Err("场景空气墙控制点已达文件上限".into());
    }
    commit_path_change(session, editor, index, Some(before), Some(after), status)
}

/// 空气墙的登记和普通摆放分开，操作层收到相同的目标、顶点坐标与实例变换。
pub(crate) fn mesh_record(path: &SceneBoundaryPath, surface: Option<SceneBoundarySurface>) -> ScenePlacementRecord {
    let (origin, yaw_degrees, scale, asset_target) = surface.map_or(
        (Vec3::ZERO, 0.0, Vec3::ONE, ScenePlacementAssetTarget::default()),
        |surface| (surface.origin, surface.yaw_degrees, surface.scale, ScenePlacementAssetTarget::EditableMesh {
            geometry: surface.geometry, color_srgb: [112; 3], roughness_milli: 700, collision: path.enabled,
        }),
    );
    ScenePlacementRecord {
        id: path.id.clone(),
        asset_path: String::new(),
        asset_target,
        translation: origin.to_array(),
        scale: scale.to_array(),
        yaw_degrees,
        editor: Default::default(),
        collision_layer: Default::default(),
        height_mode: Default::default(),
        terrain_offset: 0.0,
        mesh_lod: None,
        terrain_binding: None,
        terrain_patch: None,
        building_preset_id: None,
        courtyard: None,
    }
}

pub(crate) fn commit_mesh_record(
    session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState,
    index: usize,
    before: &SceneBoundaryPath,
    record: &ScenePlacementRecord,
) -> Result<(), String> {
    let geometry = record.asset_target.editable_geometry().ok_or("空气墙编辑结果缺少网格")?;
    let mut after = before.clone();
    after.surface = Some(SceneBoundarySurface {
        origin: record.translation.into(), yaw_degrees: record.yaw_degrees, scale: record.scale.into(), geometry,
    });
    if after.role == SceneBoundaryRole::Internal {
        after.points.clear(); // 网格接管后不再保存一份独立的内部墙轮廓。
    }
    commit_geometry_change(session, editor, index, before.clone(), after, "已修改空气墙网格，可撤销")
}
