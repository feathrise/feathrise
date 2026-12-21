//! 用真实地表快照核验摆放插件对迟到结果和多层地面的处理。
use super::*;
use feathrise_editor_scene_model::placement::grounding::PoseInput;

mod tests {
    use super::*;
    use feathrise_scene_content::{SceneTerrainBinding, TerrainId, TerrainObjectTransform};

    #[test]
    fn unchanged_records_and_failed_batches_still_reject_late_pose_or_mode_edits() {
        let mut record = super::super::tests::record();
        let frozen = PoseInput::capture(0, &record);
        assert!(frozen.matches_record(&record));
        record.height_mode = ScenePlacementHeightMode::FollowTerrain;
        assert!(!frozen.matches_record(&record));
        record.height_mode = ScenePlacementHeightMode::FixedHeight;
        record.translation[0] += 1.0;
        assert!(!frozen.matches_record(&record));
    }

    #[test]
    fn vertical_offset_scales_with_its_island_without_selecting_that_islands_roof() {
        let id = TerrainId::parse("stacked-island").unwrap();
        let mut record = super::super::tests::record();
        record.translation = [0.0, 8.0, 0.0];
        record.height_mode = ScenePlacementHeightMode::FollowTerrain;
        record.terrain_offset = 8.0;
        let mut binding = SceneTerrainBinding::capture(
            id.clone(),
            default(),
            TerrainObjectTransform {
                translation: record.translation,
                ..default()
            },
        )
        .unwrap();
        binding.local_height_offset = Some(8.0);
        record.terrain_binding = Some(binding);
        let mut positions = Vec::new();
        for y in [0.0, 6.0] {
            positions.extend([
                Vec3::new(-2.0, y, -2.0),
                Vec3::new(2.0, y, -2.0),
                Vec3::new(2.0, y, 2.0),
                Vec3::new(-2.0, y, 2.0),
            ]);
        }
        let shape = avian3d::prelude::Collider::trimesh(
            positions,
            vec![[0, 2, 1], [0, 3, 2], [4, 6, 5], [4, 7, 6]],
        );
        let pose = TerrainObjectTransform {
            translation: [10.0, 20.0, 0.0],
            yaw_degrees: 45.0,
            scale: [2.0, 3.0, 4.0],
            ..Default::default()
        };
        let ground = super::super::super::terrain_ground::TerrainGroundSnapshot::test_mesh(
            SceneId::parse("MAP-stacked").unwrap(),
            id,
            pose,
            shape,
        );
        let (_, changes) = feathrise_editor_placement::test_support::resolve_batch(
            &[PoseInput::capture(0, &record)],
            &ground,
            0,
        )
        .unwrap();
        let mut records = vec![record];
        for change in changes {
            let _ = change.apply(&mut records);
        }
        assert_eq!(records[0].translation, [10.0, 44.0, 0.0]); // 原洞底20米+缩放离地量24米；不是38米屋顶+24米。
        assert_eq!(records[0].yaw_degrees, 45.0);
        assert_eq!(records[0].scale, [2.0, 3.0, 4.0]);
        assert_eq!(
            records[0]
                .terrain_binding
                .as_ref()
                .unwrap()
                .local_height_offset,
            Some(8.0)
        );
    }
}
