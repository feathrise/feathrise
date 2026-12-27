//! 接触单测和内置实窗共用骨架、动作与武器输入，只在自建夹具中制造已知的偏差。
use super::{AnimationDocument, sockets};
use crate::{data::Keyframe, motion};
use bevy::prelude::Quat;
use feathrise_editor_animation_model::motion::{MotionKind, MotionRequest};
use serde_json::{Value, json};
use std::f32::consts::TAU;

pub fn character(target: bool, locked: bool) -> Value {
    let scale = if target { 1. } else { 0.01 };
    let mut scene = crate::retarget::test_rig_scene(scale, if target { 0. } else { 0.8 }, 0.);
    let nodes = scene["nodes"].as_array_mut().unwrap();
    // 身材差来自真实的骨长，包装根的厘米单位不能再乘一次。两掌均离腕心 4 厘米。
    for (hand, name) in [(9, sockets::RIGHT_HAND), (6, sockets::LEFT_HAND)] {
        nodes[hand]["children"] = json!([nodes.len()]);
        nodes.push(json!({"name":name, "translation":[0., 0., 0.04 / scale]}));
    }
    if target {
        nodes[1]["translation"] = json!([0., 1.10, 0.]);
        for knee in [11, 14] {
            nodes[knee]["translation"] = json!([0., -0.48, 0.]);
            nodes[knee + 1]["translation"] = json!([0., -0.46, 0.]);
        }
        for (parent, child, turn) in [
            (10, 11, Quat::from_rotation_y(0.31)),
            (7, 8, Quat::from_rotation_x(-0.27)),
        ] {
            nodes[parent]["children"] = json!([nodes.len()]);
            nodes.push(json!({"name":format!("辅助{parent}"), "children":[child], "rotation":turn.to_array()}));
        }
        if locked {
            nodes[7]["extras"] = json!({"feathriseJointLimit":{"axis":"Y","min":110,"max":110}});
            nodes[8]["extras"] = json!({"feathriseJointLimit":{"axis":"Y","min":65,"max":65}});
        }
    }
    scene
}

pub fn gait(source: &mut AnimationDocument, kind: MotionKind, moving: bool) -> Result<(), String> {
    let mut request = MotionRequest {
        only: Some(kind),
        ..Default::default()
    };
    request.settings.walk.step = 0.50;
    motion::generate(source, request)?.apply(source, true)?;
    let clip = &mut source.clips[0];
    let duration = clip.duration();
    let hips = clip
        .channels
        .iter_mut()
        .find(|c| c.node == 1 && c.path == "translation")
        .ok_or("步态夹具缺少髋位移")?;
    for key in &mut hips.keys {
        let phase = key.time / duration;
        // 明确注入两处横滑。带运动版将整段前进量写进来源髋轨，验证不会再叠加一次步幅。
        key.value[0] += 2.5 * (phase.fract() * 2. * TAU).sin();
        if moving {
            key.value[2] += phase
                * 200.
                * if kind == MotionKind::Walk {
                    0.5
                } else {
                    request.settings.run.step
                };
        }
    }
    Ok(())
}

/// 来源以厘米为单位，朝向含 0.8 弧度旋转，故意在末帧沿指定轴留下 1 毫米误差。
pub fn loop_residual(source: &mut AnimationDocument, axis: usize) -> Result<(), String> {
    let hips = source.clips[0]
        .channels
        .iter_mut()
        .find(|c| c.node == 1 && c.path == "translation")
        .ok_or("原地走缺少髋位移")?;
    hips.keys.last_mut().ok_or("空的髋位移")?.value[axis] -= 0.1;
    Ok(())
}

pub fn sword_action(source: &mut AnimationDocument) -> Result<(), String> {
    let mut clip = source.new_imported_clip("双手剑");
    // 只有上身键。主腕抵消两段手臂转动，实际掌心还必须穿过目标的辅助父骨。
    for (node, angle, step) in [(7, 1.25, 0.1), (8, 1.55, 0.), (9, -2.8, -0.1)] {
        let keys = [0., 0.375, 1.]
            .into_iter()
            .map(|time| Keyframe {
                time,
                value: Quat::from_rotation_y(angle + if time == 0. { 0. } else { step })
                    .to_array()
                    .to_vec(),
                in_tangent: vec![],
                out_tangent: vec![],
            })
            .collect();
        clip.push_transform_channel(node, &source.nodes[node].name, "rotation", keys)?;
        clip.channels.last_mut().unwrap().interpolation = "STEP".to_owned();
    }
    source.clips.push(clip);
    Ok(())
}

pub fn weapon(offset: Option<f32>) -> Value {
    // 副握把挂在另一个父节点下，额外场景中的同名点不属于这把剑。
    let mut scene = json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}, {"nodes":[4,5]}],
        "nodes":[
            {"children":[1,2],"translation":[1., 2., 3.],"rotation":Quat::from_rotation_y(0.7).to_array()},
            {"name":sockets::GRIP,"translation":[0.13,0.15,-0.11]},
            {"children":[3],"translation":[0.13,0.15,-0.11]},
            {"name":sockets::OFF_HAND,"translation":[offset.unwrap_or_default(),0.,0.]},
            {"name":sockets::OFF_HAND}, {"name":sockets::GRIP}
        ]
    });
    if offset.is_none() {
        scene["nodes"][3]["name"] = json!("护手");
    }
    scene
}
