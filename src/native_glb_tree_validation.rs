//! 为两种树入口放置同一个角色；姿势保存后从磁盘解码动作与关键帧，和窗口回执独立对照。

use super::{SCENE, TREE_ASSET, fixture};
use bevy::gltf::gltf::{Glb, Gltf, animation::util::ReadOutputs};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) struct Baseline {
    pub model: Vec<u8>,
    scene: Vec<u8>,
    input: Option<PathBuf>,
}

fn scene_file(assets: &Path) -> PathBuf {
    assets.join("scenes").join(SCENE).join("scene.glb")
}

pub(super) fn prepare(assets: &Path) -> Result<Baseline, String> {
    let input = std::env::var_os("FEATHRISE_GLB_TREE_MODEL").map(PathBuf::from);
    let model = match &input {
        Some(path) => fs::read(path).map_err(|e| format!("读取角色 {} 失败：{e}", path.display()))?,
        None => include_bytes!("../crates/feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb").to_vec(),
    };
    fs::write(assets.join(TREE_ASSET), &model).map_err(|e| e.to_string())?;
    let mut placements = fixture::read_sample_placements(assets)?;
    let first = placements
        .placements
        .iter_mut()
        .find(|p| p.id == "sample-model")
        .ok_or("缺少样例摆放")?;
    first.asset_path = TREE_ASSET.into();
    first.building_preset_id = None;
    Arc::make_mut(&mut first.editor).name = "角色 A".into();
    let mut second = first.clone();
    second.id = "second-model".into();
    Arc::make_mut(&mut second.editor).name = "角色 B".into();
    second.translation[0] += 3.;
    placements.placements.push(second);
    fixture::write_sample_scene_glb(assets, &placements, None)?;
    let scene = fs::read(scene_file(assets)).map_err(|e| e.to_string())?;
    Ok(Baseline {
        model,
        scene,
        input,
    })
}

fn json_and_bin(bytes: &[u8]) -> Result<(Value, std::borrow::Cow<'_, [u8]>), String> {
    let glb = Glb::from_slice(bytes).map_err(|e| e.to_string())?;
    let json = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
    Ok((json, glb.bin.ok_or("角色 GLB 缺少 BIN 块")?))
}

/// 在窗口退出后独立解码两份文件，防止前台选中正确、顶栏保存却落到主场景。
pub(super) fn verify_scene_clip(assets: &Path, before: &Baseline, report: &Value) -> Result<Value, String> {
    let scene = super::verify_preview_source(&scene_file(assets), &before.scene)?;
    if let Some(input) = &before.input { super::verify_preview_source(input, &before.model)?; }
    let saved = fs::read(assets.join(TREE_ASSET)).map_err(|e| e.to_string())?;
    let original = Gltf::from_slice(&before.model).map_err(|e| e.to_string())?;
    let current = Gltf::from_slice(&saved).map_err(|e| e.to_string())?;
    let count = original.animations().len();
    let copy = current.animations().nth(count).ok_or("源文件没有新增片段")?;
    let clip = original.animations().next().ok_or("原文件缺少动画")?;
    if current.animations().len() != count + 1 || copy.name() != report["saved_clip"].as_str()
        || copy.name() == clip.name() || copy.channels().count() != clip.channels().count()
        || original.animations().zip(current.animations()).any(|(a, b)| a.name() != b.name())
    {
        return Err("源 GLB 动作副本与实际保存回执或原片段不符".into());
    }
    let drag = &report["drag"];
    let read = |field: &str| serde_json::from_value::<[f32; 3]>(drag[field].clone()).map_err(|e| e.to_string());
    let (before, after) = (read("before")?, read("after")?);
    let time = drag["time"].as_f64().ok_or("缺少场景中实际拖动的帧时间")? as f32;
    let channel = copy.channels().find(|channel| drag["node"] == channel.target().node().index()
        && channel.target().property() == bevy::gltf::gltf::animation::Property::Translation)
        .ok_or("保存的副本缺少选中骨骼的位置通道")?;
    let reader = channel.reader(|buffer| (buffer.index() == 0).then(|| current.blob.as_deref()).flatten());
    let index = reader.read_inputs().ok_or("缺少位移帧时间")?.position(|t| (t - time).abs() < 1e-5)
        .ok_or("源 GLB 的副本中没有场景拖动插入的关键帧")?;
    let Some(ReadOutputs::Translations(mut keys)) = reader.read_outputs() else { return Err("位置轨数值不可读".into()); };
    let cubic = channel.sampler().interpolation() == bevy::gltf::gltf::animation::Interpolation::CubicSpline;
    let value = keys.nth(if cubic { index * 3 + 1 } else { index }).ok_or("磁盘缺少位移数值")?;
    if value != after || value == before { return Err("磁盘关键帧与场景拖动回执不一致".into()); }
    Ok(json!({"asset":TREE_ASSET,"scene_sha256":scene,"source_sha256":super::super::digest(&saved),
        "original_clips":count,"copy":copy.name(),"channels":copy.channels().count(),"time":time,"translation":value}))
}

pub(super) fn verify(assets: &Path, before: &Baseline, pose: &Value) -> Result<Value, String> {
    let saved = fs::read(assets.join(TREE_ASSET)).map_err(|e| e.to_string())?;
    if let Some(input) = &before.input {
        super::verify_preview_source(input, &before.model)?;
    }
    super::verify_preview_source(&scene_file(assets), &before.scene)?;
    let (original, binary) = json_and_bin(&before.model)?;
    let (current, written) = json_and_bin(&saved)?;
    // 新动作可追加采样数据；原动作、引用的访问器、缓冲视图以及原始采样字节都须保留。
    for field in ["animations", "accessors", "bufferViews"] {
        let old = original[field]
            .as_array()
            .ok_or_else(|| format!("原模型缺少 {field}"))?;
        if !current[field]
            .as_array()
            .is_some_and(|list| list.starts_with(old))
        {
            return Err(format!("写入姿势改变了原 {field}"));
        }
    }
    if !written.starts_with(&binary)
        || ["nodes", "scenes", "skins", "meshes", "materials"]
            .iter()
            .any(|&field| original[field] != current[field])
    {
        return Err("姿势保存改变了模型原有数据".into());
    }
    let old_count = original["animations"].as_array().unwrap().len();
    let gltf = Gltf::from_slice(&saved).map_err(|e| e.to_string())?;
    let clip = gltf.animations().nth(old_count).ok_or("磁盘缺少新动作")?;
    if gltf.animations().len() != old_count + 1
        || pose["clip"] != old_count
        || clip.name() != pose["clip_name"].as_str()
    {
        return Err("磁盘新动作的身份或通道数和窗口回执不一致".into());
    }
    let mut tracks = serde_json::Map::new();
    for channel in clip.channels() {
        let node = channel.target().node();
        let name = node.name().unwrap_or("");
        let (position, rotation, scale) = node.transform().decomposed();
        let reader = channel.reader(|buffer| (buffer.index() == 0).then_some(written.as_ref()));
        let times = reader
            .read_inputs()
            .ok_or("关键帧时间不可读")?
            .collect::<Vec<_>>();
        let (rest, keys): (Vec<f32>, Vec<Vec<f32>>) = match reader.read_outputs() {
            Some(ReadOutputs::Translations(v)) => {
                (position.to_vec(), v.map(|key| key.to_vec()).collect())
            }
            Some(ReadOutputs::Rotations(v)) => (
                rotation.to_vec(),
                v.into_f32().map(|key| key.to_vec()).collect(),
            ),
            Some(ReadOutputs::Scales(v)) => (scale.to_vec(), v.map(|key| key.to_vec()).collect()),
            _ => return Err(format!("新动作缺少可读的变换采样：{name}")),
        };
        let close = |a: &[f32], b: &[f32]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
        };
        use bevy::gltf::gltf::animation::Property;
        let field = match (name, channel.target().property()) {
            ("mixamorig:Hips" | "Root", Property::Translation) => "hips_translation",
            ("mixamorig:LeftArm" | "LeftUpperArm", Property::Rotation) => "arm_rotation",
            _ => {
                // 新建片段为各可编辑通道放两个静置键，只有当前姿势组新增中间帧。
                if times != [0.0, 1.0]
                    || keys.len() != 2
                    || !keys.iter().all(|key| close(key, &rest))
                {
                    return Err(format!("插帧意外改变了其他轨道：{name}"));
                }
                continue;
            }
        };
        let middle: Vec<f32> =
            serde_json::from_value(pose[field].clone()).map_err(|e| e.to_string())?;
        if times.len() != 3
            || json!(times) != json!([0.0, pose["time"], 1.0])
            || keys.len() != 3
            || !close(&keys[0], &rest)
            || !close(&keys[1], &middle)
            || !close(&keys[2], &rest)
            || close(&middle, &rest)
            || tracks.contains_key(field)
        {
            return Err(format!(
                "磁盘 {name} 关键帧与静止姿态或编辑回执不符：{times:?} {keys:?}"
            ));
        }
        tracks.insert(
            field.into(),
            json!({"bone":name,"times":times,"values":keys}),
        );
    }
    if tracks.len() != 2 {
        return Err("磁盘动作缺少骨盆位移或左臂旋转轨道".into());
    }
    Ok(
        json!({"asset":TREE_ASSET,"original_sha256":super::super::digest(&before.model),
        "saved_sha256":super::super::digest(&saved),"scene_sha256":super::super::digest(&before.scene),
        "original_clips":old_count,"clip":clip.index(),"name":clip.name(),
        "channels":clip.channels().count(),"tracks":tracks}),
    )
}
