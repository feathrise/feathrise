//! 用真实 Blender 调整跨绘制片的共享点和普通蒙皮，核对每一组权重、连续保存和重开。
use super::author_mesh_tests::probe;
use bevy::math::Mat4;
use feathrise_editor_animation_model::data::{
    GlbSkinPart, GlbSkinPartition, GlbStructure, GlbWideWeights, tests::{glb, skin_partition_fixture},
};
use serde_json::json;
use std::sync::atomic::AtomicBool;

// 原始第一张表指向两个骨骼。额外的普通蒙皮实例与分片实例共用这张表，写回必须各自生效。
fn mixed() -> Vec<u8> {
    let doc = GlbStructure::from_bytes(&skin_partition_fixture::partitioned().unwrap()).unwrap();
    let mut raw = doc.json().clone();
    let other = raw["nodes"].as_array().unwrap().len();
    raw["nodes"].as_array_mut().unwrap().push(json!({"mesh":0, "skin":0, "name":"普通蒙皮",
        "extras":{"feathrise_id":"other"}}));
    raw["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(other));
    glb(&raw, &doc.read_buffers().unwrap()[0])
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_paints_shared_point_and_preserves_independent_skin() {
    let original = mixed();
    let saved = probe(&original, &["asset_file"], r#"
objects = {o.get('feathrise_id'):o for o in bpy.context.scene.objects if o.type=='MESH'}
actor, other = objects['actor'], objects['other']
assert actor.data != other.data
for obj in (actor, other):
    assert obj.find_armature() is not None and len(obj.vertex_groups)==2
    assert obj.vertex_groups['骨骼 0'].weight(0) == 1
save(1, 'ready')
assert source.read_bytes() == initial
actor.vertex_groups['骨骼 0'].add([0], 0.25, 'REPLACE')
save(2, 'error')
assert '归一化' in (d/'save.version').read_text(encoding='utf-8')
assert source.read_bytes() == initial
actor.vertex_groups['骨骼 1'].add([0], 0.75, 'REPLACE')
save(3, 'ready')
painted = source.read_bytes()
assert painted != initial and other.vertex_groups['骨骼 0'].weight(0) == 1
actor.vertex_groups['骨骼 0'].add([0], 1, 'REPLACE')
actor.vertex_groups['骨骼 1'].remove([0])
save(4, 'ready')
assert source.read_bytes() == initial
actor.vertex_groups['骨骼 0'].add([0], 0.25, 'REPLACE')
actor.vertex_groups['骨骼 1'].add([0], 0.75, 'REPLACE')
other.vertex_groups['骨骼 0'].add([0], 0.5, 'REPLACE')
other.vertex_groups['骨骼 1'].add([0], 0.5, 'REPLACE')
save(5, 'ready')
"#, 5);
    let cancel = AtomicBool::new(false);
    let before = GlbStructure::from_bytes(&original).unwrap();
    let after = GlbStructure::from_bytes(&saved).unwrap();
    let old = before.author_skin_parts(&cancel).unwrap();
    let new = after.author_skin_parts(&cancel).unwrap();
    let weights = new.nodes[&0].weights[&0];
    assert_eq!(&weights.bytes[32..], &old.nodes[&0].weights[&0].bytes[32..]);
    // 分片读取器已逐个校验实际图元。另查普通网格、两个绘制片及重开的 Blender 看到相同的作者行。
    let other = after.json()["nodes"].as_array().unwrap().iter()
        .find(|node| node["extras"]["feathrise_id"] == "other").unwrap();
    let (_, ordinary) = after.skin_weight_rows(other["mesh"].as_u64().unwrap() as usize, 0, &cancel).unwrap();
    assert_eq!(&ordinary[32..], &old.nodes[&0].weights[&0].bytes[32..]);
    assert_ne!(&ordinary[..32], &weights.bytes[..32]);
    let reopened = probe(&saved, &["asset_file"], r#"
objects = {o.get('feathrise_id'):o for o in bpy.context.scene.objects if o.type=='MESH'}
for key, value in (('actor', 0.75), ('other', 0.5)):
    obj = objects[key]
    assert obj.vertex_groups['骨骼 1'].weight(0) == value
    assert obj.vertex_groups['骨骼 0'].weight(0) == 1 - value
    assert obj.vertex_groups['骨骼 0'].weight(2) == 1
save(1, 'ready')
"#, 1);
    assert_eq!(reopened, saved);
}

fn six_influences() -> Vec<u8> {
    let doc = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
    let mut raw = doc.json().clone();
    for i in 2..6 {
        raw["nodes"].as_array_mut().unwrap().push(json!({"name":format!("骨骼 {i}")}));
    }
    let joints = json!([1,2,5,6,7,8]);
    raw["nodes"][3]["children"] = joints.clone();
    raw["skins"][0] = json!({"skeleton":3,"joints":joints});
    let mut doc = GlbStructure::from_bytes(&glb(&raw, &doc.read_buffers().unwrap()[0])).unwrap();
    let ids = [0u16,1,2,3,4,5,0,0];
    let values = [0.25f32,0.25,0.125,0.125,0.125,0.125,0.,0.];
    let rows = ids.map(u32::from).into_iter().chain(values.map(f32::to_bits))
        .flat_map(u32::to_le_bytes).collect::<Vec<_>>().repeat(4);
    let weights = [GlbWideWeights { primitive:0, count:4, influence_sets:2, bytes:&rows }];
    let parts = [GlbSkinPart { primitive:0, mode:4, vertices:&[0,1,2,3], indices:&[0,1,2,0,2,3],
        elements:&[0,1], joints:&[0,1,2,3,4,5], local_joints:&ids.repeat(4) }];
    doc.replace_partitioned_skin_weights(&[GlbSkinPartition { node:0, mesh:0, skin:0,
        inverse_bindposes:&[Mat4::IDENTITY;6], weights:&weights, parts:&parts }], &AtomicBool::new(false)).unwrap();
    doc.encode().unwrap()
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_keeps_six_influences_and_subthreshold_weight() {
    let original = six_influences();
    // 官方导出会按自身设置过滤微权重、裁去第四项以后的影响。最终作者表必须保留实际的六份影响。
    let saved = probe(&original, &[], r#"
obj = next(o for o in bpy.context.scene.objects if o.type=='MESH')
assert len(obj.data.vertices[0].groups)==6
obj.vertex_groups['骨骼 4'].add([0], 0.25 - 2**-16, 'REPLACE')
obj.vertex_groups['骨骼 5'].add([0], 2**-16, 'REPLACE')
save(1, 'ready')
assert original.read_bytes() == initial
"#, 1);
    let cancel = AtomicBool::new(false);
    let before = GlbStructure::from_bytes(&original).unwrap();
    let after = GlbStructure::from_bytes(&saved).unwrap();
    let old = before.author_skin_parts(&cancel).unwrap();
    let new = after.author_skin_parts(&cancel).unwrap();
    let weights = new.nodes[&0].weights[&0];
    assert_eq!(weights.influence_sets, 2);
    assert_eq!(&weights.bytes[64..], &old.nodes[&0].weights[&0].bytes[64..]);
    let mut actual = [0f32;6];
    for (joint, value) in weights.bytes[..32].chunks_exact(4).zip(weights.bytes[32..64].chunks_exact(4)) {
        let w = f32::from_le_bytes(value.try_into().unwrap());
        if w > 0. { actual[u32::from_le_bytes(joint.try_into().unwrap()) as usize] = w; }
    }
    let tiny = 1. / 65536.;
    assert_eq!(actual, [0.25,0.25,0.125,0.125,0.25-tiny,tiny]);
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_paints_new_vertex_after_subdivision_and_renames_joint() {
    let original = skin_partition_fixture::partitioned().unwrap();
    // 分片相交的中心点是新增点，Blender 顶点号与回传行号不一定相等。
    let saved = probe(&original, &["asset_file"], r#"
actor = next(o for o in bpy.context.scene.objects if o.type=='MESH')
import bmesh
bpy.ops.object.select_all(action='DESELECT')
actor.select_set(True)
bpy.context.view_layer.objects.active = actor
bpy.ops.object.mode_set(mode='EDIT')
bm = bmesh.from_edit_mesh(actor.data)
bmesh.ops.subdivide_edges(bm, edges=bm.edges[:], cuts=1, use_grid_fill=True)
bmesh.update_edit_mesh(actor.data)
bpy.ops.object.mode_set(mode='OBJECT')
assert len(actor.data.vertices)==9
new = next(v.index for v in actor.data.vertices if abs(v.co.x - 0.5) < 1e-5 and abs(v.co.z - 0.5) < 1e-5)
actor.vertex_groups['骨骼 0'].add([new],0.125,'REPLACE')
actor.vertex_groups['骨骼 1'].add([new],0.875,'REPLACE')
actor.find_armature().pose.bones['骨骼 1'].name = 'Paint'
save(1, 'ready')
"#, 1);
    let cancel = AtomicBool::new(false);
    let doc = GlbStructure::from_bytes(&saved).unwrap();
    let view = doc.authoring_view(&cancel).unwrap();
    let (positions, indices) = view.primitive_geometry(0, 0).unwrap();
    assert_eq!((positions.len(), indices.len()), (9, 24));
    assert_eq!(doc.node(2).unwrap().name, "Paint");
    assert_eq!(view.parts().nodes[&0].weights[&0].count, 9);
    let reopened = probe(&saved, &["asset_file"], r#"
actor = next(o for o in bpy.context.scene.objects if o.type=='MESH')
assert len(actor.data.vertices)==9
for v in actor.data.vertices:
    center = abs(v.co.x - 0.5) < 1e-5 and abs(v.co.z - 0.5) < 1e-5
    assert actor.vertex_groups['骨骼 0'].weight(v.index) == (0.125 if center else 1)
    if center:
        assert actor.vertex_groups['Paint'].weight(v.index) == 0.875
save(1, 'ready')
"#, 1);
    assert_eq!(reopened, saved);
}

// 宽槽压力验收单独启用，避免每次常规 --ignored 都在用户机器导入完整的 65,537 骨架。
#[cfg(feature = "test-support")]
#[test]
#[ignore = "需要独立运行 Blender 压力验收并设置 FEATHRISE_VALIDATION_REAL_BLENDER"]
fn blender_reweights_slot_65536_without_narrowing() {
    use super::author_mesh_tests::{high_slot_source, probe_with_timeout};
    let original = high_slot_source();
    let saved = probe_with_timeout(&original, &["asset_file"], r#"
obj = next(o for o in bpy.context.scene.objects if o.type=='MESH')
rig = obj.find_armature()
assert len(rig.pose.bones) == 65537 and len(obj.data.vertices) == 4
marker = next(k for k in obj.keys() if k.startswith('fr_origin_'))
group = obj.vertex_groups[obj.data.vertices[0].groups[0].group]
assert group.weight(0) == 1 and int(rig.pose.bones[group.name][marker]) == 65539
group.add([0], 0.75, 'REPLACE')
low = obj.vertex_groups.get('骨骼 0') or obj.vertex_groups.new(name='骨骼 0')
low.add([0], 0.25, 'REPLACE')
save(1, 'ready')
"#, 1, 1200);
    let doc = GlbStructure::from_bytes(&saved).unwrap();
    let verified = doc.author_skin_parts(&AtomicBool::new(false)).unwrap();
    let group = &verified.nodes[&0];
    let high = 65536u32;
    let row = [0, high, 0, 0, 0.25f32.to_bits(), 0.75f32.to_bits(), 0, 0];
    let unchanged = [high, 0, 0, 0, 1f32.to_bits(), 0, 0, 0];
    let expected = row.into_iter().chain(unchanged.repeat(3)).flat_map(u32::to_le_bytes).collect::<Vec<_>>();
    assert_eq!(group.weights[&0].bytes, expected);
    assert_eq!(doc.json()["skins"][group.skin]["joints"][high as usize], 65539);
    let palette = doc.json()["skins"][group.parts[0].skin]["joints"].as_array().unwrap();
    assert!(palette.contains(&json!(65539)) && palette.contains(&json!(1)));
}
