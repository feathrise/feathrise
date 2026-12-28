//! 工程目录专项的中性素材。生成最小蒙皮人形、独立动作与媒体，不引用真实作者工程。

use super::{sha256, write_new};
use feathrise_editor_animation::workflow_validation::contact::{Case, fixture};
use feathrise_editor_animation_model::{data::{AnimationDocument, AnimationEventMarker}, motion::MotionKind, retarget::sdk};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

pub(super) const MOTIONS: &str = "motions.glb";
pub(super) const STATIC: &str = "roles/nested/static.glb";
pub(super) const HERO: &str = "roles/nested/hero.glb";
pub(super) const AUTHOR: &str = "roles/nested/z-author.glb";
// 使用上级目录，保留原四个模型在窄文件栏中的可见位置。
pub(super) const QUADS: &str = "roles/z-quads.glb";
pub(super) const SKIN_AUTHOR: &str = "roles/nested/z-skin.glb";
const FILES: &[&str] = &[MOTIONS, STATIC, HERO, "swatch.png", "beep.wav", "sample.avi"];
const MODEL_JOINTS: usize = 49;
const MOTION_NODES: usize = 66;

pub(crate) fn prepare(assets: &Path) -> Result<BTreeMap<String, String>, String> {
    prepare_files(assets, model(false, false))
}

/// 目录专项把同路径动作替换为共享模型，验证新统计与实际缩略图一起换代。其他专项保留原静态模型。
pub(super) fn prepare_browser(assets: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut glb = Glb::default();
    let quad = glb.floats([-1., 0., 0., 0., 0., 0., -1., 1., 0., 0., 1., 0.], 4, "VEC3");
    glb.accessors[quad]["min"] = json!([-1, 0, 0]);
    glb.accessors[quad]["max"] = json!([0, 1, 0]);
    let indices = glb.accessor([0_u16, 1, 2, 2, 1, 3].into_iter().flat_map(u16::to_le_bytes), 5123, 6, "SCALAR");
    let triangle = glb.floats([0., 0., 0., 1., 0., 0., 0., 1., 0.], 3, "VEC3");
    glb.accessors[triangle]["min"] = json!([0, 0, 0]);
    glb.accessors[triangle]["max"] = json!([1, 1, 0]);
    let uv = glb.floats([0., 0., 1., 0., 0., 1., 1., 1.], 4, "VEC2");
    let uv_triangle = glb.floats([0., 0., 1., 0., 0., 1.], 3, "VEC2");
    let image = include_bytes!("../../tests/fixtures/scene/albedo.png");
    let view = glb.views.len();
    glb.views.push(json!({"buffer":0,"byteOffset":glb.binary.len(),"byteLength":image.len()}));
    glb.binary.extend_from_slice(image);
    glb.binary.resize(glb.binary.len().next_multiple_of(4), 0);
    glb.document = json!({
        "scene":0,"scenes":[{"nodes":[0,1]},{"nodes":[0]}],
        "nodes":[{"name":"共享","mesh":0},{"name":"共享","mesh":0,"translation":[0,1.5,0]}],
        "meshes":[{"primitives":[
            {"attributes":{"POSITION":quad,"TEXCOORD_0":uv},"indices":indices,"material":0},
            {"attributes":{"POSITION":triangle,"TEXCOORD_0":uv_triangle},"material":0}
        ]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}},
            "occlusionTexture":{"index":0},"emissiveTexture":{"index":1}}],
        "samplers":[{"magFilter":9728},{"magFilter":9729}],
        "textures":[{"source":0,"sampler":0},{"source":0,"sampler":1}],
        "images":[{"mimeType":"image/png","bufferView":view}]
    });
    prepare_files(assets, glb.finish())
}

fn prepare_files(assets: &Path, static_model: Vec<u8>) -> Result<BTreeMap<String, String>, String> {
    for folder in ["roles/nested", "roles/empty", "empty/deeper"] {
        fs::create_dir_all(assets.join(folder)).map_err(|error| error.to_string())?;
    }
    for (path, bytes) in [
        (HERO, hero(&assets.join(HERO))?),
        (STATIC, static_model),
        (MOTIONS, motions(std::env::var(super::CHARACTER).as_deref() == Ok("retarget"))),
        ("swatch.png", include_bytes!("../../tests/fixtures/scene/albedo.png").to_vec()),
        ("beep.wav", wave()),
        ("sample.avi", video()),
    ] {
        write_new(&assets.join(path), &bytes)?;
    }
    fingerprints(assets)
}

pub(crate) fn fingerprints(assets: &Path) -> Result<BTreeMap<String, String>, String> {
    FILES.iter().map(|name| {
        let bytes = fs::read(assets.join(name)).map_err(|error| error.to_string())?;
        Ok(((*name).into(), sha256(&bytes)))
    }).collect()
}

/// 只有工程目录专项会编辑这个副本，复用通用夹具的其他入口仍看到原目录。
pub(super) fn prepare_author(assets: &Path) -> Result<String, String> {
    let bytes = model(false, true);
    write_new(&assets.join(AUTHOR), &bytes)?;
    Ok(sha256(&bytes))
}

/// 裸 GLB 刻意不写编辑配方。确认转四边面后，渲染索引和原始顶点应逐字节保留。
pub(super) fn prepare_quads(assets: &Path) -> Result<String, String> {
    let mut glb = Glb::default();
    let positions = glb.floats([
        [-1.,-1.,-1.], [1.,-1.,-1.], [1.,1.,-1.], [-1.,1.,-1.],
        [-1.,-1.,1.], [1.,-1.,1.], [1.,1.,1.], [-1.,1.,1.],
    ].into_iter().flatten(), 8, "VEC3");
    glb.accessors[positions]["min"] = json!([-1,-1,-1]);
    glb.accessors[positions]["max"] = json!([1,1,1]);
    let indices = glb.accessor([
        0_u16,2,1, 0,3,2, 4,5,6, 4,6,7, 0,1,5, 0,5,4,
        1,2,6, 1,6,5, 2,3,7, 2,7,6, 3,0,4, 3,4,7,
    ].into_iter().flat_map(u16::to_le_bytes), 5123, 36, "SCALAR");
    glb.document = json!({
        "nodes":[{"name":"三角化立方体","mesh":0}], "scenes":[{"nodes":[0]}], "scene":0,
        "materials":[{"name":"立方体初始材质"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":positions},"indices":indices,"material":0}]}]
    });
    let bytes = glb.finish();
    write_new(&assets.join(QUADS), &bytes)?;
    Ok(sha256(&bytes))
}

/// 控制器只接管一个骨架播放器。网格根不写形态动画，抬臂从另一份同骨名的动作 GLB 读取。
pub(crate) fn prepare_controller_model(path: &Path, actions: &Path) -> Result<(), String> {
    use feathrise_editor_animation_model::data::AnimationDocument;
    write_new(path, &model(true, false))?;
    write_new(actions, &motions(false))?;
    let mut document = AnimationDocument::load(path)?;
    feathrise_editor_animation::generate_humanoid_motions(&document, Default::default())?
        .apply(&mut document, true)?;
    document.save(path)
}

/// 蒙皮验收单独编辑副本，不能改变目录和动作测试共享的人形素材。
pub(super) fn prepare_skin_author(assets: &Path) -> Result<String, String> {
    let bytes = model(true, true);
    let path = assets.join(SKIN_AUTHOR);
    write_new(&path, &bytes)?;
    let mode = std::env::var(super::CHARACTER);
    if matches!(mode.as_deref(), Ok("footlock" | "quality")) {
        use feathrise_editor_animation_model::{data::AnimationDocument, motion::{MotionKind, MotionRequest}};
        // 两项验收共用正式生成的 Walk。接地分析、检查和修复必须在真实窗口触发。
        let mut document = AnimationDocument::load(&path)?;
        let mut request = MotionRequest { only: Some(MotionKind::Walk), ..Default::default() };
        request.settings.walk.step = 0.5;
        feathrise_editor_animation::generate_humanoid_motions(&document, request)?.apply(&mut document, true)?;
        if mode.as_deref() == Ok("quality") {
            prepare_quality(&mut document)?;
        } else {
            let hips = document.clips[0].channels.iter_mut().find(|c| c.node == 0 && c.path == "translation")
                .ok_or("行走动作缺少骨盆位移")?;
            for key in &mut hips.keys {
                key.value[0] += 0.008 * (std::f32::consts::TAU * key.time).sin().powi(2);
            }
        }
        document.save(&path)?;
        return fs::read(&path).map(|bytes|sha256(&bytes)).map_err(|e|e.to_string());
    }
    Ok(sha256(&bytes))
}

/// 正常 Walk 的右手含 q/-q 和一整圈同向转动。仅在异常副本制造四种定位明确的信号。
fn prepare_quality(doc: &mut feathrise_editor_animation_model::data::AnimationDocument) -> Result<(), String> {
    use feathrise_editor_animation_model::{data::{AnimationEventMarker, Keyframe}, resources::Edit};
    let key = |time, value| Keyframe { time, value, in_tangent: vec![], out_tangent: vec![] };
    let rotate = |time, degrees: f32| {
        let (s, c) = (0.5 * degrees.to_radians()).sin_cos();
        key(time, vec![0., s, 0., c])
    };
    doc.clips[0].push_transform_channel(8, &doc.nodes[8].name, "rotation", vec![
        rotate(0., 0.), key(0.125, vec![0., 0., 0., -1.]), rotate(0.25, 90.),
        rotate(0.5, 180.), rotate(0.75, 270.), rotate(1., 360.),
    ])?;
    let snapshot = doc.duplicate_clip(0)?;
    Edit::ClipSlot { position: 1, snapshot, insert_forward: true }.apply(doc, true)?;
    let bad = &mut doc.clips[1];
    bad.name = "异常步态".into();
    bad.events = vec![AnimationEventMarker {
        name: "握拳".into(), start: 0.25, end: None, params: json!({"side":"left"}),
    }].into();
    bad.push_transform_channel(5, &doc.nodes[5].name, "rotation", vec![
        rotate(0., 0.), rotate(0.48, 0.), rotate(0.5, 170.), rotate(0.52, 0.), rotate(1., 0.),
    ])?;
    bad.push_transform_channel(2, &doc.nodes[2].name, "translation", vec![
        key(0., vec![0., 0.48, 0.]), key(1., vec![0.08, 0.48, 0.]),
    ])?;
    // 30 FPS 的第 7.5 帧。只允许修复 X，正常的 Y 拉伸与同时发生的事件必须保留。
    bad.push_transform_channel(3, &doc.nodes[3].name, "scale", vec![
        key(0., vec![1.; 3]), key(0.25, vec![0.03125, 1.25, 1.]), key(1., vec![1.; 3]),
    ])?;
    let hips = bad.channels.iter_mut().find(|t| t.node == 0 && t.path == "translation")
        .ok_or("行走动作缺少骨盆位移")?;
    let mut shift = hips.sample(0.25);
    shift[0] += 0.08;
    hips.insert_key(0.25, shift)?;
    Ok(())
}

/// 宿主复读落盘 GLB，逐键核对两条源动作及新增副本的其余轴、通道和事件。
pub(super) fn verify_quality(path: &Path, before: &feathrise_editor_animation_model::data::AnimationDocument) -> Result<(), String> {
    let saved = feathrise_editor_animation_model::data::AnimationDocument::load(path)?;
    if saved.bone_collections() != before.bone_collections() || saved.bone_solo() != before.bone_solo() {
        return Err("动作修复改变了骨骼集合或单显状态".into());
    }
    if saved.clips.len() != 3 || saved.clips[..2] != before.clips {
        return Err("保存后两条源动作发生变化或副本数量错误".into());
    }
    let mut expected = before.duplicate_clip(1)?.clip;
    let scale = std::sync::Arc::make_mut(&mut expected).channels.iter_mut()
        .find(|t| t.node == 3 && t.path == "scale").ok_or("缺少对照缩放轨")?;
    scale.keys[1].value[0] = 1.;
    if saved.clips[2] != *expected { return Err("修复未仅改变副本异常轴".into()); }
    Ok(())
}

/// 人形定义、空挂点和批量改名均为节点元数据编辑，不能重编码原动画、蒙皮或网格缓冲。
fn metadata_edit(path: &Path) -> Result<(Value, feathrise_editor_animation_model::data::AnimationDocument), String> {
    use feathrise_editor_animation_model::data::AnimationDocument;
    let original = model(true, true);
    let before = bevy::gltf::gltf::Gltf::from_slice(&original).map_err(|e| e.to_string())?;
    let after = bevy::gltf::gltf::Gltf::open(path).map_err(|e| e.to_string())?;
    if before.blob != after.blob { return Err("本次编辑不应改写 GLB 二进制数据".into()); }
    let source = AnimationDocument::from_glb_bytes(path, original)?;
    let saved = AnimationDocument::load(path)?;
    Ok((source.source_structure().json().clone(), saved))
}

/// 以原始 JSON 片段为准。只准追加两段和替换新名称，不能重采样、重排或改写任何原资源。
pub(super) fn verify_copies(path: &Path) -> Result<Value, String> {
    let (mut expected, saved) = metadata_edit(path)?;
    let clips = expected["animations"].as_array_mut().ok_or("缺少动画副本夹具")?;
    if clips.len() != 3 || clips[2]["name"] != "夹具动作 副本" {
        return Err("未选片段应占用首个副本名".into());
    }
    for (i, name) in [(0, "夹具动作 副本 2"), (1, "右臂 副本")] {
        let mut copy = clips[i].clone();
        copy["name"] = json!(name);
        clips.push(copy);
    }
    let actual = saved.source_structure().json();
    if actual != &expected {
        return Err("保存的副本、共享采样器、事件、未选动画或原模型与夹具不符".into());
    }
    Ok(json!({"copies":[actual["animations"][3],actual["animations"][4]],"binary_unchanged":true}))
}

/// 只接受同一对原编号交换名称。两实例结构刻意不同，交换整条节点或错改动画目标都会失败。
pub(super) fn verify_rename(path: &Path) -> Result<Value, String> {
    let (mut expected, saved) = metadata_edit(path)?;
    let nodes = &mut expected["nodes"];
    if nodes[49]["name"] != "HeroMesh" || nodes[51]["name"] != "HeroTwin"
        || [49, 51].into_iter().any(|i: usize| nodes[i]["mesh"] != 0 || nodes[i]["skin"] != 0)
    {
        return Err("重命名夹具缺少共享蒙皮网格的两个实例".into());
    }
    nodes[49]["name"] = json!("HeroTwin");
    nodes[51]["name"] = json!("HeroMesh");
    let actual = saved.source_structure().json();
    if actual != &expected {
        return Err("批量改名未完整交换名称，或改写了编号、蒙皮、几何、动作等其他数据".into());
    }
    Ok(json!({"nodes":[actual["nodes"][49],actual["nodes"][51]],
        "joints":actual["skins"][0]["joints"],"channels":actual["animations"][0]["channels"]}))
}

/// 挂点必须是右手唯一新增的空子节点，原节点编号、动画目标和无关场景均不得改变。
pub(super) fn verify_socket(path: &Path) -> Result<Value, String> {
    let (mut expected, saved) = metadata_edit(path)?;
    let raw = saved.source_structure().json();
    let parent = 8;
    let nodes = expected["nodes"].as_array_mut().ok_or("挂点夹具缺少节点")?;
    let index = nodes.len();
    let node = saved.nodes.get(index).ok_or("缺少新增挂点")?;
    let socket = &raw["nodes"][index];
    if nodes[parent]["name"] != "mixamorig:RightHand" || node.name != "Socket_RightHand"
        || node.parent != Some(parent) || (node.translation[0] - 0.125).abs() > 1e-5
        || node.translation[1..] != [0., 0.] || node.rotation != [0., 0., 0., 1.] || node.scale != [1.; 3]
        || socket.as_object().is_none_or(|map| map.keys().any(|key|
            !matches!(key.as_str(), "name" | "translation" | "rotation" | "scale"))) {
        return Err("挂点名称、父关节、空节点属性或局部变换不符".into());
    }
    nodes[parent]["children"] = json!([index]);
    nodes.push(socket.clone());
    if raw != &expected { return Err("保存挂点改动了角色的其他数据".into()); }
    Ok(json!({"node":index,"parent":parent,"socket":socket}))
}

/// 父进程独立核对定义。只有核心关节的角色标签允许新增，不能改动原有扩展、静置姿势和网格。
pub(super) fn verify_humanoid(path: &Path) -> Result<Value, String> {
    use feathrise_editor_animation_model::retarget::Plan;
    let (mut expected, saved) = metadata_edit(path)?;
    let raw = saved.source_structure().json();
    let plan = Plan::definition(&saved, true)?;
    for (index, &(role, ..)) in BONES.iter().enumerate() {
        if !plan.rows.iter().any(|r| r.role == role && r.chosen[1] == Some(index)) {
            return Err(format!("校正后角色 {role} 未映射到预期关节 {index}"));
        }
        if raw["nodes"][index]["extras"].get("feathriseJoint").is_some() {
            expected["nodes"][index]["extras"]["feathriseJoint"] = json!(role);
        }
    }
    if raw["nodes"][0]["extras"]["feathriseJoint"] != "Hips" || raw != &expected {
        return Err("骨盆角色未持久化，或保存误改了骨架、动画或其他元数据".into());
    }
    Ok(json!({"roles":BONES.len(),"node":0,"extras":raw["nodes"][0]["extras"]}))
}

// 对应现有 Mixamo 重定向的最小核心骨骼，角色与纯动作共享父链及静止轴向。
const BONES: [(&str, usize, [f32; 3]); 15] = [
    ("Hips", 0, [0.0, 0.72, 0.0]),
    ("Spine", 0, [0.0, 0.36, 0.0]),
    ("Head", 1, [0.0, 0.48, 0.0]),
    ("LeftArm", 1, [0.23, 0.27, 0.0]),
    ("LeftForeArm", 3, [0.28, 0.0, 0.0]),
    ("LeftHand", 4, [0.25, 0.0, 0.0]),
    ("RightArm", 1, [-0.23, 0.27, 0.0]),
    ("RightForeArm", 6, [-0.28, 0.0, 0.0]),
    ("RightHand", 7, [-0.25, 0.0, 0.0]),
    ("LeftUpLeg", 0, [0.13, -0.02, 0.0]),
    ("LeftLeg", 9, [0.0, -0.34, 0.0]),
    ("LeftFoot", 10, [0.0, -0.34, 0.0]),
    ("RightUpLeg", 0, [-0.13, -0.02, 0.0]),
    ("RightLeg", 12, [0.0, -0.34, 0.0]),
    ("RightFoot", 13, [0.0, -0.34, 0.0]),
];

fn contact_case() -> Option<Case> {
    Case::read(&std::env::var(super::CHARACTER).ok()?)
}

/// 只在创建独占工程时写来源。试播、历史和保存都由原窗口命令发起。
fn hero(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = model(true, false);
    let Some(case) = contact_case() else { return Ok(bytes); };
    let mut source = AnimationDocument::from_glb_bytes(path, bytes)?;
    match case {
        Case::Walk | Case::Run => {
            let run = case == Case::Run;
            fixture::gait(&mut source, if run { MotionKind::Run } else { MotionKind::Walk }, run)?;
            if !run {
                fixture::loop_residual(&mut source, 0)?;
            }
        }
        _ => fixture::sword_action(&mut source)?,
    }
    source.clips[0].events = [AnimationEventMarker {
        name:"接触".into(), start:0.125, end:Some(0.375), params:json!({"role":"hero"}),
    }].into();
    source.encode()
}

fn skeleton(node_count: usize) -> Vec<Value> {
    let mut nodes: Vec<_> = BONES.iter().enumerate().map(|(index, (name, _, offset))| {
        let mut node = json!({"name":format!("mixamorig:{name}"),"translation":offset});
        let mut children = (1..BONES.len()).filter(|&child| BONES[child].1 == index).collect::<Vec<_>>();
        if index == 0 { children.extend(BONES.len()..node_count); }
        if !children.is_empty() { node["children"] = json!(children); }
        node
    }).collect();
    // 源动作比目标蒙皮多一组关节，重现 66 个源节点与 49 个目标关节的发布预算。
    nodes.extend((BONES.len()..node_count).map(|index| json!({"name":format!("mixamorig:FixtureJoint{index}")})));
    nodes
}

pub(super) fn model(skinned: bool, reverse_first_triangle: bool) -> Vec<u8> {
    // 两个四边形分别随躯干和手臂关节，抬臂动作能在实际截图中留下轮廓变化。
    let mut torso = [
        [-0.23_f32, 0.70, 0.0], [0.23, 0.70, 0.0], [0.23, 1.46, 0.0],
        [-0.23, 0.70, 0.0], [0.23, 1.46, 0.0], [-0.23, 1.46, 0.0],
    ];
    // 作者夹具以双面材质背面朝向初始镜头，相邻三角保持一致绕序并在 UV 接缝处重复顶点。
    if reverse_first_triangle {
        torso.swap(1, 2);
        torso.swap(4, 5);
    }
    let arm = [
        [0.23_f32, 1.28, 0.0], [0.79, 1.28, 0.0], [0.79, 1.42, 0.0],
        [0.23, 1.28, 0.0], [0.79, 1.42, 0.0], [0.23, 1.42, 0.0],
    ];
    let mut glb = Glb::default();
    let position = glb.floats(torso.into_iter().chain(arm).flatten(), 12, "VEC3");
    glb.accessors[position]["min"] = json!([-0.23, 0.70, 0.0]);
    glb.accessors[position]["max"] = json!([0.79, 1.46, 0.0]);
    let mut attributes = json!({"POSITION":position});
    if reverse_first_triangle {
        // 作者夹具保留不同顶点的 UV 和归一化颜色，验收必须核对编辑后这些原生属性仍在。
        let normals = glb.floats((0..12).flat_map(|_| [0.0, 0.0, 1.0]), 12, "VEC3");
        let tangents = glb.floats((0..12).flat_map(|_| [1.0, 0.0, 0.0, 1.0]), 12, "VEC4");
        let uv = if skinned {
            glb.floats((0..12).flat_map(|index| [index as f32 / 11.0, (index % 3) as f32 / 2.0]), 12, "VEC2")
        } else {
            // 静态作者夹具的躯干两面部分重叠，手臂一面拉伸、一面共线。细分后仍可按面诊断。
            glb.floats([
                [0.0625_f32, 0.0625], [0.4375, 0.6875], [0.4375, 0.0625],
                [0.1875, 0.125], [0.1875, 0.75], [0.5625, 0.75],
                [0.625, 0.125], [0.9375, 0.125], [0.9375, 0.5],
                [0.625, 0.75], [0.75, 0.75], [0.9375, 0.75],
            ].into_iter().flatten(), 12, "VEC2")
        };
        let colors = glb.accessor((0..12_u8).flat_map(|index| [index * 17, 255 - index * 13, 60, 255]), 5121, 12, "VEC4");
        glb.accessors[colors]["normalized"] = json!(true);
        attributes["NORMAL"] = json!(normals);
        attributes["TANGENT"] = json!(tangents);
        attributes["TEXCOORD_0"] = json!(uv);
        attributes["COLOR_0"] = json!(colors);
    }
    let contact = contact_case();
    let (nodes, scenes) = if skinned {
        let joints = glb.accessor(
            (0..12).flat_map(|vertex| [if vertex < 6 { 0_u8 } else { 3 }, 0, 0, 0]),
            5121, 12, "VEC4",
        );
        let weights = glb.floats((0..12).flat_map(|_| [1.0, 0.0, 0.0, 0.0]), 12, "VEC4");
        attributes["JOINTS_0"] = json!(joints);
        attributes["WEIGHTS_0"] = json!(weights);
        if let Some(case) = contact { contact_skin(&mut glb, case, reverse_first_triangle) } else {
            let mut translations = [BONES[0].2; MODEL_JOINTS];
            for (index, (_, parent, offset)) in BONES.iter().enumerate() {
                translations[index] = std::array::from_fn(|axis| {
                    offset[axis] + if index == 0 { 0.0 } else { translations[*parent][axis] }
                });
            }
            let inverse_bind = glb.floats(translations.into_iter().flat_map(|[x, y, z]| [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -x, -y, -z, 1.0,
            ]), MODEL_JOINTS, "MAT4");
            let mut nodes = skeleton(MODEL_JOINTS);
            nodes.push(json!({"name":"HeroMesh","mesh":0,"skin":0}));
            glb.document["skins"] = json!([{
                "joints":(0..MODEL_JOINTS).collect::<Vec<_>>(),"inverseBindMatrices":inverse_bind,"skeleton":0
            }]);
            // 默认场景指向只含空节点的 Scene1，检验编辑器仍打开 Scene0 的角色。
            let alternate_root = nodes.len();
            nodes.push(json!({"name":"OnlyHeroScene1"}));
            (nodes, json!([{"nodes":[0, MODEL_JOINTS]}, {"nodes":[alternate_root]}]))
        }
    } else if !reverse_first_triangle && let Some(case) = contact.filter(|case| case.sword()) {
        // 复用单测的多场景握把布局，保留原静态模型几何，真实选择 Scene0 的节点 1。
        let mut sword = fixture::weapon(Some(case.grip_distance()));
        sword["nodes"][0]["mesh"] = json!(0);
        (std::mem::take(sword["nodes"].as_array_mut().unwrap()), sword["scenes"].take())
    } else {
        (vec![json!({"name":"StaticMesh","mesh":0})], json!([{"nodes":[0]}]))
    };
    glb.document["nodes"] = json!(nodes);
    glb.document["scenes"] = scenes;
    glb.document["scene"] = json!(usize::from(skinned));
    glb.document["meshes"] = json!([{"primitives":[{"attributes":attributes,"material":0}]}]);
    glb.document["materials"] = json!([{"doubleSided":true,"pbrMetallicRoughness":{
        "baseColorFactor":[0.82,0.31,0.08,1.0],"metallicFactor":0.0,"roughnessFactor":0.8
    }}]);
    if !skinned && reverse_first_triangle && std::env::var(super::CHARACTER).as_deref() == Ok("cleanup") {
        // 0 号网格所属对象已移除。其材质的发光贴图和剩余对象的基础色共用 1 号纹理。
        // 保留项都排在孤立项之后，防止只核对资源数量时漏掉错误的重编号。
        let png = include_bytes!("../../tests/fixtures/scene/albedo.png");
        let view = glb.views.len();
        glb.views.push(json!({"buffer":0,"byteOffset":glb.binary.len(),"byteLength":png.len()}));
        glb.binary.extend_from_slice(png);
        glb.binary.resize(glb.binary.len().next_multiple_of(4), 0);
        let j = &mut glb.document;
        j["nodes"][0]["mesh"] = json!(1);
        let mut live = j["meshes"][0].clone();
        live["primitives"][0]["material"] = json!(1);
        live["name"] = json!("使用中");
        j["meshes"][0]["name"] = json!("旧网格");
        j["meshes"].as_array_mut().unwrap().push(live);
        let mut material = j["materials"][0].clone();
        material["name"] = json!("保留材质");
        material["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index":1});
        j["materials"] = json!([{"name":"旧材质","emissiveTexture":{"index":1},
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},material]);
        j["samplers"] = json!([{"wrapS":33071},{"wrapS":10497}]);
        j["textures"] = json!([{"name":"旧纹理","source":0,"sampler":0},{"name":"共用纹理","source":1,"sampler":1}]);
        j["images"] = json!([{"name":"旧图像","mimeType":"image/png","bufferView":view},
            {"name":"共用图像","mimeType":"image/png","bufferView":view}]);
    }
    if skinned && reverse_first_triangle {
        // 故意让独占副本缺少一个可识别的关节名。手动校正不能依赖外部来源动作。
        if std::env::var(super::CHARACTER).as_deref() == Ok("humanoid") {
            glb.document["nodes"][0]["name"] = json!("FixtureJoint0");
            glb.document["nodes"][0]["extras"] = json!({"retain":"fixture"});
        }
        // 独占蒙皮夹具用非零默认形态，并让同一动作改变它，验收才能区分恢复默认与清零。
        // 形态键 POSITION 的边界描述位移增量，不能沿用原网格的包围盒。
        let shift = 0.1_f32;
        let morph = glb.floats((0..12).flat_map(|index| [if index < 3 { shift } else { 0.0 }, 0.0, 0.0]), 12, "VEC3");
        glb.accessors[morph]["min"] = json!([0.0, 0.0, 0.0]);
        glb.accessors[morph]["max"] = json!([shift, 0.0, 0.0]);
        glb.document["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":morph}]);
        glb.document["meshes"][0]["weights"] = json!([0.5]);
        let mode = std::env::var(super::CHARACTER);
        if matches!(mode.as_deref(), Ok("rename" | "rename-en")) {
            // 共用 mesh、skin 和材质。场景根先列两个网格，原骨架及 Scene1 的编号不动。
            glb.document["nodes"].as_array_mut().unwrap().push(json!({
                "name":"HeroTwin","mesh":0,"skin":0,"weights":[0.25],"extras":{"retain":"twin"}
            }));
            glb.document["scenes"][0]["nodes"] = json!([MODEL_JOINTS, MODEL_JOINTS + 2, 0]);
        }
        if mode.as_deref() == Ok("quality") {
            // 单显左臂时手掌仍受第二组保护。头和脚不显示，仍应检查其接缝与滑步。
            glb.document["extras"]["feathriseBoneCollections"] = json!({"solo":0, "groups":[
                {"name":"左臂","nodes":[3,4,5],"color":[32,120,160],"visible":true,"locked":false},
                {"name":"手掌","nodes":[5],"color":[220,90,40],"visible":false,"locked":true}
            ]});
        }
        if matches!(mode.as_deref(), Ok("footlock" | "quality")) {
            return glb.finish(); // 保留原蒙皮和形态，由正式动作生成器创建 Walk。
        }
        let time = glb.floats([0.0, 1.0], 2, "SCALAR");
        glb.accessors[time]["min"] = json!([0.0]);
        glb.accessors[time]["max"] = json!([1.0]);
        let rotation = glb.floats([0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.2, 0.9797959], 2, "VEC4");
        let morph_weights = glb.floats([0.5, 0.9], 2, "SCALAR");
        glb.document["animations"] = json!([{"name":"夹具动作",
            "samplers":[{"input":time,"output":rotation,"interpolation":"LINEAR"},
                {"input":time,"output":morph_weights,"interpolation":"LINEAR"}],
            "channels":[{"sampler":0,"target":{"node":3,"path":"rotation"}},
                {"sampler":1,"target":{"node":MODEL_JOINTS,"path":"weights"}}]}]);
        // 组合验收让两段动作分别驱动左右臂。只复制第一段或丢失形态键都能从磁盘采样查出。
        if matches!(mode.as_deref(), Ok("actions" | "copies" | "copies-en")) {
            glb.document["animations"].as_array_mut().unwrap().push(json!({"name":"右臂",
                "samplers":[{"input":time,"output":rotation,"interpolation":"LINEAR"}],
                "channels":[{"sampler":0,"target":{"node":6,"path":"rotation"}}]}));
        }
        if matches!(mode.as_deref(), Ok("copies" | "copies-en")) {
            let clips = glb.document["animations"].as_array_mut().unwrap();
            // 同一 sampler 驱动两处旋转，另有形态键。点事件与区间事件同一时刻起始，顺序也应保留。
            clips[0]["channels"].as_array_mut().unwrap().push(json!({"sampler":0,"target":{"node":4,"path":"rotation"}}));
            clips[0]["extras"] = json!({"retain":{"opaque":7},"feathriseEvents":[
                {"name":"挥臂","start":0.25,"end":0.75,"params":{"side":"left"}},
                {"name":"音效","start":0.25,"params":[1,2]}
            ]});
            let mut occupied = clips[1].clone();
            occupied["name"] = json!("夹具动作 副本");
            occupied["extras"] = json!({"retain":"unselected"});
            clips.push(occupied);
        }
    }
    if skinned && reverse_first_triangle && contact.is_some() {
        lock_body(&mut glb);
    }
    if skinned && let Ok(mode @ ("root-motion" | "root-in-place")) = std::env::var(super::CHARACTER).as_deref() {
        root_clip(&mut glb, reverse_first_triangle, mode == "root-motion");
    }
    glb.finish()
}

/// 共用 P14 骨架和 P13 的掌心、辅助骨与限位。按实际静置世界矩阵生成每个蒙皮槽的逆绑定。
fn contact_skin(glb: &mut Glb, case: Case, target: bool) -> (Vec<Value>, Value) {
    let mut scene = fixture::character(target, case == Case::Limited);
    let rig = sdk::Skeleton::from_json(&scene).expect("自建接触角色骨架");
    let inverse = glb.floats((1..16).flat_map(|joint| rig.world()[joint].inverse().to_cols_array()), 15, "MAT4");
    let nodes = scene["nodes"].as_array_mut().unwrap();
    // 工作台夹具沿用 49 号可见网格及形态轨。只交换目标根、髋，原蒙皮槽顺序不变。
    nodes.resize_with(MODEL_JOINTS + 1, || json!({}));
    nodes.swap(16, MODEL_JOINTS);
    nodes[MODEL_JOINTS]["name"] = json!("HeroMesh");
    let (wrapper, hips) = if target {
        nodes.swap(0, 1);
        nodes[1]["children"] = json!([0]);
        (1, 0)
    } else { (0, 1) };
    let joints: Vec<_> = std::iter::once(hips).chain(2..16).collect();
    glb.document["skins"] = json!([{"joints":joints,"inverseBindMatrices":inverse,"skeleton":hips}]);
    let alternate = nodes.len();
    nodes.push(json!({"name":"OnlyHeroScene1"}));
    (std::mem::take(nodes), json!([{"nodes":[wrapper, MODEL_JOINTS]}, {"nodes":[alternate]}]))
}

fn lock_body(glb: &mut Glb) {
    glb.document["extras"]["feathriseBoneCollections"] = json!({"groups":[
        {"name":"身体","color":[32,120,160],"nodes":[0,3],"visible":true,"locked":true}
    ]});
}

/// 用原有的两份蒙皮。目标始终保留手臂及形态轨，集合锁只保护原有动作，不妨碍追加。
fn root_clip(glb: &mut Glb, target: bool, cross: bool) {
    if target {
        lock_body(glb);
    }
    if target == cross { return; }
    let (hips, from, to) = if cross {
        // 包装根的静置缩放只作用到骨长。平移键已经是模型空间的米，不能再乘 0.8。
        let nodes = glb.document["nodes"].as_array_mut().unwrap();
        // 只换来源髋的节点号，保持蒙皮槽 0 和已有逆绑定矩阵的对应。目标髋仍为节点 0。
        let hips = nodes.len();
        let wrapper = json!({"name":"Travel","children":[hips],"scale":[0.8,0.8,0.8],
            "rotation":[0.0,0.70710677,0.0,0.70710677]});
        let joint = std::mem::replace(&mut nodes[0], wrapper);
        nodes.push(joint);
        glb.document["skins"][0]["joints"][0] = json!(hips);
        glb.document["skins"][0]["skeleton"] = json!(hips);
        glb.document["animations"] = json!([{"channels":[], "samplers":[]}]);
        (hips, [0., 0., 0.], [-0.32, 0., -0.48])
    } else {
        (0, BONES[0].2, [0.6, 0.72, -0.4])
    };
    let time = glb.floats([0., 1.], 2, "SCALAR");
    glb.accessors[time]["min"] = json!([0.0]);
    glb.accessors[time]["max"] = json!([1.0]);
    let travel = glb.floats(from.into_iter().chain(to), 2, "VEC3");
    let turn = glb.floats([0., 0., 0., 1., 0., 0.5, 0., 0.8660254], 2, "VEC4");
    let clip = &mut glb.document["animations"][0];
    clip["name"] = json!("冲刺转身");
    clip["extras"]["feathriseEvents"] = json!([
        {"name":"出剑","start":0.375,"end":0.75,"params":{"hand":"right"}}
    ]);
    for (output, node, path) in [(travel, 0, "translation"), (turn, hips, "rotation")] {
        let samplers = clip["samplers"].as_array_mut().unwrap();
        let sampler = samplers.len();
        samplers.push(json!({"input":time,"output":output,"interpolation":"LINEAR"}));
        clip["channels"].as_array_mut().unwrap().push(json!({"sampler":sampler, "target":{"node":node,"path":path}}));
    }
}

fn motions(aliases: bool) -> Vec<u8> {
    let mut glb = Glb::default();
    let times = glb.floats([0.0, 2.0], 2, "SCALAR");
    glb.accessors[times]["min"] = json!([0.0]);
    glb.accessors[times]["max"] = json!([2.0]);
    let clips = [("原地", -0.2_f32, 6), ("抬臂", 1.4, 3)].map(|(name, angle, joint)| {
        let (z, w) = (angle / 2.0).sin_cos();
        let rotation = glb.floats([0.0, 0.0, 0.0, 1.0, 0.0, 0.0, z, w], 2, "VEC4");
        json!({"name":name,"samplers":[{"input":times,"output":rotation,"interpolation":"LINEAR"}],
            "channels":[{"sampler":0,"target":{"node":joint,"path":"rotation"}}]})
    });
    let mut nodes = skeleton(MOTION_NODES);
    if aliases {
        // 目标仍为原 Mixamo 骨架；来源无命名空间，另用常见的骨盆和左右臂命名。
        for (node, &(name, _, _)) in nodes.iter_mut().zip(&BONES) {
            node["name"] = json!(match name {
                "Hips" => "pelvis", "LeftArm" => "upperarm_l", "RightArm" => "upperarm_r",
                other => other,
            });
        }
    }
    glb.document["nodes"] = json!(nodes);
    glb.document["scenes"] = json!([{"nodes":[0]}]);
    glb.document["scene"] = json!(0);
    glb.document["animations"] = json!(clips);
    glb.finish()
}

/// 两个独立根共用网格、材质、采样器和内嵌 PNG，一个动作同时驱动两个根。
pub(super) fn weapon_pair() -> Vec<u8> {
    let mut glb = Glb::default();
    let pos = glb.floats([
        -0.04,0.,0., 0.04,0.,0., 0.04,1.,0., -0.04,0.,0., 0.04,1.,0., -0.04,1.,0.,
    ], 6, "VEC3");
    glb.accessors[pos]["min"] = json!([-0.04,0.,0.]);
    glb.accessors[pos]["max"] = json!([0.04,1.,0.]);
    let uv = glb.floats([0.,0., 1.,0., 1.,1., 0.,0., 1.,1., 0.,1.], 6, "VEC2");
    let time = glb.floats([0.,1.], 2, "SCALAR");
    glb.accessors[time]["min"] = json!([0.]);
    glb.accessors[time]["max"] = json!([1.]);
    let sword = glb.floats([0.45,0.2,0., 0.45,0.9,0.], 2, "VEC3");
    let sheath = glb.floats([0.61,0.2,0., 0.61,0.1,0.], 2, "VEC3");
    let image = include_bytes!("../../tests/fixtures/scene/albedo.png");
    let view = glb.views.len();
    glb.views.push(json!({"buffer":0,"byteOffset":glb.binary.len(),"byteLength":image.len()}));
    glb.binary.extend_from_slice(image);
    glb.binary.resize(glb.binary.len().next_multiple_of(4), 0);
    glb.document = json!({
        "scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"name":"长剑","mesh":0,"translation":[0.45,0.2,0],"children":[2]},
            {"name":"剑鞘","mesh":0,"translation":[0.61,0.2,0],"scale":[1.2,0.9,1]},
            {"name":"剑穗","translation":[0,1,0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"TEXCOORD_0":uv},"material":0}]}],
        "materials":[{"name":"青钢","doubleSided":true,"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
        "samplers":[{"wrapS":33071,"wrapT":33648}],"textures":[{"source":0,"sampler":0}],
        "images":[{"mimeType":"image/png","bufferView":view}],
        "animations":[{"name":"拔剑","samplers":[{"input":time,"output":sword},{"input":time,"output":sheath}],
            "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}},
                        {"sampler":1,"target":{"node":1,"path":"translation"}}],
            "extras":{"feathriseEvents":[{"name":"出鞘","start":0.5,"params":{"hand":"right"}}]}}]
    });
    glb.finish()
}

pub(super) fn blank_scene() -> Vec<u8> {
    Glb { document: json!({"scene":0,"scenes":[{"nodes":[]}]}), ..Default::default() }.finish()
}

#[derive(Default)]
struct Glb {
    document: Value,
    binary: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Glb {
    fn floats(&mut self, values: impl IntoIterator<Item = f32>, count: usize, kind: &str) -> usize {
        self.accessor(values.into_iter().flat_map(f32::to_le_bytes), 5126, count, kind)
    }

    fn accessor(&mut self, bytes: impl IntoIterator<Item = u8>, component: u32, count: usize, kind: &str) -> usize {
        let offset = self.binary.len();
        self.binary.extend(bytes);
        let view = self.views.len();
        self.views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":self.binary.len() - offset}));
        let accessor = self.accessors.len();
        self.accessors.push(json!({"bufferView":view,"componentType":component,"count":count,"type":kind}));
        accessor
    }

    fn finish(mut self) -> Vec<u8> {
        self.document["asset"] = json!({"version":"2.0","generator":"Feathrise 工程目录验收"});
        if !self.binary.is_empty() {
            self.document["buffers"] = json!([{"byteLength":self.binary.len()}]);
            self.document["bufferViews"] = json!(self.views);
            self.document["accessors"] = json!(self.accessors);
        }
        let mut header = self.document.to_string().into_bytes();
        header.resize(header.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        let size = 20 + header.len() + if self.binary.is_empty() { 0 } else { 8 + self.binary.len() };
        bytes.extend((size as u32).to_le_bytes());
        // GLB chunk 先写字节长度，再写四字节类型。
        for (kind, body) in [(b"JSON", &header), (b"BIN\0", &self.binary)] {
            if body.is_empty() { continue; }
            bytes.extend((body.len() as u32).to_le_bytes());
            bytes.extend(kind);
            bytes.extend(body);
        }
        bytes
    }
}

fn riff_chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut bytes = kind.to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    if body.len() % 2 != 0 { bytes.push(0); }
    bytes
}

fn riff_container(kind: &[u8; 4], format: &[u8; 4], chunks: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    let mut body = format.to_vec();
    body.extend(chunks.into_iter().flatten());
    riff_chunk(kind, &body)
}

fn wave() -> Vec<u8> {
    let mut format = vec![1, 0, 1, 0]; // PCM 单声道，8 kHz / 8 bit。
    format.extend(8_000_u32.to_le_bytes());
    format.extend(8_000_u32.to_le_bytes());
    format.extend([1, 0, 8, 0]);
    let samples: Vec<_> = (0..800).map(|i| if i % 20 < 10 { 112 } else { 144 }).collect();
    riff_container(b"RIFF", b"WAVE", [riff_chunk(b"fmt ", &format), riff_chunk(b"data", &samples)])
}

fn video() -> Vec<u8> {
    // AVI 包含两帧 2×2 的 24 位 RGB，行宽按 4 字节对齐。
    let words = |values: &[u32]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let main = words(&[500_000, 32, 0, 0, 2, 0, 1, 16, 2, 2, 0, 0, 0, 0]);
    let stream = words(&[
        u32::from_le_bytes(*b"vids"), u32::from_le_bytes(*b"DIB "), 0, 0, 0, 1, 2, 0, 2, 16, u32::MAX, 0, 0, 0x0002_0002,
    ]);
    let pixels = words(&[40, 2, 2, 0x0018_0001, 0, 16, 0, 0, 0, 0]);
    let stream_list = riff_container(b"LIST", b"strl", [riff_chunk(b"strh", &stream), riff_chunk(b"strf", &pixels)]);
    let headers = riff_container(b"LIST", b"hdrl", [riff_chunk(b"avih", &main), stream_list]);
    let movies = riff_container(b"LIST", b"movi", [riff_chunk(b"00db", &[80; 16]), riff_chunk(b"00db", &[160; 16])]);
    riff_container(b"RIFF", b"AVI ", [headers, movies])
}
