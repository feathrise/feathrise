//! 真人形资源验证组合点播的实际剪辑、骨骼遮罩、取样时钟和画布。

use super::*;
use bevy::{
    animation::{AnimationTargetId, graph::AnimationNodeType},
    input::{ButtonState, keyboard::Key},
};

const DOCUMENT: &str = "玩家组合点播.animation_controller.json";

#[derive(Default)]
pub(super) struct Proof {
    walk: Option<AssetId<AnimationClip>>,
    attack: Option<AssetId<AnimationClip>>,
    graph: Option<AssetId<AnimationGraph>>,
    clock: (f64, f32),
    first: Option<(Quat, Quat)>,
}

struct Sample {
    clip: AssetId<AnimationClip>,
    mask: u64,
    time: f32,
    duration: f32,
}

fn samples(world: &World, player: Entity, graph: &AnimationGraph) -> Option<Vec<Sample>> {
    let clips = world.resource::<Assets<AnimationClip>>();
    world.get::<AnimationPlayer>(player)?.playing_animations().map(|(index, active)| {
        let node = &graph[*index];
        let AnimationNodeType::Clip(handle) = &node.node_type else { return None; };
        (active.weight() == 1.0).then_some(Sample {
            clip: handle.id(), mask: node.mask, time: active.seek_time(), duration: clips.get(handle)?.duration(),
        })
    }).collect()
}

fn bone(world: &mut World, player: Entity, bone: &str) -> Option<(AnimationTargetId, Quat)> {
    world.query::<(&AnimatedBy, &Name, &AnimationTargetId, &Transform)>().iter(world)
        .find_map(|(owner, name, target, transform)| {
            (owner.0 == player && name.as_str().rsplit(':').next() == Some(bone)).then_some((*target, transform.rotation))
        })
}

fn ctrl(world: &mut World, window: Entity, state: ButtonState) {
    crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
}

fn clock_advanced(previous: (f64, f32), now: f64, sample: &Sample) -> bool {
    let difference = (sample.time - previous.1 - (now - previous.0) as f32).rem_euclid(sample.duration);
    difference.min(sample.duration - difference) < 0.025
}

pub(super) fn step(world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path) -> Result<bool, String> {
    if run.stage == 0 {
        world.write_message(OpenManagedFile { path: assets.join(DOCUMENT) });
        return Ok(true);
    }
    if !ready_document(world, DOCUMENT) { return Ok(false); }
    let (Some(walk), Some(attack)) = (state_id(world, "行走"), state_id(world, ATTACK)) else {
        return Err("玩家夹具需要已绑定的行走和普通攻击".into());
    };
    let Some((player, layer)) = preview_layer(world) else { return Ok(false); };
    let state = layer.state.clone();
    let graph_id = world.get::<AnimationGraphHandle>(player).ok_or("玩家没有实际播放图")?.0.id();
    let graph = world.resource::<Assets<AnimationGraph>>().get(graph_id).ok_or("玩家播放图未登记")?;
    let playing = samples(world, player, graph).unwrap_or_default();
    if let Some(expected) = &run.preview_layout && preview_layout(world).as_ref() != Some(expected) {
        return Err("组合点播导致属性栏画布位置或大小变化".into());
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let walk_action = Action::State(LayerKind::Base, walk.clone());
    let attack_action = Action::State(LayerKind::Base, attack.clone());
    Ok(match run.stage {
        1 => action(world, run, window, attack_action),
        2 => {
            if state != attack { return Ok(false); }
            let [sample] = playing.as_slice() else { return Ok(false); };
            run.player.attack = Some(sample.clip);
            action(world, run, window, walk_action)
        }
        3 => {
            if state != walk { return Ok(false); }
            let [sample] = playing.as_slice() else { return Ok(false); };
            let Some(layout) = preview_layout(world) else { return Ok(false); };
            run.preview_layout = Some(layout);
            run.baseline = Some(proof(world)?);
            run.player.graph = Some(graph_id);
            run.player.walk = Some(sample.clip);
            ctrl(world, window, ButtonState::Pressed);
            true
        }
        4 => {
            let [sample] = playing.as_slice() else { return Ok(false); };
            run.player.clock = (now, sample.time);
            action(world, run, window, attack_action)
        }
        5 | 6 => {
            if state != walk || playing.len() != 2 { return Ok(false); }
            if run.player.graph != Some(graph_id) { return Err("叠加时替换了播放图".into()); }
            let Some(upper) = playing.iter().find(|sample| Some(sample.clip) == run.player.attack) else {
                return Err("叠加节点没有采样实际普通攻击剪辑".into());
            };
            let lower = playing.iter().find(|sample| Some(sample.clip) == run.player.walk).ok_or("行走剪辑不再采样")?;
            let Some((leg, leg_rotation)) = bone(world, player, "LeftUpLeg") else { return Err("玩家骨架缺少左大腿".into()); };
            let Some((arm, arm_rotation)) = bone(world, player, "RightForeArm") else { return Err("玩家骨架缺少右前臂".into()); };
            let groups = &world.resource::<Assets<AnimationGraph>>().get(graph_id).unwrap().mask_groups;
            let (leg, arm) = (groups.get(&leg).copied().unwrap_or_default(), groups.get(&arm).copied().unwrap_or_default());
            if leg == 0 || arm == 0 || upper.mask & leg == 0 || upper.mask & arm != 0 || lower.mask & arm == 0 || lower.mask & leg != 0 {
                return Err("行走和攻击的实际播放遮罩没有分别保留腿部和前臂".into());
            }
            if run.stage == 5 {
                if !clock_advanced(run.player.clock, now, lower) { return Err("勾选叠加时行走时钟重置".into()); }
                if !world.resource::<Studio>().preview_overlays.contains(&(LayerKind::Base, attack)) {
                    return Err("叠加状态没有经原按钮进入组合选区".into());
                }
                run.player.first = Some((leg_rotation, arm_rotation));
                ctrl(world, window, ButtonState::Released);
                true
            } else {
                let (first_leg, first_arm) = run.player.first.unwrap();
                if first_leg.dot(leg_rotation).abs() > 0.99999 || first_arm.dot(arm_rotation).abs() > 0.99999 {
                    return Ok(false);
                }
                run.checks.insert("complementary_player_overlay".into(), json!(true));
                true
            }
        }
        7 => {
            if !screenshot(world, run, "controller-player-layered.png")? { return Ok(false); }
            ctrl(world, window, ButtonState::Pressed);
            true
        }
        8 => {
            let Some(lower) = playing.iter().find(|sample| Some(sample.clip) == run.player.walk) else { return Ok(false); };
            run.player.clock = (now, lower.time);
            action(world, run, window, attack_action)
        }
        9 => {
            if state != walk || !world.resource::<Studio>().preview_overlays.is_empty() { return Ok(false); }
            let [sample] = playing.as_slice() else { return Ok(false); };
            if sample.mask != 0 || Some(sample.clip) != run.player.walk || !clock_advanced(run.player.clock, now, sample) {
                return Err("移除攻击后没有从原行走相位恢复全身播放".into());
            }
            ctrl(world, window, ButtonState::Released);
            unchanged(world, run)?;
            run.checks.insert("player_overlay_removed_without_restart".into(), json!(true));
            run.checks.insert("stable_preview_layout".into(), json!(true));
            true
        }
        _ => return capture(world, run),
    })
}
