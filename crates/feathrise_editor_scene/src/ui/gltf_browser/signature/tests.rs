use std::collections::BTreeSet;

use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord};

use super::*;
use crate::ui::gltf_browser::retirement::{BrowserRetiredGeneration, BrowserRetirement};

fn placement(id: impl Into<String>, asset_path: impl Into<String>) -> ScenePlacementRecord {
    ScenePlacementRecord {
        collision_layer: Default::default(), mesh_lod: None,
        terrain_binding: None,
        editor: Default::default(),
        terrain_patch: None,
        id: id.into(),
        asset_path: asset_path.into(),
        asset_target: Default::default(), // 浏览签名基线使用可展开Scene0。
        building_preset_id: None,         // 普通浏览签名不附带建筑身份。
        courtyard: None,                  // 独立摆放记录不属于任何院落副本。
        translation: [0.0; 3],
        height_mode: feathrise_scene_content::ScenePlacementHeightMode::FixedHeight, // 树签名测试只比较结构身份。
        terrain_offset: 0.0, // 固定高度不携带离地偏移。
        yaw_degrees: 0.0,
        scale: [1.0; 3],
    }
}

#[test]
fn large_short_signature_indexes_the_tail_under_the_frame_budget() {
    let placements = (0..8_193)
        .map(|index| placement(format!("instance-{index}"), "gltf/shared.glb"))
        .collect::<Vec<_>>();
    let expanded = placements
        .iter()
        .map(|placement| placement.id.clone())
        .collect::<BTreeSet<_>>();
    let observation = BrowserSessionObservation {
        scene_objects_revision: Default::default(),
        draft_available: true,
        draft_scene_id: Some("MAP-budget".to_owned()),
        source_placement_count: placements.len(),
        placement_structure_revision: 7,
    };
    let mut build = BrowserSignatureBuild::new(observation);

    assert!(!advance_signature_build(&mut build, &placements, &expanded, None));
    assert_eq!(
        build.next_placement,
        MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME
    );
    assert_eq!(
        build.signature.len(),
        MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME
    ); // 第一帧不复制8192项。

    let mut frames = 1usize;
    while !advance_signature_build(&mut build, &placements, &expanded, None) {
        frames += 1;
    }
    frames += 1; // 最后一次返回true的推进同样占一个Update预算。

    assert_eq!(frames, placements.len().div_ceil(MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME));
    assert_eq!(build.signature.len(), placements.len());
    assert_eq!(
        build.asset_demand_counts["gltf/shared.glb"],
        placements.len()
    ); // 共享路径只保留一个强句柄需求键。
    assert_eq!(build.wanted_asset_paths.len(), 1);
    assert_eq!(
        build.placement_record_indices["instance-8192"],
        placements.len() - 1,
    ); // 最后一项也由分帧构建直接记录下标，后续数值拖动无需线性查找。
}

#[test]
fn duplicate_id_removes_expansion_and_all_provisional_asset_demand() {
    let placements = vec![
        placement("duplicate", "gltf/first.glb"),
        placement("duplicate", "gltf/second.glb"),
    ];
    let expanded = BTreeSet::from(["duplicate".to_owned()]);
    let mut build = BrowserSignatureBuild::new(BrowserSessionObservation {
        scene_objects_revision: Default::default(),
        draft_available: true,
        draft_scene_id: Some("MAP-duplicate".to_owned()),
        source_placement_count: placements.len(),
        placement_structure_revision: 1,
    });

    assert!(advance_signature_build(&mut build, &placements, &expanded, None));

    assert!(build.duplicate_ids.contains("duplicate"));
    assert!(!build.placement_asset_paths.contains_key("duplicate"));
    assert!(!build.placement_record_indices.contains_key("duplicate")); // 重复ID不能获得任意一条写回下标。
    assert!(!build.expanded_live.contains("duplicate"));
    assert!(build.asset_demand_counts.is_empty());
    assert!(build.wanted_asset_paths.is_empty());
}

#[test]
fn collapsed_duplicate_preserves_the_other_expanded_instance_of_the_same_asset() {
    let shared = "gltf/shared.glb";
    let records = [placement("expanded", shared), placement("duplicate", shared), placement("duplicate", shared)];
    let mut build = BrowserSignatureBuild::new(BrowserSessionObservation {
        source_placement_count: records.len(), ..Default::default()
    });
    let expanded = BTreeSet::from(["expanded".to_owned()]);
    assert!(advance_signature_build(&mut build, &records, &expanded, None));
    assert_eq!(build.expanded_live, expanded);
    assert_eq!(build.asset_demand_counts.get(shared), Some(&1));
    assert!(build.wanted_asset_paths.contains(shared));
}

#[test]
fn primitive_target_never_restores_scene_expansion_or_asset_demand() {
    let mut primitive = placement("leaf", "gltf/plant.glb");
    primitive.asset_target = ScenePlacementAssetTarget::Primitive {
        mesh: 6,
        primitive: 0,
        material: Some(2),
        collision: false,
    };
    let expanded = BTreeSet::from([primitive.id.clone()]); // 模拟该ID上一代曾经还是展开的Scene0。
    let mut build = BrowserSignatureBuild::new(BrowserSessionObservation {
        scene_objects_revision: Default::default(),
        draft_available: true,
        draft_scene_id: Some("MAP-primitive-browser".to_owned()),
        source_placement_count: 1,
        placement_structure_revision: 2,
    });

    assert!(advance_signature_build(&mut build, &[primitive], &expanded, None));
    assert!(!build.expanded_live.contains("leaf"));
    assert!(build.asset_demand_counts.is_empty());
    assert!(build.wanted_asset_paths.is_empty());
    assert_eq!(
        build.signature[0].asset_target,
        ScenePlacementAssetTarget::Primitive {
            mesh: 6,
            primitive: 0,
            material: Some(2),
            collision: false,
        },
    ); // 子资产仍进入根和作者下标索引，但绝不为同路径加载完整Scene0树。
}

#[test]
fn records_after_the_old_limit_also_invalidate_duplicate_ids() {
    let mut placements = (0..8_192)
        .map(|index| placement(format!("instance-{index}"), format!("gltf/{index}.glb")))
        .collect::<Vec<_>>();
    placements.push(placement("instance-0", "gltf/duplicate.glb"));
    let mut build = BrowserSignatureBuild::new(BrowserSessionObservation {
        scene_objects_revision: Default::default(),
        draft_available: true,
        draft_scene_id: Some("MAP-limit".to_owned()),
        source_placement_count: placements.len(),
        placement_structure_revision: 1,
    });
    let expanded = BTreeSet::new();

    while !advance_signature_build(&mut build, &placements, &expanded, None) {}

    assert_eq!(build.signature.len(), placements.len());
    assert!(build.duplicate_ids.contains("instance-0"));
    assert!(!build.placement_record_indices.contains_key("instance-0"));
}

#[test]
fn signature_string_budget_yields_between_records() {
    let records = [placement("first", "a".repeat(MAX_GLTF_SIGNATURE_STRING_BYTES_PER_FRAME)),
        placement("second", "gltf/model.glb")];
    let mut build = BrowserSignatureBuild::new(BrowserSessionObservation {
        source_placement_count: records.len(), ..Default::default()
    });
    let expanded = BTreeSet::new();
    assert!(!advance_signature_build(&mut build, &records, &expanded, None));
    assert_eq!(build.next_placement, 1);
    assert!(advance_signature_build(&mut build, &records, &expanded, None));
    assert_eq!(build.signature.len(), records.len());
}

#[test]
fn completed_signature_auxiliary_index_retires_across_frames() {
    let mut build = BrowserSignatureBuild::new(BrowserSessionObservation::default());
    build.seen_ids = (0..8_193)
        .map(|index| format!("completed-instance-{index}"))
        .collect(); // 最终签名发布后仍留在草稿内的唯一辅助索引。
    let mut generation = BrowserRetiredGeneration::default();
    generation.signature_build(Some(build));
    let mut retirement = BrowserRetirement::default();
    retirement.enqueue_normal_reserved(generation);

    retirement.advance_frame();
    assert!(!retirement.is_empty()); // 大量 seen_ids 的释放分摊到后续帧。
    let mut frames = 1usize;
    while !retirement.is_empty() {
        retirement.advance_frame();
        frames += 1;
    }

    assert!(frames > 1); // 固定元素/字节预算逐帧清空完成草稿壳。
}
