//! 作者骨架只提交有来源的关节编辑。引用、动作曲线、绑定和分片沿用编辑器的原生事务。
use bevy::math::Mat4;
use feathrise_editor_animation_model::data::{GlbStructure, JointEdit};
use std::{collections::{HashMap, HashSet}, sync::atomic::{AtomicBool, Ordering}};

// 原关节号或本次新增的负号、改名、改父、世界静置变化、是否删除。父级先于子级到达。
// 只有新关节传完整世界矩阵。旧关节用左乘差量，避免把导入器显示骨轴的校正固化进源文件。
pub(super) type Row = (i64, Option<String>, Option<i64>, Option<[f32; 16]>, bool);

pub(super) fn apply(doc: &mut GlbStructure, rows: Vec<Row>, cancel: &AtomicBool) -> Result<HashMap<i64, usize>, String> {
    if rows.is_empty() { return Ok(HashMap::new()); }
    if rows.iter().all(|(id, name, parent, pose, deleted)| *id >= 0 && name.is_some()
        && parent.is_none() && pose.is_none() && !deleted) {
        return apply_rows(doc, rows, cancel);
    }
    let mut added = HashMap::new();
    super::author_weights::with_skeleton(doc, cancel, |draft| {
        added = apply_rows(draft, rows, cancel)?;
        Ok(())
    })?;
    Ok(added)
}

fn apply_rows(doc: &mut GlbStructure, rows: Vec<Row>, cancel: &AtomicBool) -> Result<HashMap<i64, usize>, String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    let mut added = HashMap::new();
    let mut removed = Vec::new();
    for (id, name, parent, matrix, deleted) in &rows {
        if !seen.insert(*id) || (*deleted && (*id < 0 || name.is_some() || parent.is_some() || matrix.is_some())) {
            return Err("骨架交接中的关节身份重复或编辑冲突".into());
        }
        if let Ok(node) = usize::try_from(*id) {
            if name.is_none() && parent.is_none() && matrix.is_none() && !deleted { return Err("空骨骼改动".into()); }
            doc.node(node)?;
            if let Some(name) = name { names.push((node, name.clone())); }
            if *deleted {
                // Blender 删除操作无法表达同时放弃部位定义或关节限制的意图。手工关节标记仅描述其身份。
                if let Some(extra) = doc.json()["nodes"][node].get("extras")
                    && !extra.as_object().is_some_and(|o| o.keys().all(|k| k == "feathrise_joint")) {
                    return Err(format!("关节 {node} 带有附加属性，请在 Feathrise 中确认后删除"));
                }
                removed.push(node);
            }
        }
    }
    if !names.is_empty() { doc.edit_joint(JointEdit::RenameSet { names })?; }
    for (id, name, parent, matrix, deleted) in rows {
        if cancel.load(Ordering::Relaxed) { return Err("骨架编辑已取消".into()); }
        if deleted { continue; }
        let parent = parent.map(|key| usize::try_from(key).ok().or_else(|| added.get(&key).copied())
            .ok_or("骨骼指向未知的新父级")).transpose()?;
        let matrix = matrix.map(|cols| Mat4::from_cols_array(&cols));
        if id < 0 {
            let parent = parent.ok_or("新增关节须指定已有骨架的父级")?;
            let world = matrix.ok_or("新增关节缺少静置坐标系")?;
            let name = name.ok_or("新增关节缺少名称")?;
            let next = doc.edit_joint(JointEdit::AddWorld { parent, name, world })?.ok_or("未能追加骨骼")?;
            added.insert(id, next);
            continue;
        }
        let node = usize::try_from(id).map_err(|_| "骨骼节点号超出范围")?;
        if parent.is_some() { doc.edit_joint(JointEdit::Reparent { node, parent })?; }
        if let Some(delta) = matrix {
            let world = delta * doc.node_world_matrix(node)?;
            doc.edit_joint(JointEdit::RestWorld { node, world })?;
        }
    }
    // 先移走要保留的子级，再逆序移除无引用的末端骨骼。拒绝自动合并到父级或猜测权重归属。
    for node in removed { doc.edit_joint(JointEdit::Delete { node })?; }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::author_mesh_tests::probe;
    use bevy::math::Vec3;
    use feathrise_editor_animation_model::data::tests::{glb, skin_partition_fixture};
    use serde_json::json;

    fn actor() -> Vec<u8> {
        let doc = GlbStructure::from_bytes(&skin_partition_fixture::partitioned().unwrap()).unwrap();
        let mut raw = doc.json().clone();
        raw["asset"]["extras"] = json!({"feathriseHumanoidMappings":{"other":{"Arm":["Left","骨骼 0"]}}});
        raw["extras"] = json!({
            "feathriseBoneCollections":{"groups":[{"name":"Body","nodes":[1,2],"visible":true,"locked":false,"color":[12,37,81]}]},
            "feathriseRig":{"controllers":[],"constraints":[],"colliders":[{"start":1,"radius":0.2}]}
        });
        glb(&raw, &doc.read_buffers().unwrap()[0])
    }

    #[test]
    fn partitioned_skeleton_conflicts_do_not_publish_or_remove_bone_data() {
        let mut doc = GlbStructure::from_bytes(&actor()).unwrap();
        let before = doc.encode().unwrap();
        let cancel = AtomicBool::new(false);
        for invalid in [
            json!([[1,null,null,null,true]]),
            json!([[1,"A",null,null,false],[1,"B",null,null,false]]),
            json!([[2,"B",null,null,false],[1,null,1,null,false]]),
            json!([[1,null,null,Mat4::ZERO.to_cols_array(),false]]),
        ] {
            assert!(apply(&mut doc, serde_json::from_value(invalid).unwrap(), &cancel).is_err());
            assert_eq!(doc.encode().unwrap(), before);
        }
        apply(&mut doc, vec![(2, None, None, None, true)], &cancel).unwrap();
        let group = doc.author_skin_parts(&cancel).unwrap();
        assert_eq!(doc.json()["skins"][group.nodes[&0].skin]["joints"], json!([1]));
        assert_eq!(doc.json()["extras"]["feathriseBoneCollections"]["groups"][0]["nodes"], json!([1]));
        assert_eq!(doc.json()["extras"]["feathriseRig"]["colliders"][0]["start"], 1);
    }

    #[test]
    fn deleting_an_unweighted_bone_still_checks_every_external_reference() {
        let doc = GlbStructure::from_bytes(&actor()).unwrap();
        let cancel = AtomicBool::new(false);
        let mut raw = doc.json().clone();
        for (path, value, expected) in [
            ("/nodes/2", json!({"name":"骨骼 1","extras":{"feathriseJointLimit":{"axis":"Y","min":-90,"max":90}}}), "附加属性"),
            ("/extras/feathriseRig/colliders/0/start", json!(2), "碰撞体"),
            ("/asset/extras/feathriseHumanoidMappings/other/Arm/1", json!("骨骼 1"), "人形映射"),
            ("/extras/feathriseRig/constraints", json!([{
                "node":1,"target":2,"weight":1.0,"enabled":true,"kind":{"type":"parent"}
            }]), "约束"),
        ] {
            let original = std::mem::replace(raw.pointer_mut(path).unwrap(), value);
            let mut candidate = GlbStructure::from_bytes(&glb(&raw, &doc.read_buffers().unwrap()[0])).unwrap();
            let source = candidate.encode().unwrap();
            let reason = apply(&mut candidate, vec![(2, None, None, None, true)], &cancel).unwrap_err();
            assert!(reason.contains(expected), "{reason}");
            assert_eq!(candidate.encode().unwrap(), source);
            *raw.pointer_mut(path).unwrap() = original;
        }
    }

    #[test]
    #[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
    fn blender_partition_renames_animated_joint_without_baking_keys() {
        let doc = GlbStructure::from_bytes(&actor()).unwrap();
        let mut raw = doc.json().clone();
        let mut binary = doc.read_buffers().unwrap()[0].to_vec();
        let mut append = |samples: &[f32], kind: &str| {
            let view = raw["bufferViews"].as_array().unwrap().len();
            raw["bufferViews"].as_array_mut().unwrap().push(json!({
                "buffer":0, "byteOffset":binary.len(), "byteLength":std::mem::size_of_val(samples)
            }));
            binary.extend(samples.iter().flat_map(|f| f.to_le_bytes()));
            let index = raw["accessors"].as_array().unwrap().len();
            raw["accessors"].as_array_mut().unwrap().push(json!({
                "bufferView":view,"type":kind,"componentType":5126,"count":2
            }));
            index
        };
        let times = append(&[0., 0.375], "SCALAR");
        let rotations = append(&[0.,0.,0.,1., 0.,0.,0.6,0.8], "VEC4");
        raw["accessors"][times]["min"] = json!([0]);
        raw["accessors"][times]["max"] = json!([0.375]);
        raw["buffers"][0]["byteLength"] = json!(binary.len());
        raw["animations"] = json!([{
            "name":"Turn","channels":[{"sampler":0,"target":{"node":1,"path":"rotation"}}],
            "samplers":[{"input":times,"output":rotations}],
            "extras":{"feathriseEvents":[{"name":"step","start":0.125}]}
        }]);
        let saved = probe(&glb(&raw, &binary), &["asset_file"], r#"
rig = next(o for o in bpy.context.scene.objects if o.type == 'ARMATURE')
rig.data.bones['骨骼 0'].name = 'Hero'
save(1, 'ready')
before = source.read_bytes()
curve = next(c for a in bpy.data.actions for layer in a.layers for strip in layer.strips
             for bag in strip.channelbags for c in bag.fcurves if 'Hero' in c.data_path)
value = curve.keyframe_points[0].co[1]
curve.keyframe_points[0].co[1] = 0.125
save(2, 'error')
assert source.read_bytes() == before
curve.keyframe_points[0].co[1] = value
rig.data.bones['Hero'].name = 'HeroFinal'
save(3, 'ready')
"#, 3);
        let renamed = GlbStructure::from_bytes(&saved).unwrap();
        assert_eq!(renamed.node(1).unwrap().name, "HeroFinal");
        assert_eq!(renamed.json()["animations"], raw["animations"]);
        assert_eq!(renamed.json()["skins"], raw["skins"]);
        assert_eq!(&*renamed.read_buffers().unwrap()[0], binary);
    }

    #[test]
    #[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
    fn blender_edits_partitioned_armature_and_reopens_with_bindings() {
        let bytes = actor();
        let saved = probe(&bytes, &["asset_file"], r#"
from mathutils import Vector
rig = next(o for o in bpy.context.scene.objects if o.type == 'ARMATURE')
bpy.ops.object.select_all(action='DESELECT')
rig.select_set(True)
bpy.context.view_layer.objects.active = rig
rig.data.bones['骨骼 0'].name = 'Arm'
save(1, 'ready')
renamed = source.read_bytes()
assert renamed != initial
rig.pose.bones['Arm'].location.x = 0.5
save(2, 'error')
assert source.read_bytes() == renamed
rig.pose.bones['Arm'].location.x = 0
bpy.ops.object.mode_set(mode='EDIT')
bones = rig.data.edit_bones
bones['骨骼 1'].parent = bones['Arm']
bones['骨骼 1'].translate(Vector((0.25, 0, 0)))
new = bones.new('Hand')
new.parent = bones['骨骼 1']
new.head = (0.5, 0, 0)
new.tail = (0.5, 0, 1)
save(3, 'ready')
assert rig.mode == 'EDIT'
bpy.ops.object.mode_set(mode='OBJECT')
previous = source.read_bytes()
save(4, 'ready')
assert source.read_bytes() == previous
"#, 4);
        let cancel = AtomicBool::new(false);
        let doc = GlbStructure::from_bytes(&saved).unwrap();
        let group = doc.author_skin_parts(&cancel).unwrap();
        let source = &group.nodes[&0];
        let original = GlbStructure::from_bytes(&bytes).unwrap();
        assert_eq!(source.weights[&0].bytes, original.author_skin_parts(&cancel).unwrap().nodes[&0].weights[&0].bytes);
        assert_eq!(doc.json()["extras"], original.json()["extras"]);
        assert_eq!(doc.json()["asset"]["extras"]["feathriseHumanoidMappings"]["other"]["Arm"], json!(["Left","Arm"]));
        assert_eq!(doc.node(1).unwrap().children, vec![2]);
        let hand = doc.node(2).unwrap().children[0];
        assert_eq!(doc.node(hand).unwrap().name, "Hand");
        assert_eq!(doc.json()["skins"][source.skin]["joints"], json!([1, 2, hand]));
        let binds = doc.skin_inverse_bindposes(source.skin, &cancel).unwrap();
        for (slot, node) in [1, 2, hand].into_iter().enumerate() {
            let world = doc.node_world_matrix(node).unwrap();
            assert!(world.w_axis.truncate().abs_diff_eq(Vec3::X * (slot as f32 * 0.25), 1e-5));
            assert!((world * binds[slot]).abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }
        let removed = probe(&saved, &["asset_file"], r#"
rig = next(o for o in bpy.context.scene.objects if o.type == 'ARMATURE')
assert rig.data.bones['Hand'].parent.name == '骨骼 1'
assert rig.data.bones['骨骼 1'].parent.name == 'Arm'
save(1, 'ready')
assert source.read_bytes() == initial
bpy.context.view_layer.objects.active = rig
rig.select_set(True)
bpy.ops.object.mode_set(mode='EDIT')
rig.data.edit_bones.remove(rig.data.edit_bones['Hand'])
bpy.ops.object.mode_set(mode='OBJECT')
save(2, 'ready')
"#, 2);
        let reopened = GlbStructure::from_bytes(&removed).unwrap();
        let parts = reopened.author_skin_parts(&cancel).unwrap();
        assert_eq!(reopened.json()["skins"][parts.nodes[&0].skin]["joints"], json!([1, 2]));
        assert_eq!(parts.nodes[&0].weights[&0].bytes, source.weights[&0].bytes);
    }
}
