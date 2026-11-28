//! 多选建组、成员配置、保存重开与实际播放器验收。
use super::{player::*, *};
use bevy::input::{ButtonState, keyboard::Key, mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase};
use feathrise_scene::character_animation::{GroupBlend, GroupMask, StateGroup};
const NAMES: [&str; 4] = ["上下身组合", "全身权重组合", "加法组合", "自定义骨骼组合"];
const AUTHOR_STEPS: usize = 18;

fn select(world: &mut World, run: &mut Run, window: Entity, action: Action) -> bool {
    let Some(target) = visible(world, |candidate: &Action| *candidate == action) else { return false; };
    let mut ancestor = world.get::<ChildOf>(target).map(ChildOf::parent);
    while let Some(entity) = ancestor {
        if world.get::<view::ListScroll>(entity).is_some() {
            if let Some((bounds, viewport)) = ui_bounds(world, target).zip(ui_bounds(world, entity))
                && !contains_bounds(viewport, bounds) {
                move_cursor(world, window, viewport.center().as_dvec2());
                crate::standalone::validation_fixture::window_event(world, MouseWheel { window,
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
    crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft,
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
        7 => select(world, run, window, Action::MemberMask(1, match index { 1 => GroupMask::FullBody, 3 => custom(), _ => GroupMask::UpperBody })),
        8 => field(world, Field::MemberWeight(0), if index == 1 { "63" } else { "100" }),
        9 => field(world, Field::MemberWeight(1), if matches!(index, 1 | 2) { "37" } else { "100" }),
        10 => select(world, run, window, Action::MemberBlend(1, if index == 2 { GroupBlend::Add } else { GroupBlend::Blend })),
        11 | 12 if index == 3 => {
            let spine = world.query::<&Name>().iter(world).find(|name| name.as_str().rsplit(':').next() == Some("Spine"))
                .ok_or("自定义骨骼夹具缺少脊柱")?.as_str().to_owned();
            field(world, Field::MemberBones(stage - 11), &spine)
        }
        13 if index == 3 => select(world, run, window, Action::MemberInvert(0)),
        14 if index == 0 => select(world, run, window, Action::ToggleInitial),
        15 => {
            unchanged(world, run)?;
            if !verify_form(world)? { return Ok(false); }
            if index == 0 { screenshot(world, run, "controller-group-dialog.png")? }
            else if index == 3 { screenshot(world, run, "controller-group-custom-dialog.png")? }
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
    let walk = playing.iter().find(|sample| Some(sample.clip) == run.player.walk).ok_or("组内缺少实际行走取样")?;
    let attack = playing.iter().find(|sample| Some(sample.clip) != run.player.walk).ok_or("组内缺少实际攻击取样")?;
    if playing.len() != 2 { return Err(format!("组内多出其他目标取样：{}", playing.len())); }
    let expected = if index == 1 { [0.63, 0.37] } else if index == 2 { [1., 0.37] } else { [1., 1.] };
    if [walk.weight, attack.weight].iter().zip(expected).any(|(actual, expected)| (*actual - expected).abs() > 0.001) { return Err("实际成员权重不符".into()); }
    let (arm, _) = bone(world, player, "RightForeArm").ok_or("模型缺少前臂")?;
    let (leg, _) = bone(world, player, "LeftUpLeg").ok_or("模型缺少大腿")?;
    let graph = world.resource::<Assets<AnimationGraph>>().get(graph_id).unwrap();
    let allows = |sample: &Sample, bone| graph.mask_groups.get(&bone).copied().unwrap_or_default() & sample.mask == 0;
    let actual = [allows(walk, arm), allows(walk, leg), allows(attack, arm), allows(attack, leg)];
    let expected = match index { 0 | 3 => [false, true, true, false], 1 => [true; 4], _ => [true, true, true, false] };
    if actual != expected { return Err(format!("组成员实际骨骼范围不符：{actual:?}")); }
    if index == 2 && !matches!(graph[graph.root].node_type, AnimationNodeType::Add) { return Err("加法方案未采用 Bevy Add 节点".into()); }
    let rig = world.resource::<ControllerPreviewRequest>().rig.ok_or("没有预览实例")?;
    if !world.get::<ControllerStatus>(rig).is_some_and(|status| status.overlays.is_empty()) { return Err("组播放混入临时多目标输入".into()); }
    Ok(())
}
fn group_screenshot(world: &mut World, run: &mut Run, name: &str) -> Result<bool, String> {
    // 两个进程保留各自的原始截图，重开验收不能覆盖创作阶段证据。
    let prefix = if run.phase == "composition-reopen" { "reopen-" } else { "" };
    screenshot(world, run, &format!("controller-group-{prefix}{name}.png"))
}
pub(super) fn step(world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path) -> Result<bool, String> {
    let Some(stage) = run.stage.checked_sub(1) else { world.write_message(OpenManagedFile { path: assets.join(DOCUMENT) }); return Ok(true); };
    if !ready_document(world, DOCUMENT) { return Ok(false); }
    let walk = state_id(world, "行走").ok_or("夹具缺少行走")?;
    let attack = state_id(world, ATTACK).ok_or("夹具缺少攻击")?;
    let author_steps = if run.phase == "composition" { AUTHOR_STEPS * NAMES.len() } else { 0 };
    if stage < author_steps { return author(world, run, window, stage / AUTHOR_STEPS, stage % AUTHOR_STEPS, &walk, &attack); }
    let stage = stage - author_steps;
    if stage == 0 {
        for index in 0..NAMES.len() { if authored(world, index).is_none_or(|group| group.members.len() != 2) { return Err("组成员没有保存或重开后丢失".into()); } }
        run.checks.insert("authored_modes".into(), json!(true));
        return Ok(run.phase != "composition" || global_action(world, run, window, EditorAction::Save));
    }
    if proof(world)?.dirty { return Ok(false); }
    if stage == 1 {
        run.baseline = Some(proof(world)?); run.author_toolbars = author_toolbars(world);
        run.checks.insert("saved".into(), json!(true));
        return Ok(select(world, run, window, Action::LayerPlayback(LayerKind::Base, walk.clone())));
    }
    let Some((player, layer)) = preview_layer(world) else { return Ok(false); };
    let current = layer.state.clone(); let complete = layer.blend_progress >= 1.;
    let graph_id = world.get::<AnimationGraphHandle>(player).ok_or("没有实际动画图")?.0.id();
    let playing = world.resource::<Assets<AnimationGraph>>().get(graph_id).and_then(|graph| samples(world, player, graph)).ok_or("没有实际取样回执")?;
    let now = world.resource::<Time<Real>>().elapsed_secs_f64();
    if run.player.walk.is_none() {
        if current != walk || !complete { return Ok(false); }
        let [sample] = playing.as_slice() else { return Ok(false); };
        run.player.walk = Some(sample.clip); run.player.graph = Some(graph_id);
    }
    let case_step = stage - 2;
    if case_step < NAMES.len() * 4 {
        let index = case_step / 4; let group = authored(world, index).unwrap().id.clone();
        return match case_step % 4 {
            0 => Ok(select(world, run, window, Action::LayerPlayback(LayerKind::Base, group))),
            1 => {
                if current != group || !complete { return Ok(false); }
                verify_members(world, run, player, graph_id, index, &playing)?;
                // 等待真实行内反馈采用新目标，再截图，不能保存切换前一帧的绿色播放图标。
                if !playback_icon_is(world, &group, "■", view::STOP_ICON_COLOR)
                    || !playback_icon_is(world, &walk, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
                run.checks.insert(["split", "weighted", "additive", "custom"][index].into(), json!(true));
                if author_toolbars(world) != run.author_toolbars || !verify_toolbars(world)? { return Err("滚动改变了固定操作栏".into()); }
                run.checks.insert("fixed_toolbars_while_scrolling".into(), json!(true));
                group_screenshot(world, run, &index.to_string())
            }
            2 => Ok(select(world, run, window, Action::LayerPlayback(LayerKind::Base, walk.clone()))),
            _ => {
                if current != walk || !complete { return Ok(false); }
                if playing.len() != 1 || Some(playing[0].clip) != run.player.walk { return Err("组切到状态后仍残留其他成员".into()); }
                run.checks.insert("exclusive_target_switch".into(), json!(true)); Ok(true)
            }
        };
    }
    let group = authored(world, 0).unwrap().id.clone();
    Ok(match case_step - NAMES.len() * 4 {
        0 => select(world, run, window, Action::LayerPlayback(LayerKind::Base, group.clone())),
        1 => {
            if current != group || playing.len() != 2 { return Ok(false); }
            if run.player.clock.0 == 0. { run.player.clock.0 = now; }
            if now - run.player.clock.0 < 0.3 { return Ok(false); }
            run.player.held_action = playing[0].time;
            select(world, run, window, Action::LayerPlayback(LayerKind::Base, group.clone()))
        }
        2 => {
            if world.resource::<Studio>().playing || !playing.is_empty()
                || !playback_icon_is(world, &group, "▶", view::PLAY_ICON_COLOR) { return Ok(false); }
            run.checks.insert("group_stop".into(), json!(true)); group_screenshot(world, run, "stopped")?
        }
        3 => select(world, run, window, Action::LayerPlayback(LayerKind::Base, group.clone())),
        4 => {
            if current != group || playing.len() != 2 { return Ok(false); }
            if playing.iter().any(|sample| sample.time >= run.player.held_action) { return Err("组重播没有从头开始".into()); }
            run.checks.insert("group_restart".into(), json!(true)); unchanged(world, run)?; true
        }
        _ => return capture(world, run),
    })
}
