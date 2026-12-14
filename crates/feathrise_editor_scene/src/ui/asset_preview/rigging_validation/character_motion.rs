//! 仅供本轮自建人形夹具在后台使用。通过正式调权、插帧与保存接口制作动作并重读结果。

use bevy::math::Quat;
use feathrise_editor_animation_model::{
    data::{AnimationDocument, GlbStructure, verify_scene_mesh_edit},
    request::checked_clip_path,
    resources::Edit,
};
use feathrise_editor_glb_model::weights::{
    EditRequest, Operation, VertexWeights, WeightDocument, WeightOperations,
};
use serde_json::{Value, json};
use std::{path::Path, sync::{Arc, atomic::AtomicBool}};

pub(super) async fn author(assets: &Path, file: &str, operations: WeightOperations) -> Result<Value, String> {
    let path = checked_clip_path(assets, file)?;
    let source = AnimationDocument::load(&path)?;
    if !source.source_path().starts_with(assets.canonicalize().map_err(|e| e.to_string())?)
        || !source.clips.is_empty() || source.skin_preview_topology().len() != 66
    {
        return Err("验收要求本工程刚生成的无动作内置人形".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let load = |doc: &AnimationDocument| -> Result<_, String> {
        let structure = GlbStructure::from_bytes(doc.disk_bytes())?;
        Ok((operations.load_structure)(Arc::new(structure), 0, cancel.clone()))
    };
    let weights = load(&source)?.await?;
    let edit = adjust_shoulder(&source, &weights, &cancel)?;
    let mut animated = publish(&edit.draft, &path)?;
    let adjusted = load(&animated)?.await?;
    // 原 65 个关节与新增辅助关节均不触发分片或调序，逐一核对编辑区和其余顶点。
    if adjusted.surface_count() != edit.expected.len()
        || adjusted.surfaces().zip(&edit.expected).any(|(part, expected)| &part.original != expected)
    {
        return Err("调权后重读的关节或权重与实际草稿不符".into());
    }

    for (name, seconds, stride) in [("Idle", 2.4, 0.), ("Walk", 1., 1.), ("Run", 0.65, 1.7)] {
        append_motion(&mut animated, name, seconds, stride)?;
    }
    publish(&animated, &path)?;
    // 独立重开，不使用保存返回的作者曲线。重新验证每个图元的几何、关节、逆绑定与权重。
    let saved = AnimationDocument::load(&path)?;
    let final_weights = load(&saved)?.await?;
    adjusted.verify_source_geometry_and_weights(final_weights.as_ref(), &cancel)?;
    verify_appearance(source.disk_bytes(), saved.disk_bytes())?;
    if saved.clips.len() != animated.clips.len() {
        return Err("重开后动画数量不符".into());
    }
    let mut clips = Vec::new();
    for (expected, clip) in animated.clips.iter().zip(&saved.clips) {
        let moving = clip.channels.iter().filter(|track| track.keys.windows(2).any(|k| k[0].value != k[1].value)).count();
        if clip.name != expected.name || clip.duration() != expected.duration() || moving == 0
            || clip.channels.len() != expected.channels.len()
        {
            return Err(format!("{} 的动作未完整保存", expected.name));
        }
        for (before, after) in expected.channels.iter().zip(&clip.channels) {
            after.validate()?;
            if before.node != after.node || before.path != after.path || before.keys.len() != after.keys.len()
                || after.sample(0.) != after.sample(clip.duration())
                || before.keys.iter().zip(&after.keys).any(|(a,b)| a.time != b.time
                    || a.value.iter().zip(&b.value).any(|(x,y)| (x - y).abs() > 1e-5))
            {
                return Err(format!("{} 的 {} 关键帧或循环首尾不符", clip.name, before.node_name));
            }
        }
        clips.push(json!({"name":clip.name,"seconds":clip.duration(),"moving_tracks":moving}));
    }
    Ok(json!({"weight_edit":edit.report,"clips":clips,"joints":saved.skin_preview_topology().len(),
        "vertices":final_weights.surfaces().map(|surface| surface.original.len()).sum::<usize>(),
        "material_slots":saved.material_count(),"bytes":saved.disk_bytes().len()}))
}

/// 从落盘 GLB 独立重读。仅有节点不够，新增的关节必须进入每个网格的蒙皮和逆绑定表。
pub(super) fn manual_joint(path: &Path) -> Result<Value, String> {
    let file = gltf::Gltf::open(path).map_err(|error| error.to_string())?;
    let mut identity = None;
    for skin in file.skins() {
        let mut joints = skin.joints();
        let root = joints.next().ok_or("骨架没有根关节")?;
        let child = joints.nth(64).ok_or("重开后缺少新挤出的末端骨骼")?;
        if root.name() != Some("mixamorig:Hips") || !root.children().any(|node| node.index() == child.index())
            || !child.name().is_some_and(|name| name.starts_with("Bone."))
            || child.transform().decomposed().0 != [0., 0.2, 0.] || joints.next().is_some()
            || skin.inverse_bind_matrices().is_none_or(|accessor| accessor.count() != 66)
            || identity.replace(child.index()).is_some_and(|previous| previous != child.index())
        { return Err("新增关节的父级、静置姿态或逆绑定未保留".into()); }
    }
    Ok(json!({"node":identity.ok_or("新增关节未绑定")?,"parent":"mixamorig:Hips","offset":[0.,0.2,0.]}))
}

fn publish(document: &AnimationDocument, path: &Path) -> Result<AnimationDocument, String> {
    let (result, published) = document.save_rebased_with_publication(path);
    let saved = result?;
    if !published { return Err("保存没有产生新的 GLB 版本".into()); }
    Ok(saved)
}

struct WeightEdit {
    draft: AnimationDocument,
    expected: Vec<Arc<[VertexWeights]>>,
    report: Value,
}

fn adjust_shoulder(
    source: &AnimationDocument,
    doc: &Arc<dyn WeightDocument>,
    cancel: &AtomicBool,
) -> Result<WeightEdit, String> {
    // 找靠近左肩的实际顶点，增强上臂影响；若已完全归属上臂，则适量补给锁骨。
    let (surface, vertex, arm, _) = doc.surfaces().enumerate().filter_map(|(surface, part)| {
        let arm = part.skin.joints.iter().position(|bone| bone.name == "mixamorig:LeftArm")?;
        let center = part.skin.joints[arm].rest;
        let (vertex, dist) = doc.rest_positions(surface).iter().map(|point| point.distance_squared(center))
            .enumerate().min_by(|a,b| a.1.total_cmp(&b.1))?;
        Some((surface, vertex, arm, dist))
    }).min_by(|a,b| a.3.total_cmp(&b.3)).ok_or("未找到左臂可调权的顶点")?;
    let part = doc.surface(surface);
    let row = part.original[vertex];
    let joint = if row.weight(arm) < 0.9 { arm } else { part.skin.joints[arm].parent.ok_or("左臂缺少锁骨")? };
    let amount = row.weight(joint) + 0.05;
    let position = doc.rest_positions(surface)[vertex];
    let locks = Arc::new(vec![false; part.skin.joints.len()]);
    let mut values: Vec<_> = doc.surfaces().map(|s| s.original.clone()).collect();
    let mut changed = 0;
    // UV 接缝和材质分面可拆出同位置顶点。一起调权，避免手臂摆动时开裂。
    for (index, other) in doc.surfaces().enumerate().filter(|(_, s)| s.node == part.node) {
        let selection: Vec<_> = doc.rest_positions(index).iter().enumerate()
            .filter_map(|(v, p)| (*p == position).then_some(v as u32)).collect();
        if selection.is_empty() { continue; }
        let result = doc.prepare(EditRequest {
            surface: index, before: other.original.clone(), selection: selection.into(), joint,
            operation: Operation::Set { joint, amount, locks: locks.clone() }, heat_peers: vec![],
        }, cancel)?;
        changed += result.changed;
        values[index] = result.weights;
    }
    let after = values[surface][vertex].weight(joint);
    if changed == 0 || after <= row.weight(joint) { return Err("左肩调权未生效".into()); }
    let draft = source.edit_structure(|structure| {
        verify_scene_mesh_edit(structure)?;
        *structure = GlbStructure::from_bytes(&doc.encode_bytes(&values, cancel)?)?;
        Ok(())
    })?;
    let report = json!({"surface":surface,"vertex":vertex,"joint":joint,"bone":part.skin.joints[joint].name,
        "before":row.weight(joint),"after":after,"changed_vertices":changed});
    Ok(WeightEdit { draft, expected: values, report })
}

fn append_motion(doc: &mut AnimationDocument, name: &str, seconds: f32, stride: f32) -> Result<(), String> {
    let mut clip = doc.create_clip()?;
    clip.name = name.into();
    for track in &mut clip.channels {
        track.move_key(1, seconds)?;
        if track.path != "rotation" { continue; }
        let Some(bone) = doc.nodes[track.node].name.strip_prefix("mixamorig:") else { continue; };
        let rest = Quat::from_array(doc.nodes[track.node].rotation);
        let right = bone.starts_with("Right");
        let side = if right { -1. } else { 1. };
        let limb = bone.trim_start_matches("Left").trim_start_matches("Right");
        // 第九个姿势重复第一帧，保证普通 GLB 循环采样时没有额外停顿。
        for frame in 0..=8 {
            let phase = frame % 8;
            let sway = (phase as f32 * std::f32::consts::FRAC_PI_4).sin();
            let i = (phase + if right { 4 } else { 0 }) % 8;
            // 从脚跟接地到蹬地再到屈膝摆回。双侧错开半周期，同侧手臂反向摆动。
            let thigh = [-22., -12., 2., 14., 18., 3., -18., -29.][i] * stride;
            let knee = [8., 14., 6., 5., 17., 42., 52., 29.][i] * stride;
            let swing = [21., 13., 0., -14., -21., -16., -3., 12.][i] * stride;
            let pitch = |degrees: f32| Quat::from_rotation_x(degrees.to_radians());
            let pose = match limb {
                "Hips" => Quat::from_rotation_y(0.085 * stride * sway) * rest,
                "Spine2" => pitch(3. * stride + 1.6 * sway) * rest,
                "Head" => pitch(-2. * stride - sway) * rest,
                "Arm" => pitch(swing) * Quat::from_rotation_z(-side * (1.33 + 0.02 * sway)),
                "ForeArm" => Quat::from_rotation_y(-side * (0.18 + 0.25 * stride * stride)),
                "UpLeg" => pitch(thigh) * rest,
                "Leg" => pitch(knee) * rest,
                "Foot" => pitch(-0.72 * (thigh + knee)) * rest,
                _ => break,
            };
            track.insert_key(seconds * (frame as f32 / 8.), pose.to_array().into())?;
        }
    }
    Edit::AppendClip(Arc::new(clip)).apply(doc, true)?;
    Ok(())
}

fn verify_appearance(before: &[u8], after: &[u8]) -> Result<(), String> {
    let old = gltf::binary::Glb::from_slice(before).map_err(|e| e.to_string())?;
    let new = gltf::binary::Glb::from_slice(after).map_err(|e| e.to_string())?;
    let a: Value = serde_json::from_slice(&old.json).map_err(|e| e.to_string())?;
    let b: Value = serde_json::from_slice(&new.json).map_err(|e| e.to_string())?;
    if ["materials", "textures", "images", "samplers"].iter().any(|&key| a[key] != b[key])
        || !new.bin.as_deref().zip(old.bin.as_deref()).is_some_and(|(new, old)| new.starts_with(old))
    {
        return Err("调权或动画保存改动了原始材质、贴图或原始二进制内容".into());
    }
    for (m, mesh) in a["meshes"].as_array().ok_or("缺少角色网格")?.iter().enumerate() {
        for (p, part) in mesh["primitives"].as_array().ok_or("缺少角色图元")?.iter().enumerate() {
            let saved = &b["meshes"][m]["primitives"][p];
            if part["material"] != saved["material"] || part["attributes"]["TEXCOORD_0"] != saved["attributes"]["TEXCOORD_0"] {
                return Err("动画重开后图元材质或 UV 引用已变化".into());
            }
        }
    }
    Ok(())
}
