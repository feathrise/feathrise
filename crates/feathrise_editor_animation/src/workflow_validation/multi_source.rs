//! 组合验收的已知输入与断言。宿主回读、窗口草稿和独立播放共用同一份姿态基准。
use bevy::prelude::{Quat, Vec3};
use feathrise_editor_animation_model::data::{AnimationDocument, Clip};

pub const SOURCES: [&str; 2] = ["motion-a.glb", "motion-b.glb"];
pub const TARGET: &str = "actor.glb";
pub const BLANK: &str = "blank.glb";
pub const OUTPUT: &str = "actor_所选.glb";
pub const CLIPS: [&str; 2] = ["Move", "Move_2"];
pub const EVENTS: [&str; 2] = ["向右", "向左"];
pub const SIGNS: [f32; 2] = [1., -1.];
pub const IMAGES: [&str; 2] = ["multi-right.png", "multi-left.png"];
pub const PROBE: &str = "VENDOR_p3_probe";

/// 每段一秒，半秒到达极值再返回。方向相反，调换两来源或复制同一来源就会失败。
pub fn expected(index: usize, time: f32) -> (Vec3, Quat) {
    let phase = SIGNS[index] * (1. - (2. * time - 1.).abs());
    (Vec3::new(0.35 * phase, 0.65, 0.), Quat::from_rotation_z(-0.4 * phase))
}

/// 关节按实际 skin 引用传入。导出会压紧编号，不以原模型下标或重名节点推断绑定。
pub fn check_tracks(clip: &Clip, index: usize, root: usize, joint: usize) -> Result<(), String> {
    let track = |node, path: &str| clip.channels.iter().find(|c| c.node == node && c.path == path);
    let rotation = track(root, "rotation").ok_or("动作未驱动所选骨架的根旋转")?;
    let translation = track(joint, "translation").ok_or("动作未驱动所选骨架的子关节平移")?;
    if clip.channels.len() != 2
        || clip.events.len() != 1
        || clip.events[0].name != EVENTS[index]
        || clip.events[0].start != 0.5
        || clip.events[0].end.is_some()
        || clip.events[0].params["source"] != index
        || clip.channels.iter().any(|c| c.interpolation != "LINEAR" || !c.keys.iter().map(|k| k.time).eq([0., 0.5, 1.]))
    {
        return Err(format!("来源 {index} 的通道、插值、事件或时间发生变化"));
    }
    for time in [0., 0.25, 0.5, 0.75, 1.] {
        let (position, orientation) = expected(index, time);
        let point: [f32; 3] = translation.sample(time).try_into().map_err(|_| "平移缺少三个分量")?;
        let axes: [f32; 4] = rotation.sample(time).try_into().map_err(|_| "旋转缺少四个分量")?;
        if !Vec3::from_array(point).abs_diff_eq(position, 1e-5)
            || !Quat::from_array(axes).abs_diff_eq(orientation, 1e-5)
        {
            return Err(format!("来源 {index} 在 {time} 秒的局部姿态不符"));
        }
    }
    Ok(())
}

/// 返回实际绑定的根、子关节、网格节点。空白草稿和独立副本仅含所选分支。
pub fn check_model(doc: &AnimationDocument, count: usize, compact: bool) -> Result<[usize; 3], String> {
    let json = doc.source_structure().json();
    let skin = usize::from(!compact);
    let rig = &json["skins"][skin];
    let mesh = doc.nodes.iter().position(|n| n.name == "Hero").ok_or("角色网格不在输出中")?;
    let id = |row: usize| rig["joints"][row].as_u64().and_then(|v| usize::try_from(v).ok()).ok_or("缺少骨骼索引");
    let (root, joint) = (id(0)?, id(1)?);
    if rig["name"] != "ChosenRig"
        || rig["skeleton"] != root
        || json["nodes"][mesh]["skin"] != skin
        || json["nodes"][mesh]["mesh"] != 0
        || json["skins"].as_array().map(Vec::len) != Some(skin + 1)
        || doc.nodes.len() != (skin + 1) * 3
        || (!compact && [root, joint, mesh] != [3, 4, 5])
        || doc.nodes.get(root).is_none_or(|n| n.name != "Root" || n.parent.is_some())
        || doc.nodes.get(joint).is_none_or(|n| n.name != "Joint" || n.parent != Some(root))
        || doc.clips.len() != count
    {
        return Err("组合结果串绑、遗漏所选分支或混入未选角色".into());
    }
    // 显式点选的 Silk 同时是网格依赖，整笔复制和所选另存都只能生成一份材质及贴图链。
    if ["meshes", "textures", "images", "samplers"].iter().any(|&table| json[table].as_array().map(Vec::len) != Some(1))
        || json["materials"].as_array().map(Vec::len) != Some(skin + 1)
        || json["meshes"][0]["primitives"][0]["material"] != 0
        || json["materials"][0]["name"] != "Silk"
        || json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"] != 0
        || json["textures"][0]["source"] != 0
        || json["textures"][0]["sampler"] != 0
        || json["images"][0]["bufferView"].as_u64().is_none()
    {
        return Err("所选网格和显式材质没有共享同一份内嵌贴图资源".into());
    }
    // 两组骨架独立，但原稿两对象共用一份网格和逆绑定矩阵。动作导入不能拆开引用。
    if !compact
        && (json["nodes"][2]["mesh"] != 0
            || json["nodes"][2]["skin"] != 0
            || json["skins"][0]["joints"] != serde_json::json!([0, 1])
            || json["skins"][0]["inverseBindMatrices"] != rig["inverseBindMatrices"])
    {
        return Err("未选角色的关节或共用资源发生变化".into());
    }
    for (index, clip) in doc.clips.iter().enumerate() {
        if CLIPS.get(index).copied() != Some(clip.name.as_str()) || clip.source_index != index {
            return Err("默认改名或片段顺序改变".into());
        }
        check_tracks(clip, index, root, joint)?;
    }
    Ok([root, joint, mesh])
}
