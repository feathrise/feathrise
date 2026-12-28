//! 两个真实编辑器进程使用同一份本轮独占的夹具工程。只在首进程打开前生成 GLB。

use super::*;
use bevy::gltf::gltf::{Glb, Gltf};
use std::borrow::Cow;

pub(super) const MODE: &str = "FEATHRISE_GLB_MATERIAL_IMPORT_VALIDATION";
const SPHERE: &str = "FEATHRISE_GLB_MATERIAL_SPHERE_VALIDATION";
const SOURCE: &str = "scene/材质库.glb";
const TARGET: &str = "scene/客栈.glb";

fn encode(glb: &mut Glb<'_>, doc: Value) -> Result<Vec<u8>, String> {
    glb.json = Cow::Owned(serde_json::to_vec(&doc).map_err(|e| e.to_string())?);
    glb.to_vec().map_err(|e| e.to_string())
}

fn prepare(assets: &Path, mode: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let default_slots = mode == "default";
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
    // 两张 1×1 RGBA PNG。第 0 张分别由颜色、金粗两张纹理采样，法线贴图重用第 0 个采样器。
    const COLOR: &[u8] = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,80,110,152,255,31,0,4,78,2,66,236,7,34,80,0,0,0,0,73,69,78,68,174,66,96,130];
    const NORMAL: &[u8] = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,104,104,248,255,31,0,6,130,2,255,179,190,81,51,0,0,0,0,73,69,78,68,174,66,96,130];
    let mut pixels = COLOR.to_vec();
    pixels.resize(pixels.len().next_multiple_of(4), 0);
    let offset = pixels.len();
    pixels.extend_from_slice(NORMAL);
    let mut library = json!({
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
    if mode == "texture" {
        seed_texture_target(&mut doc, bin, &library, NORMAL);
        // 单槽来源只有纹理、图像和采样器，不能借助另一项材质打开目录。
        library.as_object_mut().unwrap().remove("materials");
    }
    let inn = encode(&mut glb, doc)?;
    glb.bin = Some(Cow::Owned(pixels));
    let source = encode(&mut glb, library)?;
    fixture::write_new(&assets.join(SOURCE), &source)?;
    fixture::write_new(&assets.join(TARGET), &inn)?;
    Ok((source, inn))
}

/// 旧漆色和来源法线故意使用相同 PNG，分别检查 sRGB、线性采样和跨文件导入后的独立编号。
fn seed_texture_target(doc: &mut Value, bin: &mut Vec<u8>, library: &Value, paint: &[u8]) {
    let offset = bin.len();
    bin.extend_from_slice(paint);
    let views = doc["bufferViews"].as_array_mut().unwrap();
    let view = views.len();
    views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":bin.len()-offset}));
    bin.resize(bin.len().next_multiple_of(4), 0);
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["images"] = json!([{"bufferView":view,"mimeType":"image/png"}]);
    doc["samplers"] = library["samplers"].clone();
    doc["textures"] = json!([library["textures"][0],library["textures"][1]]);
    for primitive in doc["meshes"][0]["primitives"].as_array_mut().unwrap() {
        primitive["attributes"]["TEXCOORD_1"] = json!(4);
    }
    doc["extensionsUsed"] = json!(["KHR_texture_transform"]);
    doc["materials"][0] = json!({
        "name":"客栈原漆","doubleSided":true,
        "pbrMetallicRoughness":{"baseColorFactor":[0.9,0.8,0.7,1.0],"metallicFactor":0.32,"roughnessFactor":0.44,
            "baseColorTexture":{"index":0,"texCoord":1,"extensions":{"KHR_texture_transform":{"offset":[0.25,0.125]}}},
            "metallicRoughnessTexture":{"index":1}},
        "occlusionTexture":{"index":1,"strength":0.57},
        // 保持非零、各通道不同，避免蓝紫自发光盖过背光面的基础色差异。
        "emissiveTexture":{"index":0},"emissiveFactor":[0.0008,0.0007,0.0006]
    });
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

fn verify(source: &[u8], inn: &[u8], saved: &[u8], texture: bool) -> Result<(), String> {
    let (library, pixels) = parse(source)?;
    let (old, geometry) = parse(inn)?;
    let (doc, bin) = parse(saved)?;
    let mut materials = old["materials"].as_array().cloned().unwrap_or_default();
    let mut roof = old["meshes"][0].clone();
    roof["primitives"][1]["material"] = json!(materials.len());
    if texture {
        // 首笔隔离共享材质并加入法线，第二笔只改该副本的基础色索引。原 UV、变换和遮蔽强度逐字段比对。
        let mut copy = materials[0].clone();
        copy["normalTexture"] = json!({"index":2});
        copy["pbrMetallicRoughness"]["baseColorTexture"]["index"] = json!(3);
        materials.push(copy);
        let samplers = &old["samplers"];
        if doc["extensionsUsed"] != old["extensionsUsed"]
            || doc["textures"] != json!([old["textures"][0],old["textures"][1],{"source":1,"sampler":2},{"source":2,"sampler":3}])
            || doc["samplers"] != json!([samplers[0],samplers[1],library["samplers"][0],library["samplers"][0]])
            || doc["images"].as_array().map(Vec::len) != Some(3) || doc["images"][0] != old["images"][0]
            || image(&doc, &bin, 0)? != image(&old, &geometry, 0)?
            || image(&doc, &bin, 2)? != image(&library, &pixels, 2)?
            || image(&doc, &bin, 3)? != image(&library, &pixels, 0)?
        { return Err("单槽替换改动了旧贴图，或没有仅带入指定的两张纹理及各自的采样器".into()); }
    } else {
        materials.push(library["materials"][0].clone());
        if doc["textures"] != library["textures"] || doc["samplers"] != library["samplers"]
            || doc["images"].as_array().map(Vec::len) != Some(2)
        { return Err("整套材质的纹理、采样器或图像数量不符".into()); }
        for i in 0..3 {
            if image(&library, &pixels, i)? != image(&doc, &bin, i)? { return Err(format!("纹理 {i} 嵌入字节不符")); }
        }
    }
    let mut nodes = old["nodes"].clone();
    nodes[0]["mesh"] = json!(1);
    if doc["materials"] != json!(materials) || doc["nodes"] != nodes || doc["meshes"] != json!([old["meshes"][0],roof])
        || doc["scenes"] != old["scenes"] || doc["animations"] != old["animations"]
        || doc["accessors"] != old["accessors"] || !bin.starts_with(&geometry)
        || doc["buffers"].as_array().map(Vec::len) != Some(1) || doc["buffers"][0].get("uri").is_some()
    { return Err("保存未保持目标图元隔离、原有动画几何或完整的材质依赖关系".into()); }
    Ok(())
}

pub(super) fn run(work: &Path, root: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>,
    mut command: Command, mode: &str) -> Result<(), String> {
    let assets = root.join("assets");
    let output = work.join("editor-1");
    let texture = mode == "texture";
    let (source, inn) = prepare(&assets, mode)?;
    let sphere = !texture && std::env::var(SPHERE).as_deref() == Ok("1");
    if sphere { command.env(SPHERE, "1"); }
    command.env(MODE, mode);
    let (_, observed) = run_author_window(&command, control, root, &output)?;
    let workflow = &observed["animation_edit"];
    let first = &workflow["animation_assets"]["material_import"];
    let source_path = assets.join(SOURCE);
    let saved_path = assets.join(TARGET);
    let saved = fs::read(&saved_path).map_err(|e| e.to_string())?;
    let sha256 = digest(&saved);
    let history = if texture { json!([0,1,0,1,2,1,2]) } else { json!([0,1,0,1,2,1,1]) };
    let slots = if texture { 5 } else { 3 };
    if workflow["complete"] != true || workflow["animation_assets"]["passed"] != true
        || first["history"] != history || !first["request"].is_u64()
        || first["sha256"] != sha256 || first["images"].as_array().map(Vec::len) != Some(slots)
        || fs::read(&source_path).map_err(|e| e.to_string())? != source
    { return Err(format!("来源、历史、实际贴图或保存回执错误：{first}")); }
    verify(&source, &inn, &saved, texture)?;
    let mut screenshots = Vec::new();
    if texture { screenshots.push(read_author_screenshot(&output.join("texture-normal-draft.png"))?); }
    screenshots.push(read_author_screenshot(&output.join("material-import-draft.png"))?);
    if !texture { screenshots.push(read_author_screenshot(&output.join("material-import-branch.png"))?); }
    if sphere {
        if first["spheres"] != json!([first["images"], first["images"], first["images"]]) {
            return Err("材质库、未保存草稿或分店单图元上的材质球贴图与屋顶不一致".into());
        }
        for name in ["material-sphere-library.png", "material-sphere-draft.png", "material-sphere-single.png"] {
            screenshots.push(read_author_screenshot(&output.join(name))?);
        }
    }

    // 仅移动刚生成、已逐字节复核的来源。另一个进程没有同名文件或首进程的资源缓存。
    let detached = work.join("detached-material-source");
    fs::create_dir(&detached).map_err(|e| e.to_string())?;
    fs::rename(&source_path, detached.join("材质库.glb")).map_err(|e| e.to_string())?;
    let output = work.join("editor-reopen");
    let mut reopen = author_window_command(root, target, &output, true)?;
    if sphere { reopen.env(SPHERE, "1"); }
    reopen.env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1").env("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS", "1")
        .env(ANIMATION_EDIT_VALIDATION,"1").env(MODE, if mode == "1" { "reopen".into() } else { format!("reopen-{mode}") });
    let (_, observed) = run_author_window(&reopen, control, root, &output)?;
    let workflow = &observed["animation_edit"];
    let second = &workflow["animation_assets"]["material_import"];
    if workflow["complete"] != true || workflow["animation_assets"]["passed"] != true
        || second["history"] != json!([0]) || second["images"] != first["images"]
        || source_path.try_exists().map_err(|e| e.to_string())? || fs::read(saved_path).map_err(|e| e.to_string())? != saved
    { return Err(format!("移开材质库后重开失败：{second}")); }
    screenshots.push(read_author_screenshot(&output.join("material-import-reopen.png"))?);
    if sphere {
        if second["spheres"] != json!([first["images"]]) { return Err("移开材质库重开后材质球贴图发生变化".into()); }
        screenshots.push(read_author_screenshot(&output.join("material-sphere-reopen.png"))?);
    }
    steps.push(json!({"stage":"glb_material_import","mode":mode,"sha256":sha256,"source_sha256":digest(&source),
        "window":first,"reopened":second,"screenshots":screenshots,"passed":true}));
    Ok(())
}
