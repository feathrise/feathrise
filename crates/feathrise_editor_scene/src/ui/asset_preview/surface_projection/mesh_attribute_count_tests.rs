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
    let mut proof = MeshEquivalence::begin_content(&source, &same, version, 16)
        .expect("未被 shader 使用的额外属性不能按设备输入槽数拒绝");
    let mut steps = 0;
    while !proof.advance(&source, &same, version, 32).unwrap() { steps += 1; }
    assert!(steps > 3, "大量属性仍须按预算分帧比较");

    let mut changed = same;
    let last = MeshVertexAttribute::new("unused_custom", 10_019, VertexFormat::Float32);
    changed.insert_attribute(last, VertexAttributeValues::Float32(vec![1.0, 2.0, 3.0]));
    let mut proof = MeshEquivalence::begin_content(&source, &changed, version, 16).unwrap();
    loop { match proof.advance(&source, &changed, version, 32) {
        Ok(false) => {}, Ok(true) => panic!("最后一个未使用属性变化不能被忽略"), Err(_) => break,
    }}
}
