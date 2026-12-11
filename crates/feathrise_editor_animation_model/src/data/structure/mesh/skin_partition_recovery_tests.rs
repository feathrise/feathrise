//! 真实多作者文件中逐组回退、保留和不可恢复歧义的事务回归。

use super::*;
use crate::data::{GlbSkinPart, GlbSkinPartition, GlbWideWeights, tests::skin_partition_fixture as fixture};
use bevy::prelude::Mat4;
use serde_json::json;

fn two_authors() -> (GlbStructure, usize) {
    let mut structure = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let other = structure.json["nodes"].as_array().unwrap().len();
    structure.json["nodes"].as_array_mut().unwrap().push(json!({"name":"other author","mesh":0,"skin":0}));
    structure.json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(other));
    let mut rows = Vec::new();
    for _ in 0..4 {
        for joint in [0_u32; 4] { rows.extend(joint.to_le_bytes()); }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
    }
    let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
    let local = [0_u16; 12];
    let pieces = [
        GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,1,2], indices: &[0,1,2],
            elements: &[0], joints: &[0,1], local_joints: &local },
        GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,2,3], indices: &[0,1,2],
            elements: &[1], joints: &[0,1], local_joints: &local },
    ];
    let partition = GlbSkinPartition { node: other, mesh: 0, skin: 0,
        inverse_bindposes: &[Mat4::IDENTITY; 2], weights: &weights, parts: &pieces };
    structure.replace_partitioned_skin_weights(&[partition], &AtomicBool::new(false)).unwrap();
    (structure, other)
}

fn change_first_part_position(structure: &mut GlbStructure) {
    let entry = &structure.json["extensions"][metadata::EXTENSION]["nodes"][0];
    let mesh = entry["parts"][1]["mesh"].as_u64().unwrap() as usize;
    let accessor = structure.json["meshes"][mesh]["primitives"][0]["attributes"]["POSITION"]
        .as_u64().unwrap() as usize;
    let definition = &structure.json["accessors"][accessor];
    let view = definition["bufferView"].as_u64().unwrap() as usize;
    let start = structure.json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize
        + definition["byteOffset"].as_u64().unwrap_or(0) as usize;
    std::sync::Arc::make_mut(&mut structure.binary)[start..start + 4]
        .copy_from_slice(&0.25_f32.to_le_bytes());
}

#[test]
fn changed_author_group_keeps_other_verified_group_and_retains_it_on_save() {
    let (mut structure, other) = two_authors();
    change_first_part_position(&mut structure);
    let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
    assert!(view.parts().fallback_reason.is_some());
    assert!(!view.node(0).unwrap().unwrap().partitioned);
    assert!(view.node(other).unwrap().unwrap().partitioned);
    let generated_other = *view.parts().generated_nodes.first().unwrap();
    assert!(view.node(generated_other).unwrap().is_none());
    drop(view);
    structure.retain_verified_skin_partitions(&AtomicBool::new(false)).unwrap();
    let retained = structure.author_skin_parts(&AtomicBool::new(false)).unwrap();
    assert_eq!(retained.nodes.keys().copied().collect::<Vec<_>>(), [other]);
}

#[test]
fn ambiguous_group_ownership_never_clears_the_metadata() {
    let (mut structure, _) = two_authors();
    let shared = structure.json["extensions"][metadata::EXTENSION]["nodes"][0]["parts"][1]["node"].clone();
    structure.json["extensions"][metadata::EXTENSION]["nodes"][1]["parts"][1]["node"] = shared;
    let before = structure.encode().unwrap();
    assert!(structure.retain_verified_skin_partitions(&AtomicBool::new(false)).is_err());
    assert_eq!(structure.encode().unwrap(), before);
    assert!(structure.retain_verified_skin_partitions(&AtomicBool::new(true)).is_err());
    assert_eq!(structure.encode().unwrap(), before);
}

#[test]
fn required_or_unreadable_author_metadata_is_a_recoverable_conflict() {
    let mut required = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    change_first_part_position(&mut required);
    required.json["extensionsRequired"] = json!([metadata::EXTENSION]);
    let before = required.encode().unwrap();
    assert!(required.retain_verified_skin_partitions(&AtomicBool::new(false)).is_err());
    assert_eq!(required.encode().unwrap(), before);

    let (mut unreadable, _) = two_authors();
    unreadable.json["extensions"][metadata::EXTENSION]["nodes"][0]["fingerprint"] = json!("not a digest");
    let before = unreadable.encode().unwrap();
    assert!(unreadable.retain_verified_skin_partitions(&AtomicBool::new(false)).is_err());
    assert_eq!(unreadable.encode().unwrap(), before);
}
