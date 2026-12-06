//! 空气墙保持世界 XZ 折线和独立高度；对象和点边编辑只提交一条单墙历史。

use super::{helpers::validate_path_geometry, path_history::commit_path_change};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use bevy::prelude::*;
use feathrise_scene_content::SceneBoundaryPath;

#[derive(Clone, Copy)]
pub(crate) struct BoundaryShape {
    pub bottom: f32,
    pub top: f32,
    pub thickness: f32,
}

impl From<&SceneBoundaryPath> for BoundaryShape {
    fn from(path: &SceneBoundaryPath) -> Self {
        Self { bottom: path.bottom_y, top: path.top_y, thickness: path.thickness }
    }
}

/// 稳定帧只把姿态用于已经可见的线段，松手才生成完整的新轮廓。
#[derive(Clone, Copy)]
pub(crate) struct BoundaryPose {
    pub origin: Vec3,
    pub position: Vec3,
    pub yaw: f32,
    pub scale: Vec3,
    pub uniform: bool,
}

impl BoundaryPose {
    pub fn at(origin: Vec3) -> Self {
        Self { origin, position: origin, yaw: 0.0, scale: Vec3::ONE, uniform: false }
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
            thickness: if self.uniform { path.thickness * self.scale.x } else { path.thickness },
        }
    }

    pub fn apply(self, path: &SceneBoundaryPath) -> SceneBoundaryPath {
        let shape = self.shape(path);
        let mut result = path.clone();
        for point in &mut result.points {
            *point = self.point(*point);
        }
        result.bottom_y = shape.bottom;
        result.top_y = shape.top;
        result.thickness = shape.thickness;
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
