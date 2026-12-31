//! 宿主独立核对场景内源 GLB 的保存与新进程实际实例。

use super::{BuildControl, digest, read_author_screenshot, reopen_tree};
use serde_json::{Value, json};
use std::{fs, path::Path};

/// 为场景建模验收生成共享边的双材质节点，覆盖跨图元的选区和保存交接。
pub(super) fn with_two_primitives(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use std::borrow::Cow;

    let mut glb = bevy::gltf::gltf::Glb::from_slice(bytes).map_err(|error| error.to_string())?;
    let mut document: Value = serde_json::from_slice(&glb.json).map_err(|error| error.to_string())?;
    let binary = glb.bin.as_mut().ok_or("多图元夹具缺少 BIN")?.to_mut();
    let offset = binary.len().next_multiple_of(4);
    binary.resize(offset, 0);
    for value in [2.0_f32, -1.0, 0.0, 6.0, -1.0, 0.0, 6.0, 3.0, 0.0, 2.0, 3.0, 0.0] {
        binary.extend_from_slice(&value.to_le_bytes());
    }
    document["buffers"][0]["byteLength"] = json!(binary.len());
    let views = document["bufferViews"].as_array_mut().ok_or("多图元夹具缺少缓冲视图")?;
    let view = views.len();
    views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":48,"target":34962}));
    let accessors = document["accessors"].as_array_mut().ok_or("多图元夹具缺少访问器")?;
    let accessor = accessors.len();
    accessors.push(json!({"bufferView":view,"componentType":5126,"count":4,"type":"VEC3",
        "min":[2.0,-1.0,0.0],"max":[6.0,3.0,0.0]}));
    let materials = document["materials"].as_array_mut().ok_or("多图元夹具缺少材质")?;
    let mut material = materials.first().cloned().ok_or("多图元夹具缺少原材质")?;
    material["name"] = json!("MultiPrimitiveSecondMaterial");
    material["pbrMetallicRoughness"]["baseColorFactor"] = json!([0.2, 0.6, 1.0, 1.0]);
    let material_index = materials.len();
    materials.push(material);
    let primitives = document["meshes"][0]["primitives"].as_array_mut().ok_or("多图元夹具缺少网格")?;
    let mut second = primitives.first().cloned().ok_or("多图元夹具缺少原图元")?;
    second["attributes"]["POSITION"] = json!(accessor);
    second["material"] = json!(material_index);
    primitives.push(second);
    glb.json = Cow::Owned(serde_json::to_vec(&document).map_err(|error| error.to_string())?);
    glb.to_vec().map_err(|error| error.to_string())
}

fn read_blender(output: &Path, name: &str) -> Result<Value, String> {
    serde_json::from_slice(&fs::read(output.join(name)).map_err(|error| format!("{name}：{error}"))?)
        .map_err(|error| format!("{name}：{error}"))
}

fn verify_blender_log(output: &Path, phase: &str, saves: usize) -> Result<(), String> {
    let log = fs::read_to_string(output.join(format!("{phase}.log"))).map_err(|error| error.to_string())?;
    if log.matches("[Bevy GLB 自动导出] 已更新").count() != saves || !log.contains("[Feathrise 建模] 已打开：") {
        return Err(format!("{phase} 缺少真实 Blender 导入或出件日志"));
    }
    Ok(())
}

/// 草稿交接与独立摆放沿用同一套 Blender 两次保存回执，并独立比对编辑器实际采用的版本。
pub(super) fn verify_blender_saves(
    output: &Path, source_hash: &str, preview: &Value, export: &Value,
) -> Result<(Value, Vec<Value>), String> {
    let saved = read_blender(output, "blender-save.imported.json")?;
    let first = read_blender(output, "blender-save.exported.json")?;
    let last = read_blender(output, "blender-save.finished.json")?;
    if saved["source_sha256"] != source_hash || saved["pid"].as_u64().is_none() || !saved["session"].is_string()
        || saved["receipt"] != json!(["0", "ready"]) || first["receipt"] != json!(["1", "ready"])
        || last["receipt"] != json!(["2", "ready"]) || first["positions"] == saved["positions"]
        || last["positions"] == first["positions"] || first["glb_sha256"] == last["glb_sha256"]
    {
        return Err(format!("Blender 导入来源或连续两次保存不符：{saved}，{first}，{last}"));
    }
    for (receipt, adopted) in [(&first, preview), (&last, export)] {
        if receipt["pid"] != saved["pid"] || receipt["session"] != saved["session"]
            || receipt["glb_sha256"] != adopted["glb_sha256"] || receipt["positions"] != adopted["positions"]
        {
            return Err(format!("Blender 出件与编辑器采用的会话或几何不符：{receipt}，{adopted}"));
        }
    }
    verify_blender_log(output, "blender-save", 3)?;
    let shots = ["blender-save-import.png", "blender-save-export.png"].into_iter()
        .map(|name| read_author_screenshot(&output.join(name))).collect::<Result<Vec<_>, _>>()?;
    Ok((saved, shots))
}

pub(super) fn verify_blender_handoff(
    root: &Path, work: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>,
    observed: &Value, original: &[u8], project_name: &str,
) -> Result<(), String> {
    use feathrise_scene_content::{authoring_io::safe_content_path, read_scene_placements};

    let assets = root.join("assets");
    let output = work.join("editor-1");
    let author = &observed["author_save"];
    let proof = &author["scene_tree"]["startup"]["blender_handoff"];
    let discarded = read_blender(&output, "blender-discard.finished.json")?;
    let before = digest(original);
    let source = fs::read(assets.join("scene/probe.glb")).map_err(|error| error.to_string())?;
    let peer = fs::read(assets.join("scene/blender-peer.glb")).map_err(|error| error.to_string())?;
    let after = digest(&source);
    let export = &proof["export"];
    let (saved, save_shots) = verify_blender_saves(&output, &after, &proof["preview"], export)?;
    if proof["editor_pid"].as_u64().is_none()
        || !proof["window_title"].as_str().is_some_and(|title| title.contains(project_name))
        || proof["cancel"]["disk_sha256"] != before || proof["cancel"]["draft_sha256"] == before
        || proof["discard"] != discarded || discarded["source_sha256"] != before
        || before == after || peer != original || discarded["session"] == saved["session"]
        || discarded["positions"] == saved["positions"] || discarded["receipt"] != saved["receipt"]
        || proof["locked_placement"] != "scene-tree-group-0" || proof["unlocked_placement"] != proof["locked_placement"]
        || proof["editable_peer"] != "scene-tree-blender-peer"
        || author["original_save_sequence"].as_u64().and_then(|value| value.checked_add(1))
            != author["successful_save_sequence"].as_u64()
    {
        return Err(format!("Blender 交接缺少互相独立的窗口、保存和导出凭据：{proof}"));
    }
    let relative = export["asset_path"].as_str().ok_or("Blender 更新缺少已采用的模型路径")?;
    let model = fs::read(safe_content_path(&assets, relative)?).map_err(|error| error.to_string())?;
    let scene_path = super::fixture::SAMPLE_SCENE_GLB;
    let scene = fs::read(assets.join(scene_path)).map_err(|error| error.to_string())?;
    let placements = read_scene_placements(&scene, scene_path)?;
    if export["glb_sha256"] != digest(&model)
        || !placements.placements.iter().any(|record| record.id == "sample-model" && record.asset_path == relative)
        || !placements.placements.iter().any(|record| record.id == "scene-tree-group-0" && record.asset_path == "scene/probe.glb")
    {
        return Err("磁盘主场景没有保留采用的 Blender 版本及未替换的同源摆放".into());
    }
    verify_blender_log(&output, "blender-discard", 1)?;
    let mut screenshots = ["blender-handoff-dialog.png", "blender-handoff-source-locked.png", "blender-discard-import.png"]
        .into_iter().map(|name| read_author_screenshot(&output.join(name))).collect::<Result<Vec<_>, _>>()?;
    screenshots.extend(save_shots);
    steps.push(json!({"stage":"scene_source_glb_blender_handoff","passed":true,"report":observed,
        "source_sha256":after,"screenshots":screenshots}));

    let output = work.join("editor-2");
    let reopened = reopen_tree(root, target, &output, control, Some("mesh-blender"))?;
    let node = &reopened["current_author_document"]["reopened_source_node"];
    if reopened["author_save_requested"] != false || node["asset_path"] != relative
        || node["positions"] != export["rendered_positions"] || node["source_positions"] != proof["saved_source_positions"]
        || fs::read(assets.join("scene/probe.glb")).map_err(|error| error.to_string())? != source
    {
        return Err(format!("新窗口重开时没有采用同一 Blender 模型及保留来源：{node}"));
    }
    let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
    steps.push(json!({"stage":"reopen_blender_handoff_saved_scene","passed":true,"report":reopened,"screenshot":screenshot}));
    Ok(())
}

/// 另一个进程回读场景的完整摆放，避免把重复取样或同路径的直接图元算成百件实例。
fn verify_stress(root: &Path, relative: &str, stress: &Value) -> Result<(), String> {
    let count = super::STRESS_INSTANCES;
    let scene = super::fixture::SAMPLE_SCENE_GLB;
    let bytes = fs::read(root.join("assets").join(scene)).map_err(|error| error.to_string())?;
    let placements = feathrise_scene_content::read_scene_placements(&bytes, scene)?;
    let ids: std::collections::HashSet<_> = placements.placements.iter()
        .filter(|record| record.asset_path == relative && record.asset_target.is_scene0() && !record.editor.hidden)
        .map(|record| record.id.as_str()).collect();
    if ids.len() != count || !ids.contains("sample-model")
        || !(0..count - 1).all(|index| ids.contains(format!("scene-tree-group-{index}").as_str()))
    {
        return Err("百件场景夹具的同源摆放身份不完整".into());
    }
    let ms = |key: &str| stress[key].as_f64().unwrap_or(-1.0);
    if stress["instances"] != count || stress["edit_frames"].as_u64().unwrap_or(0) == 0
        || ms("edit_ms") <= 0.0 || ms("p50_ms") <= 0.0 || ms("p95_ms") < ms("p50_ms")
        || ms("max_ms") < ms("p95_ms") || stress["settle_frames"].as_u64().is_none() || ms("settle_ms") < 0.0
    {
        return Err(format!("百件场景缺少有效的编辑帧时或同源刷新记录：{stress}"));
    }
    Ok(())
}

fn reload_verified(reload: &Value, mode: &str, instances: usize) -> bool {
    if reload["instance_nodes_replaced"] != true || reload["draft_and_history_preserved"] != true
        || reload["source_untouched"] != true { return false; }
    if mode == "1" { return reload["changed_frames"] == 0; }
    let (Some(frames), Some(changed), Some(behind)) = (reload["frames"].as_u64(),
        reload["changed_frames"].as_u64(), reload["instance_frames_behind"].as_u64()) else { return false; };
    mode == "recover" && reload["recovered_instances"] == instances && frames > 0 && changed <= frames
        && (changed..=changed.saturating_mul(instances as u64)).contains(&behind)
}

pub(super) fn verify(
    root: &Path,
    work: &Path,
    target: &Path,
    control: &BuildControl,
    steps: &mut Vec<Value>,
    observed: &Value,
    original: &[u8],
    mode: &str,
) -> Result<(), String> {
    let main = mode == "main-mesh";
    let relative = if main { super::fixture::SAMPLE_SCENE_GLB } else { "scene/probe.glb" };
    let stress = super::scene_mesh_stress(mode);
    let expected_instances = if stress { super::STRESS_INSTANCES } else if main { 1 } else { 3 };
    let proof = &observed["author_save"];
    let mesh = &proof["scene_tree"]["startup"]["native_mesh"];
    let before: Vec<[f32; 3]> =
        serde_json::from_value(mesh["before"].clone()).map_err(|error| error.to_string())?;
    let after: Vec<[f32; 3]> =
        serde_json::from_value(mesh["after"].clone()).map_err(|error| error.to_string())?;
    if mesh["path"] != relative
        || before == after
        || after.is_empty()
        || mesh["selection_counts"] != json!([1, 1, 1])
        || mesh["cancel_restored"] != true
        || mesh["undo_redo_restored"] != true
        || mesh["exit_preserved"] != true
        || mesh["exit_undo_redo_restored"] != true
        || mesh["instance_switch_preserved"] != true
        || mesh["instance_sync_in_edit"] != true
        || mesh["reentry_preserved"] != true
        || mesh["source_untouched_before_save"] != true
        || mesh["rendered_instances"] != expected_instances
        || proof["original_save_sequence"]
            .as_u64()
            .and_then(|sequence| sequence.checked_add(1))
            != proof["successful_save_sequence"].as_u64()
    {
        return Err(format!(
            "场景源 GLB 的点边面、实时画面或历史证据不完整：{mesh}"
        ));
    }
    if stress { verify_stress(root, relative, &mesh["stress"])?; }
    let requested = std::env::var(super::SCENE_MESH_RELOAD_VALIDATION).ok();
    if let Some(reload_mode) = super::scene_mesh_reload_mode(mode, requested.as_deref()) {
        let reload = &mesh["source_reload"];
        if !reload_verified(reload, reload_mode, expected_instances) {
            return Err(format!("同源实例热重载未通过 {reload_mode} 验收：{reload}"));
        }
        let screenshot = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-reload.png"))?;
        steps.push(json!({"stage":"scene_source_glb_hot_reload","passed":true,"mode":reload_mode,
            "screenshot":screenshot,"proof":reload}));
    }

    // 逐种复核真实选区对应的源顶点和连续历史，不能仅凭模式切换或整件移动判通过。
    let kinds: &[&str] = if mode == "mesh" { &["vertex", "vertex", "edge", "face"] }
        else { &["vertex", "edge", "face"] };
    let operations = mesh["operations"].as_array().filter(|items| items.len() == kinds.len())
        .ok_or("场景源 GLB 缺少点、边、面的独立操作回执")?;
    let mut previous = before.clone();
    for (index, (operation, &kind)) in operations.iter().zip(kinds).enumerate() {
        let stage_before: Vec<[f32; 3]> = serde_json::from_value(operation["before"].clone())
            .map_err(|error| error.to_string())?;
        let stage_after: Vec<[f32; 3]> = serde_json::from_value(operation["after"].clone())
            .map_err(|error| error.to_string())?;
        let expected: Vec<usize> = serde_json::from_value(operation["affected_source_vertices"].clone())
            .map_err(|error| error.to_string())?;
        let changed: Vec<_> = stage_before.iter().zip(&stage_after).enumerate()
            .filter_map(|(index, (old, new))| (old != new).then_some(index)).collect();
        let verified = if mode == "mesh" && index == 0 {
            operation["mouse_release"] == true && operation["element"] != operations[1]["element"]
        } else {
            operation["undo_restored"] == true && operation["redo_restored"] == true
                && (mode != "mesh" || index != 1 || operation["release_during_recheck"] == true)
        };
        if operation["kind"] != kind || operation["element"].as_u64().is_none() || !verified
            || stage_before != previous || stage_after.len() != stage_before.len()
            || expected.is_empty() || expected.len() >= stage_before.len() || changed != expected
        {
            return Err(format!("场景源 GLB 的 {kind} 局部编辑或历史证据不完整：{operation}"));
        }
        previous = stage_after;
    }
    if previous != after { return Err("最终保存候选不匹配点、边、面的连续编辑结果".into()); }
    if mode == "mesh" && std::env::var_os("FEATHRISE_SCENE_MESH_SOURCE").is_none() {
        let touched = |operation: &Value| -> Vec<usize> {
            operation["affected_source_vertices"].as_array().into_iter().flatten()
                .filter_map(|value| value.as_u64().and_then(|index| usize::try_from(index).ok())).collect()
        };
        if !touched(&operations[0]).iter().all(|index| (4..8).contains(index))
            || !operations[1..].iter().flat_map(touched).any(|index| index < 4)
        { return Err("双图元夹具没有分别编辑两个材质图元".into()); }
    }

    // 由父进程独立读取真正写入的标准 GLB，并核对未编辑的原生属性。
    let path = root.join("assets").join(relative);
    let saved = fs::read(&path).map_err(|error| error.to_string())?;
    verify_geometry(original, &saved, &before, &after, mode, proof["new_placement_id"].as_str())?;
    let elements = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-elements.png"))?;
    let drag = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-drag.png"))?;
    let exit = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-exit.png"))?;
    steps.push(json!({"stage":"scene_source_glb_mesh_saved","passed":true,
        "source_before_sha256":digest(original),"source_after_sha256":digest(&saved),
        "elements":elements,"drag":drag,"exit":exit,"proof":mesh}));

    let reopened = reopen_tree(root, target, &work.join("editor-2"), control, Some(mode))?;
    let document = &reopened["current_author_document"];
    let restored = &document["reopened_source_node"];
    if reopened["author_save_requested"] != false
        || document["scene_id"] != "M1-SAMPLE"
        || restored["path"] != relative
        || restored["positions"] != json!(after)
        || restored["rendered_instances"] != expected_instances
        || fs::read(path).map_err(|error| error.to_string())? != saved
    {
        return Err(format!(
            "独立窗口未显示保存后的所有同源场景实例：{restored}"
        ));
    }
    let screenshot = read_author_screenshot(&work.join("editor-2/native-editor.png"))?;
    steps.push(
        json!({"stage":"scene_source_glb_mesh_reopened","passed":true,
        "screenshot":screenshot,"rendered_instances":restored["rendered_instances"]}),
    );
    Ok(())
}

/// 重开后读取已比对过字节的 GLB。对照真实点选和画笔结果，避免只有文档草稿正确。
pub(super) fn verify_skin_tools(bytes: &[u8], painted: &Value) -> Result<(), String> {
    let gltf = bevy::gltf::gltf::Gltf::from_slice(bytes).map_err(|e| e.to_string())?;
    let node = gltf.nodes().nth(5).ok_or("缺少蒙皮对象")?;
    let mesh = node.mesh().ok_or("缺少蒙皮网格")?;
    let primitive = mesh.primitives().next().ok_or("缺少蒙皮图元")?;
    let reader = primitive.reader(|_| gltf.blob.as_deref());
    let mut targets = reader.read_morph_targets();
    let offsets = targets.next().and_then(|target| target.0).ok_or("缺少形态键位移")?;
    let mut expected = [[0.0; 3]; 4];
    expected[2][0] = 0.25;
    if targets.next().is_some() || !offsets.eq(expected) || node.weights().or_else(|| mesh.weights()) != Some(&[0.0][..]) {
        return Err("保存后的形态键数量、选中顶点位移或默认权重不符".into());
    }
    let joints = reader.read_joints(0).ok_or("缺少关节索引")?.into_u16();
    let weights = reader.read_weights(0).ok_or("缺少权重")?.into_f32();
    let expected: [f32; 4] = serde_json::from_value(painted.clone()).map_err(|e| e.to_string())?;
    if joints.len() != 4 || weights.len() != 4 { return Err("蒙皮顶点数量不符".into()); }
    for ((indices, values), desired) in joints.zip(weights).zip(expected) {
        let root: f32 = indices.into_iter().zip(values).filter(|(i, _)| *i == 0).map(|(_, w)| w).sum();
        if (root - desired).abs() > 1e-5 || (values.iter().sum::<f32>() - 1.0).abs() > 1e-5 {
            return Err(format!("重开后根骨骼权重应为 {desired}，实际为 {root}，全部影响为 {values:?}"));
        }
    }
    Ok(())
}

/// 场景直接编辑与独立工作台回到场景，都以原生 GLB 和真实可见顶点交叉验证。
pub(super) fn verify_geometry(
    original: &[u8], saved: &[u8], before: &[[f32; 3]], after: &[[f32; 3]], mode: &str,
    new_placement_id: Option<&str>,
) -> Result<(), String> {
    let main = mode == "main-mesh";
    let old_json: Value = serde_json::from_slice(
        &bevy::gltf::gltf::Glb::from_slice(original).map_err(|error| error.to_string())?.json,
    ).map_err(|error| error.to_string())?;
    let new_json: Value = serde_json::from_slice(
        &bevy::gltf::gltf::Glb::from_slice(saved).map_err(|error| error.to_string())?.json,
    ).map_err(|error| error.to_string())?;
    let node_index = if main {
        if old_json["scene"] != 1 || new_json["scene"] != 1 { return Err("主场景默认索引未保留".into()); }
        old_json["nodes"].as_array().and_then(|nodes| nodes.iter().position(|node|
            node["extras"]["feathrise_id"] == "scene-tree-main-native-mesh"))
            .ok_or("主场景缺少原生网格节点")?
    } else if mode == "mesh-recipe" {
        let path = "scene/probe.glb";
        let old = feathrise_scene_content::read_scene_placements(original, path)?;
        let new = feathrise_scene_content::read_scene_placements(saved, path)?;
        if old.placements.len() != 1 || new.placements.len() != 1
            || !old.placements[0].asset_target.is_builtin_mesh() || new.placements[0].asset_target.is_builtin_mesh()
            || new.placements[0].id != old.placements[0].id
            || new_json["nodes"][1]["extras"].get("feathrise_builtin").is_some()
            || new_json["nodes"][1]["extras"].get("feathrise_builtin_mesh").is_some() {
            return Err("引用 GLB 转换后创建参数或对象身份不符".into());
        }
        1
    } else if mode == "skinned-glb" { 5 } else { 0 };
    if main {
        let witness = old_json["nodes"].as_array().and_then(|nodes| nodes.iter().position(|node|
            node["extras"]["feathrise_id"] == "scene-tree-main-mesh-witness"))
            .ok_or("主场景缺少共享网格见证对象")?;
        if old_json["nodes"][node_index]["mesh"] != old_json["nodes"][witness]["mesh"]
            || old_json["nodes"][witness] != new_json["nodes"][witness]
            || new_json["nodes"][node_index]["mesh"] == old_json["nodes"][node_index]["mesh"]
        { return Err("主场景写时复制没有保留未编辑的共享网格对象".into()); }
    }
    let old = bevy::gltf::gltf::Gltf::from_slice(original).map_err(|error| error.to_string())?;
    let new = bevy::gltf::gltf::Gltf::from_slice(saved).map_err(|error| error.to_string())?;
    let (old_bin, new_bin) = (
        old.blob.as_deref().ok_or("夹具缺少原 BIN")?,
        new.blob.as_deref().ok_or("保存的 GLB 缺少 BIN")?,
    );
    let old_node = old.nodes().nth(node_index).ok_or("夹具缺少源网格节点")?;
    let new_node = new.nodes().nth(node_index).ok_or("保存后缺少源网格节点")?;
    let old_primitives: Vec<_> = old_node.mesh().ok_or("夹具缺少源网格")?.primitives().collect();
    let new_primitives: Vec<_> = new_node.mesh().ok_or("保存后缺少源网格")?.primitives().collect();
    let count = if mode == "mesh" && std::env::var_os("FEATHRISE_SCENE_MESH_SOURCE").is_some() {
        old_primitives.len()
    } else if matches!(mode, "mesh" | "glb-roundtrip") { 2 } else { 1 };
    if old_primitives.len() != count || new_primitives.len() != count
        || (count == 2 && old_primitives[0].material().index() == old_primitives[1].material().index())
    { return Err("场景建模图元数量或多材质夹具不符".into()); }
    let mut old_positions = Vec::new();
    let mut new_positions = Vec::new();
    for (old_primitive, new_primitive) in old_primitives.iter().zip(&new_primitives) {
        let old_reader = old_primitive.reader(|_| Some(old_bin));
        let new_reader = new_primitive.reader(|_| Some(new_bin));
        old_positions.extend(old_reader.read_positions().ok_or("夹具缺少 POSITION")?);
        new_positions.extend(new_reader.read_positions().ok_or("保存缺少 POSITION")?);
        // 蒙皮建模只移动顶点，必须保留原骨架、每个顶点的关节索引和权重。
        if mode == "skinned-glb" && (old_node.skin().zip(new_node.skin())
            .is_none_or(|(a, b)| a.index() != b.index() || b.joints().len() != 5)
            || old_reader.read_joints(0).zip(new_reader.read_joints(0)).is_none_or(|(a, b)| !a.into_u16().eq(b.into_u16()))
            || old_reader.read_weights(0).zip(new_reader.read_weights(0)).is_none_or(|(a, b)| !a.into_f32().eq(b.into_f32())))
        { return Err("场景建模改变了网格的蒙皮绑定、关节或权重".into()); }
        if old_primitive.material().index() != new_primitive.material().index()
            || old_reader.read_normals().map(|items| items.collect::<Vec<_>>())
                != new_reader.read_normals().map(|items| items.collect::<Vec<_>>())
            || old_reader.read_tangents().map(|items| items.collect::<Vec<_>>())
                != new_reader.read_tangents().map(|items| items.collect::<Vec<_>>())
            || old_reader.read_tex_coords(0).map(|items| items.into_f32().collect::<Vec<_>>())
                != new_reader.read_tex_coords(0).map(|items| items.into_f32().collect::<Vec<_>>())
        { return Err("场景建模没有保留每个图元的材质、法线或纹理坐标".into()); }
    }
    // 主场景验收先通过原工具新建立方体，只有它的节点和材质可随场景一并追加。
    let same_materials = if main {
        let id = new_placement_id.ok_or("主场景保存回执缺少新增立方体 ID")?;
        let node = &new_json["nodes"][old.nodes().len()];
        let materials = old_json["materials"].as_array().ok_or("主场景夹具缺少材质")?;
        if node["extras"]["feathrise_id"] != id
            || new.nodes().nth(old.nodes().len()).and_then(|n| n.mesh())
                .and_then(|mesh| mesh.primitives().next()).and_then(|p| p.material().index()) != Some(materials.len())
        { return Err("主场景追加节点或材质与本次新建立方体不符".into()); }
        new_json["materials"].as_array().is_some_and(|saved|
            saved.len() == materials.len() + 1 && saved.starts_with(materials))
    } else { old_json["materials"] == new_json["materials"] };
    // 编辑几何允许写时复制网格，原节点的父子关系和局部变换必须保留，包括夹具的坐标父节点。
    let same_hierarchy = old.nodes().len() + usize::from(main) == new.nodes().len()
        && old.nodes().zip(new.nodes()).all(|(a, b)| {
            a.transform().matrix() == b.transform().matrix()
                && a.children().map(|child| child.index()).eq(b.children().map(|child| child.index()))
        });
    if old_positions != before
        || new_positions != after
        || !new_bin.starts_with(old_bin)
        || !same_hierarchy
        || !same_materials
        || old_json["skins"] != new_json["skins"]
        || old_json["animations"] != new_json["animations"]
        || old_json["images"] != new_json["images"]
        || (main && new_json["nodes"][node_index]["extras"]["feathrise_id"] != "scene-tree-main-native-mesh")
    {
        return Err("场景建模保存没有保留原节点、材质、属性、图片、骨架或动画".into());
    }
    Ok(())
}

/// 从已冻结的本轮 GLB 读取目标规模，不把顶点或索引数当成产品限制。
pub(super) fn dense_metrics(bytes: &[u8]) -> Result<(usize, usize), String> {
    use bevy::gltf::gltf::{Semantic, mesh::Mode};
    let gltf = bevy::gltf::gltf::Gltf::from_slice(bytes).map_err(|error| error.to_string())?;
    let mesh = gltf.nodes().next().and_then(|node| node.mesh()).ok_or("大网格缺少节点 0 的网格")?;
    let mut primitives = mesh.primitives();
    let primitive = primitives.next().ok_or("大网格节点缺少图元")?;
    if primitives.next().is_some() || primitive.mode() != Mode::Triangles {
        return Err("大网格验收目标需要单个带索引的三角图元".into());
    }
    let vertices = primitive.get(&Semantic::Positions).ok_or("大网格缺少 POSITION")?.count();
    let indices = primitive.indices().ok_or("大网格缺少真实索引")?.count();
    if vertices == 0 || indices == 0 { return Err("大网格顶点或索引为空".into()); }
    Ok((vertices, indices))
}

/// 未编辑节点引用的访问器和视图仍须指向原始字节；稀疏覆盖也属于同一份几何。
fn verify_dense_accessor(old: &Value, new: &Value, reference: &Value) -> Result<(), String> {
    let index = reference.as_u64().and_then(|index| usize::try_from(index).ok())
        .ok_or("未编辑图元的访问器索引无效")?;
    let accessor = old["accessors"].get(index).ok_or("未编辑图元缺少原访问器")?;
    if new["accessors"].get(index) != Some(accessor) {
        return Err("大网格保存改变了其他节点使用的访问器".into());
    }
    for reference in [accessor.get("bufferView"), accessor.pointer("/sparse/indices/bufferView"),
        accessor.pointer("/sparse/values/bufferView")].into_iter().flatten() {
        let view = reference.as_u64().and_then(|index| usize::try_from(index).ok())
            .ok_or("未编辑图元的缓冲视图索引无效")?;
        let original = old["bufferViews"].get(view).ok_or("未编辑图元缺少原缓冲视图")?;
        if new["bufferViews"].get(view) != Some(original) {
            return Err("大网格保存改变了其他节点使用的缓冲视图".into());
        }
    }
    Ok(())
}

/// 窗口内观察真实可见图元的常数个取样；完整文件对照在父进程独立执行。
pub(super) fn verify_dense(root: &Path, work: &Path, target: &Path, control: &BuildControl,
    steps: &mut Vec<Value>, observed: &Value, original: &[u8]) -> Result<(), String> {
    let proof = &observed["author_save"];
    let mesh = &proof["scene_tree"]["startup"]["native_mesh"];
    let dense = &mesh["dense"];
    let (vertices, indices) = dense_metrics(original)?;
    if mesh["path"] != "scene/probe.glb" || mesh["selection_counts"] != json!([1, 1, 1])
        || mesh["cancel_restored"] != true || mesh["undo_redo_restored"] != true
        || mesh["exit_preserved"] != true || mesh["exit_undo_redo_restored"] != true
        || mesh["instance_switch_preserved"] != true || mesh["instance_sync_in_edit"] != true
        || mesh["reentry_preserved"] != true || mesh["source_untouched_before_save"] != true
        || mesh["rendered_instances"] != 3 || dense["vertices"] != vertices
        || proof["original_save_sequence"].as_u64().and_then(|value| value.checked_add(1))
            != proof["successful_save_sequence"].as_u64() {
        return Err(format!("大网格的真实选择、画面或历史回执不完整：{mesh}"));
    }
    let operations = mesh["operations"].as_array().filter(|items| items.len() == 3)
        .ok_or("大网格缺少点、边、面的完整源对照")?;
    let mut expected_hash = digest(original);
    for (operation, kind) in operations.iter().zip(["vertex", "edge", "face"]) {
        let changed = operation["changed"].as_u64().ok_or("大网格缺少实际变化数量")?;
        if operation["kind"] != kind || operation["element"].as_u64().is_none()
            || operation["vertices"] != vertices || changed == 0 || changed >= vertices as u64
            || operation["affected_count"] != changed || operation["before_sha256"] != expected_hash
            || operation["undo_restored"] != true || operation["redo_restored"] != true
            || (kind != "face" && operation["outside_overlay_sample"] != true) {
            return Err(format!("大网格 {kind} 操作未通过完整源对照：{operation}"));
        }
        expected_hash = operation["after_sha256"].as_str().ok_or("大网格缺少结果摘要")?.to_owned();
    }
    let timings = dense["input_frames"].as_array().ok_or("大网格缺少实际输入帧时")?;
    for kind in ["vertex", "edge", "face"] {
        for input in ["pick", "move_key", "drag"] {
            let label = format!("{kind}_{input}");
            if !timings.iter().any(|item| item["input"] == label && item["milliseconds"].as_f64()
                .is_some_and(|value| value.is_finite() && value > 0.0)) {
                return Err(format!("大网格缺少真实输入帧时：{label}"));
            }
        }
    }
    let saved_path = root.join("assets/scene/probe.glb");
    let saved = fs::read(&saved_path).map_err(|error| error.to_string())?;
    if digest(&saved) != expected_hash { return Err("落盘 GLB 与最后确认的完整草稿不同".into()); }
    let old = bevy::gltf::gltf::Gltf::from_slice(original).map_err(|error| error.to_string())?;
    let new = bevy::gltf::gltf::Gltf::from_slice(&saved).map_err(|error| error.to_string())?;
    let (old_bin, new_bin) = (old.blob.as_deref().ok_or("原始大网格缺少 BIN")?,
        new.blob.as_deref().ok_or("保存的大网格缺少 BIN")?);
    let old_glb = bevy::gltf::gltf::Glb::from_slice(original).map_err(|error| error.to_string())?;
    let new_glb = bevy::gltf::gltf::Glb::from_slice(&saved).map_err(|error| error.to_string())?;
    let old_json: Value = serde_json::from_slice(&old_glb.json).map_err(|error| error.to_string())?;
    let new_json: Value = serde_json::from_slice(&new_glb.json).map_err(|error| error.to_string())?;
    let old_node = old.nodes().next().ok_or("原始大网格缺少节点")?;
    let new_node = new.nodes().next().ok_or("保存的大网格缺少节点")?;
    let old_primitive = old_node.mesh().and_then(|mesh| mesh.primitives().next()).ok_or("原始大网格缺少图元")?;
    let new_primitive = new_node.mesh().and_then(|mesh| mesh.primitives().next()).ok_or("保存的大网格缺少图元")?;
    let old_reader = old_primitive.reader(|_| Some(old_bin));
    let new_reader = new_primitive.reader(|_| Some(new_bin));
    let same_indices = match (old_reader.read_indices(), new_reader.read_indices()) {
        (Some(a), Some(b)) => a.into_u32().eq(b.into_u32()), _ => false,
    };
    let same_normals = match (old_reader.read_normals(), new_reader.read_normals()) {
        (Some(a), Some(b)) => a.eq(b), (None, None) => true, _ => false,
    };
    if dense_metrics(&saved)? != (vertices, indices) || !same_indices || !same_normals
        || !new_bin.starts_with(old_bin) || old_node.transform().matrix() != new_node.transform().matrix()
        || old_primitive.material().index() != new_primitive.material().index()
        || old_json["materials"] != new_json["materials"]
        || old_json["skins"] != new_json["skins"] || old_json["animations"] != new_json["animations"]
        || old_json["images"] != new_json["images"] {
        return Err("大网格保存改变了索引、法线、原二进制或节点/动画结构".into());
    }
    let old_nodes = old_json["nodes"].as_array().ok_or("原始大网格缺少节点表")?;
    let new_nodes = new_json["nodes"].as_array().ok_or("保存的大网格缺少节点表")?;
    if old_nodes.len() != new_nodes.len() { return Err("大网格保存改变了节点数量".into()); }
    for (old_node, new_node) in old_nodes.iter().zip(new_nodes).skip(1) {
        if old_node != new_node { return Err("大网格保存改变了其他节点".into()); }
        if let Some(index) = old_node["mesh"].as_u64().and_then(|index| usize::try_from(index).ok())
            && old_json["meshes"][index] != new_json["meshes"][index] {
            return Err("大网格保存改变了其他节点的网格".into());
        }
        if let Some(index) = old_node["mesh"].as_u64().and_then(|index| usize::try_from(index).ok()) {
            let primitives = old_json["meshes"][index]["primitives"].as_array()
                .ok_or("未编辑节点缺少原图元")?;
            for primitive in primitives {
                if primitive["extensions"].as_object().is_some_and(|extensions| !extensions.is_empty()) {
                    return Err("大网格验收尚未核验其他节点的图元扩展".into());
                }
                for reference in primitive["attributes"].as_object().ok_or("未编辑图元缺少属性")?.values() {
                    verify_dense_accessor(&old_json, &new_json, reference)?;
                }
                if let Some(reference) = primitive.get("indices") {
                    verify_dense_accessor(&old_json, &new_json, reference)?;
                }
                if let Some(targets) = primitive.get("targets").and_then(Value::as_array) {
                    for target in targets {
                        for reference in target.as_object().ok_or("未编辑图元的形态目标无效")?.values() {
                            verify_dense_accessor(&old_json, &new_json, reference)?;
                        }
                    }
                }
            }
        }
    }
    let source = std::path::PathBuf::from(std::env::var_os(super::SCENE_MESH_DENSE_SOURCE)
        .ok_or("大网格验收缺少原始来源路径")?);
    let provenance: Value = serde_json::from_slice(&fs::read(root.join(".native-fixture-provenance.json"))
        .map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    let copied = provenance["copied_files"].as_array().and_then(|items| items.iter().find(|item|
        item["destination"] == "scene/probe.glb" && item["embedded"] == false))
        .ok_or("大网格缺少自有夹具的来源记录")?;
    let canonical = source.canonicalize().map_err(|error| error.to_string())?;
    if copied["source"] != canonical.to_string_lossy().as_ref() || copied["sha256"] != digest(original)
        || fs::read(&source).map_err(|error| error.to_string())?.as_slice() != original {
        return Err("大网格验收期间原始用户文件发生变化".into());
    }
    let samples: Vec<usize> = serde_json::from_value(dense["sample_affected"].clone()).map_err(|error| error.to_string())?;
    if samples.len() != 3 || samples.iter().any(|&index| index >= vertices) {
        return Err("大网格重开采样身份不完整".into());
    }
    let elements = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-elements.png"))?;
    let drag = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-drag.png"))?;
    let exit = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-exit.png"))?;
    steps.push(json!({"stage":"dense_scene_mesh_saved","passed":true,"source_sha256":digest(original),
        "saved_sha256":expected_hash,"vertices":vertices,"indices":indices,"input_frames":timings,
        "elements":elements,"drag":drag,"exit":exit,"operations":operations}));
    let reopened = super::reopen_dense_tree(root, target, &work.join("editor-2"), control, &samples)?;
    let document = &reopened["current_author_document"];
    let restored = &document["reopened_source_node"];
    if reopened["author_save_requested"] != false || document["scene_id"] != "M1-SAMPLE"
        || restored["path"] != "scene/probe.glb" || restored["positions"] != mesh["after"]
        || restored["rendered_instances"] != 3 || fs::read(saved_path).map_err(|error| error.to_string())? != saved
        || source.canonicalize().ok().as_ref() != Some(&canonical)
        || fs::read(&source).map_err(|error| error.to_string())?.as_slice() != original {
        return Err(format!("独立窗口未重新显示保存的大网格：{restored}"));
    }
    let screenshot = read_author_screenshot(&work.join("editor-2/native-editor.png"))?;
    steps.push(json!({"stage":"dense_scene_mesh_reopened","passed":true,"screenshot":screenshot}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_recovery_allows_lag_only_if_all_instances_recover_the_unchanged_draft() {
        let mut reload = json!({"instance_nodes_replaced":true, "draft_and_history_preserved":true,
            "source_untouched":true, "frames":22, "changed_frames":20, "instance_frames_behind":39,
            "recovered_instances":3});
        assert!(reload_verified(&reload, "recover", 3));
        assert!(!reload_verified(&reload, "1", 3));
        assert!(!reload_verified(&reload, "recover", 100));
        reload["instance_frames_behind"] = json!(61);
        assert!(!reload_verified(&reload, "recover", 3));
        reload["changed_frames"] = json!(0);
        reload["instance_frames_behind"] = json!(0);
        assert!(reload_verified(&reload, "1", 3));
        reload["draft_and_history_preserved"] = json!(false);
        assert!(!reload_verified(&reload, "recover", 3));
    }

    #[test]
    fn dense_metrics_read_the_source_vertex_and_index_accessors() {
        let bytes = super::super::fixture::scene_fixture("probe.glb").unwrap();
        assert_eq!(dense_metrics(bytes).unwrap(), (4, 6));
    }

    #[test]
    fn dense_unchanged_accessor_checks_sparse_views_without_rejecting_unrelated_data() {
        let old = json!({"accessors":[{"bufferView":0,"sparse":{"indices":{"bufferView":1},"values":{"bufferView":2}}}],
            "bufferViews":[{"byteOffset":0},{"byteOffset":4},{"byteOffset":8},{"byteOffset":12}]});
        let mut new = old.clone();
        new["bufferViews"][3]["byteOffset"] = json!(99);
        assert!(verify_dense_accessor(&old, &new, &json!(0)).is_ok());
        new["bufferViews"][2]["byteOffset"] = json!(100);
        assert!(verify_dense_accessor(&old, &new, &json!(0)).is_err());
        assert!(verify_dense_accessor(&old, &new, &json!(99)).is_err());
    }

    #[test]
    fn multi_material_fixture_preserves_attributes_and_shared_edge() {
        let original = super::super::fixture::scene_fixture("probe.glb").unwrap();
        let bytes = with_two_primitives(original).unwrap();
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        let binary = gltf.blob.as_deref().unwrap();
        let primitives: Vec<_> = gltf.meshes().next().unwrap().primitives().collect();
        assert_eq!(primitives.len(), 2);
        assert_ne!(primitives[0].material().index(), primitives[1].material().index());
        let first = primitives[0].reader(|_| Some(binary));
        let second = primitives[1].reader(|_| Some(binary));
        let first_positions: Vec<_> = first.read_positions().unwrap().collect();
        let second_positions: Vec<_> = second.read_positions().unwrap().collect();
        assert_eq!((first_positions[1], first_positions[2]), (second_positions[0], second_positions[3]));
        assert_eq!(first.read_indices().unwrap().into_u32().collect::<Vec<_>>(),
            second.read_indices().unwrap().into_u32().collect::<Vec<_>>());
        assert_eq!(first.read_tex_coords(0).unwrap().into_f32().collect::<Vec<_>>(),
            second.read_tex_coords(0).unwrap().into_f32().collect::<Vec<_>>());
    }
}
