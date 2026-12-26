//! 多选建组、成员配置、保存重开与实际播放器验收。
use super::{player::*, *};
use bevy::input::{ButtonState, keyboard::Key, mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase};
use feathrise_character::character_animation::{GroupBlend, GroupMask, StateGroup};
const NAMES: [&str; 5] = ["上下身组合", "全身权重组合", "加法组合", "自定义骨骼组合", "一维移动"];
const AUTHOR_STEPS: usize = 18;
const PLAY_STEPS: usize = 12;

fn select(world: &mut World, run: &mut Run, window: Entity, action: Action) -> bool {
    let Some(target) = visible(world, |candidate: &Action| *candidate == action) else { return false; };
    let mut ancestor = world.get::<ChildOf>(target).map(ChildOf::parent);
    while let Some(entity) = ancestor {
        if world.get::<view::ListScroll>(entity).is_some() {
            if let Some((bounds, viewport)) = ui_bounds(world, target).zip(ui_bounds(world, entity))
                && !contains_bounds(viewport, bounds) {
                move_cursor(world, window, viewport.center().as_dvec2());
                feathrise_editor_file_manager_model::validation::window_event(world, MouseWheel { window,
                    unit: MouseScrollUnit::Line, x: 0., y: if bounds.min.y < viewport.min.y { 3. } else { -3. }, phase: TouchPhase::Moved });
                return false;
            }
            break;
        }
        ancestor = world.get::<ChildOf>(entity).map(ChildOf::parent);
    }
    click(world, &mut run.pending_click, window, Some(target))
}
fn authored(world: &World, index: usize) -> Option<&StateGroup> {
    world.resource::<Studio>().definition.as_ref()?.groups.iter().find(|group| group.name == NAMES[index])
}
fn modifier(world: &mut World, window: Entity, pressed: bool) {
    feathrise_editor_file_manager_model::validation::key_state(world, window, KeyCode::ControlLeft,
        Key::Control, if pressed { ButtonState::Pressed } else { ButtonState::Released });
}
fn author(world: &mut World, run: &mut Run, window: Entity, index: usize, stage: usize, walk: &str, attack: &str) -> Result<bool, String> {
    let custom = || GroupMask::Custom { bones: Vec::new(), descendants: true, invert: false };
    Ok(match stage {
        0 => select(world, run, window, Action::State(LayerKind::Base, walk.into())),
        1 => { modifier(world, window, true); true }
        2 => select(world, run, window, Action::State(LayerKind::Base, attack.into())),
        3 => {
            modifier(world, window, false);
            if world.resource::<Studio>().selected_states.len() != 2 { return Err("Ctrl 多选未保留两个状态".into()); }
            run.baseline = Some(proof(world)?); true
        }
        4 => action(world, run, window, Action::AddToGroup),
        5 => field(world, Field::Name, NAMES[index]),
        6 => select(world, run, window, Action::MemberMask(0, match index { 0 => GroupMask::LowerBody, 3 => custom(), _ => GroupMask::FullBody })),
        7 => select(world, run, window, Action::MemberMask(1, match index { 1 | 4 => GroupMask::FullBody, 3 => custom(), _ => GroupMask::UpperBody })),
        8 if index == 4 => select(world, run, window, Action::BlendSpace(true)),
        9 if index == 4 => field(world, Field::AxisParameter, "speed"),
        10 if index == 4 => field(world, Field::AxisThreshold(0), "2"),
        11 if index == 4 => field(world, Field::AxisThreshold(1), "6"),
        8 => field(world, Field::MemberWeight(0), if index == 1 { "63" } else { "100" }),
        9 => field(world, Field::MemberWeight(1), if matches!(index, 1 | 2) { "37" } else { "100" }),
        10 => select(world, run, window, Action::MemberBlend(1, if index == 2 { GroupBlend::Add } else { GroupBlend::Blend })),
        11 | 12 if index == 3 => {
            let spine = world.query::<&Name>().iter(world).find(|name| name.as_str().rsplit(':').next() == Some("Spine"))
                .ok_or("自定义骨骼夹具缺少脊柱")?.as_str().to_owned();
            field(world, Field::MemberBones(stage - 11), &spine)
        }
        13 if index == 3 => select(world, run, window, Action::MemberInvert(0)),
        15 => {
            unchanged(world, run)?;
            if !verify_form(world)? { return Ok(false); }
            if index == 0 { screenshot(world, run, "controller-group-dialog.png")? }
            else if index == 3 { screenshot(world, run, "controller-group-custom-dialog.png")? }
            else if index == 4 { screenshot(world, run, "controller-space-dialog.png")? }
            else { true }
        }
        16 => action(world, run, window, Action::Confirm),
        17 => {
            if !ready_document(world, DOCUMENT) || authored(world, index).is_none() { return Ok(false); }
            if proof(world)?.history.0 != run.baseline.as_ref().unwrap().history.0 + 1 { return Err("组确认没有形成一笔原文档历史".into()); }
            true
        }
        _ => true,
    })
}
fn verify_form(world: &mut World) -> Result<bool, String> {
    let cards: Vec<_> = world.query_filtered::<Entity, With<view::GroupMemberCard>>().iter(world).collect();
    if cards.len() != 2 { return Ok(false); }
    for card in cards {
        let Some(bounds) = ui_bounds(world, card) else { return Ok(false); };
        let mut previous = bounds.min.y;
        for child in world.get::<Children>(card).ok_or("组成员表单没有控件")?.iter() {
            let Some(rect) = ui_bounds(world, child) else { return Ok(false); };
            if !contains_bounds(bounds, rect) || rect.min.y < previous - 0.5 {
                return Err("组成员表单控件相互遮挡或超出卡片".into());
            }
            previous = rect.max.y;
            if let Some(children) = world.get::<Children>(child)
                && children.iter().any(|entity| world.get::<Field>(entity).is_some()) {
                for entity in children.iter() {
                    if ui_bounds(world, entity).is_none_or(|inner| !contains_bounds(rect, inner)) {
                        return Err("组成员输入框或标签被压缩，未保留实际高度".into());
                    }
                }
            }
        }
    }
    Ok(true)
}
fn verify_members(world: &mut World, run: &Run, player: Entity, graph_id: AssetId<AnimationGraph>, index: usize, playing: &[Sample]) -> Result<(), String> {
    let (arm, _) = bone(world, player, "RightForeArm").ok_or("模型缺少前臂")?;
    let (leg, _) = bone(world, player, "LeftUpLeg").ok_or("模型缺少大腿")?;
    let graph = world.resource::<Assets<AnimationGraph>>().get(graph_id).unwrap();
    let expected = match index {
        1 => [[0.63, 0.37]; 2], 2 => [[1., 0.37], [1., 0.]], 4 => [[0.75, 0.25]; 2], _ => [[0., 1.], [1., 0.]],
    };
    for (bone, expected) in [arm, leg].into_iter().zip(expected) {
        let mut actual = [0.; 2];
        for sample in playing {
            if graph.mask_groups.get(&bone).copied().unwrap_or_default() & sample.mask == 0 {
                actual[usize::from(Some(sample.clip) != run.player.walk)] += sample.weight;
            }
        }
        if actual.iter().zip(expected).any(|(actual, expected)| (*actual - expected).abs() > 0.001) {
            return Err(format!("规则 {index} 的实际部位权重不符：{actual:?}，期望 {expected:?}"));
        }
    }
    if index == 2 && !matches!(graph[graph.root].node_type, AnimationNodeType::Add) { return Err("加法规则未采用 Bevy Add".into()); }
    Ok(())
}
fn group_screenshot(world: &mut World, run: &mut Run, name: &str) -> Result<bool, String> {
    let prefix = if run.phase == "composition-reopen" { "reopen-" } else { "" };
    screenshot(world, run, &format!("controller-group-{prefix}{name}.png"))
}
fn status(world: &World) -> Option<&ControllerStatus> {
    let request = world.resource::<Playback>();
    let status = world.get::<ControllerStatus>(request.rig?)?;
    request.adopted_status(world.resource::<Studio>(), status, world.resource::<Assets<ControllerAsset>>())
}
fn seconds(world: &World, id: &str) -> Option<f32> {
    status(world)?.members.iter().find(|member| member.kind == LayerKind::Base && member.state == id).map(|member| member.seconds)
}
pub(super) fn step(world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path) -> Result<bool, String> {
    let Some(stage) = run.stage.checked_sub(1) else { world.write_message(OpenManagedFile { path: assets.join(DOCUMENT) }); return Ok(true); };
    if !ready_document(world, DOCUMENT) { return Ok(false); }
    let walk = state_id(world, "行走").ok_or("夹具缺少行走")?;
    let attack = state_id(world, ATTACK).ok_or("夹具缺少攻击")?;
    let running = state_id(world, "奔跑").or_else(|| state_id(world, "跑步")).ok_or("一维移动夹具缺少奔跑")?;
    let author_steps = if run.phase == "composition" { AUTHOR_STEPS * NAMES.len() } else { 0 };
    if stage < author_steps {
        let index = stage / AUTHOR_STEPS;
        return author(world, run, window, index, stage % AUTHOR_STEPS, &walk, if index == 4 { &running } else { &attack });
    }
    let stage = stage - author_steps;
    if stage == 0 {
        for index in 0..NAMES.len() {
            let rule = authored(world, index).ok_or("混合规则没有保存或重开后丢失")?;
            if rule.members.len() != 2 { return Err("混合规则成员数量不符".into()); }
            let id = rule.id.clone();
            if visible(world, |action: &Action| matches!(action, Action::State(_, state) | Action::LayerPlayback(_, state) if *state == id)).is_some() {
                return Err("混合规则出现在状态或播放目标列表".into());
            }
        }
        run.checks.insert("authored_modes".into(), json!(true));
        run.checks.insert("rules_are_not_targets".into(), json!(true));
        return Ok(action(world, run, window, Action::RuleKind(RuleKind::Mixing)));
    }
    let modes: &[usize] = if run.phase == "composition" { &[0, 1, 2, 3, 4] } else { &[3, 4] };
    let case = stage - 1;
    if case < modes.len() * PLAY_STEPS {
        let index = modes[case / PLAY_STEPS];
        let attack = if index == 4 { running } else { attack };
        let rule = authored(world, index).unwrap();
        let (kind, id) = (rule.layer, rule.id.clone());
        return Ok(match case % PLAY_STEPS {
            0 => select(world, run, window, Action::Mix(kind, id.clone())),
            1 if index == 4 => true, // 行走和奔跑有独立的匹配集合，重开不改规则优先级。
            1 => {
                if world.resource::<Studio>().definition.as_ref().unwrap().groups[0].id == id { true }
                else { select(world, run, window, Action::MoveMix(true)); false }
            }
            2 => {
                if world.resource::<Studio>().playing && preview_layer(world).is_some_and(|(_, layer)| layer.state == walk) { true }
                else { select(world, run, window, Action::LayerPlayback(LayerKind::Base, walk.clone())) }
            }
            3 => {
                let Some((player, layer)) = preview_layer(world) else { return Ok(false); };
                if layer.state != walk || layer.blend_progress < 1. { return Ok(false); }
                let graph_id = world.get::<AnimationGraphHandle>(player).unwrap().0.id();
                let playing = samples(world, player, world.resource::<Assets<AnimationGraph>>().get(graph_id).unwrap()).unwrap_or_default();
                let [sample] = playing.as_slice() else { return Ok(false); };
                run.player.walk = Some(sample.clip);
                run.player.clock = (world.resource::<Time<Real>>().elapsed_secs_f64(), sample.time);
                run.author_toolbars = author_toolbars(world);
                run.baseline = Some(proof(world)?);
                true
            }
            4 if index == 4 => select(world, run, window, Action::Mix(kind, id.clone())),
            5 if index == 4 => select(world, run, window, Action::PlayMembers),
            6 if index == 4 => action(world, run, window, Action::PreviewInputs),
            7 if index == 4 => field(world, Field::TestValue("speed".into()), "3"),
            8 if index == 4 => action(world, run, window, Action::Confirm),
            4 => { modifier(world, window, true); true }
            5 => select(world, run, window, Action::LayerPlayback(LayerKind::Base, attack.clone())),
            6 => { modifier(world, window, false); true }
            7 | 8 => true,
            9 => {
                if !status(world).is_some_and(|status| status.overlays.iter().any(|member| member.state == attack)) { return Ok(false); }
                if index == 4 && (!status(world).is_some_and(|s| s.blend_samples.iter().any(|p| p.value == 3. && p.weight == 0.25))
                    || !active_rules_text(world).is_some_and(|text| text.contains("75.0%") && text.contains("25.0%"))) {
                    return Ok(false);
                }
                let Some((player, _)) = preview_layer(world) else { return Ok(false); };
                let graph_id = world.get::<AnimationGraphHandle>(player).unwrap().0.id();
                let playing = samples(world, player, world.resource::<Assets<AnimationGraph>>().get(graph_id).unwrap()).unwrap_or_default();
                verify_members(world, run, player, graph_id, index, &playing)?;
                if !status(world).is_some_and(|status| status.active_mixing_rules == [id.clone()])
                    || !active_rules_text(world).is_some_and(|text| text.contains(NAMES[index])) { return Ok(false); }
                run.checks.insert("active_mixing_feedback".into(), json!(true));
                let walk_sample = playing.iter().find(|sample| Some(sample.clip) == run.player.walk).ok_or("混合规则丢失行走")?;
                if !clock_advanced(run.player.clock, world.resource::<Time<Real>>().elapsed_secs_f64(), walk_sample) { return Err("Ctrl 加入播放重置了行走时间".into()); }
                if !playback_icon_is(world, &walk, "■", view::STOP_ICON_COLOR) || !playback_icon_is(world, &attack, "■", view::STOP_ICON_COLOR) { return Ok(false); }
                if author_toolbars(world) != run.author_toolbars || !verify_toolbars(world)? { return Err("滚动移动了固定操作栏".into()); }
                unchanged(world, run)?;
                run.checks.insert(["split", "weighted", "additive", "custom", "linear_space"][index].into(), json!(true));
                run.checks.insert("ctrl_add_preserves_time".into(), json!(true));
                run.checks.insert("fixed_toolbars_while_scrolling".into(), json!(true));
                group_screenshot(world, run, &index.to_string())?
            }
            10 => select(world, run, window, Action::LayerPlayback(LayerKind::Base, attack.clone())),
            _ => {
                if !status(world).is_some_and(|status| status.overlays.is_empty()) || seconds(world, &attack).is_some() { return Ok(false); }
                if !status(world).is_some_and(|status| status.active_mixing_rules.is_empty())
                    || !active_rules_text(world).is_some_and(|text| text.contains("混合规则：无")) { return Ok(false); }
                run.checks.insert("inactive_mixing_feedback".into(), json!(true));
                if !playback_icon_is(world, &walk, "■", view::STOP_ICON_COLOR) || !playback_icon_is(world, &attack, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
                unchanged(world, run)?;
                run.checks.insert("member_stop".into(), json!(true)); true
            }
        });
    }
    Ok(match case - modes.len() * PLAY_STEPS {
        0 => { modifier(world, window, true); true }
        1 => select(world, run, window, Action::LayerPlayback(LayerKind::Base, attack.clone())),
        2 => { modifier(world, window, false); true }
        3 => {
            let Some(elapsed) = seconds(world, &attack) else { return Ok(false); };
            run.player.held_action = elapsed;
            select(world, run, window, Action::LayerPlayback(LayerKind::Base, walk.clone()))
        }
        4 => {
            if !preview_layer(world).is_some_and(|(_, layer)| layer.state == attack) || seconds(world, &walk).is_some() { return Ok(false); }
            if seconds(world, &attack).is_none_or(|elapsed| elapsed < run.player.held_action) { return Err("停止主体重播了保留的攻击".into()); }
            run.checks.insert("primary_stop_preserves_member".into(), json!(true));
            select(world, run, window, Action::LayerPlayback(LayerKind::Base, attack.clone()))
        }
        5 => {
            if world.resource::<Studio>().playing || status(world).is_none_or(|status| !status.members.is_empty()) { return Ok(false); }
            if !playback_icon_is(world, &attack, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
            group_screenshot(world, run, "stopped")?
        }
        6 => select(world, run, window, Action::LayerPlayback(LayerKind::Base, walk.clone())),
        7 => {
            if seconds(world, &walk).is_none() { return Ok(false); }
            if seconds(world, &walk).unwrap() > 0.3 { return Err("停止后重播未从头开始".into()); }
            run.checks.insert("state_restart".into(), json!(true));
            if proof(world)?.dirty { global_action(world, run, window, EditorAction::Save) } else { true }
        }
        8 => {
            if proof(world)?.dirty { return Ok(false); }
            run.checks.insert("saved".into(), json!(true));
            run.checks.insert("rule_priority".into(), json!(true));
            run.baseline = Some(proof(world)?); true
        }
        9 => action(world, run, window, Action::MixFilter(MixFilter::All)),
        10 => {
            if listed_rule_ids(world, true).len() != NAMES.len() { return Ok(false); }
            action(world, run, window, Action::MixFilter(MixFilter::Contains))
        }
        11 => {
            if listed_rule_ids(world, true).len() != NAMES.len() { return Ok(false); }
            let idle = state_id(world, "待机").ok_or("夹具缺少待机")?;
            action(world, run, window, Action::State(LayerKind::Base, idle))
        }
        12 => {
            if !listed_rule_ids(world, true).is_empty() { return Ok(false); }
            run.checks.insert("mix_filter_contains_empty".into(), json!(true));
            action(world, run, window, Action::MixFilter(MixFilter::All))
        }
        13 => {
            if listed_rule_ids(world, true).len() != NAMES.len() { return Ok(false); }
            run.checks.insert("mix_filter_all".into(), json!(true));
            action(world, run, window, Action::State(LayerKind::Base, attack.clone()))
        }
        14 => action(world, run, window, Action::MixFilter(MixFilter::Contains)),
        15 => {
            if listed_rule_ids(world, true).len() != NAMES.len() - 1 { return Ok(false); } // 一维移动不含攻击。
            let rule = authored(world, 0).ok_or("混合规则缺失")?;
            let action = Action::Mix(rule.layer, rule.id.clone());
            select(world, run, window, action)
        }
        16 => {
            if world.resource::<Studio>().filter_state.as_ref() != Some(&(LayerKind::Base, attack.clone())) { return Ok(false); }
            unchanged(world, run)?;
            run.checks.insert("mix_filter_contains_stable".into(), json!(true));
            group_screenshot(world, run, "filter-contains")?
        }
        17 => action(world, run, window, Action::MixFilter(MixFilter::All)),
        _ => return capture(world, run),
    })
}
