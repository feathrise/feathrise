//! 对照真实作者夹具的原始字节、磁盘曲线与两个进程实际发布的髋姿态。
use super::*;
use bevy::{
    gltf::gltf::Gltf,
    prelude::{Mat4, Quat, Vec3},
};
use feathrise_editor_animation_model::data::{
    AnimationDocument, Clip, sampled_local, world_matrices_under,
};

const START: Vec3 = Vec3::new(0., 0.72, 0.);
const DELTA: Vec3 = Vec3::new(0.6, 0., -0.4);
const EPS: f32 = 2e-4;

fn sample(doc: &AnimationDocument, clip: &Clip, hips: usize, time: f32) -> Mat4 {
    let local = sampled_local(&doc.nodes, &clip.channels, time);
    world_matrices_under(&doc.nodes, &local, Mat4::IDENTITY)[hips]
}

fn vector(value: &Value) -> Result<Vec3, String> {
    serde_json::from_value(value.clone())
        .map(Vec3::from_array)
        .map_err(|e| e.to_string())
}

/// 来源绕 Y 轴 90°，静置腿长为目标的 0.8 倍。直接给定夹具换算后的终点，避免用待验算法算期望。
fn pose(position: Vec3, forward: Vec3, moving: bool, time: f32) -> Result<(), String> {
    let fraction = if moving { time } else { 0. };
    let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_3 * fraction);
    if !position.abs_diff_eq(START + DELTA * fraction, EPS)
        || !forward.abs_diff_eq(turn * Vec3::Z, EPS)
    {
        return Err(format!(
            "根运动姿态不符，带位移 {moving}，秒 {time}，髋部 {position:?}，朝向 {forward:?}"
        ));
    }
    Ok(())
}

fn frame(value: &Value, moving: bool, time: f32, trial: bool) -> Result<(), String> {
    let name = if moving {
        "冲刺转身-根运动"
    } else {
        "冲刺转身-原地"
    };
    if value["name"] != name || value["time"] != json!(time) {
        return Err(format!("动作或播放头不符，期望 {name} 在 {time} 秒"));
    }
    let path = &value["path"];
    if trial
        && (path["points"].as_u64().is_none_or(|n| n < 2)
            || !vector(&path["start"])?.abs_diff_eq(START, EPS)
            || !vector(&path["end"])?.abs_diff_eq(START + DELTA, EPS))
    {
        return Err(format!("{name} 未在实际相机层保持完整移动轨迹"));
    }
    pose(
        vector(&value["position"])?,
        vector(&value["forward"])?,
        moving,
        time,
    )
}

pub(super) fn verify(
    assets: &Path,
    mode: &str,
    digest: &str,
    proof: &Value,
) -> Result<Value, String> {
    let moving = mode == "root-motion";
    let steps = &proof["window"]["steps"];
    if steps["root_edit"] != 1
        || steps["root_undo"] != 0
        || steps["root_redo"] != 1
        || steps["root_source_unchanged"] != true
        || steps[mode]["save"] != json!({"Ok":null})
    {
        return Err("根运动未形成单条可撤销、重做和保存的追加历史".into());
    }
    frame(&steps["root_start"], true, 0., true)?;
    frame(&steps["root_moving"], true, 1., true)?;
    frame(&steps["root_fixed"], false, 1., true)?;
    if moving {
        frame(&steps["root_restored"], true, 1., true)?;
    }

    let path = assets.join(fixture::SKIN_AUTHOR);
    // 重建的基线必须与本次启动前保护的实际字节一致。新增轨可追加 BIN，不得改原网格或原采样。
    let bytes = fixture::model(true, true);
    if sha256(&bytes) != digest {
        return Err("原蒙皮夹具摘要不符".into());
    }
    let original = Gltf::from_slice(&bytes)
        .map_err(|e| e.to_string())?
        .blob
        .ok_or("原模型缺少 BIN")?;
    let saved = Gltf::open(&path)
        .map_err(|e| e.to_string())?
        .blob
        .ok_or("保存模型缺少 BIN")?;
    if !saved.starts_with(&original) {
        return Err("追加动作改写了原始二进制数据".into());
    }
    let before = AnimationDocument::from_glb_bytes(&path, bytes)?;
    let after = AnimationDocument::load(&path)?;
    let [base, baked] = after.clips.as_slice() else {
        return Err("只应追加选定的一个版本".into());
    };
    let old = before.source_structure().json();
    let new = after.source_structure().json();
    if before.clips.as_slice() != std::slice::from_ref(base)
        || old["animations"][0] != new["animations"][0]
        || ["nodes", "meshes", "skins", "scenes"]
            .iter()
            .any(|&key| old[key] != new[key])
        || before.bone_collections() != after.bone_collections()
        || !after.bone_locked(0)
        || !after.bone_locked(3)
    {
        return Err("原动作、集合锁、骨架或网格被改写".into());
    }
    let hero = if moving {
        Some(AnimationDocument::load(&assets.join(fixture::HERO))?)
    } else {
        None
    };
    let source = hero.as_ref().unwrap_or(&before);
    let [clip] = source.clips.as_slice() else {
        return Err("根运动来源不唯一".into());
    };
    let [event] = clip.events.as_ref() else {
        return Err("来源应有一个出剑区间".into());
    };
    let selected = if moving { "root_moving" } else { "root_fixed" };
    if steps[selected]["name"].as_str() != Some(baked.name.as_str())
        || after.clip_duration(baked) != 1.
        || baked.events != clip.events
        || event.name != "出剑"
        || event.start != 0.375
        || event.end != Some(0.75)
        || event.params != json!({"hand":"right"})
    {
        return Err("保存版本、结束帧或事件区间和参数未保留".into());
    }
    if !moving {
        for (node, path) in [(3, "rotation"), (49, "weights")] {
            let track = clip
                .channels
                .iter()
                .find(|c| c.node == node && c.path == path)
                .ok_or("原动作缺少手臂或形态")?;
            if !baked.channels.contains(track) {
                return Err(format!("原地动作丢失或改写 {node}/{path}"));
            }
        }
    }
    let source_hips = source
        .nodes
        .iter()
        .position(|node| node.name == "mixamorig:Hips")
        .ok_or("来源缺少髋关节")?;
    if (source_hips != 0) != moving || after.nodes[0].name != "mixamorig:Hips" {
        return Err("来源髋与目标髋的节点编号不符合本轮夹具".into());
    }
    let delta = (sample(source, clip, source_hips, 1.).w_axis
        - sample(source, clip, source_hips, 0.).w_axis)
        .truncate();
    let expected = if moving {
        Vec3::new(-0.32, 0., -0.48)
    } else {
        DELTA
    };
    if !delta.abs_diff_eq(expected, EPS) {
        return Err("原动作模型空间位移与夹具不符".into());
    }
    let mut frames = Vec::new();
    for time in [0., 0.5, 1.] {
        let hips = sample(&after, baked, 0, time);
        let position = hips.w_axis.truncate();
        let forward = hips.z_axis.truncate();
        pose(position, forward, moving, time)?;
        frames
            .push(json!({"time":time,"position":position.to_array(),"forward":forward.to_array()}));
    }
    Ok(
        json!({"moving":moving,"source_hips":source_hips,"target_hips":0,"source_delta":delta.to_array(),"frames":frames,"name":baked.name,"locked":[0,3]}),
    )
}

pub(super) fn verify_reopen(proof: &Value) -> Result<(), String> {
    let name = proof["project_name"].as_str().ok_or("缺少工程名")?;
    let first = &proof["window"];
    let again = &proof["reopen"]["window"];
    if [first, again].iter().any(|w| {
        w["pid"].as_u64().is_none_or(|id| id == 0)
            || w["window_title"]
                .as_str()
                .is_none_or(|title| !title.contains(name))
    }) || first["pid"] == again["pid"]
    {
        return Err("未在同一自建工程的两个独立编辑器进程中验收".into());
    }
    let moving = proof["root_motion"]["moving"]
        .as_bool()
        .ok_or("缺少落盘版本")?;
    frame(&again["steps"]["root_start"], moving, 0., false)?;
    frame(&again["steps"]["root_reopen"], moving, 1., false)
}
