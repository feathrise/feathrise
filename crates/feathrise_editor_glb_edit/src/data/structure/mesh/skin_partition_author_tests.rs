//! 同一实际分片文件在作者视图与标准回退视图中的身份回归。

use super::*;
use crate::data::{GlbStructure, tests::skin_partition_fixture as fixture};
use serde_json::json;
use std::sync::atomic::AtomicBool;

fn partitioned_with(second_vertices: &[u32]) -> Result<GlbStructure, String> {
    GlbStructure::from_bytes(&fixture::partitioned_with_second_vertices(second_vertices)?)
}

fn partitioned() -> GlbStructure { partitioned_with(&[0,2,3]).unwrap() }

#[test]
fn verified_authoring_view_uses_the_complete_original_mesh_and_omits_only_generated_nodes() {
    let structure = partitioned();
    assert_ne!(structure.node(0).unwrap().mesh, Some(0), "夹具必须采用真实分片");
    assert_eq!(structure.primitive_geometry(0, 0).unwrap().1.len(), 3);
    let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
    assert!(view.parts().fallback_reason.is_none());
    assert_eq!(view.node(0).unwrap(), Some(GlbAuthoringNode { mesh: Some(0), skin: Some(0), partitioned: true }));
    let generated = *view.parts().generated_nodes.first().unwrap();
    assert_eq!(view.node(generated).unwrap(), None);
    let (owner, drawn) = view.drawing(generated).expect("真实绘制片必须能映射回作者节点");
    assert_eq!((owner, drawn.primitive), (0, 0));
    assert_eq!((drawn.author_vertex(0), drawn.author_vertex(1), drawn.author_vertex(2)),
        (Some(0), Some(2), Some(3)));
    assert_eq!(drawn.author_element(0), Some(1));
    assert_eq!((drawn.author_vertex(3), drawn.author_element(1)), (None, None));
    assert!(view.drawing(1).is_none(), "普通骨骼不是派生绘制片");
    assert!(view.node(1).unwrap().is_some(), "实际作者骨骼不能被误隐藏");
    let (positions, indices) = view.primitive_geometry(0, 0).unwrap();
    assert_eq!(positions.len(), 4);
    assert_eq!(indices, [0, 1, 2, 0, 2, 3]);
    assert_eq!(view.primitive_count(0).unwrap(), 1);
    assert!(view.primitive_geometry(generated, 0).is_err());
}

#[test]
fn changed_generated_node_falls_back_to_all_actual_standard_nodes() {
    let mut structure = partitioned();
    let generated = *structure.authoring_view(&AtomicBool::new(false)).unwrap().parts().generated_nodes.first().unwrap();
    structure.set_node_extra(generated, "external_edit", Some(json!(true))).unwrap();
    let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
    assert!(view.parts().fallback_reason.is_some());
    assert!(view.parts().generated_nodes.is_empty());
    assert!(view.drawing(generated).is_none(), "过期映射不能继续解释标准节点的拾取结果");
    assert!(!view.node(0).unwrap().unwrap().partitioned);
    assert!(view.node(generated).unwrap().is_some(), "过期关联不得隐藏外部改过的标准节点");
    assert_eq!(view.primitive_geometry(0, 0).unwrap().1.len(), 3);
    assert!(structure.authoring_view(&AtomicBool::new(true)).is_err(), "取消不能转成标准回退");
    assert!(GlbStructure::from_bytes(&fixture::original()).unwrap().authoring_view(&AtomicBool::new(true)).is_err(),
        "没有分片元数据时也必须遵守取消");
}

#[test]
fn external_interactivity_target_keeps_the_real_generated_node() {
    let mut structure = partitioned();
    let entry = structure.json["extensions"][EXTENSION]["nodes"][0].clone();
    let generated = entry["parts"][1]["node"].as_u64().unwrap() as usize;
    let fingerprint_before = fingerprint(&structure, &entry, &AtomicBool::new(false)).unwrap();

    // 节点默认 translation 可由对象模型直接访问，无需修改派生节点本身。
    // 若折回时删除该节点，交互图仍会运行，但控制的实际绘制对象已经消失。
    structure.json["extensionsUsed"].as_array_mut().unwrap().push(json!("KHR_interactivity"));
    structure.json["extensions"]["KHR_interactivity"] = json!({
        "graph": 0,
        "graphs": [{
            "types": [{"signature": "float3"}],
            "declarations": [{"op": "event/onStart"}, {"op": "pointer/set"}],
            "nodes": [
                {"declaration": 0, "flows": {"out": {"node": 1}}},
                {"declaration": 1,
                 "configuration": {"pointer": {"value": [format!("/nodes/{generated}/translation")]},
                                   "type": {"value": [0]}},
                 "values": {"value": {"type": 0, "value": [3.0, 0.0, 0.0]}}}
            ]
        }]
    });
    assert_eq!(fingerprint(&structure, &entry, &AtomicBool::new(false)).unwrap(), fingerprint_before,
        "该外部引用不会改变当前分片摘要，必须另查实际引用");
    let bytes = structure.encode().unwrap();
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
    assert!(view.parts().fallback_reason.is_some(), "外部交互引用必须阻止隐藏派生节点");
    assert!(view.node(generated).unwrap().is_some());
}

#[test]
fn writer_rejects_a_piece_whose_mapped_triangle_differs_from_the_source() {
    // 两片都能正常构造且局部索引没有越界，但第二片的源顶点次序与原三角不符。
    assert!(partitioned_with(&[0,3,2]).is_err(), "分片编码不能改变原三角的顶点顺序");
}

fn alter_mapping_and_reseal(field: &str, value: u32) -> GlbStructure {
    let mut structure = partitioned();
    let mut entry = structure.json["extensions"][EXTENSION]["nodes"][0].clone();
    let index = entry["parts"][1][field].as_u64().unwrap() as usize;
    let view = &structure.json["bufferViews"][index];
    assert_eq!(view["buffer"].as_u64(), Some(0));
    let start = view["byteOffset"].as_u64().unwrap() as usize;
    std::sync::Arc::make_mut(&mut structure.binary)[start..start + 4].copy_from_slice(&value.to_le_bytes());
    // 用正式指纹算法重封印，证明校验不能把“摘要一致”冒充映射语义正确。
    entry["fingerprint"] = json!(fingerprint(&structure, &entry, &AtomicBool::new(false)).unwrap());
    structure.json["extensions"][EXTENSION]["nodes"][0] = entry;
    GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap()
}

fn alter_position_and_reseal() -> GlbStructure {
    let mut structure = partitioned();
    let mut entry = structure.json["extensions"][EXTENSION]["nodes"][0].clone();
    let mesh = entry["parts"][1]["mesh"].as_u64().unwrap() as usize;
    let accessor = structure.json["meshes"][mesh]["primitives"][0]["attributes"]["POSITION"]
        .as_u64().unwrap() as usize;
    let definition = &structure.json["accessors"][accessor];
    let view = definition["bufferView"].as_u64().unwrap() as usize;
    let offset = definition["byteOffset"].as_u64().unwrap_or(0) as usize;
    let start = structure.json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize + offset;
    std::sync::Arc::make_mut(&mut structure.binary)[start..start + 4].copy_from_slice(&7.0_f32.to_le_bytes());
    entry["fingerprint"] = json!(fingerprint(&structure, &entry, &AtomicBool::new(false)).unwrap());
    structure.json["extensions"][EXTENSION]["nodes"][0] = entry;
    GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap()
}

fn alter_position_metadata_and_reseal(field: &str) -> GlbStructure {
    let mut structure = partitioned();
    let mut entry = structure.json["extensions"][EXTENSION]["nodes"][0].clone();
    let mesh = entry["parts"][1]["mesh"].as_u64().unwrap() as usize;
    let accessor = structure.json["meshes"][mesh]["primitives"][0]["attributes"]["POSITION"]
        .as_u64().unwrap() as usize;
    structure.json["accessors"][accessor][field] = match field {
        "name" => json!("external partition name"),
        "extras" => json!({"editor_annotation": "externally edited"}),
        "extensions" => json!({"VENDOR_accessor_data": {"preserve": true}}),
        "min" => json!([-5.0, 0.0, 0.0]),
        _ => unreachable!(),
    };
    if field == "extensions" {
        structure.json["extensionsUsed"].as_array_mut().unwrap().push(json!("VENDOR_accessor_data"));
    }
    entry["fingerprint"] = json!(fingerprint(&structure, &entry, &AtomicBool::new(false)).unwrap());
    structure.json["extensions"][EXTENSION]["nodes"][0] = entry;
    GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap()
}

fn alter_skin_data_and_reseal(field: &str) -> GlbStructure {
    let mut structure = partitioned();
    let mut entry = structure.json["extensions"][EXTENSION]["nodes"][0].clone();
    let piece = &entry["parts"][1];
    let accessor = if field == "inverseBindMatrices" {
        let skin = piece["skin"].as_u64().unwrap() as usize;
        structure.json["skins"][skin][field].as_u64().unwrap() as usize
    } else {
        let mesh = piece["mesh"].as_u64().unwrap() as usize;
        structure.json["meshes"][mesh]["primitives"][0]["attributes"][field].as_u64().unwrap() as usize
    };
    let definition = &structure.json["accessors"][accessor];
    let view = definition["bufferView"].as_u64().unwrap() as usize;
    let offset = definition["byteOffset"].as_u64().unwrap_or(0) as usize;
    let start = structure.json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize + offset;
    let bytes = std::sync::Arc::make_mut(&mut structure.binary);
    if field == "JOINTS_0" {
        // 片内还有第 1 个合法关节：索引仍有效，但不再指向作者的非零影响。
        bytes[start..start + 2].copy_from_slice(&1_u16.to_le_bytes());
    } else {
        bytes[start..start + 4].copy_from_slice(&0.5_f32.to_le_bytes());
    }
    entry["fingerprint"] = json!(fingerprint(&structure, &entry, &AtomicBool::new(false)).unwrap());
    structure.json["extensions"][EXTENSION]["nodes"][0] = entry;
    GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap()
}

#[test]
fn resealed_bad_vertex_or_element_mapping_falls_back_to_standard_gltf() {
    for (field, value) in [("vertexMap", 1), ("elementMap", 0)] {
        let structure = alter_mapping_and_reseal(field, value);
        let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
        assert!(view.parts().fallback_reason.is_some(), "{field} 的自洽摘要不能掩盖错误映射");
        assert!(view.parts().generated_nodes.is_empty());
    }
    let structure = alter_position_and_reseal();
    let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
    assert!(view.parts().fallback_reason.is_some(), "绘制位置与作者位置不一致不能认领原顶点");
}

#[test]
fn resealed_external_accessor_metadata_remains_in_the_standard_view() {
    for field in ["name", "extras", "extensions", "min"] {
        let structure = alter_position_metadata_and_reseal(field);
        let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
        assert!(view.parts().fallback_reason.is_some(), "分片访问器的 {field} 不能在折回时丢失");
        assert!(view.parts().generated_nodes.is_empty());
    }
}

#[test]
fn resealed_skin_joint_weight_and_inverse_bindpose_keep_the_standard_view() {
    for field in ["JOINTS_0", "WEIGHTS_0", "inverseBindMatrices"] {
        let structure = alter_skin_data_and_reseal(field);
        let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
        assert!(view.parts().fallback_reason.is_some(), "分片的 {field} 与作者绑定不一致时不能折回");
        assert!(view.parts().generated_nodes.is_empty());
    }
}

#[test]
fn mapping_cannot_read_past_the_declared_gltf_buffer() {
    let mut structure = partitioned();
    let entry = &structure.json["extensions"][EXTENSION]["nodes"][0];
    let view = entry["parts"][1]["vertexMap"].as_u64().unwrap() as usize;
    let definition = &structure.json["bufferViews"][view];
    let start = definition["byteOffset"].as_u64().unwrap() as usize;
    let length = definition["byteLength"].as_u64().unwrap() as usize;
    assert!(structure.binary.len() >= start + length);
    // BIN 仍有足够字节，只有 buffers[0].byteLength 缩短：不能把尾随数据当有效映射。
    structure.json["buffers"][0]["byteLength"] = json!(start + length - 1);
    assert!(view_bytes(&structure, view).is_err());
}
