//! 用真实 Blender 和编辑器打包的桥接脚本验证身份、重复保存和拒绝覆盖。只使用本次创建的文件。
use super::*;
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_assets::glb_metadata::write_json_prefix;
use serde_json::json;

#[test]
fn refused_export_keeps_authors_last_blend() {
    let dir = create_session_directory().unwrap();
    prepare_bridge(&dir).unwrap();
    fs::write(dir.join("model.blend"), b"latest").unwrap();
    fs::write(dir.join(VERSION), "1\nerror\noriginal\nrejected").unwrap();
    cleanup_directory(&dir);
    assert_eq!(fs::read(dir.join("model.blend")).unwrap(), b"latest");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}

fn rigged_triangle(locked: bool) -> Vec<u8> {
    // 一个绑定到 Hips 的三角形，一段真实旋转动画。用非导出顺序排节点，避免旧索引碰巧可用。
    let mut binary = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut push = |data: &[f32], kind: &str, count: usize| {
        views.push(json!({"buffer":0,"byteOffset":binary.len(),"byteLength":std::mem::size_of_val(data)}));
        binary.extend(data.iter().flat_map(|f| f.to_le_bytes()));
        accessors.push(json!({"bufferView":views.len()-1,"componentType":5126,"count":count,"type":kind}));
    };
    push(&[0.,0.,0., 1.,0.,0., 0.,1.,0.], "VEC3", 3);
    push(&[0.; 3], "VEC4", 3); // 每组 4 个 u8 的关节槽均为 0
    push(&[1.,0.,0.,0.].repeat(3), "VEC4", 3);
    push(&[0.,1.], "SCALAR", 2);
    push(&[0.,0.,0.,1., 0.,0.,0.6,0.8], "VEC4", 2);
    accessors[0]["min"] = json!([0,0,0]);
    accessors[0]["max"] = json!([1,1,0]);
    accessors[1]["componentType"] = json!(5121);
    accessors[3]["min"] = json!([0]);
    accessors[3]["max"] = json!([1]);
    let raw = json!({
        "asset":{"version":"2.0","extras":{"feathriseHumanoidMappings":{"source":{"Hips":["HipSrc","Hips"]}}}},
        "extras":{"feathriseBoneCollections":{"solo":0,"groups":[
            {"name":"Body","nodes":[2],"visible":true,"locked":locked,"color":[12,37,81]}]},
            "feathriseRig":{"controllers":[],"constraints":[],"colliders":[{"start":2,"radius":0.2}]}},
        "scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"name":"Body","mesh":0,"skin":0},{"name":"Armature","children":[2]},
            {"name":"Hips","extras":{"feathriseJoint":"Hips","feathriseJointLimit":{"axis":"Y","min":-90,"max":90}}}],
        "skins":[{"joints":[2]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2},"material":0}]}],
        "materials":[{"name":"Cloth","pbrMetallicRoughness":{"metallicFactor":0.2},
            "extras":{"feathriseMaterialNodes":{"version":1,"base":0,"maps":[null,null,null],
                "nodes":[{"kind":"Color","color":[60,70,80],"inputs":[0,0],"amount":8}]}}}],
        "animations":[{"name":"Turn","channels":[{"sampler":0,"target":{"node":2,"path":"rotation"}}],
            "samplers":[{"input":3,"output":4}],
            "extras":{"feathriseEvents":[{"name":"step","start":0.5}],
                "feathrise_material_tracks":{"node:0":{"color":[{"time":0.5,"value":[1,0,0]}]}}}}],
        "buffers":[{"byteLength":binary.len()}],"bufferViews":views,"accessors":accessors
    });
    let mut bytes = Vec::new();
    write_json_prefix(&mut bytes, &raw, binary.len() as u64 + 8).unwrap();
    bytes.extend((binary.len() as u32).to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(binary);
    bytes
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_metadata_follows_bone_rename_and_rejects_missing_identity() {
    // 锁定集合与普通集合都必须服从和编辑器相同的改名检查，不能靠整件重导绕过。
    let locked = rigged_triangle(true);
    let rejected = super::author_mesh_tests::probe_session(&locked, &["asset_file"], r#"
rig = next(o for o in bpy.context.scene.objects if o.type == "ARMATURE")
rig.data.bones["Hips"].name = "Pelvis"
save(1, "error")
assert "锁定" in (d/"save.version").read_text(encoding="utf-8")
assert source.read_bytes() == initial
"#, 90, None);
    fs::remove_dir_all(rejected).unwrap();
    let bytes = rigged_triangle(false);
    GlbStructure::from_bytes(&bytes).unwrap();
    let probe = r#"
rig = next(o for o in bpy.context.scene.objects if o.type == 'ARMATURE')
rig.data.bones['Hips'].name = 'Pelvis'
save(1, 'ready')
rig.data.bones['Pelvis'].name = 'RootHip'
save(2, 'ready')
saved = source.read_bytes()
other = d/'other.glb'
other.write_bytes(b'occupied')
assert 'FINISHED' in bpy.ops.wm.save_as_mainfile(filepath=str(other.with_suffix('.blend')), check_existing=False)
assert other.read_bytes() == b'occupied'
# 原节点图已不再描述实际材质时，原地保存须拒绝，另存到新文件仍可保留改过的着色。
shader = next(n for n in bpy.data.materials['Cloth'].node_tree.nodes if n.type == 'BSDF_PRINCIPLED')
color = shader.inputs['Base Color']
before = tuple(color.default_value)
color.default_value = (0.7, 0.1, 0.3, 1.0)
save(3, 'error')
assert '材质' in (d/'save.version').read_text(encoding='utf-8')
assert source.read_bytes() == saved
assert 'FINISHED' in bpy.ops.wm.save_as_mainfile(filepath=str(d/'edited.blend'), check_existing=False)
assert 'FINISHED' in bpy.ops.wm.save_mainfile()
color.default_value = before
bone = rig.data.bones['RootHip']
del bone[next(k for k in bone.keys() if k.startswith('fr_origin_'))]
save(4, 'error')
assert source.read_bytes() == saved
"#;
    let fields = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/验证附加字段往返.py");
    let directory = super::author_mesh_tests::probe_session(&bytes, &["asset_file"], probe, 90, Some(&fields));
    let source = directory.join("author_test.glb");
    assert!(read_receipt(&directory).unwrap().contains("身份"));
    let edited = GlbStructure::from_bytes(&fs::read(directory.join("edited.glb")).unwrap()).unwrap();
    let material = &edited.json()["materials"][0];
    assert!(material["extras"].get("feathriseMaterialNodes").is_none());
    assert!((material["pbrMetallicRoughness"]["baseColorFactor"][0].as_f64().unwrap() - 0.7).abs() < 1e-6);
    let doc = GlbStructure::from_bytes(&fs::read(source).unwrap()).unwrap();
    let raw = doc.json();
    let nodes = raw["nodes"].as_array().unwrap();
    let hip = nodes.iter().position(|n| n["name"] == "RootHip").unwrap();
    let mesh = nodes.iter().position(|n| n.get("mesh").is_some()).unwrap();
    // 原生改名沿用原节点号。显式另存的新模型仍须按真实导出顺序重绑引用。
    assert_eq!((hip, mesh), (2, 0));
    let exported = edited.json();
    let mapped = exported["nodes"].as_array().unwrap().iter().position(|n| n["name"] == "RootHip").unwrap();
    let mapped_mesh = exported["nodes"].as_array().unwrap().iter().position(|n| n.get("mesh").is_some()).unwrap();
    assert_ne!((mapped, mapped_mesh), (hip, mesh));
    assert_eq!(exported["extras"]["feathriseRig"]["colliders"][0]["start"], mapped);
    assert_eq!(raw["extras"]["feathriseBoneCollections"]["groups"][0]["nodes"], json!([hip]));
    assert_eq!(raw["extras"]["feathriseRig"]["colliders"][0]["start"], hip);
    assert_eq!(raw["asset"]["extras"]["feathriseHumanoidMappings"]["source"]["Hips"], json!(["HipSrc","RootHip"]));
    assert_eq!(doc.joint_role(hip).unwrap(), Some("Hips"));
    assert_eq!(nodes[hip]["extras"]["feathriseJointLimit"]["min"], -90);
    assert_eq!(raw["materials"][0]["extras"]["feathriseMaterialNodes"]["maps"], json!([null,null,null]));
    let fields = &raw["animations"][0]["extras"];
    assert_eq!(fields["feathriseEvents"][0]["name"], "step");
    assert_eq!(fields["feathrise_material_tracks"][format!("node:{mesh}")]["color"][0]["time"], 0.5);
    assert!(!raw.to_string().contains("fr_origin_"));
    fs::remove_dir_all(directory).unwrap();
}
