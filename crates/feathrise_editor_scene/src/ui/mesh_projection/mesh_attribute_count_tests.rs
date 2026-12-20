//! 存储属性总数不等于 shader 同时使用的顶点输入数。

use super::*;
use bevy::{asset::RenderAssetUsages,
    mesh::{MeshVertexAttribute, PrimitiveTopology, VertexAttributeValues, VertexFormat}};

#[test]
fn stored_attributes_beyond_shader_input_limit_are_compared_without_rejection() {
    let version = MeshVersions { original: 1, candidate: 2, barrier: 0 };
    let mut source = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    source.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0, 0.0, 0.0]; 3]);
    for index in 0_u64..20 {
        let attribute = MeshVertexAttribute::new("unused_custom", 10_000 + index, VertexFormat::Float32);
        source.insert_attribute(attribute, VertexAttributeValues::Float32(vec![index as f32; 3]));
    }
    let same = source.clone();
    let mut proof = MeshEquivalence::begin_content(&source, &same, version)
        .expect("未被 shader 使用的额外属性不能按设备输入槽数拒绝");
    let mut steps = 0;
    while !proof.advance(&source, &same, version, 32).unwrap() { steps += 1; }
    assert!(steps > 3, "大量属性仍须按预算分帧比较");

    let mut changed = same;
    let last = MeshVertexAttribute::new("unused_custom", 10_019, VertexFormat::Float32);
    changed.insert_attribute(last, VertexAttributeValues::Float32(vec![1.0, 2.0, 3.0]));
    let mut proof = MeshEquivalence::begin_content(&source, &changed, version).unwrap();
    loop { match proof.advance(&source, &changed, version, 32) {
        Ok(false) => {}, Ok(true) => panic!("最后一个未使用属性变化不能被忽略"), Err(_) => break,
    }}
}

#[test]
fn empty_attributes_consume_budget_and_missing_attributes_fail() {
    let version = MeshVersions { original: 1, candidate: 2, barrier: 0 };
    let mut source = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::default());
    let attribute = |i| MeshVertexAttribute::new("empty", 10_000_u64 + i, VertexFormat::Float32);
    for i in 0_u64..12 { source.insert_attribute(attribute(i), Vec::<f32>::new()); }
    let mut copy = source.clone();
    let mut proof = MeshEquivalence::begin_content(&source, &copy, version).unwrap();
    assert!(!proof.advance(&source, &copy, version, 6).unwrap());
    assert!(proof.advance(&source, &copy, version, 32).unwrap());
    copy.remove_attribute(attribute(11_u64));
    assert!(MeshEquivalence::begin_content(&source, &copy, version).is_err());
}

#[test]
fn identical_attribute_bytes_with_different_compression_are_rejected() {
    let version = MeshVersions { original: 1, candidate: 2, barrier: 0 };
    let mut compressed = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::default());
    compressed.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0., 0., 0.], [1., 1., 1.]]);
    compressed.compress_positions().unwrap();
    let (descriptor, values) = compressed.try_attributes().unwrap().next().unwrap();
    let mut ordinary = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::default());
    ordinary.insert_attribute(*descriptor, values.clone());
    assert_eq!(values.get_bytes(), ordinary.try_attributes().unwrap().next().unwrap().1.get_bytes());
    assert!(MeshEquivalence::begin_content(&compressed, &ordinary, version).is_err());
}
