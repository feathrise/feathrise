//! 宿主独立核对场景内源 GLB 的保存与新进程实际实例。

use super::{BuildControl, digest, read_author_screenshot, reopen_tree};
use serde_json::{Value, json};
use std::{fs, path::Path};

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
    let relative = if main { super::fixture::MODEL_SURFACE_SOURCE } else { "scene/probe.glb" };
    let expected_instances = if main { 1 } else { 3 };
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

    // 逐种复核真实选区对应的源顶点和连续历史，不能仅凭模式切换或整件移动判通过。
    let operations = mesh["operations"].as_array().filter(|items| items.len() == 3)
        .ok_or("场景源 GLB 缺少点、边、面的独立操作回执")?;
    let mut previous = before.clone();
    for (operation, kind) in operations.iter().zip(["vertex", "edge", "face"]) {
        let stage_before: Vec<[f32; 3]> = serde_json::from_value(operation["before"].clone())
            .map_err(|error| error.to_string())?;
        let stage_after: Vec<[f32; 3]> = serde_json::from_value(operation["after"].clone())
            .map_err(|error| error.to_string())?;
        let expected: Vec<usize> = serde_json::from_value(operation["affected_source_vertices"].clone())
            .map_err(|error| error.to_string())?;
        let changed: Vec<_> = stage_before.iter().zip(&stage_after).enumerate()
            .filter_map(|(index, (old, new))| (old != new).then_some(index)).collect();
        if operation["kind"] != kind || operation["element"].as_u64().is_none()
            || operation["undo_restored"] != true || operation["redo_restored"] != true
            || stage_before != previous || stage_after.len() != stage_before.len()
            || expected.is_empty() || expected.len() >= stage_before.len() || changed != expected
        {
            return Err(format!("场景源 GLB 的 {kind} 局部编辑或历史证据不完整：{operation}"));
        }
        previous = stage_after;
    }
    if previous != after { return Err("最终保存候选不匹配点、边、面的连续编辑结果".into()); }

    // 由父进程独立读取真正写入的标准 GLB，并核对未编辑的原生属性。
    let path = root.join("assets").join(relative);
    let saved = fs::read(&path).map_err(|error| error.to_string())?;
    let old_json: Value = serde_json::from_slice(
        &bevy::gltf::gltf::Glb::from_slice(original).map_err(|error| error.to_string())?.json,
    ).map_err(|error| error.to_string())?;
    let new_json: Value = serde_json::from_slice(
        &bevy::gltf::gltf::Glb::from_slice(&saved).map_err(|error| error.to_string())?.json,
    ).map_err(|error| error.to_string())?;
    let node_index = if main {
        if old_json["scene"] != 1 || new_json["scene"] != 1 { return Err("主场景默认索引未保留".into()); }
        old_json["nodes"].as_array().and_then(|nodes| nodes.iter().position(|node|
            node["extras"]["feathrise_id"] == "scene-tree-main-native-mesh"))
            .ok_or("主场景缺少原生网格节点")?
    } else { 0 };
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
    let new = bevy::gltf::gltf::Gltf::from_slice(&saved).map_err(|error| error.to_string())?;
    let (old_bin, new_bin) = (
        old.blob.as_deref().ok_or("夹具缺少原 BIN")?,
        new.blob.as_deref().ok_or("保存的 GLB 缺少 BIN")?,
    );
    let old_node = old.nodes().nth(node_index).ok_or("夹具缺少源网格节点")?;
    let new_node = new.nodes().nth(node_index).ok_or("保存后缺少源网格节点")?;
    let old_primitive = old_node
        .mesh()
        .and_then(|mesh| mesh.primitives().next())
        .ok_or("夹具缺少源图元")?;
    let new_primitive = new_node
        .mesh()
        .and_then(|mesh| mesh.primitives().next())
        .ok_or("保存后缺少源图元")?;
    let old_reader = old_primitive.reader(|_| Some(old_bin));
    let new_reader = new_primitive.reader(|_| Some(new_bin));
    let old_positions: Vec<_> = old_reader
        .read_positions()
        .ok_or("夹具缺少 POSITION")?
        .collect();
    let new_positions: Vec<_> = new_reader
        .read_positions()
        .ok_or("保存缺少 POSITION")?
        .collect();
    let normals = old_reader
        .read_normals()
        .map(|items| items.collect::<Vec<_>>())
        == new_reader
            .read_normals()
            .map(|items| items.collect::<Vec<_>>());
    let tangents = old_reader
        .read_tangents()
        .map(|items| items.collect::<Vec<_>>())
        == new_reader
            .read_tangents()
            .map(|items| items.collect::<Vec<_>>());
    let uv = old_reader
        .read_tex_coords(0)
        .map(|items| items.into_f32().collect::<Vec<_>>())
        == new_reader
            .read_tex_coords(0)
            .map(|items| items.into_f32().collect::<Vec<_>>());
    if old_positions != before
        || new_positions != after
        || !new_bin.starts_with(old_bin)
        || old_node.transform().matrix() != new_node.transform().matrix()
        || old_primitive.material().index() != new_primitive.material().index()
        || !normals
        || !tangents
        || !uv
        || old_json["skins"] != new_json["skins"]
        || old_json["animations"] != new_json["animations"]
        || old_json["images"] != new_json["images"]
        || (main && new_json["nodes"][node_index]["extras"]["feathrise_id"] != "scene-tree-main-native-mesh")
    {
        return Err("场景建模保存没有保留原节点、材质、属性、图片、骨架或动画".into());
    }
    let elements = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-elements.png"))?;
    let drag = read_author_screenshot(&work.join("editor-1/scene-glb-mesh-drag.png"))?;
    steps.push(json!({"stage":"scene_source_glb_mesh_saved","passed":true,
        "source_before_sha256":digest(original),"source_after_sha256":digest(&saved),
        "elements":elements,"drag":drag,"proof":mesh}));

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
