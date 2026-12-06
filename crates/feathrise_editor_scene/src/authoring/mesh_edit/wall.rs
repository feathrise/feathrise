//! 空气墙折线把共享点边操作写回世界 XZ。渲染与碰撞继续消费同一条作者轮廓。

use super::{selection::MeshSelection, types::EditRecord};
use bevy::prelude::*;
use feathrise_scene_content::{MAX_SCENE_BOUNDARY_POINTS_PER_PATH, MIN_SCENE_BOUNDARY_SEGMENT_METERS, SceneBoundaryPath};
use std::sync::Arc;

pub(super) fn translate(path: &SceneBoundaryPath, selected: &MeshSelection, delta: Vec2) -> Result<EditRecord, String> {
    let mut result = path.clone();
    for index in selected.iter() {
        let point = result.points.get_mut(index).ok_or("控制点已变化")?;
        *point = (Vec2::from_array(*point) + delta).to_array();
    }
    Ok(EditRecord::Wall(Arc::new(result)))
}

pub(super) fn subdivide(path: &SceneBoundaryPath, edges: &MeshSelection, cuts: u8)
    -> Result<(EditRecord, MeshSelection), String> {
    let count = path.points.len();
    let edge_count = count - usize::from(!path.closed);
    let cuts = usize::from(cuts);
    let total = count + edges.len() * cuts;
    if total > MAX_SCENE_BOUNDARY_POINTS_PER_PATH || edges.iter().any(|index| index >= edge_count) {
        return Err("细分后控制点超出空气墙容量".into());
    }
    let mut points = Vec::with_capacity(total);
    let mut selection = MeshSelection::default();
    for (index, &a) in path.points.iter().enumerate() {
        points.push(a);
        if edges.contains(index) {
            let a = Vec2::from_array(a);
            let b = Vec2::from_array(path.points[(index + 1) % count]);
            if a.distance(b) / ((cuts + 1) as f32) < MIN_SCENE_BOUNDARY_SEGMENT_METERS {
                return Err("线段太短，无法按当前切数细分".into());
            }
            for cut in 1..=cuts {
                selection.insert(points.len());
                points.push(a.lerp(b, cut as f32 / ((cuts + 1) as f32)).to_array());
            }
        }
    }
    let mut result = path.clone();
    result.points = points;
    Ok((EditRecord::Wall(Arc::new(result)), selection))
}
