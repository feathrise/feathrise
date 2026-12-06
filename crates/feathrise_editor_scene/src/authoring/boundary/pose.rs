//! 空气墙与公共网格记录之间的作者适配，保留单墙身份和历史。

use super::{helpers::validate_path_geometry, path_history::commit_path_change};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundaryPath, SceneBoundaryRole, SceneBoundarySurface,
    ScenePlacementAssetTarget, ScenePlacementRecord};

#[derive(Clone, Copy)]
pub(crate) struct BoundaryShape {
    pub bottom: f32,
    pub top: f32,
}

impl From<&SceneBoundaryPath> for BoundaryShape {
    fn from(path: &SceneBoundaryPath) -> Self {
        path.surface.as_ref().map_or(Self { bottom: path.bottom_y, top: path.top_y }, |surface| {
            let [min, max] = surface.bounds();
            Self { bottom: min.y, top: max.y }
        })
    }
}

/// 稳定帧只把姿态用于已经可见的线段，松手才生成完整的新轮廓。
#[derive(Clone, Copy)]
pub(crate) struct BoundaryPose {
    pub origin: Vec3,
    pub position: Vec3,
    pub yaw: f32,
    pub scale: Vec3,
}

impl BoundaryPose {
    pub fn at(origin: Vec3) -> Self {
        Self { origin, position: origin, yaw: 0.0, scale: Vec3::ONE }
    }

    pub fn point(self, point: [f32; 2]) -> [f32; 2] {
        if self.scale == Vec3::ONE && self.yaw == 0.0 {
            return (Vec2::from_array(point) + (self.position - self.origin).xz()).to_array();
        }
        let local = (Vec3::new(point[0], self.origin.y, point[1]) - self.origin) * self.scale;
        (self.position + Quat::from_rotation_y(self.yaw.to_radians()) * local).xz().to_array()
    }

    pub fn shape(self, path: &SceneBoundaryPath) -> BoundaryShape {
        let delta_y = self.position.y - self.origin.y;
        let height = |y| if self.scale.y == 1.0 { y + delta_y }
            else { self.position.y + (y - self.origin.y) * self.scale.y };
        BoundaryShape {
            bottom: height(path.bottom_y),
            top: height(path.top_y),
        }
    }

    pub fn surface_transform(self, surface: &SceneBoundarySurface) -> Transform {
        let transform = surface.transform();
        let minimum = Vec3::splat(feathrise_scene_content::MIN_SCENE_PLACEMENT_SCALE);
        let maximum = Vec3::splat(feathrise_scene_content::MAX_SCENE_PLACEMENT_SCALE);
        let scale = (transform.scale * self.scale).clamp(minimum, maximum);
        let local_origin = transform.rotation.inverse() * (transform.translation - self.origin);
        let rotation = Quat::from_rotation_y(self.yaw.to_radians()) * transform.rotation;
        Transform::from_translation(self.position + rotation * (local_origin * (scale / transform.scale)))
            .with_rotation(rotation)
            .with_scale(scale)
    }

    pub fn apply(self, path: &SceneBoundaryPath) -> SceneBoundaryPath {
        let mut result = path.clone();
        if let Some(surface) = &mut result.surface {
            // 对象变换与普通实例相同，只修改位置、方向和局部比例。
            // 大型墙面也复用原拓扑，松键时无需重新检查每个顶点。
            if self.position != self.origin || self.yaw != 0.0 || self.scale != Vec3::ONE {
                let transform = self.surface_transform(surface);
                surface.origin = transform.translation;
                surface.yaw_degrees = (surface.yaw_degrees + self.yaw).rem_euclid(360.0);
                surface.scale = transform.scale;
            }
        } else {
            let shape = self.shape(path);
            for point in &mut result.points {
                *point = self.point(*point);
            }
            result.bottom_y = shape.bottom;
            result.top_y = shape.top;
        }
        result
    }
}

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
            geometry: surface.geometry, color_srgb: [5, 97, 184], roughness_milli: 700, collision: path.enabled,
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
        water_surfaces: Vec::new(),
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
