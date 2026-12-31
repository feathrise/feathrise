//! 自定义编码引用派生节点时，真实改权和重开仍须保留节点身份。

use super::*;
use crate::data::tests::skin_partition_fixture as fixture;
use bevy::prelude::{Mat4, Vec3};
use std::sync::{Arc, atomic::AtomicBool};

fn merge_parts(source: &mut GlbStructure) -> Result<(), String> {
    let mut rows = Vec::new();
    for vertex in 0..4 {
        for joint in [if vertex == 0 { 1_u32 } else { 0 }, 0, 0, 0] { rows.extend(joint.to_le_bytes()); }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
    }
    let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
    let local = [1_u16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let parts = [super::super::GlbSkinPart { primitive: 0, mode: 4, vertices: &[0, 1, 2, 3],
        indices: &[0, 1, 2, 0, 2, 3], elements: &[0, 1], joints: &[0, 1], local_joints: &local }];
    let partition = GlbSkinPartition { node: 0, mesh: 0, skin: 0,
        inverse_bindposes: &[Mat4::IDENTITY; 2], weights: &weights, parts: &parts };
    source.replace_partitioned_skin_weights(&[partition], &AtomicBool::new(false))
}

fn write_two_parts(source: &mut GlbStructure, inverse: &[Mat4; 2], reordered: bool,
    single: bool) -> Result<(), String> {
    let mut rows = Vec::new();
    for vertex in 0..4 {
        for joint in [if reordered && vertex == 0 { 1_u32 } else { 0 }, 0, 0, 0] {
            rows.extend(joint.to_le_bytes());
        }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
    }
    let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
    let second = if reordered { 1_u16 } else { 0 };
    let local = [0, 0, 0, 0, second, 0, 0, 0, second, 0, 0, 0];
    let joints: &[usize] = if reordered { &[1, 0] } else if single { &[0] } else { &[0, 1] };
    let parts = [
        super::super::GlbSkinPart { primitive: 0, mode: 4, vertices: &[0, 1, 2], indices: &[0, 1, 2],
            elements: &[0], joints, local_joints: &local },
        super::super::GlbSkinPart { primitive: 0, mode: 4, vertices: &[0, 2, 3], indices: &[0, 1, 2],
            elements: &[1], joints, local_joints: &local },
    ];
    let partition = GlbSkinPartition { node: 0, mesh: 0, skin: 0, inverse_bindposes: inverse,
        weights: &weights, parts: &parts };
    source.replace_partitioned_skin_weights(&[partition], &AtomicBool::new(false))
}

#[test]
fn opaque_external_identity_survives_real_weight_edit_and_reopen() {
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let generated = source.authoring_view(&AtomicBool::new(false)).unwrap().parts()
        .generated_nodes.iter().next().copied().unwrap();
    let key = format!("custom-draw-node:{generated};application=v2");
    source.json["nodes"][0]["extras"]["vendor_handle"] = json!(&key);
    // 让派生节点不再位于尾部，禁止旧下标恰好被重用而掩盖真实退役。
    let extra = source.json["nodes"].as_array().unwrap().len();
    source.json["nodes"].as_array_mut().unwrap().push(json!({"name":"后续节点"}));
    source.json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(extra));
    let before_len = source.encode().unwrap().len();
    super::external_tests::rewrite_same_partition(&mut source)
        .expect("同一分片映射应原位保存真实权重");
    let bytes = source.encode().unwrap();
    assert_eq!(bytes.len(), before_len, "原位保存不能累积派生资源");
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    assert_eq!(reopened.json["nodes"][0]["extras"]["vendor_handle"], json!(key));
    let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
    assert_eq!(view.drawing(generated).expect("外部引用的原节点已消失").0, 0);
    assert_eq!(u32::from_le_bytes(view.parts().nodes[&0].weights[&0].bytes[0..4].try_into().unwrap()), 1);
}

#[test]
fn opaque_references_do_not_silently_lose_retired_parts() {
    for kind in ["node", "mesh", "skin", "accessor", "bufferView"] {
        let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
        let part = &source.json["extensions"][EXTENSION]["nodes"][0]["parts"][1];
        let id = match kind {
            "node" | "mesh" | "skin" => part[kind].as_u64().unwrap(),
            "accessor" => source.json["meshes"][part["mesh"].as_u64().unwrap() as usize]
                ["primitives"][0]["attributes"]["JOINTS_0"].as_u64().unwrap(),
            _ => part["vertexMap"].as_u64().unwrap(),
        };
        // 自定义编码不一定是 JSON 指针或裸数字，也可能引用节点以外的资源。
        source.json["nodes"][0]["extras"]["vendor_handle"] = json!(format!("private-{kind}:{id};v=2"));
        let before = source.encode().unwrap();
        assert!(merge_parts(&mut source).is_err(), "{kind} 的外部身份无法证明可安全退役");
        assert_eq!(source.encode().unwrap(), before, "失败不能改写来源或草稿");
    }
}

#[test]
fn restructuring_without_unknown_extras_still_saves_real_weights() {
    for keep_scene_markers in [false, true] {
        let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
        if !keep_scene_markers {
            for node in source.json["nodes"].as_array_mut().unwrap() {
                node.as_object_mut().unwrap().remove("extras");
            }
        }
        merge_parts(&mut source).unwrap();
        let reopened = GlbStructure::from_bytes(&source.encode().unwrap()).unwrap();
        let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
        assert_eq!(view.parts().nodes[&0].parts.len(), 1);
        assert_eq!(u32::from_le_bytes(view.parts().nodes[&0].weights[&0].bytes[0..4].try_into().unwrap()), 1);
        if keep_scene_markers {
            assert_eq!(reopened.json["nodes"][0]["extras"]["feathrise_id"], "actor");
        }
    }
}

#[test]
fn bone_collections_allow_repartition_only_for_verified_joint_members() {
    use crate::data::{BoneCollectionEdit::*, bone_collections::KEY};
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    source.edit_bone_collection(Create { name: "身体".into(), color: [32, 120, 160] }).unwrap();
    for members in [vec![], vec![1, 2]] {
        let mut draft = source.clone();
        draft.edit_bone_collection(Add { index: 0, nodes: members.into() }).unwrap();
        draft.edit_bone_collection(SetLocked { index: 0, locked: true }).unwrap();
        let before = draft.json["extras"].clone();
        merge_parts(&mut draft).unwrap();
        let reopened = GlbStructure::from_bytes(&draft.encode().unwrap()).unwrap();
        assert_eq!(reopened.json["extras"], before);
        let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
        let author = &view.parts().nodes[&0];
        assert_eq!(author.parts.len(), 1);
        assert_eq!(u32::from_le_bytes(author.weights[&0].bytes[..4].try_into().unwrap()), 1);
    }
    let generated = source.json["extensions"][EXTENSION]["nodes"][0]["parts"][1]["node"].clone();
    // 同名字段放在其他位置、未知字段或指向待退役节点的非法成员都不能获得豁免。
    for case in 0..4 {
        let mut draft = source.clone();
        match case {
            0 => draft.json["extras"][KEY]["groups"][0]["nodes"] = json!([generated]),
            1 => draft.json["extras"][KEY]["future"] = generated.clone(),
            2 => draft.json["extras"]["vendor"] = generated.clone(),
            _ => draft.json["asset"]["extras"] = source.json["extras"].clone(),
        }
        let before = draft.encode().unwrap();
        assert!(merge_parts(&mut draft).unwrap_err().contains("附加数据"));
        assert_eq!(draft.encode().unwrap(), before);
    }
}

#[test]
fn scene_drafts_and_clip_material_tracks_check_only_the_retiring_references() {
    let cancel = AtomicBool::new(false);
    let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
    let generated = source.author_skin_parts(&cancel).unwrap().nodes[&0].parts[1].node;
    let track = json!({"color":[{"time":0.0,"value":[0.2,0.3,0.4]}]});
    source.json["extras"] = json!({
        "feathrise_object_folders":["外层","内层"],"feathrise_object_folder_parents":{"内层":"外层"}
    });
    source.json["nodes"][4]["extras"]["feathrise_scene_animation_drafts"] = json!([{
        "name":"效果","duration_seconds":1,"playback":"once","auto_play":false,
        "feathrise_material_tracks":{"actor":track}
    }]);
    source.json["animations"] = json!([{"samplers":[],"channels":[],"extras":{
        "feathrise_clip_id":"test","feathrise_material_tracks":{"node:0":track},
        "feathrise_motion_triggers":[{"center":[0,0,0],"half_extents":[1,1,1],"enter":"play","exit":"stop"}]
    }}]);
    let clips = source.json["animations"].clone();
    let marker = source.json["nodes"][4].clone();
    for draft in [false, true] {
        let mut bad = source.clone();
        let owner = if draft { &mut bad.json["nodes"][4]["extras"]["feathrise_scene_animation_drafts"][0] }
                    else { &mut bad.json["animations"][0]["extras"] };
        owner["feathrise_material_tracks"] = json!({format!("node:{generated}"):track});
        let before = bad.encode().unwrap();
        assert!(merge_parts(&mut bad).unwrap_err().contains("附加数据"));
        assert_eq!(bad.encode().unwrap(), before);
    }
    merge_parts(&mut source).unwrap();
    let reopened = GlbStructure::from_bytes(&source.encode().unwrap()).unwrap();
    assert_eq!(reopened.json["animations"], clips);
    assert_eq!(reopened.json["nodes"][4], marker);
    assert_eq!(reopened.author_skin_parts(&cancel).unwrap().nodes[&0].parts.len(), 1);
}

#[test]
fn scene_marker_names_require_the_correct_location_and_type() {
    for wrong_location in [false, true] {
        let mut source = GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap();
        if wrong_location {
            source.json["asset"]["extras"] = json!({"feathrise_id": "opaque"});
        } else {
            source.json["nodes"][0]["extras"]["feathrise_id"] = json!({"opaque": 7});
        }
        let before = source.encode().unwrap();
        assert!(merge_parts(&mut source).is_err());
        assert_eq!(source.encode().unwrap(), before);
    }
}

#[test]
fn reordered_palette_keeps_external_identity_and_updates_inverse_matrices() {
    let inverse = [Mat4::IDENTITY, Mat4::from_scale(Vec3::new(2.0, 3.0, 4.0))];
    for shared_inverse in [false, true] {
        let mut source = GlbStructure::from_bytes(&fixture::original()).unwrap();
        // 原作者矩阵不同，才能发现只改关节编号而忘记同步逆绑定的错误。
        let binary = Arc::make_mut(&mut source.binary);
        for (component, value) in inverse[1].to_cols_array().into_iter().enumerate() {
            let offset = 156 + 64 + component * 4;
            binary[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        write_two_parts(&mut source, &inverse, false, false).unwrap();
        let piece = source.json["extensions"][EXTENSION]["nodes"][0]["parts"][1].clone();
        let node = piece["node"].as_u64().unwrap() as usize;
        let skin = piece["skin"].as_u64().unwrap() as usize;
        source.json["nodes"][0]["extras"]["vendor_handle"] = json!(format!("opaque-node:{node}"));
        if shared_inverse {
            // 不同 skin 借用同一逆绑定访问器时，不能为一个分片原位覆盖共享数据。
            let shared_skin = source.json["skins"].as_array().unwrap().len();
            let definition = source.json["skins"][skin].clone();
            source.json["skins"].as_array_mut().unwrap().push(definition);
            let other = source.json["nodes"].as_array().unwrap().len();
            source.json["nodes"].as_array_mut().unwrap().push(json!({"mesh": 0, "skin": shared_skin}));
            source.json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(other));
        }
        let before = source.encode().unwrap();
        if shared_inverse {
            assert!(write_two_parts(&mut source, &inverse, true, false).is_err());
            assert_eq!(source.encode().unwrap(), before);
            continue;
        }
        write_two_parts(&mut source, &inverse, true, false).unwrap();
        let bytes = source.encode().unwrap();
        assert_eq!(bytes.len(), before.len());
        let reopened = GlbStructure::from_bytes(&bytes).unwrap();
        let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
        assert_eq!(view.drawing(node).unwrap().0, 0);
        assert_eq!(view.parts().nodes[&0].parts[1].skin, skin);
        let accessor = index_field(&reopened.json["skins"][skin], "inverseBindMatrices").unwrap();
        let matrices = reopened.read_matrix_accessor_cancellable(accessor, &AtomicBool::new(false)).unwrap();
        assert_eq!(matrices.component(matrices.element(0).unwrap(), 0).unwrap(), 2.0);
        assert_eq!(matrices.component(matrices.element(1).unwrap(), 0).unwrap(), 1.0);
    }
}

#[test]
fn changing_palette_size_keeps_skin_and_external_buffer_identities() {
    let inverse = [Mat4::IDENTITY, Mat4::from_scale(Vec3::new(2.0, 3.0, 4.0))];
    let mut source = GlbStructure::from_bytes(&fixture::original()).unwrap();
    let binary = Arc::make_mut(&mut source.binary);
    for (component, value) in inverse[1].to_cols_array().into_iter().enumerate() {
        let offset = 156 + 64 + component * 4;
        binary[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    write_two_parts(&mut source, &inverse, false, true).unwrap();
    let piece = source.json["extensions"][EXTENSION]["nodes"][0]["parts"][1].clone();
    let node = piece["node"].as_u64().unwrap() as usize;
    let skin = piece["skin"].as_u64().unwrap() as usize;
    let accessor = index_field(&source.json["skins"][skin], "inverseBindMatrices").unwrap();
    let old_view = index_field(&source.json["accessors"][accessor], "bufferView").unwrap();
    let old_definition = source.json["bufferViews"][old_view].clone();
    let old_start = old_definition["byteOffset"].as_u64().unwrap() as usize;
    let old_end = old_start + old_definition["byteLength"].as_u64().unwrap() as usize;
    let old_bytes = source.binary[old_start..old_end].to_vec();
    source.json["nodes"][0]["extras"]["vendor_handle"] = json!(format!("opaque-view:{old_view}"));

    write_two_parts(&mut source, &inverse, true, false).unwrap();
    let grown = source.encode().unwrap();
    let reopened = GlbStructure::from_bytes(&grown).unwrap();
    assert_eq!(reopened.json["bufferViews"][old_view], old_definition);
    assert_eq!(&reopened.binary[old_start..old_end], old_bytes);
    assert_eq!(index_field(&reopened.json["skins"][skin], "inverseBindMatrices").unwrap(), accessor);
    assert_ne!(index_field(&reopened.json["accessors"][accessor], "bufferView").unwrap(), old_view);
    let view = reopened.authoring_view(&AtomicBool::new(false)).unwrap();
    assert_eq!(view.drawing(node).unwrap().0, 0);
    let matrices = reopened.read_matrix_accessor_cancellable(accessor, &AtomicBool::new(false)).unwrap();
    assert_eq!(matrices.component(matrices.element(0).unwrap(), 0).unwrap(), 2.0);
    assert_eq!(matrices.component(matrices.element(1).unwrap(), 0).unwrap(), 1.0);

    // 复用扩容后的矩阵视图，反复缩小及恢复关节数不得重复追加。
    let length = grown.len();
    let binary_length = reopened.binary.len();
    let views = reopened.json["bufferViews"].as_array().unwrap().len();
    source = reopened;
    write_two_parts(&mut source, &inverse, false, true).unwrap();
    assert_eq!(source.binary.len(), binary_length);
    assert_eq!(source.json["bufferViews"].as_array().unwrap().len(), views);
    write_two_parts(&mut source, &inverse, true, false).unwrap();
    assert_eq!(source.encode().unwrap().len(), length);
    assert_eq!(&source.binary[old_start..old_end], old_bytes);
}
