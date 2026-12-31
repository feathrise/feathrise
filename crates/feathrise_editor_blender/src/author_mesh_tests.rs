//! 从真实编辑器配方和双片夹具开始，验证 Blender 保存后的可编辑性、连续操作和失败保护。
use super::*;
use bevy::math::Mat4;
use feathrise_editor_animation_model::data::{
    GlbStructure, MeshModifierEdit, MeshModifiers, tests::skin_partition_fixture,
};
use feathrise_scene_content::{EditableMeshGeometry, MeshFace, ScenePlacementAssetTarget, ScenePlacementsAsset, SCENE_SCHEMA_VERSION};
use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};
use serde_json::json;
use std::sync::atomic::AtomicBool;

fn detached_source(main: bool) -> Vec<u8> {
    use feathrise_editor_assets::glb_metadata::{split_json, write_json_prefix};
    let source = feathrise_editor_animation_model::data::tests::copied_objects::weapons();
    let (raw, tail) = split_json(&source).unwrap();
    let mut doc: serde_json::Value = serde_json::from_slice(raw).unwrap();
    doc["scene"] = json!(1);
    doc["scenes"] = json!([{"name":"非活动场景","nodes":[2]},{"name":"主场景","nodes":[0]}]);
    doc["nodes"].as_array_mut().unwrap().extend([
        json!({"name":"未挂载父级","children":[4]}), json!({"name":"未挂载动作目标"}),
    ]);
    doc["animations"][0]["channels"].as_array_mut().unwrap().push(
        json!({"sampler":0,"target":{"node":4,"path":"translation"}}));
    if main {
        doc["scenes"][1]["nodes"] = json!([0,5,6]);
        doc["scenes"][1]["extras"] = json!({"feathrise_detached_order":{"slots":{"waiting":0},"created_extras":true}});
        doc["nodes"].as_array_mut().unwrap().extend([
            json!({"extras":{"feathrise_scene_id":"level","feathrise_scene_version":SCENE_SCHEMA_VERSION}}),
            json!({"name":"保留锚点"}),
            json!({"extras":{"feathrise_id":"payload","feathrise_detached_anchor":6}}),
            json!({"extras":{"feathrise_id":"waiting"}}),
        ]);
    }
    let mut bytes = Vec::new();
    write_json_prefix(&mut bytes, &doc, tail.len() as u64).unwrap();
    bytes.extend_from_slice(tail);
    bytes
}

fn verify_detached(before: &[u8], after: &[u8]) {
    let original = GlbStructure::from_bytes(before).unwrap();
    let saved = GlbStructure::from_bytes(after).unwrap();
    let doc = saved.json();
    feathrise_scene_glb::references::validate_glb_references(after).unwrap();
    assert_eq!(doc["scene"], original.json()["scene"]);
    assert_eq!(&doc["scenes"].as_array().unwrap()[..2], original.json()["scenes"].as_array().unwrap());
    assert_eq!(doc["scenes"].as_array().unwrap().len(), 3);
    assert_eq!(doc["scenes"][2]["nodes"], json!([3]));
    assert_eq!(&doc["nodes"].as_array().unwrap()[2..], &original.json()["nodes"].as_array().unwrap()[2..]);
    assert_eq!(doc["animations"], original.json()["animations"]);
    assert_eq!(doc["accessors"], original.json()["accessors"]);
    assert_eq!(saved.read_buffers().unwrap(), original.read_buffers().unwrap());
}

#[test]
fn exported_candidates_use_the_existing_reference_guard_before_acknowledgement() {
    let dir = create_session_directory().unwrap();
    let source = dir.join("source.glb");
    let request = dir.join(author_mesh::REQUEST);
    let bytes = detached_source(false);
    fs::write(&source, &bytes).unwrap();
    let mut exchange = author_mesh::Exchange::new(&source, &bytes_hash(&bytes));
    let changed = |from: &[u8], to: &[u8]| {
        let mut changed = bytes.clone();
        let offset = changed.windows(from.len()).position(|window| window == from).unwrap();
        changed[offset..offset + from.len()].copy_from_slice(to);
        fs::write(&request, changed).unwrap();
    };
    for (from, to) in [(br#""node":4"#.as_slice(), br#""node":9"#.as_slice()),
        (br#""nodes":[2]"#,br#""nodes":[0]"#)] {
        changed(from, to);
        assert!(exchange.prepare(&dir, &request).is_err());
        assert!(!dir.join(author_mesh::RESULT).exists());
        assert_eq!(fs::read(&source).unwrap(), bytes);
    }
    fs::write(&request, &bytes).unwrap();
    let digest = exchange.prepare(&dir, &request).unwrap();
    let result = fs::read(dir.join(author_mesh::RESULT)).unwrap();
    assert_eq!(bytes_hash(&result), digest);
    verify_detached(&bytes, &result);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_preserves_inactive_nodes_and_archives_only_original_missing_targets() {
    for mode in [&["asset_file"][..], &["main_scene","level"][..], &[][..]] {
        let bytes = detached_source(mode.first() == Some(&"main_scene"));
        let output = probe(&bytes, mode, r#"
save(1,'ready')
obj = bpy.data.objects['长剑']
previous = source.read_bytes()
key = next(k for k in obj.keys() if k.startswith('fr_origin_'))
token = obj[key]
obj[key] = '99'
save(2,'error')
assert source.read_bytes() == previous
obj[key] = token
obj.name = '改名后的长剑'
save(3,'ready')
"#, 3);
        verify_detached(&bytes, &output);
        assert_eq!(GlbStructure::from_bytes(&output).unwrap().json()["nodes"][1]["name"], "改名后的长剑");
    }
}

fn point_request(before: [f32; 3]) -> serde_json::Value {
    json!({"nodes":[{"node":0, "points":[[0, [[0, before, [-0.25,0,0]]]]], "weights":[]}], "skeleton":[]})
}

pub(super) fn plane(options: MeshModifiers) -> Vec<u8> {
    let geometry = EditableMeshGeometry::from_open_surface(
        vec![[0,0,0],[0,0,2000],[2000,0,2000],[2000,0,0]], vec![MeshFace::new(&[0,1,2,3]).unwrap()]).unwrap();
    let target = ScenePlacementAssetTarget::EditableMesh {
        geometry, color_srgb: [150,130,120], roughness_milli: 700, collision: true,
    };
    let scene: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION,"scene_id":"SCENE-modeling","placements":[
            {"id":"source","asset_target":target,"translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]},
            {"id":"keep","asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
             "translation":[2,0,0],"yaw_degrees":0,"scale":[1,1,1]}
        ]
    })).unwrap();
    let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
    let doc = GlbStructure::from_bytes(&bytes).unwrap();
    doc.edit_surface_transaction(1, |draft| {
        draft.edit_mesh_modifiers(1, draft.node(1)?.mesh.unwrap(), MeshModifierEdit::Set(options),
            |next, mesh, cfg| feathrise_editor_mesh_session::evaluate_mesh_modifiers(
                feathrise_editor_mesh::OPERATIONS.topology, next, 1, mesh, Mat4::IDENTITY, cfg, &AtomicBool::new(false)))
    }).unwrap().unwrap().encode().unwrap()
}

fn check_partition(original: &[u8], changed: &[u8]) {
    let cancel = AtomicBool::new(false);
    let before = GlbStructure::from_bytes(original).unwrap();
    let after = GlbStructure::from_bytes(changed).unwrap();
    let old = before.author_skin_parts(&cancel).unwrap();
    let verified = after.author_skin_parts(&cancel).unwrap();
    let group = &verified.nodes[&0];
    assert_eq!(group.parts.len(), 2);
    assert_eq!(group.weights[&0].bytes, old.nodes[&0].weights[&0].bytes);
    assert_eq!(before.json()["skins"], after.json()["skins"]);
    let positions = after.authoring_view(&cancel).unwrap().primitive_geometry(0, 0).unwrap().0;
    assert_eq!(positions[0].x, -0.25);
    for (piece, source) in group.parts.iter().zip(&old.nodes[&0].parts) {
        assert_eq!((piece.vertices, piece.elements), (source.vertices, source.elements));
        let physical = after.primitive_geometry(piece.node, 0).unwrap().0;
        for (local, point) in physical.iter().enumerate() {
            assert_eq!(*point, positions[piece.author_vertex(local).unwrap() as usize]);
        }
    }
}

fn check_modifier(bytes: &[u8], settings: MeshModifiers) {
    let mut doc = GlbStructure::from_bytes(bytes).unwrap();
    assert!(doc.trusted_geometry(0).unwrap());
    let placements = read_scene_placements(bytes, "scene.glb").unwrap().placements;
    assert!(placements.iter().find(|p| p.id == "keep").unwrap().asset_target.is_builtin_mesh());
    assert_eq!(doc.mesh_modifiers(1).unwrap(), Some(settings));
    if !settings.show_base {
        assert!(doc.primitive_geometry(1, 0).unwrap().1.len() > 6);
        doc.edit_mesh_modifiers(1, doc.node(1).unwrap().mesh.unwrap(),
            MeshModifierEdit::Set(MeshModifiers { show_base: true, ..settings }),
            |_, _, _| panic!("显示基础不应再次求值")).unwrap();
    }
    let (points, indices) = doc.primitive_geometry(1, 0).unwrap();
    assert_eq!(indices.len(), 6);
    assert!(points.iter().any(|v| v.x == -0.25));
}

#[test]
fn native_exchange_preserves_rows_and_rejects_stale_sources() {
    let dir = create_session_directory().unwrap();
    let source = dir.join("original.glb");
    let request = dir.join(author_mesh::REQUEST);
    let original = skin_partition_fixture::partitioned().unwrap();
    fs::write(&source, &original).unwrap();
    let mut exchange = author_mesh::Exchange::new(&source, &bytes_hash(&original));
    let mut save = |edit| {
        fs::write(&request, serde_json::to_vec(&edit).unwrap()).unwrap();
        exchange.prepare(&dir, &request)
    };
    assert!(save(point_request([9.,0.,0.])).unwrap_err().contains("原顶点"));
    assert!(!dir.join(author_mesh::RESULT).exists());
    save(point_request([0.; 3])).unwrap();
    check_partition(&original, &fs::read(dir.join(author_mesh::RESULT)).unwrap());
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_author_fingerprints_prevent_even_an_unchanged_save() {
    for (mut source, key) in [
        (skin_partition_fixture::partitioned().unwrap(), "/extensions/FEATHRISE_skin_partitions/nodes/0/fingerprint"),
        (plane(MeshModifiers { subdivisions: 1, ..Default::default() }), "/meshes/0/extras/feathriseModifiers/hash"),
    ] {
        let document = GlbStructure::from_bytes(&source).unwrap();
        let hash = document.json().pointer(key).unwrap().as_str().unwrap().as_bytes();
        let offset = source.windows(hash.len()).position(|w| w == hash).unwrap();
        source[offset] = if source[offset] == b'0' { b'1' } else { b'0' };
        let empty = serde_json::from_value(json!({"nodes":[], "skeleton":[]})).unwrap();
        assert!(author_mesh::apply(&source, empty).is_err(), "{key}");
    }
}

pub(super) fn high_slot_source() -> Vec<u8> {
    use feathrise_editor_animation_model::data::{GlbSkinPart, GlbSkinPartition, GlbWideWeights};
    // 第 65,536 槽不能放进 u16。只给绘制片分配局部槽 0，作者行仍须引用原来的高槽。
    const HIGH: usize = u16::MAX as usize + 1;
    let source = skin_partition_fixture::original();
    let mut raw = GlbStructure::from_bytes(&source).unwrap().json().clone();
    let mut joints = vec![1, 2];
    let nodes = raw["nodes"].as_array_mut().unwrap();
    while joints.len() <= HIGH {
        joints.push(nodes.len());
        nodes.push(json!({"name":format!("J{}", joints.len()-1)}));
    }
    raw["nodes"][3]["children"] = json!(joints);
    raw["skins"][0] = json!({"joints":joints,"skeleton":3});
    let size = raw["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    let bytes = feathrise_editor_animation_model::data::tests::glb(&raw, &source[source.len()-size..]);
    let mut doc = GlbStructure::from_bytes(&bytes).unwrap();
    let row = [HIGH as u32, 0, 0, 0, 1f32.to_bits(), 0, 0, 0];
    let rows = row.repeat(4).into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
    let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
    let parts = [GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,1,2,3], indices: &[0,1,2,0,2,3],
        elements: &[0,1], joints: &[HIGH], local_joints: &[0;16] }];
    let cancel = AtomicBool::new(false);
    doc.replace_partitioned_skin_weights(&[GlbSkinPartition { node: 0, mesh: 0, skin: 0,
        inverse_bindposes: &vec![Mat4::IDENTITY; HIGH+1], weights: &weights, parts: &parts }], &cancel).unwrap();
    doc.encode().unwrap()
}

#[test]
fn high_joint_slot_survives_author_position_edit() {
    let source = high_slot_source();
    let doc = GlbStructure::from_bytes(&source).unwrap();
    let changes = serde_json::from_value(point_request([0.; 3])).unwrap();
    let output = author_mesh::apply(&source, changes).unwrap().unwrap();
    let reopened = GlbStructure::from_bytes(&output).unwrap();
    let cancel = AtomicBool::new(false);
    let verified = reopened.author_skin_parts(&cancel).unwrap();
    let group = &verified.nodes[&0];
    assert_eq!(group.weights[&0].bytes, doc.author_skin_parts(&cancel).unwrap().nodes[&0].weights[&0].bytes);
    assert_eq!(reopened.json()["skins"][group.parts[0].skin]["joints"][0], doc.json()["skins"][0]["joints"][65536]);
}

const PRELUDE: &str = r#"import bpy, sys
from pathlib import Path
d = Path(sys.argv[sys.argv.index('--')+1])
mode = sys.argv[sys.argv.index('--')+4:]
original = d/'author_test.glb'
source = original if mode else d/'model.glb'
blend = d/'author_test.blend' if mode and mode[0] == 'asset_file' else d/'model.blend'
def save(revision, state):
    assert 'FINISHED' in bpy.ops.wm.save_as_mainfile(filepath=str(blend), check_existing=False)
    receipt = (d/'save.version').read_text(encoding='utf-8')
    assert receipt.splitlines()[:2] == [str(revision), state], receipt
initial = original.read_bytes()
"#;

const PROBE: &str = r#"objects = [o for o in bpy.context.scene.objects if o.type == 'MESH' and o.get('feathrise_id') in ('actor','source')]
assert len(objects) == 1, list(bpy.context.scene.objects)
obj = objects[0]
mesh = obj.data
assert len(mesh.vertices) == 4, (len(mesh.vertices),len(mesh.polygons))
save(1,'ready')
assert source.read_bytes() == initial
import bmesh
row = next(v.index for v in mesh.vertices if v.co.length < 0.001)
bpy.ops.object.select_all(action='DESELECT')
obj.select_set(True)
bpy.context.view_layer.objects.active = obj
bpy.ops.object.mode_set(mode='EDIT')
bm = bmesh.from_edit_mesh(mesh)
bm.verts.ensure_lookup_table()
bm.verts[row].co.x = -0.125
bmesh.update_edit_mesh(mesh)
save(2,'ready')
assert obj.mode == 'EDIT'
bpy.ops.object.mode_set(mode='OBJECT')
first = source.read_bytes()
assert first != initial and mesh.vertices[row].co.x == -0.125
# 保存时 Blender 会重新分配网格数组，按行重新取得顶点，不跨保存持有 MeshVertex。
mesh.vertices[row].co.x = -0.25
mesh.update()
assert mesh.vertices[row].co.x == -0.25
if obj.get('feathrise_id') == 'source':
    obj.location.x = 1.25
    obj.name = 'Edited'
save(3,'ready')
saved = source.read_bytes()
assert mesh.vertices[row].co.x == -0.25 and first != saved
mesh.edges[0].use_seam = True
mesh.update()
save(4,'ready')
with_seam = source.read_bytes()
assert with_seam != saved
# 暂时破坏对象来源，确认不会回滚或覆盖刚刚写入的新版本。
marker = next(k for k in obj.keys() if k.startswith('fr_origin_'))
origin = obj[marker]
del obj[marker]
save(5,'error')
assert '来源' in (d/'save.version').read_text(encoding='utf-8')
assert source.read_bytes() == with_seam
obj[marker] = origin
mesh.edges[0].use_seam = False
mesh.update()
save(6,'ready')
assert source.read_bytes() == saved
if not mode:
    assert original.read_bytes() == initial
"#;

fn roundtrip(bytes: &[u8], mode: &[&str]) -> Vec<u8> {
    probe(bytes, mode, PROBE, 6)
}

// 所有验收都从产品的会话脚本进入，复用同一条子进程管道、文件版本检查和保存回执。
pub(super) fn probe(bytes: &[u8], mode: &[&str], script_body: &str, revision: u32) -> Vec<u8> {
    probe_with_timeout(bytes, mode, script_body, revision, 90)
}

pub(super) fn probe_with_timeout(bytes: &[u8], mode: &[&str], script_body: &str, revision: u32, seconds: u64) -> Vec<u8> {
    let directory = probe_session(bytes, mode, script_body, seconds, None);
    let receipt = read_receipt(&directory).unwrap_or_default();
    assert!(receipt.lines().take(2).eq([revision.to_string().as_str(), "ready"]), "{directory:?}\n{receipt}");
    let changed = fs::read(directory.join(if mode.is_empty() { RESULT } else { "author_test.glb" })).unwrap();
    fs::remove_dir_all(directory).unwrap();
    changed
}

pub(super) fn probe_session(bytes: &[u8], mode: &[&str], script_body: &str, seconds: u64, extra: Option<&Path>) -> PathBuf {
    let executable = std::env::var_os("FEATHRISE_VALIDATION_REAL_BLENDER").unwrap();
    let directory = create_session_directory().unwrap();
    let (script, exporter) = prepare_bridge(&directory).unwrap();
    let source = directory.join("author_test.glb");
    fs::write(&source, bytes).unwrap();
    let digest = bytes_hash(bytes);
    let mut command = Command::new(executable);
    command.env("BLENDER_USER_RESOURCES", directory.join("blender-user"))
        .env("PYTHONIOENCODING", "utf-8").env("FEATHRISE_BLENDER_AUTHOR_MESH", "1")
        .args(["--background","--factory-startup","--disable-autoexec","--python-exit-code","1","--python"])
        .arg(script).args(["--python-expr", &format!("{PRELUDE}{script_body}")]);
    if let Some(path) = extra { command.arg("--python").arg(path); }
    command.arg("--").arg(&directory).arg(&source).arg(exporter)
        .args(mode).stdin(Stdio::piped())
        .stdout(File::create(directory.join("stdout.log")).unwrap())
        .stderr(File::create(directory.join("stderr.log")).unwrap());
    if mode.is_empty() { command.env("FEATHRISE_BLENDER_PLACEMENT_SHA256", &digest); }
    else { command.arg(&digest); }
    let author = author_mesh::Exchange::new(&source, &digest);
    let child = command.spawn().unwrap();
    let mut bridge = Bridge { child, directory: directory.clone(), handoff: None, author };
    let start = std::time::Instant::now();
    let status = loop {
        if let BridgeStatus::Running(Some(status)) = bridge.poll().unwrap() { break status; }
        if start.elapsed() > std::time::Duration::from_secs(seconds) {
            let _ = bridge.child.kill();
            let _ = bridge.child.wait();
            panic!("Blender 测试超时：{directory:?}");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let receipt = read_receipt(&directory).unwrap_or_default();
    assert!(status.success(), "{directory:?}\n{receipt}\n{}",
        fs::read_to_string(directory.join("stderr.log")).unwrap());
    assert!(author_mesh::FILES.iter().all(|name| !directory.join(name).exists()));
    directory
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_rebuilds_every_skin_piece() {
    let bytes = skin_partition_fixture::partitioned().unwrap();
    for mode in [&["asset_file"][..], &[][..]] {
        check_partition(&bytes, &roundtrip(&bytes, mode));
    }
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_edits_base_and_reevaluates_modifiers() {
    for settings in [MeshModifiers { subdivisions: 1, ..Default::default() },
        MeshModifiers { array_count: 2, spacing_mm: 3000, ..Default::default() },
        MeshModifiers { mirror_x: true, show_base: true, ..Default::default() }] {
        let mode = if settings.array_count > 1 { &["main_scene","SCENE-modeling"][..] } else { &["asset_file"][..] };
        let saved = roundtrip(&plane(settings), mode);
        let doc = GlbStructure::from_bytes(&saved).unwrap();
        assert_eq!(doc.node(1).unwrap().name, "Edited");
        assert_eq!(doc.node_transform(1).unwrap().translation.x, 1.25);
        check_modifier(&saved, settings);
    }
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_edits_independent_uv_and_subdivides_modifier_in_one_save() {
    // 同一主场景内的普通对象应能独立改 UV；再改另一对象、撤销以及重开，均不可污染相邻配方。
    let options = MeshModifiers { subdivisions: 1, ..Default::default() };
    let original = plane(options);
    let mode = &["main_scene", "SCENE-modeling"];
    let bytes = probe(&original, mode, r#"
import bmesh
objects = {o.get("feathrise_id"):o for o in bpy.context.scene.objects if o.type=="MESH"}
keep = objects["keep"].data
layer = keep.uv_layers.active or keep.uv_layers.new()
layer.data[0].uv = (0.1875, 0.375)
keep.uv_layers.new(name="Lightmap").data[0].uv = (0.5, 0.25)
keep.edges[0].use_seam = True
keep.update()
save(1,"ready")
uv_only = source.read_bytes()
assert uv_only != initial
mesh = objects["source"].data
assert len(mesh.polygons) == 1 and len(mesh.vertices) == 4
bm = bmesh.new()
bm.from_mesh(mesh)
bmesh.ops.subdivide_edges(bm,edges=list(bm.edges),cuts=1,use_grid_fill=True)
bm.to_mesh(mesh)
bm.free()
mesh.update()
save(2,"ready")
divided = source.read_bytes()
assert divided != uv_only
# 第二次保存后继续移新点，再损坏和恢复来源，验证失败无覆盖、重试等价和撤销。
row = next(v.index for v in mesh.vertices if abs(v.co.x-1)<1e-6 and abs(v.co.y+1)<1e-6)
mesh.vertices[row].co.z += 0.25
mesh.update()
save(3,"ready")
assert source.read_bytes() != divided
edited = source.read_bytes()
identity = next(a.name for a in mesh.attributes if a.name.startswith(".fr_origin_") and a.name.endswith("_FACE"))
value = mesh.attributes[identity].data[0].value
mesh.attributes[identity].data[0].value = 0
save(4,"error")
assert "来源" in (d/"save.version").read_text(encoding="utf-8")
assert source.read_bytes() == edited
mesh.attributes[identity].data[0].value = value
mesh.vertices[row].co.z -= 0.25
mesh.update()
save(5,"ready")
assert source.read_bytes() == divided
"#, 5);
    let mut doc = GlbStructure::from_bytes(&bytes).unwrap();
    assert!(doc.trusted_geometry(0).unwrap());
    assert_eq!(doc.mesh_modifiers(1).unwrap(), Some(options));
    let old = GlbStructure::from_bytes(&original).unwrap();
    assert_eq!(doc.json()["nodes"][2]["extras"]["feathrise_builtin_source"],
        old.json()["nodes"][2]["extras"]["feathrise_builtin"]);
    assert_eq!(doc.uv_seams(2).unwrap().len(), 2);
    assert!(doc.primitive_uv(2, 0).unwrap().unwrap().iter().any(|v| v.to_array() == [0.1875,0.625]));
    assert!(doc.primitive_geometry(1, 0).unwrap().1.len() > 24);
    doc.edit_mesh_modifiers(1, doc.node(1).unwrap().mesh.unwrap(),
        MeshModifierEdit::Set(MeshModifiers { show_base: true, ..options }),
        |_, _, _| panic!("读取基础无需重新求值")).unwrap();
    assert_eq!(doc.primitive_geometry(1, 0).unwrap().1.len(), 24);
    let reopened = probe(&bytes, mode, r#"
objects = {o.get("feathrise_id"):o for o in bpy.context.scene.objects if o.type=="MESH"}
assert len(objects["source"].data.polygons) == 4
keep = objects["keep"].data
assert len(keep.uv_layers) == 2 and any(e.use_seam for e in keep.edges)
assert any(tuple(v.uv) == (0.5, 0.25) for v in keep.uv_layers[1].data)
save(1,"ready")
"#, 1);
    assert_eq!(bytes, reopened);
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_extrude_restore_and_delete_faces_with_seams() {
    let options = MeshModifiers { mirror_x:true, show_base:true, ..Default::default() };
    let saved = probe(&plane(options), &["asset_file"], r#"
import bmesh
obj = next(o for o in bpy.context.scene.objects if o.get("feathrise_id")=="source")
mesh = obj.data
bm = bmesh.new()
bm.from_mesh(mesh)
added = bmesh.ops.extrude_face_region(bm,geom=list(bm.faces))
bmesh.ops.translate(bm,vec=(0,0,1),verts=[v for v in added["geom"] if isinstance(v,bmesh.types.BMVert)])
bm.to_mesh(mesh)
mesh.update()
save(1,"ready")
extruded = source.read_bytes()
assert len(mesh.polygons)==6 and extruded != initial
top = max(bm.faces, key=lambda f: f.calc_center_median().z)
bmesh.ops.delete(bm, geom=[top], context="FACES")
bm.to_mesh(mesh)
bm.free()
mesh.edges[0].use_seam = True
mesh.update()
save(2,"ready")
assert source.read_bytes() != extruded
"#, 2);
    let doc = GlbStructure::from_bytes(&saved).unwrap();
    assert_eq!(doc.mesh_modifiers(1).unwrap(), Some(options));
    let part = doc.primitive_geometry(1,0).unwrap();
    assert_eq!(part.1.len(), 30);
    let topology = doc.mesh_editing_data(doc.node(1).unwrap().mesh.unwrap(), &[part], &AtomicBool::new(false)).unwrap();
    assert!(!topology.stale && topology.faces.len() == 5 && !topology.seams.is_empty());
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_new_extra_influences_on_ordinary_skin_survive_reopen() {
    // 只有单组权重的普通 GLB 可能在本次编辑中首次出现微权重和第五项影响。
    let source = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
    let mut raw = source.json().clone();
    for i in 2..6 {
        raw["nodes"].as_array_mut().unwrap().push(json!({"name":format!("骨骼 {i}")}));
    }
    let joints = json!([1,2,5,6,7,8]);
    raw["nodes"][3]["children"] = joints.clone();
    raw["skins"][0] = json!({"skeleton":3,"joints":joints});
    let original = feathrise_editor_animation_model::data::tests::glb(&raw, &source.read_buffers().unwrap()[0]);
    let next = probe(&original, &["asset_file"], r#"
actor = next(o for o in bpy.context.scene.objects if o.type == "MESH")
# 先按普通导出流程改名并覆盖同名文件，第二次保存才需要完整的作者权重。
actor.name = "Reweighted"
save(1,"ready")
first = source.read_bytes()
assert first != initial
actor.vertex_groups["骨骼 0"].add([0],0.875,"REPLACE")
save(2,"error")
assert "未归一化" in (d/"save.version").read_text(encoding="utf-8")
assert source.read_bytes() == first
for i, weight in enumerate([0.25,0.25,0.125,0.125,0.25-2**-16,2**-16]):
    actor.vertex_groups[f"骨骼 {i}"].add([0],weight,"REPLACE")
save(3,"ready")
"#, 3);
    let reopened = probe(&next, &["asset_file"], r#"
actor = next(o for o in bpy.context.scene.objects if o.type == "MESH")
assert actor.name == "Reweighted"
assert len(actor.data.vertices[0].groups) == 6
assert actor.vertex_groups["骨骼 5"].weight(0) == 2**-16
save(1,"ready")
"#, 1);
    assert_eq!(reopened, next);
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_uv_split_on_shared_skin_vertex_keeps_other_rows() {
    let original = skin_partition_fixture::partitioned().unwrap();
    let next = probe(&original, &["asset_file"], r#"
actor = next(o for o in bpy.context.scene.objects if o.type == "MESH")
mesh = actor.data
uv = mesh.uv_layers.new()
for c in mesh.loops:
    uv.data[c.index].uv = (0.25,0.25) if c.index == 0 else (0.125,0.125)
assert mesh.loops[0].vertex_index == mesh.loops[3].vertex_index
mesh.edges[mesh.loops[3].edge_index].use_seam = True
mesh.update()
save(1,"ready")
"#, 1);
    let doc = GlbStructure::from_bytes(&next).unwrap();
    let cancel = AtomicBool::new(false);
    let view = doc.authoring_view(&cancel).unwrap();
    let (points, indices) = view.primitive_geometry(0,0).unwrap();
    assert_eq!((points.len(),indices.len()), (5,6));
    assert_eq!(points[indices[0] as usize], points[indices[3] as usize]);
    assert_ne!(indices[0],indices[3]);
    assert_eq!(view.parts().nodes[&0].weights[&0].count, 5);
    let reopened = probe(&next, &["asset_file"], r#"
actor = next(o for o in bpy.context.scene.objects if o.type == "MESH")
mesh = actor.data
assert len(mesh.vertices)==5
assert sum(e.use_seam for e in mesh.edges)==2
assert tuple(mesh.uv_layers[0].data[0].uv) == (0.25,0.25)
assert tuple(mesh.uv_layers[0].data[3].uv) == (0.125,0.125)
save(1,"ready")
"#, 1);
    assert_eq!(reopened, next);
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_undo_redo_reuses_original_ids_across_saves() {
    let settings = MeshModifiers { subdivisions: 1, ..Default::default() };
    let original = plane(settings);
    let saved = probe(&original, &["asset_file"], r#"
def target():
    return next(o for o in bpy.context.scene.objects if o.get("feathrise_id")=="source")
bpy.context.preferences.edit.use_global_undo = True
assert 'FINISHED' in bpy.ops.ed.undo_push(message="before")
target().data.edges[0].use_seam = True
target().data.update()
assert 'FINISHED' in bpy.ops.ed.undo_push(message="seam")
save(1,"ready")
marked = source.read_bytes()
assert marked != initial
assert 'FINISHED' in bpy.ops.ed.undo()
assert not any(e.use_seam for e in target().data.edges)
save(2,"ready")
assert source.read_bytes() == initial
assert 'FINISHED' in bpy.ops.ed.redo()
assert any(e.use_seam for e in target().data.edges)
save(3,"ready")
assert source.read_bytes() == marked
"#, 3);
    let doc = GlbStructure::from_bytes(&saved).unwrap();
    assert_eq!(doc.mesh_modifiers(1).unwrap(), Some(settings));
    assert_eq!(doc.uv_seams(1).unwrap().len(), 2);
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_adds_and_paints_a_child_bone_in_one_save() {
    let source = skin_partition_fixture::partitioned().unwrap();
    let mode = &["asset_file"];
    let saved = probe(&source, mode, r#"
obj = next(o for o in bpy.context.scene.objects if o.type == 'MESH')
rig = obj.find_armature()
bpy.ops.object.select_all(action='DESELECT')
rig.select_set(True)
bpy.context.view_layer.objects.active = rig
bpy.ops.object.mode_set(mode='EDIT')
bones = rig.data.edit_bones
new = bones.new("Tip")
new.parent = bones["骨骼 1"]
new.head, new.tail = (0.25,0,0), (0.25,0,0.5)
bpy.ops.object.mode_set(mode='OBJECT')
obj.vertex_groups.new(name="Tip").add([0], 0.375, 'REPLACE')
obj.vertex_groups["骨骼 0"].add([0], 0.625, 'REPLACE')
save(1,"ready")
first = source.read_bytes()
save(2,"ready")
assert source.read_bytes() == first
"#, 2);
    let reopened = probe(&saved, mode, r#"
obj = next(o for o in bpy.context.scene.objects if o.type == 'MESH')
assert obj.find_armature().data.bones["Tip"].parent.name == "骨骼 1"
assert obj.vertex_groups["Tip"].weight(0) == 0.375
assert obj.vertex_groups["骨骼 0"].weight(0) == 0.625
save(1,"ready")
"#, 1);
    assert_eq!(reopened, saved);
}

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn blender_splits_one_edge_with_colors_and_morph_offsets() {
    use feathrise_editor_animation_model::data::{GlbSkinPart, GlbSkinPartition, GlbWideWeights};
    let bytes = skin_partition_fixture::original();
    let doc = GlbStructure::from_bytes(&bytes).unwrap();
    let mut raw = doc.json().clone();
    // 沿用四行的合法浮点访问器。形态偏移取原位置，便于逐点检查插值是否保持一致。
    raw["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(3);
    raw["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":0}]);
    raw["meshes"][0]["weights"] = json!([0.0]);
    raw["meshes"][0]["extras"] = json!({"targetNames":["Grow"]});
    let mut doc = GlbStructure::from_bytes(&feathrise_editor_animation_model::data::tests::glb(
        &raw, &doc.read_buffers().unwrap()[0])).unwrap();
    let cancel = AtomicBool::new(false);
    let (_, weights) = doc.skin_weight_rows(0,0,&cancel).unwrap();
    let weights = [GlbWideWeights { primitive:0, count:4, influence_sets:1, bytes:&weights }];
    let parts = [GlbSkinPart { primitive:0, mode:4, vertices:&[0,1,2,3], indices:&[0,1,2,0,2,3],
        elements:&[0,1], joints:&[0,1], local_joints:&[0;16] }];
    doc.replace_partitioned_skin_weights(&[GlbSkinPartition { node:0, mesh:0, skin:0,
        inverse_bindposes:&[Mat4::IDENTITY;2], weights:&weights, parts:&parts }], &cancel).unwrap();
    let mode = &["asset_file"];
    let output = probe(&doc.encode().unwrap(), mode, r#"
import bmesh
obj = next(o for o in bpy.context.scene.objects if o.type == 'MESH')
bpy.context.view_layer.objects.active = obj
obj.select_set(True)
bpy.ops.object.mode_set(mode='EDIT')
bm = bmesh.from_edit_mesh(obj.data)
edge = next(e for e in bm.edges if len(e.link_faces)==2)
bmesh.ops.subdivide_edges(bm,edges=[edge],cuts=1)
bmesh.update_edit_mesh(obj.data)
bpy.ops.object.mode_set(mode='OBJECT')
assert len(obj.data.vertices) == 5
save(1,"ready")
"#, 1);
    let doc = GlbStructure::from_bytes(&output).unwrap();
    let (points, indices) = doc.authoring_view(&cancel).unwrap().primitive_geometry(0,0).unwrap();
    assert_eq!(indices.len(), 12);
    for tri in indices.chunks_exact(3) {
        let a = points[tri[0] as usize];
        assert!((points[tri[1] as usize]-a).cross(points[tri[2] as usize]-a).length() > 0.);
    }
    let reopened = probe(&output, mode, r#"
mesh = next(o.data for o in bpy.context.scene.objects if o.type == 'MESH')
assert len(mesh.vertices)==5 and len(mesh.polygons)==2
assert len(mesh.color_attributes)==1
for i, v in enumerate(mesh.vertices):
    assert (mesh.shape_keys.key_blocks["Grow"].data[i].co - v.co * 2).length < 1e-6
save(1,"ready")
"#, 1);
    assert_eq!(reopened, output);
}

// 真实角色使用与交互会话相同的双向管道，避免单跑 Blender 漏掉 Rust 原件事务。
// 驱动由验收工程提供，编辑器与公开测试夹具不依赖特定游戏资产目录。
#[test]
#[ignore = "需要真实 Blender、FEATHRISE_VALIDATION_CHARACTER 与 FEATHRISE_VALIDATION_CHARACTER_DRIVER"]
fn blender_roundtrips_project_character() {
    let input = std::env::var_os("FEATHRISE_VALIDATION_CHARACTER").unwrap();
    let driver = std::env::var_os("FEATHRISE_VALIDATION_CHARACTER_DRIVER").unwrap();
    let bytes = fs::read(&input).unwrap();
    let directory = probe_session(&bytes, &["asset_file"], "", 240, Some(Path::new(&driver)));
    let output = fs::read(directory.join("author_test.glb")).unwrap();
    let receipt = read_receipt(&directory).unwrap();
    assert!(receipt.lines().eq(["1", "ready", &bytes_hash(&bytes), &bytes_hash(&output)]));
    assert_eq!(fs::read(input).unwrap(), bytes);
    assert_ne!(output, bytes);
    let before = GlbStructure::from_bytes(&bytes).unwrap();
    let after = GlbStructure::from_bytes(&output).unwrap();
    for key in ["skins", "animations", "nodes", "materials", "textures", "images", "samplers"] {
        assert_eq!(before.json()[key], after.json()[key], "鞋尖移点改变了 {key}");
    }
    println!("角色往返验收记录 {}", directory.display());
}
