//! 应用变换前核对所有已保存片段。后台折入几何，成功前不更改原显示与碰撞。
use bevy::{
    math::{DAffine3, DVec3},
    prelude::*,
};
use feathrise_editor_scene_model::placement::{
    pose::{placement_rotation, set_placement_rotation},
    transform::{ApplyPart, Candidate},
};
use feathrise_scene_content::{SceneId, ScenePlacementHeightMode, ScenePlacementRecord};

pub(super) fn bake(
    before: &ScenePlacementRecord,
    scene: &SceneId,
    bounds: Rect,
    part: ApplyPart,
    path: Option<std::path::PathBuf>,
) -> Result<Option<Candidate>, String> {
    if let Some(path) = path {
        let glb = feathrise_editor_assets::glb_metadata::read_directory(&path)?;
        if has_animation_channels(&glb, &before.id) {
            return Err("此对象已绑定到场景动画".to_owned());
        }
    }
    bake_record(before, scene, bounds, part)
}

fn has_animation_channels(glb: &serde_json::Value, id: &str) -> bool {
    let Some(nodes) = glb["nodes"].as_array() else {
        return false;
    };
    glb["animations"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|clip| clip["channels"].as_array().into_iter().flatten())
        .filter_map(|channel| usize::try_from(channel["target"]["node"].as_u64()?).ok())
        .any(|index| {
            nodes
                .get(index)
                .is_some_and(|node| node["extras"]["feathrise_id"].as_str() == Some(id))
        })
}

fn bake_record(
    before: &ScenePlacementRecord,
    scene: &SceneId,
    bounds: Rect,
    part: ApplyPart,
) -> Result<Option<Candidate>, String> {
    let mut record = before.clone();
    let (position, rotation, scale) = part.components();
    if position && record.translation != [0.0; 3] {
        if record.height_mode == ScenePlacementHeightMode::FollowTerrain {
            return Err("请先将跟随地形的对象设为固定高度，再应用位置".into());
        }
        record.translation = [0.0; 3];
    }
    let original_rotation = placement_rotation(before);
    if rotation {
        set_placement_rotation(&mut record, Quat::IDENTITY)?;
    }
    if scale {
        record.scale = [1.0; 3];
    }
    if record == *before {
        return Ok(None);
    }

    // 对非均匀缩放也必须用完整仿射矩阵。保留变换乘回去后，网格仍占据原来的世界位置。
    let matrix = |record: &ScenePlacementRecord, rotation: Quat| {
        DAffine3::from_scale_rotation_translation(
            Vec3::from_array(record.scale).as_dvec3(),
            rotation.as_dquat().normalize(),
            Vec3::from_array(record.translation).as_dvec3(),
        )
    };
    let bake =
        matrix(&record, placement_rotation(&record)).inverse() * matrix(before, original_rotation);
    let geometry = before
        .asset_target
        .editable_geometry()
        .ok_or("当前网格没有可应用的作者几何")?;
    let mut vertices = Vec::with_capacity(geometry.vertex_count());
    for vertex in geometry.vertices() {
        let point = DVec3::from_array(vertex.map(f64::from)) * 0.0005;
        let value = (bake.transform_point3(point) * 2000.0).round();
        if !value.is_finite()
            || value.min_element() < f64::from(i32::MIN)
            || value.max_element() > f64::from(i32::MAX)
        {
            return Err("应用后的顶点超过可保存的坐标范围".into());
        }
        vertices.push(value.to_array().map(|coordinate| coordinate as i32));
    }
    if vertices != geometry.vertices() {
        record.asset_target = before
            .asset_target
            .with_editable_geometry(geometry.with_vertices(vertices)?)?;
    }
    let transform = record
        .validated_transform(scene, bounds)?
        .with_rotation(placement_rotation(&record));
    Ok(Some(Candidate { record, transform }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::record;
    use feathrise_scene_content::ScenePlacementsAsset;

    fn assert_geometry_preserved(before: &ScenePlacementRecord, after: &ScenePlacementRecord) {
        let world_points = |record: &ScenePlacementRecord| {
            record
                .asset_target
                .editable_geometry()
                .unwrap()
                .vertices()
                .iter()
                .map(|point| {
                    Vec3::from_array(record.translation)
                        + placement_rotation(record)
                            * (Vec3::from_array(point.map(|value| value as f32 * 0.0005))
                                * Vec3::from_array(record.scale))
                })
                .collect::<Vec<_>>()
        };
        let points = world_points(before);
        let baked = world_points(after);
        // 每一轴最多半个半毫米刻度，误差只可能被保留的缩放放大。
        let tolerance = Vec3::from_array(after.scale).length() * 0.00025 + 1e-5;
        assert_eq!(points.len(), baked.len());
        for (original, new) in points.into_iter().zip(baked) {
            assert!(
                original.distance(new) <= tolerance,
                "{original:?} != {new:?}"
            );
        }
    }

    #[test]
    fn each_part_clears_its_fields_and_keeps_nonuniform_world_geometry_on_reload() {
        let scene = SceneId("SCENE-apply-transform".into());
        let before = record();
        for (part, position, rotation, scale) in [
            (ApplyPart::Position, true, false, false),
            (ApplyPart::Rotation, false, true, false),
            (ApplyPart::Scale, false, false, true),
            (ApplyPart::RotationScale, false, true, true),
            (ApplyPart::All, true, true, true),
        ] {
            let result = bake_record(&before, &scene, Rect::default(), part)
                .unwrap()
                .unwrap()
                .record;
            assert_eq!(
                result.translation,
                if position {
                    [0.0; 3]
                } else {
                    before.translation
                }
            );
            assert_eq!(
                placement_rotation(&result),
                if rotation {
                    Quat::IDENTITY
                } else {
                    placement_rotation(&before)
                }
            );
            assert_eq!(result.scale, if scale { [1.0; 3] } else { before.scale });
            assert_eq!(result.id, before.id);
            assert_eq!(result.editor, before.editor);
            assert_geometry_preserved(&before, &result);

            let path = "scenes/SCENE-apply-transform/scene.glb";
            let placements = ScenePlacementsAsset {
                scene_id: scene.clone(),
                placements: vec![result.clone()],
                ..default()
            };
            let bytes =
                feathrise_scene_content::write_scene_placements_glb(&placements, path, None)
                    .unwrap();
            let reloaded = feathrise_scene_content::read_scene_placements(&bytes, path).unwrap();
            let reloaded = &reloaded.placements[0];
            assert_eq!(
                reloaded.asset_target, result.asset_target,
                "材质和碰撞随几何保存"
            );
            assert_geometry_preserved(&before, reloaded);
        }
    }

    #[test]
    fn position_requires_fixed_height_and_identity_needs_no_candidate() {
        let scene = SceneId("SCENE-apply-transform".into());
        let mut before = record();
        before.height_mode = ScenePlacementHeightMode::FollowTerrain;
        assert!(bake_record(&before, &scene, Rect::default(), ApplyPart::Position).is_err());
        assert!(bake_record(&before, &scene, Rect::default(), ApplyPart::Rotation).is_ok());
        assert!(bake_record(&before, &scene, Rect::default(), ApplyPart::RotationScale).is_ok());
        before.scale = [1.0; 3];
        assert!(
            bake_record(&before, &scene, Rect::default(), ApplyPart::Scale)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn all_saved_clips_are_considered_when_protecting_animated_targets() {
        let value = serde_json::json!({
            "nodes": [{"extras": {"feathrise_id":"mesh-a"}}, {"extras": {"feathrise_id":"mesh-b"}}],
            "animations": [
                {"channels": [{"target": {"node": 0, "path":"rotation"}}]},
                {"channels": [{"target": {"node": 1, "path":"scale"}}]}
            ]
        });
        assert!(has_animation_channels(&value, "mesh-a"));
        assert!(has_animation_channels(&value, "mesh-b"));
        assert!(!has_animation_channels(&value, "mesh-c"));
    }
}
