//! 连续画笔与严格悬停分离：后台完成点保持原射线，只有已证实的同表面路径可插值。

use super::resources::CursorIdentity;

/// 本笔自己会推进作者修订；消费方仍负责校验预期修订，光标连续性只放行这一字段。
pub(super) fn same_context(previous: &CursorIdentity, current: &CursorIdentity) -> bool {
    let mut previous = previous.clone();
    previous.revision = current.revision;
    previous == *current
}

/// 本网格雕刻换代时保留最后真点的显示；写入仍用严格新快照，移动/旋转或换源绝不沿用旧圈。
pub(super) fn same_display_context(sample: &super::resources::CursorDisplaySample,
    current: &CursorIdentity, draft: Option<&crate::authoring::EditorSceneDraft>) -> bool {
    if same_context(&sample.identity, current) { return true; }
    let definition = draft.and_then(|draft| draft.terrain_documents.active.as_ref())
        .filter(|canvas| canvas.definition.id == sample.hit.terrain).map(|canvas| &canvas.definition);
    if definition.zip(sample.definition.as_ref()).is_none_or(|(current, previous)| !same_display_source(current, previous)) {
        return false;
    }
    let mut previous = sample.identity.clone();
    previous.revision = current.revision;
    previous.terrain_revision = current.terrain_revision;
    previous.ground_snapshot = current.ground_snapshot.clone();
    previous == *current // 相机、场景、工具、可见性等门保持原样；只忽略同来源高度的短暂在途状态。
}

fn same_display_source(a: &feathrise_scene_content::SceneTerrainObject, b: &feathrise_scene_content::SceneTerrainObject) -> bool {
    // 只核对决定落点位置的小型来源字段，不能在每帧显示门遍历任意数量的LOD/拼接/画布列表。
    a.id == b.id && a.enabled == b.enabled && a.transform == b.transform
        && a.world_min == b.world_min && a.world_max == b.world_max
        && a.terrain.kind == b.terrain.kind && a.terrain.glb_path == b.terrain.glb_path
        && a.terrain.height_path == b.terrain.height_path && a.terrain.resolution == b.terrain.resolution
        && a.terrain.base_height == b.terrain.base_height && a.terrain.height_scale == b.terrain.height_scale
        && a.voxel.as_ref().map(|v| (v.cell_size_meters, v.min, v.max, &v.source_path))
            == b.voxel.as_ref().map(|v| (v.cell_size_meters, v.min, v.max, &v.source_path))
}

#[cfg(test)]
mod tests {
    use super::super::TerrainGroundSnapshot;
    use bevy::prelude::*;
    use feathrise_editor_scene_model::terrain::GroundRay;
    use feathrise_scene_content::TerrainId;
    use std::collections::BTreeSet;
    use feathrise_scene_content::{SceneId, TerrainObjectTransform};
    use std::sync::Arc;

    fn plane(min: f32, max: f32) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        (
            vec![
                Vec3::new(min, 0.0, -1.0),
                Vec3::new(max, 0.0, -1.0),
                Vec3::new(max, 0.0, 1.0),
                Vec3::new(min, 0.0, 1.0),
            ],
            vec![[0, 2, 1], [0, 3, 2]],
        )
    }

    fn camera() -> Mat4 {
        Transform::from_xyz(0.0, 10.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y).to_matrix()
    }

    /// 真实射线命中后才检查连续性，跨对象或遮挡都不能产生插值起点。
    fn paint_from(ground: &TerrainGroundSnapshot, hidden: &BTreeSet<TerrainId>, owner: &TerrainId, from: Vec3, to: Vec3) -> Option<Vec3> {
        let camera = camera();
        let origin = camera.w_axis.truncate();
        let ray = GroundRay {
            origin,
            direction: (to - origin).normalize(),
            camera,
            orthographic: false,
            paint: Some(crate::types::EditorTool::Surface),
            previous: Some((owner.clone(), from)),
        };
        let trace = (feathrise_editor_terrain::TERRAIN_TOOLS.trace)(ground, hidden, ray);
        trace.complete.unwrap();
        let hit = trace.visible.unwrap();
        assert!(hit.point.distance(to) < 0.001);
        hit.paint_from
    }

    #[test]
    fn continuous_paint_path_uses_the_actual_connected_mesh_and_rejects_an_island_gap() {
        let map = SceneId::parse("MAP-paint-path").unwrap();
        let owner = TerrainId::parse("paint-path").unwrap();
        for gap in [false, true] {
            let (mut vertices, mut faces) = plane(-4.0, if gap { -1.0 } else { 4.0 });
            if gap {
                let (other, indices) = plane(1.0, 4.0);
                let base = vertices.len() as u32;
                vertices.extend(other);
                faces.extend(
                    indices
                        .into_iter()
                        .map(|face| face.map(|index| index + base)),
                );
            }
            let ground = TerrainGroundSnapshot::test_mesh(
                map.clone(),
                owner.clone(),
                TerrainObjectTransform::default(),
                avian3d::prelude::Collider::trimesh(vertices, faces),
            );
            let from = Vec3::new(-3.0, 0.0, 0.0);
            assert_eq!(
                paint_from(
                    &ground,
                    &BTreeSet::new(),
                    &owner,
                    from,
                    Vec3::new(3.0, 0.0, 0.0),
                ),
                (!gap).then_some(from)
            );
            assert!(
                paint_from(
                    &ground,
                    &BTreeSet::new(),
                    &TerrainId::parse("other-grid").unwrap(),
                    from,
                    Vec3::new(3.0, 0.0, 0.0),
                )
                .is_none()
            );
        }
    }

    #[test]
    fn continuous_paint_path_cannot_connect_visible_endpoints_through_another_grid_occluder() {
        let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let mut target = draft.manifest.terrain_objects_for_edit()[0].clone();
        target.id = TerrainId::parse("paint-target").unwrap();
        target.transform = TerrainObjectTransform {
            scale: [4.0, 1.0, 4.0],
            ..Default::default()
        };
        let mut blocker = target.clone();
        blocker.id = TerrainId::parse("paint-blocker").unwrap();
        blocker.transform = TerrainObjectTransform {
            translation: [0.0, 5.0, 2.0],
            scale: [0.2, 1.0, 0.2],
            ..Default::default()
        };
        let (vertices, faces) = plane(-1.0, 1.0);
        let ground = TerrainGroundSnapshot::test_meshes(
            draft.scene_id,
            &[target.clone(), blocker.clone()],
            avian3d::prelude::Collider::trimesh(vertices, faces),
        );
        let from = Vec3::new(-2.0, 0.0, 0.0);
        let to = Vec3::new(2.0, 0.0, 0.0);
        for point in [from, to] {
            let eye = camera().w_axis.truncate();
            assert_eq!(
                ground.ray(eye, (point - eye).normalize()).unwrap().0,
                target.id
            );
        }
        assert!(
            paint_from(
                &ground,
                &BTreeSet::new(),
                &target.id,
                from,
                to,
            )
            .is_none()
        );
        assert_eq!(
            paint_from(
                &ground,
                &BTreeSet::from([blocker.id]),
                &target.id,
                from,
                to,
            ),
            Some(from)
        );
    }
}
