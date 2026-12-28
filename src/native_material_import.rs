//! 两个真实编辑器进程使用同一份本轮独占的夹具工程。只在首进程打开前生成 GLB。

use super::*;
use bevy::gltf::gltf::{Glb, Gltf};
use std::borrow::Cow;

pub(super) const MODE: &str = "FEATHRISE_GLB_MATERIAL_IMPORT_VALIDATION";
const SOURCE: &str = "scene/材质库.glb";
const TARGET: &str = "scene/客栈.glb";

fn encode(glb: &mut Glb<'_>, doc: Value) -> Result<Vec<u8>, String> {
    glb.json = Cow::Owned(serde_json::to_vec(&doc).map_err(|e| e.to_string())?);
    glb.to_vec().map_err(|e| e.to_string())
}

fn prepare(assets: &Path, default_slots: bool) -> Result<(Vec<u8>, Vec<u8>), String> {
    fixture::write_material_slots(assets)?;
    let panels = fs::read(assets.join("scene/material-slots.glb")).map_err(|e| e.to_string())?;
    let mut glb = Glb::from_slice(&panels).map_err(|e| e.to_string())?;
    let mut doc: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
    doc["nodes"][0]["name"] = json!("客栈");
    doc["nodes"][1]["name"] = json!("分店");
    if default_slots { doc.as_object_mut().unwrap().remove("materials"); }
    let bin = glb.bin.as_mut().ok_or("双实例夹具没有二进制数据")?.to_mut();
    // 原夹具没有 UV 或法线。这里明确提供这两项，不写切线，交给真实 GLTF 加载器生成。
    for (ty, values) in [
        ("VEC2", &[0f32,0.,1.,0.,0.5,1.][..]),
        ("VEC3", &[0f32,0.,1.,0.,0.,1.,0.,0.,1.][..]),
    ] {
        let offset = bin.len();
        bin.extend(values.iter().flat_map(|x| x.to_le_bytes()));
        let views = doc["bufferViews"].as_array_mut().unwrap();
        let view = views.len();
        views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":bin.len()-offset,"target":34962}));
        doc["accessors"].as_array_mut().unwrap().push(json!({"bufferView":view,"count":3,"type":ty,"componentType":5126}));
    }
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    for primitive in doc["meshes"][0]["primitives"].as_array_mut().unwrap() {
        primitive["attributes"]["TEXCOORD_0"] = json!(4);
        primitive["attributes"]["NORMAL"] = json!(5);
        if default_slots { primitive.as_object_mut().unwrap().remove("material"); }
    }
    let inn = encode(&mut glb, doc)?;
    // 两张 1×1 RGBA PNG。第 0 张分别由颜色、金粗两张纹理采样，法线贴图重用第 0 个采样器。
    const COLOR: &[u8] = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,80,110,152,255,31,0,4,78,2,66,236,7,34,80,0,0,0,0,73,69,78,68,174,66,96,130];
    const NORMAL: &[u8] = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,104,104,248,255,31,0,6,130,2,255,179,190,81,51,0,0,0,0,73,69,78,68,174,66,96,130];
    let mut pixels = COLOR.to_vec();
    pixels.resize(pixels.len().next_multiple_of(4), 0);
    let offset = pixels.len();
    pixels.extend_from_slice(NORMAL);
    let library = json!({
        "asset":{"version":"2.0"},"buffers":[{"byteLength":pixels.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":COLOR.len()},{"buffer":0,"byteOffset":offset,"byteLength":NORMAL.len()}],
        "images":[{"bufferView":0,"mimeType":"image/png"},{"bufferView":1,"mimeType":"image/png"}],
        "samplers":[{"wrapS":10497,"wrapT":10497,"magFilter":9728,"minFilter":9728},
                    {"wrapS":33071,"wrapT":33071,"magFilter":9729,"minFilter":9729}],
        "textures":[{"source":0,"sampler":0},{"source":0,"sampler":1},{"source":1,"sampler":0}],
        "materials":[{"name":"青瓦","doubleSided":true,
            "pbrMetallicRoughness":{"baseColorFactor":[0.65,0.8,0.9,1.0],"metallicFactor":0.21,"roughnessFactor":0.73,
                "baseColorTexture":{"index":0},"metallicRoughnessTexture":{"index":1}},
            "normalTexture":{"index":2,"scale":0.8}},{"name":"未选的黄铜"}]
    });
    glb.bin = Some(Cow::Owned(pixels));
    let source = encode(&mut glb, library)?;
    fixture::write_new(&assets.join(SOURCE), &source)?;
    fixture::write_new(&assets.join(TARGET), &inn)?;
    Ok((source, inn))
}

fn parse(bytes: &[u8]) -> Result<(Value, Vec<u8>), String> {
    Gltf::from_slice(bytes).map_err(|e| format!("夹具 GLB 不符合标准：{e}"))?;
    let file = Glb::from_slice(bytes).map_err(|e| e.to_string())?;
    let json = serde_json::from_slice(&file.json).map_err(|e| e.to_string())?;
    Ok((json, file.bin.ok_or("夹具 GLB 缺少二进制块")?.into_owned()))
}

fn image<'a>(doc: &Value, bin: &'a [u8], texture: usize) -> Result<&'a [u8], String> {
    let image = &doc["images"][doc["textures"][texture]["source"].as_u64().ok_or("贴图没有图像")? as usize];
    let view = &doc["bufferViews"][image["bufferView"].as_u64().ok_or("图像未嵌入")? as usize];
    if image.get("uri").is_some() || image["mimeType"] != "image/png" || view["buffer"] != 0 {
        return Err("图像仍指向外链或 MIME 错误".into());
    }
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let count = view["byteLength"].as_u64().ok_or("图片字节数缺失")? as usize;
    bin.get(start..start.checked_add(count).ok_or("图片范围溢出")?).ok_or_else(|| "图片越界".into())
}

fn verify(source: &[u8], inn: &[u8], saved: &[u8]) -> Result<(), String> {
    let (library, pixels) = parse(source)?;
    let (old, geometry) = parse(inn)?;
    let (doc, bin) = parse(saved)?;
    let mut materials = old["materials"].as_array().cloned().unwrap_or_default();
    let mut roof = old["meshes"][0].clone();
    roof["primitives"][1]["material"] = json!(materials.len());
    materials.push(library["materials"][0].clone());
    let mut nodes = old["nodes"].clone();
    nodes[0]["mesh"] = json!(1);
    if doc["materials"] != json!(materials) || doc["nodes"] != nodes || doc["meshes"] != json!([old["meshes"][0],roof])
        || doc["scenes"] != old["scenes"] || doc["animations"] != old["animations"]
        || doc["accessors"] != old["accessors"] || !bin.starts_with(&geometry)
        || doc["textures"] != library["textures"] || doc["samplers"] != library["samplers"]
        || doc["images"].as_array().map(Vec::len) != Some(2)
        || doc["buffers"].as_array().map(Vec::len) != Some(1) || doc["buffers"][0].get("uri").is_some()
    { return Err("保存未保持目标图元隔离、原有动画几何或完整的材质依赖关系".into()); }
    for i in 0..3 {
        if image(&library, &pixels, i)? != image(&doc, &bin, i)? { return Err(format!("纹理 {i} 嵌入字节不符")); }
    }
    Ok(())
}

pub(super) fn run(work: &Path, root: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>,
    mut command: Command, mode: &str) -> Result<(), String> {
    let assets = root.join("assets");
    let output = work.join("editor-1");
    let default_slots = mode == "default";
    let (source, inn) = prepare(&assets, default_slots)?;
    command.env(MODE, mode);
    let (_, observed) = run_author_window(&command, control, root, &output)?;
    let workflow = &observed["animation_edit"];
    let first = &workflow["animation_assets"]["material_import"];
    let source_path = assets.join(SOURCE);
    let saved_path = assets.join(TARGET);
    let saved = fs::read(&saved_path).map_err(|e| e.to_string())?;
    let sha256 = digest(&saved);
    if workflow["complete"] != true || workflow["animation_assets"]["passed"] != true
        || first["history"] != json!([0,1,0,1,2,1,1]) || !first["request"].is_u64()
        || first["sha256"] != sha256 || first["images"].as_array().map(Vec::len) != Some(3)
        || fs::read(&source_path).map_err(|e| e.to_string())? != source
    { return Err(format!("来源、历史、实际贴图或保存回执错误：{first}")); }
    verify(&source, &inn, &saved)?;
    let draft = read_author_screenshot(&output.join("material-import-draft.png"))?;
    let branch = read_author_screenshot(&output.join("material-import-branch.png"))?;

    // 仅移动刚生成、已逐字节复核的来源。另一个进程没有同名文件或首进程的资源缓存。
    let detached = work.join("detached-material-source");
    fs::create_dir(&detached).map_err(|e| e.to_string())?;
    fs::rename(&source_path, detached.join("材质库.glb")).map_err(|e| e.to_string())?;
    let output = work.join("editor-reopen");
    let mut reopen = author_window_command(root, target, &output, true)?;
    reopen.env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1").env("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS", "1")
        .env(ANIMATION_EDIT_VALIDATION,"1").env(MODE, if default_slots { "reopen-default" } else { "reopen" });
    let (_, observed) = run_author_window(&reopen, control, root, &output)?;
    let workflow = &observed["animation_edit"];
    let second = &workflow["animation_assets"]["material_import"];
    if workflow["complete"] != true || workflow["animation_assets"]["passed"] != true
        || second["history"] != json!([0]) || second["images"] != first["images"]
        || source_path.try_exists().map_err(|e| e.to_string())? || fs::read(saved_path).map_err(|e| e.to_string())? != saved
    { return Err(format!("移开材质库后重开失败：{second}")); }
    let clean = read_author_screenshot(&output.join("material-import-reopen.png"))?;
    steps.push(json!({"stage":"glb_material_import","mode":mode,"sha256":sha256,"source_sha256":digest(&source),
        "window":first,"reopened":second,"screenshots":[draft,branch,clean],"passed":true}));
    Ok(())
}
