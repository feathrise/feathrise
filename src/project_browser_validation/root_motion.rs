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
    if Case::read(mode).is_none() {
        frame(&steps["root_start"], true, 0., true)?;
        frame(&steps["root_moving"], true, 1., true)?;
        frame(&steps["root_fixed"], false, 1., true)?;
        if moving {
            frame(&steps["root_restored"], true, 1., true)?;
        }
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
    if let Some(case) = Case::read(mode) {
        return verify_contact(case, assets, &after, steps);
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
    let disk = &proof["root_motion"];
    if disk["contact"] == true {
        let end = disk["duration"].as_f64().ok_or("缺少落盘时长")? as f32;
        check_points(
            &again["steps"]["root_start"],
            &disk["start"],
            &disk["name"],
            0.,
        )?;
        return check_points(
            &again["steps"]["root_reopen"],
            &disk["end"],
            &disk["name"],
            end,
        );
    }
    let moving = proof["root_motion"]["moving"]
        .as_bool()
        .ok_or("缺少落盘版本")?;
    frame(&again["steps"]["root_start"], moving, 0., false)?;
    frame(&again["steps"]["root_reopen"], moving, 1., false)
}

/// 比对首窗试播、磁盘回读与新进程已发布的髋、双脚、双掌，保持同一秒值。
fn check_points(frame: &Value, points: &Value, name: &Value, time: f32) -> Result<(), String> {
    if &frame["name"] != name || frame["time"].as_f64().map(|t| t as f32) != Some(time) {
        return Err(format!("接触片段或播放头不符，期望 {name} 在 {time} 秒"));
    }
    let decode =
        |v: &Value| serde_json::from_value::<[[f32; 3]; 5]>(v.clone()).map_err(|e| e.to_string());
    for (i, (shown, disk)) in decode(&frame["points"])?
        .into_iter()
        .zip(decode(points)?)
        .enumerate()
    {
        if !Vec3::from_array(shown).abs_diff_eq(Vec3::from_array(disk), EPS) {
            return Err(format!("接触片段 {time} 秒第 {i} 个观测点与落盘不同"));
        }
    }
    Ok(())
}

fn verify_contact(
    case: Case,
    assets: &Path,
    after: &AnimationDocument,
    steps: &Value,
) -> Result<Value, String> {
    if steps["contact_cancelled"] != true {
        return Err("缺少关闭预览并核对原历史的回执".into());
    }
    let source = AnimationDocument::load(&assets.join(fixture::HERO))?;
    let [clip] = source.clips.as_slice() else {
        return Err("接触来源必须只有一段动作".into());
    };
    let baked = &after.clips[1];
    let end = after.clip_duration(baked);
    let report = &steps["contact_report"];
    if baked.name != format!("{}-接触校正", clip.name)
        || !(end > 0. && end == source.clip_duration(clip))
        || baked.events != clip.events
        || !matches!(clip.events.as_ref(), [event] if event.name == "接触" && event.start == 0.125
            && event.end == Some(0.375) && event.params == json!({"role":"hero"}))
    {
        return Err("接触试播切换、追加版本、时长或事件回读不符".into());
    }
    if case == Case::Limited {
        for (node, angle) in [(7, 110.), (8, 65.)] {
            if !after
                .joint_limit(node)
                .is_some_and(|limit| limit.axis == 1 && limit.min == angle && limit.max == angle)
            {
                return Err(format!("节点 {node} 的关节限位没有保留"));
            }
        }
    }
    let measured = contact::distances(case, &source, after, baked)?;
    for (i, d) in measured.iter().enumerate() {
        if report["after_m"][i]
            .as_f64()
            .is_none_or(|v| (v as f32 - *d).abs() > 2e-5)
        {
            return Err(format!("第 {i} 侧落盘接触偏差与试播不符"));
        }
    }
    let at = |time| -> Result<Value, String> {
        let pose = feathrise_editor_animation::workflow_validation::pose_world_at(after, 1, time)
            .ok_or("没有落盘接触姿势")?;
        Ok(json!(
            contact::landmarks(&pose, Mat4::IDENTITY).ok_or("接触姿势缺少掌心或脚踝")?
        ))
    };
    check_points(
        &steps["contact_before"],
        &report["before_end"],
        &json!(format!("{}-根运动", clip.name)),
        end,
    )?;
    let name = json!(baked.name);
    let first = at(0.)?;
    let last = at(end)?;
    // 闭环残差保留在髋轨里。带运动的跑步已写前进量，不能再叠加一次步距。
    let delta = vector(&last[0])? - vector(&first[0])?;
    let travel = match case {
        Case::Walk => -Vec3::X * 0.001,
        Case::Run => Vec3::Z * 1.90,
        _ => Vec3::ZERO,
    };
    if !(delta * Vec3::new(1., 0., 1.)).abs_diff_eq(travel * (0.94 / 0.84), EPS) {
        return Err(format!("接触片段的水平根位移不符 {delta:?}"));
    }
    let reference = &steps["contact_before"]["screen_px"]["source"];
    if !reference.is_array() || ["contact_after", "root_restored"].iter()
        .any(|&key| &steps[key]["screen_px"]["source"] != reference)
    {
        return Err("切换修正版本改变了来源骨架的屏幕位置".into());
    }
    check_points(&steps["root_start"], &first, &name, 0.)?;
    for step in ["contact_after", "root_restored"] {
        check_points(&steps[step], &last, &name, end)?;
    }
    if case.locate() {
        let time = report["first"]["time"].as_f64().ok_or("没有不可达位置")? as f32;
        check_points(&steps["contact_miss"], &at(time)?, &name, time)?;
    }
    Ok(
        json!({"contact":true,"name":name,"duration":end,"start":first,"end":last,
        "after_m":measured,"locked":[0,3]}),
    )
}
