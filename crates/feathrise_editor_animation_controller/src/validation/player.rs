//! 真人形资源验证状态点播、播放停止、取样时钟和画布。

use super::*;
use bevy::animation::{AnimationTargetId, graph::AnimationNodeType};

pub(super) const DOCUMENT: &str = "玩家组合点播.animation_controller.json";

#[derive(Default)]
pub(super) struct Proof {
    pub(super) walk: Option<AssetId<AnimationClip>>,
    pub(super) attack: Option<AssetId<AnimationClip>>,
    pub(super) graph: Option<AssetId<AnimationGraph>>,
    pub(super) clock: (f64, f32),
    pub(super) held_action: f32,
    selected_from: Option<(String, u64, AssetId<AnimationClip>)>,
    selection_clicked: bool,
}

pub(super) struct Sample {
    pub(super) clip: AssetId<AnimationClip>,
    pub(super) mask: u64,
    pub(super) weight: f32,
    pub(super) time: f32,
    pub(super) duration: f32,
}

pub(super) fn samples(world: &World, player: Entity, graph: &AnimationGraph) -> Option<Vec<Sample>> {
    let clips = world.resource::<Assets<AnimationClip>>();
    world.get::<AnimationPlayer>(player)?.playing_animations().map(|(index, active)| {
        let node = &graph[*index];
        let AnimationNodeType::Clip(handle) = &node.node_type else { return None; };
        Some(Sample {
            clip: handle.id(), mask: node.mask, weight: active.weight(),
            time: active.seek_time(), duration: clips.get(handle)?.duration(),
        })
    }).collect()
}

pub(super) fn bone(world: &mut World, player: Entity, bone: &str) -> Option<(AnimationTargetId, Quat)> {
    world.query::<(&AnimatedBy, &Name, &AnimationTargetId, &Transform)>().iter(world)
        .find_map(|(owner, name, target, transform)| {
            (owner.0 == player && name.as_str().rsplit(':').next() == Some(bone)).then_some((*target, transform.rotation))
        })
}

pub(super) fn clock_advanced(previous: (f64, f32), now: f64, sample: &Sample) -> bool {
    let difference = (sample.time - previous.1 - (now - previous.0) as f32).rem_euclid(sample.duration);
    difference.min(sample.duration - difference) < 0.025
}

fn icon_is(world: &World, button: Entity, icon: &str, color: Color) -> bool {
    let Some(label) = world.get::<Children>(button).and_then(|children| children.first()) else { return false; };
    button_label(world, button) == icon && world.get::<TextColor>(*label).is_some_and(|value| value.0 == color)
        && world.get::<feathrise_editor_ui::EditorNoButtonBackground>(button).is_some()
        && world.get::<Node>(button).is_some_and(|node| node.border == UiRect::ZERO)
        && world.get::<BackgroundColor>(button).is_some_and(|background| background.0 == Color::NONE)
}

pub(super) fn playback_icon_is(world: &mut World, id: &str, icon: &str, color: Color) -> bool {
    let row = visible(world, |action: &Action| matches!(action, Action::State(LayerKind::Base, state) if state == id));
    let button = visible(world, |action: &Action| matches!(action, Action::LayerPlayback(LayerKind::Base, state) if state == id));
    row.is_some_and(|row| world.get::<Node>(row).is_some_and(|node| node.border == UiRect::ZERO))
        && button.is_some_and(|button| icon_is(world, button, icon, color))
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
    let blended = layer.blend_progress >= 1.;
    let graph_id = world.get::<AnimationGraphHandle>(player).ok_or("玩家没有实际播放图")?.0.id();
    let graph = world.resource::<Assets<AnimationGraph>>().get(graph_id).ok_or("玩家播放图未登记")?;
    let playing = samples(world, player, graph).unwrap_or_default();
    if let Some(expected) = &run.preview_layout {
        let Some(actual) = preview_layout(world) else { return Ok(false); };
        // 整体播放切换会重建工具栏，取消按钮的屏幕位置仍须保持不动。
        if actual.status != expected.status || actual.canvas != expected.canvas
            || actual.cancel.1 != expected.cancel.1
        { return Err(format!("播放切换导致预览布局变化：{expected:?} → {actual:?}")); }
    }
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    let walk_playback = Action::LayerPlayback(LayerKind::Base, walk.clone());
    let attack_playback = Action::LayerPlayback(LayerKind::Base, attack.clone());
    Ok(match run.stage {
        1 => {
            if !run.player.selection_clicked {
                let [sample] = playing.as_slice() else { return Ok(false); };
                if run.player.selected_from.is_none() {
                    if state == attack { return Err("选择验收需要从其他实际播放状态开始".into()); }
                    run.player.selected_from = Some((state.clone(), world.resource::<Studio>().playback_revision, sample.clip));
                    run.player.clock = (now, sample.time);
                }
                if action(world, run, window, Action::State(LayerKind::Base, attack.clone())) {
                    run.player.selection_clicked = true;
                }
                return Ok(false);
            }
            if !run.checks.contains_key("selection_preserves_playback") {
                if world.resource::<Studio>().selected.as_ref() != Some(&Selection::State(attack.clone())) { return Ok(false); }
                let (original, revision, clip) = run.player.selected_from.as_ref().unwrap();
                let [sample] = playing.as_slice() else { return Err("选中状态改变了实际播放节点".into()); };
                if &state != original || world.resource::<Studio>().playback_revision != *revision
                    || sample.clip != *clip || sample.time != run.player.clock.1 || world.resource::<Studio>().playing
                { return Err("选中状态启动了预览或改变了播放请求".into()); }
                if !playback_icon_is(world, &attack, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
                run.checks.insert("selection_preserves_playback".into(), json!(true));
            }
            action(world, run, window, walk_playback.clone())
        }
        2 => {
            if state != walk || !blended { return Ok(false); }
            let [sample] = playing.as_slice() else { return Ok(false); };
            if !playback_icon_is(world, &walk, "■", view::STOP_ICON_COLOR) { return Ok(false); }
            if run.player.graph.is_none() {
                run.preview_layout = preview_layout(world);
                if run.preview_layout.is_none() { return Ok(false); }
                run.baseline = Some(proof(world)?);
                run.player.graph = Some(graph_id);
                run.player.walk = Some(sample.clip);
                run.player.clock = (now, sample.time);
            }
            if now - run.player.clock.0 < 0.25 { return Ok(false); }
            if !clock_advanced(run.player.clock, now, sample) {
                return Err("播放取样时钟没有随真实时间推进".into());
            }
            run.checks.insert("playback_clock".into(), json!(true));
            run.player.held_action = sample.time;
            action(world, run, window, walk_playback.clone())
        }
        3 => {
            if !world.resource::<Studio>().layer_stopped(LayerKind::Base) || !playing.is_empty()
                || !playback_icon_is(world, &walk, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
            run.player.clock.0 = now;
            screenshot(world, run, "controller-player-stopped.png")?
        }
        4 => {
            if now - run.player.clock.0 < 0.15 { return Ok(false); }
            if !playing.is_empty() { return Err("停止行走后仍有动画取样".into()); }
            action(world, run, window, Action::State(LayerKind::Base, attack.clone()))
        }
        5 => {
            if world.resource::<Studio>().selected.as_ref() != Some(&Selection::State(attack.clone())) { return Ok(false); }
            if !playing.is_empty() || !world.resource::<Studio>().layer_stopped(LayerKind::Base)
                || !playback_icon_is(world, &walk, "▶", view::PLAY_ICON_COLOR)
            { return Err("选中其他状态改变了停止状态".into()); }
            run.checks.insert("stopped_selection".into(), json!(true));
            action(world, run, window, walk_playback.clone())
        }
        6 => {
            if world.resource::<Studio>().layer_stopped(LayerKind::Base) || state != walk { return Ok(false); }
            let [sample] = playing.as_slice() else { return Ok(false); };
            if !playback_icon_is(world, &walk, "■", view::STOP_ICON_COLOR) { return Ok(false); }
            if run.player.graph != Some(graph_id) || run.player.walk != Some(sample.clip) {
                return Err("再次播放时替换了原动画".into());
            }
            if sample.time >= run.player.held_action { return Err("停止后重播没有从头开始".into()); }
            run.checks.insert("playback_toggle".into(), json!(true));
            action(world, run, window, attack_playback.clone())
        }
        7 => {
            if state != attack || !blended { return Ok(false); }
            let [sample] = playing.as_slice() else { return Err("切换到攻击后仍有多个目标取样".into()); };
            if Some(sample.clip) == run.player.walk { return Err("目标回执已切换但仍播放行走".into()); }
            run.player.attack = Some(sample.clip);
            if !playback_icon_is(world, &walk, "▶", view::PLAY_ICON_COLOR)
                || !playback_icon_is(world, &attack, "■", view::STOP_ICON_COLOR) { return Ok(false); }
            screenshot(world, run, "controller-player-exclusive.png")?
        }
        8 => action(world, run, window, walk_playback.clone()),
        9 => {
            if state != walk || !blended { return Ok(false); }
            let [sample] = playing.as_slice() else { return Err("切回行走后残留其他目标".into()); };
            if Some(sample.clip) != run.player.walk { return Err("切回行走播放了错误片段".into()); }
            run.checks.insert("exclusive_live_switch".into(), json!(true));
            action(world, run, window, Action::State(LayerKind::Base, attack.clone()))
        }
        10 => {
            if state != walk || playing.len() != 1 { return Err("播放中选中状态改变了实际目标".into()); }
            action(world, run, window, attack_playback.clone())
        }
        11 => {
            if state != attack || !blended { return Ok(false); }
            if playing.len() != 1 || Some(playing[0].clip) != run.player.attack { return Err("重复切换仍残留其他状态".into()); }
            action(world, run, window, attack_playback.clone())
        }
        12 => {
            if !playing.is_empty() || world.resource::<Studio>().playing { return Ok(false); }
            run.checks.insert("single_target_stop".into(), json!(true));
            action(world, run, window, walk_playback.clone())
        }
        13 => {
            if state != walk || !playback_icon_is(world, &walk, "■", view::STOP_ICON_COLOR) { return Ok(false); }
            action(world, run, window, Action::Playback)
        }
        14 => {
            if world.resource::<Studio>().playing || !playing.is_empty()
                || !playback_icon_is(world, &walk, "▶", view::PLAY_ICON_COLOR)
                || !playback_icon_is(world, &attack, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
            let Some(button) = visible(world, |value: &Action| *value == Action::Playback) else { return Ok(false); };
            if !icon_is(world, button, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
            run.player.clock.0 = now;
            true
        }
        15 => {
            if now - run.player.clock.0 < 0.15 { return Ok(false); }
            if !playing.is_empty() { return Err("全部停止后仍有动画取样".into()); }
            action(world, run, window, Action::Playback)
        }
        16 => {
            if !world.resource::<Studio>().playing || state != walk
                || !playback_icon_is(world, &walk, "■", view::STOP_ICON_COLOR)
                || !playback_icon_is(world, &attack, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
            let Some(button) = visible(world, |value: &Action| *value == Action::Playback) else { return Ok(false); };
            if !icon_is(world, button, "■", view::STOP_ICON_COLOR) { return Ok(false); }
            unchanged(world, run)?;
            run.checks.insert("playback_colors".into(), json!(true));
            run.checks.insert("global_playback_toggle".into(), json!(true));
            run.checks.insert("stable_preview_layout".into(), json!(true));
            true
        }
        17 => action(world, run, window, Action::State(LayerKind::Base, walk.clone())),
        18 => action(world, run, window, Action::TransitionFilter(TransitionFilter::All)),
        19 => {
            if listed_rule_ids(world, false) != ["idle-walk", "run-walk", "walk-run"] { return Ok(false); }
            run.checks.insert("transition_filter_all".into(), json!(true));
            action(world, run, window, Action::TransitionFilter(TransitionFilter::Source))
        }
        20 => {
            if listed_rule_ids(world, false) != ["walk-run"] { return Ok(false); }
            run.checks.insert("transition_filter_source".into(), json!(true));
            action(world, run, window, Action::TransitionFilter(TransitionFilter::Target))
        }
        21 => {
            if listed_rule_ids(world, false) != ["idle-walk", "run-walk"] { return Ok(false); }
            action(world, run, window, Action::Edge(LayerKind::Base, "idle-walk".into()))
        }
        22 => {
            if listed_rule_ids(world, false) != ["idle-walk", "run-walk"]
                || world.resource::<Studio>().filter_state.as_ref() != Some(&(LayerKind::Base, walk.clone())) { return Ok(false); }
            run.checks.insert("transition_filter_target_stable".into(), json!(true));
            screenshot(world, run, "controller-transition-filter-target.png")?
        }
        23 => action(world, run, window, Action::State(LayerKind::Base, attack.clone())),
        24 => {
            if !listed_rule_ids(world, false).is_empty() { return Ok(false); }
            run.checks.insert("transition_filter_empty".into(), json!(true));
            unchanged(world, run)?;
            action(world, run, window, Action::TransitionFilter(TransitionFilter::All))
        }
        _ => return capture(world, run),
    })
}
