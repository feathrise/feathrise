//! 外部应用数据关联派生节点时，真实保存不得丢失原节点或静默更换目标。

use super::*;
use crate::data::{GlbSkinPart, tests::skin_partition_fixture as fixture};
use bevy::prelude::Mat4;
use std::sync::atomic::AtomicBool;

pub(super) fn rewrite_same_partition(structure: &mut GlbStructure) -> Result<(), String> {
    rewrite_with_joint(structure, 1)
}

fn rewrite_with_joint(structure: &mut GlbStructure, target: u16) -> Result<(), String> {
    let mut rows = Vec::new();
    for vertex in 0..4 {
        // 真实改变共享作者顶点的权重，避免空事务或原地重写冒充身份交接。
        for joint in [if vertex == 0 { u32::from(target) } else { 0 }, 0, 0, 0] { rows.extend(joint.to_le_bytes()); }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
    }
    let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
    let mut local = [0_u16; 12];
    local[0] = target;
    let pieces = [
        GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,1,2], indices: &[0,1,2],
            elements: &[0], joints: &[0,1], local_joints: &local },
        GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,2,3], indices: &[0,1,2],
            elements: &[1], joints: &[0,1], local_joints: &local },
    ];
    let partition = GlbSkinPartition { node: 0, mesh: 0, skin: 0,
        inverse_bindposes: &[Mat4::IDENTITY; 2], weights: &weights, parts: &pieces };
    structure.replace_partitioned_skin_weights(&[partition], &AtomicBool::new(false))
}

#[test]
fn external_extras_keep_the_same_generated_node_or_a_recoverable_conflict() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let old = source.authoring_view(&AtomicBool::new(false)).unwrap();
    let generated = *old.parts().generated_nodes.first().unwrap();
    let before_map = (0..3).map(|vertex| old.drawing(generated).unwrap().1.author_vertex(vertex).unwrap())
        .collect::<Vec<_>>();
    drop(old);
    // 任意应用 extras 的含义未知，不得在重分片时让它悄悄引用被清空的旧节点。
    source.json["nodes"][0]["extras"]["vendor_target"] = json!({"node": generated});
    // 后续普通节点使旧分片不再是 JSON 尾部，避免因复用数组下标掩盖身份损失。
    let extra = source.json["nodes"].as_array().unwrap().len();
    source.json["nodes"].as_array_mut().unwrap().push(json!({"name":"后续真实节点"}));
    source.json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(extra));
    let before = source.encode().unwrap();
    match rewrite_same_partition(&mut source) {
        Err(_) => assert_eq!(source.encode().unwrap(), before, "失败时原文件和草稿必须保持完整"),
        Ok(()) => {
            let reopened = GlbStructure::from_bytes(&source.encode().unwrap()).unwrap();
            assert_eq!(reopened.json["nodes"][0]["extras"]["vendor_target"]["node"], json!(generated));
            let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
            let (owner, part) = view.drawing(generated).expect("外部引用的绘制节点必须仍然存在");
            assert_eq!(owner, 0);
            assert_eq!((0..3).map(|vertex| part.author_vertex(vertex).unwrap()).collect::<Vec<_>>(), before_map);
            assert!(reopened.json["nodes"][0]["children"].as_array().unwrap().contains(&json!(generated)));
            let rows = view.parts().nodes[&0].weights[&0];
            assert_eq!(u32::from_le_bytes(rows.bytes[0..4].try_into().unwrap()), 1,
                "成功时必须真的保存共享作者顶点的权重");
        }
    }
}

#[test]
fn unrelated_extras_do_not_block_partitioned_saving() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    source.json["nodes"][0]["extras"]["description"] = json!("作者自定义描述");
    source.json["nodes"][0]["extras"]["revision"] = json!(987654);
    rewrite_same_partition(&mut source).unwrap();
    let reopened = GlbStructure::from_bytes(&source.encode().unwrap()).unwrap();
    assert_eq!(reopened.json["nodes"][0]["extras"]["description"], json!("作者自定义描述"));
    assert_eq!(reopened.json["nodes"][0]["extras"]["revision"], json!(987654));
    let parts = reopened.author_skin_parts(&AtomicBool::new(false)).unwrap();
    assert_eq!(u32::from_le_bytes(parts.nodes[&0].weights[&0].bytes[0..4].try_into().unwrap()), 1);
}

#[test]
fn ordinary_revision_matching_generated_node_does_not_block_weight_save() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let generated = source.authoring_view(&AtomicBool::new(false)).unwrap().parts()
        .generated_nodes.iter().next().copied().unwrap();
    // revision 是应用自定义计数，不因为恰好同号就成为节点引用。
    source.json["nodes"][0]["extras"]["revision"] = json!(generated);
    rewrite_same_partition(&mut source).expect("普通 revision 不应禁止权重编辑");
    let reopened = GlbStructure::from_bytes(&source.encode().unwrap()).unwrap();
    assert_eq!(reopened.json["nodes"][0]["extras"]["revision"], json!(generated));
    let parts = reopened.author_skin_parts(&AtomicBool::new(false)).unwrap();
    assert_eq!(u32::from_le_bytes(parts.nodes[&0].weights[&0].bytes[0..4].try_into().unwrap()), 1);
}

#[test]
fn extras_json_pointer_keeps_its_node_when_mapping_is_unchanged() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let generated = source.authoring_view(&AtomicBool::new(false)).unwrap().parts()
        .generated_nodes.iter().next().copied().unwrap();
    source.json["nodes"][0]["extras"]["external_path"] = json!(format!("/nodes/{generated}/translation"));
    let before = source.encode().unwrap();
    rewrite_same_partition(&mut source).unwrap();
    let bytes = source.encode().unwrap();
    assert_eq!(bytes.len(), before.len(), "原位更新不能累积派生数据");
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
    assert_eq!(view.drawing(generated).unwrap().0, 0);
    assert_eq!(u32::from_le_bytes(view.parts().nodes[&0].weights[&0].bytes[0..4].try_into().unwrap()), 1);
}

#[test]
fn extras_float_node_index_keeps_its_node_when_mapping_is_unchanged() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let generated = source.authoring_view(&AtomicBool::new(false)).unwrap().parts()
        .generated_nodes.iter().next().copied().unwrap();
    source.json["nodes"][0]["extras"]["external_node"] = json!(generated as f64);
    let before = source.encode().unwrap();
    rewrite_same_partition(&mut source).unwrap();
    let bytes = source.encode().unwrap();
    assert_eq!(bytes.len(), before.len());
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
    assert_eq!(view.drawing(generated).unwrap().0, 0);
    assert_eq!(u32::from_le_bytes(view.parts().nodes[&0].weights[&0].bytes[0..4].try_into().unwrap()), 1);
}

#[test]
fn externally_shared_part_returns_conflict_without_changing_the_source() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let entry = &source.json["extensions"][EXTENSION]["nodes"][0]["parts"][1];
    let generated = entry["node"].as_u64().unwrap() as usize;
    let mesh = entry["mesh"].clone();
    let skin = entry["skin"].clone();
    source.json["nodes"][0]["extras"]["vendor_target"] = json!({"node": generated});
    let other = source.json["nodes"].as_array().unwrap().len();
    source.json["nodes"].as_array_mut().unwrap().push(json!({"name":"外部共享", "mesh":mesh, "skin":skin}));
    source.json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(other));
    let before = source.encode().unwrap();
    assert!(rewrite_same_partition(&mut source).is_err(), "共享资源不能被另一个作者对象原位改写");
    assert_eq!(source.encode().unwrap(), before);
}

#[test]
fn repeated_in_place_weight_changes_preserve_external_node_and_file_size() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let generated = source.authoring_view(&AtomicBool::new(false)).unwrap().parts()
        .generated_nodes.iter().next().copied().unwrap();
    source.json["nodes"][0]["extras"]["external_path"] = json!(format!("/nodes/{generated}/translation"));
    let length = source.encode().unwrap().len();
    for target in [1_u16, 0, 1, 0, 1] {
        rewrite_with_joint(&mut source, target).unwrap();
        let bytes = source.encode().unwrap();
        assert_eq!(bytes.len(), length, "重复保存不能累积派生资源");
        source = GlbStructure::from_bytes(&bytes).unwrap();
        let view = source.authoring_view(&AtomicBool::new(false)).unwrap();
        assert_eq!(view.drawing(generated).unwrap().0, 0);
        assert_eq!(u32::from_le_bytes(view.parts().nodes[&0].weights[&0].bytes[0..4].try_into().unwrap()), u32::from(target));
    }
}
