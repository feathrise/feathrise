//! 多选建组、成员配置、保存重开与实际播放器验收。

pub(super) mod graph;

use super::{player::*, *};
use bevy::input::{ButtonState, keyboard::Key, mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase};
use feathrise_character::character_animation::{GroupBlend, GroupMask, StateGroup};
const NAMES: [&str; 5] = ["上下身组合", "全身权重组合", "加法组合", "自定义骨骼组合", "一维移动"];
const AUTHOR_STEPS: usize = 18;
const PLAY_STEPS: usize = 12;

fn scroll(world: &mut World, window: Entity, viewport: Rect, lines: f32) {
    move_cursor(world, window, viewport.center().as_dvec2());
    feathrise_editor_file_manager_model::validation::window_event(world, MouseWheel {
        window, unit: MouseScrollUnit::Line, x: 0., y: lines, phase: TouchPhase::Moved,
    });
}

fn select(world: &mut World, run: &mut Run, window: Entity, action: Action) -> bool {
    let Some(target) = visible(world, |candidate: &Action| *candidate == action) else { return false; };
    let mut ancestor = world.get::<ChildOf>(target).map(ChildOf::parent);
    while let Some(entity) = ancestor {
        if world.get::<view::ListScroll>(entity).is_some() {
            if let Some((bounds, viewport)) = ui_bounds(world, target).zip(ui_bounds(world, entity))
                // 八方向走跑的规则卡可能高于滚动区；此时只要求真正点击的中心可见。
                && !contains_bounds(viewport, bounds)
                && !(bounds.height() > viewport.height() && viewport.contains(bounds.center())) {
                scroll(world, window, viewport, if bounds.center().y < viewport.center().y { 3. } else { -3. });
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
            if !verify_form(world, 2)? { return Ok(false); }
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
fn verify_form(world: &mut World, members: usize) -> Result<bool, String> {
    let cards: Vec<_> = world.query_filtered::<Entity, With<view::GroupMemberCard>>().iter(world).collect();
    if cards.len() != members { return Ok(false); }
    for card in cards {
        let Some(bounds) = ui_bounds(world, card) else { return Ok(false); };
        let mut previous = bounds.min.y;
        for child in world.get::<Children>(card).ok_or("组成员表单没有控件")?.iter() {
            let Some(rect) = ui_bounds(world, child) else { return Ok(false); };
            if !contains_bounds(bounds, rect) || rect.min.y < previous - 0.5 {
                return Err("组成员表单控件相互遮挡或超出卡片".into());
            }
            previous = rect.max.y;
            // 兼顾旧的单列字段和速度/方向、左右脚双列字段。逐个核对标签、输入框以及同排间距。
            let mut right = rect.min.x;
            let nested = world.get::<Children>(child).into_iter().flat_map(|children| children.iter());
            for wrapper in std::iter::once(child).chain(nested) {
                let Some(items) = world.get::<Children>(wrapper) else { continue; };
                if !items.iter().any(|entity| world.get::<Field>(entity).is_some()) { continue; }
                let Some(box_rect) = ui_bounds(world, wrapper) else { return Ok(false); };
                if box_rect.min.x < right - 0.5 || !contains_bounds(rect, box_rect)
                    || items.iter().any(|entity| ui_bounds(world, entity).is_none_or(|r| !contains_bounds(box_rect, r))) {
                    return Err("组成员字段重叠、越界或输入框高度不足".into());
                }
                right = box_rect.max.x;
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

// 图和二维规则必须经过相同的全局历史与保存回执，不能靠重写夹具模拟重开。
#[derive(Default)]
pub(super) struct MixHistory {
    accepted: Option<Arc<str>>,
    submitted: Option<u64>,
}

fn history(world: &mut World, run: &mut Run, window: Entity, stage: usize, present: bool) -> Result<bool, String> {
    let expect_rule = stage != 1; // 仅撤销完成后应回到编辑前的定义。
    if world.resource::<DocumentState>().json.exit_pending() || present != expect_rule { return Ok(false); }
    let before = run.baseline.as_ref().ok_or("缺少编辑前的控制器正文")?;
    Ok(match stage {
        0 => {
            let committed = proof(world)?;
            if !committed.dirty || committed.history != (before.history.0 + 1, 0) || committed.source == before.source {
                return Err("混合规则的完整修改没有形成一笔历史".into());
            }
            run.history.accepted = Some(committed.source);
            global_action(world, run, window, EditorAction::Undo)
        }
        1 => {
            let undone = proof(world)?;
            if undone.source != before.source || undone.dirty != before.dirty || undone.history != (before.history.0, 1) {
                return Err("一次撤销没有还原修改前的完整文档".into());
            }
            global_action(world, run, window, EditorAction::Redo)
        }
        2 => {
            let doc = world.resource::<DocumentState>().current().ok_or("控制器文档已关闭")?;
            if Some(&doc.source) != run.history.accepted.as_ref() || !doc.dirty() {
                return Err("重做后控制器正文或脏状态不符".into());
            }
            run.history.submitted = Some(doc.content_revision());
            global_action(world, run, window, EditorAction::Save)
        }
        3 => {
            let doc = world.resource::<DocumentState>().current().ok_or("控制器文档已关闭")?;
            if doc.dirty() { return Ok(false); }
            if run.history.submitted != Some(doc.saved_revision) || Some(&doc.source) != run.history.accepted.as_ref() {
                return Err("保存回执不属于本次重做后的正文".into());
            }
            run.checks.insert(format!("{}_history", run.phase), json!(true));
            run.checks.insert("saved_content_revision".into(), json!(doc.saved_revision));
            true
        }
        _ => unreachable!(),
    })
}

fn solo_clip(world: &World, state: &str) -> Result<Option<AssetId<AnimationClip>>, String> {
    let Some((player, layer)) = preview_layer(world) else { return Ok(None); };
    if layer.state != state || layer.blend_progress < 1. { return Ok(None); }
    let graph = world.get::<AnimationGraphHandle>(player).ok_or("独播缺少动画图")?;
    let graph = world.resource::<Assets<AnimationGraph>>().get(&graph.0).ok_or("独播图未采用")?;
    let Some(playing) = samples(world, player, graph) else { return Ok(None); };
    let [sample] = playing.as_slice() else { return Ok(None); };
    if sample.duration <= 0. || !sample.duration.is_finite() { return Err("独播片段时长无效".into()); }
    Ok(Some(sample.clip))
}

// 同一窗口新建八方向走跑，在保存和独立重开两个阶段核对真实播放节点。
pub(super) mod directional {
    use super::*;
    use feathrise_editor_file_manager_model::validation::key_state;

    const TITLE_2D: &str = "八方向走跑";
    const AUTHOR: usize = 13;
    const HEADING: &str = "p15_heading";

    #[derive(Default)]
    pub(in crate::validation) struct Proof {
        clips: [Option<AssetId<AnimationClip>>; 2],
        support: [bool; 2],
    }

    fn rule(world: &World) -> Option<(usize, &StateGroup)> {
        world.resource::<Studio>().definition.as_ref()?.groups.iter().enumerate()
            .find(|(_, group)| group.layer == LayerKind::Base && group.name == TITLE_2D)
    }

    fn configure(world: &mut World) -> bool {
        // 错开各方向的落脚点，让同一实际片段按不同局部时间取样，跑步还覆盖跨零的标记。
        let mut ready = field(world, Field::Name, TITLE_2D);
        ready &= field(world, Field::AxisParameter, "speed");
        ready &= field(world, Field::DirectionParameter, HEADING);
        ready &= field(world, Field::SyncGroup, "gait");
        for i in 0..16 {
            let left = i as f32 / 16.;
            let right = (left + if i < 8 { 0.5 } else { 0.375 }).fract();
            ready &= field(world, Field::AxisThreshold(i), if i < 8 { "2" } else { "6" });
            ready &= field(world, Field::AxisDegrees(i), &((i % 8) * 45).to_string());
            ready &= field(world, Field::LeftFoot(i), &left.to_string());
            ready &= field(world, Field::RightFoot(i), &right.to_string());
        }
        ready
    }

    fn author(world: &mut World, run: &mut Run, window: Entity, stage: usize) -> Result<bool, String> {
        if stage >= 9 {
            let present = rule(world).is_some();
            return history(world, run, window, stage - 9, present);
        }
        Ok(match stage {
            0 => select(world, run, window, Action::State(LayerKind::Base, "p15-0".into())),
            1 => { key_state(world, window, KeyCode::ShiftLeft, Key::Shift, ButtonState::Pressed); true }
            2 => select(world, run, window, Action::State(LayerKind::Base, "p15-15".into())),
            3 => {
                key_state(world, window, KeyCode::ShiftLeft, Key::Shift, ButtonState::Released);
                if world.resource::<Studio>().selected_states.len() != 16 {
                    return Err("未选中两圈八方向状态".into());
                }
                run.baseline = Some(proof(world)?);
                true
            }
            4 => action(world, run, window, Action::AddToGroup),
            5 => select(world, run, window, Action::DirectionalBlend),
            6 => configure(world),
            7 => unchanged(world, run)? && verify_form(world, 16)?
                && screenshot(world, run, "controller-directional-dialog.png")?,
            8 => action(world, run, window, Action::Confirm),
            _ => unreachable!(),
        })
    }

    type Probe = (f32, f32, &'static [(usize, f32)]);
    const SEAM: &[(usize, f32)] = &[(0, 0.375), (7, 0.375), (8, 0.125), (15, 0.125)];
    const CASES: &[Probe] = &[
        (2., 0., &[(0, 1.)]), (2., 45., &[(1, 1.)]), (2., 90., &[(2, 1.)]), (2., 135., &[(3, 1.)]),
        (2., 180., &[(4, 1.)]), (2., -180., &[(4, 1.)]), (2., -135., &[(5, 1.)]),
        (2., -90., &[(6, 1.)]), (2., -45., &[(7, 1.)]), (6., 0., &[(8, 1.)]),
        (3., 337.5, SEAM), (3., -22.5, SEAM),
    ];

    fn observe(world: &mut World, run: &mut Run, case: usize) -> Result<bool, String> {
        let (speed, heading, expected) = CASES[case];
        let Some(label) = active_rules_text(world) else { return Ok(false); };
        if !label.contains(TITLE_2D) || !label.contains(HEADING) { return Ok(false); }
        let Some((player, _)) = preview_layer(world) else { return Ok(false); };
        let (arm, _) = bone(world, player, "RightForeArm").ok_or("二维夹具缺少前臂")?;
        let (leg, _) = bone(world, player, "LeftUpLeg").ok_or("二维夹具缺少大腿")?;
        let Some(status) = status(world) else { return Ok(false); };
        let (index, group) = rule(world).ok_or("二维规则已失效")?;
        let points = &status.blend_samples;
        if status.active_mixing_rule_indices != [index] || points.is_empty()
            || points.iter().any(|p| p.rule != index || p.value != speed || p.direction_degrees != Some(heading)) {
            return Ok(false);
        }
        let phase = points[0].support_phase.filter(|p| (0.0..1.0).contains(p)).ok_or("二维回执没有有效支撑相位")?;
        let regions: std::collections::BTreeSet<_> = points.iter().map(|p| p.region).collect();
        for region in regions {
            let mut local: Vec<_> = points.iter().filter(|p| p.region == region).collect();
            local.sort_unstable_by_key(|p| p.member);
            if local.len() != expected.len() || local.iter().zip(expected).any(|(p, &(i, w))| {
                p.member != i || p.support_phase != Some(phase) || !p.weight.is_finite() || (p.weight - w).abs() > 0.001
            }) { return Err(format!("速度 {speed} 方向 {heading} 区域 {region} 权重或相位不符：{local:?}")); }
        }
        let graph_id = world.get::<AnimationGraphHandle>(player).ok_or("预览缺少动画图")?.0.id();
        let graph = world.resource::<Assets<AnimationGraph>>().get(graph_id).ok_or("二维动画图未登记")?;
        let playing = samples(world, player, graph).ok_or("实际二维播放节点缺失")?;
        let mut measured = Vec::new();
        for bone in [arm, leg] {
            let mask = graph.mask_groups.get(&bone).copied().unwrap_or_default();
            let mut visible: Vec<_> = playing.iter().filter(|p| p.mask & mask == 0).collect();
            for &(i, weight) in expected {
                let id = &group.members[i].state;
                let seconds = seconds(world, id).ok_or("二维成员没有实际时钟")?;
                // 两圈左右脚间隔分别为 1/2、3/8，从共同支撑相位换算预期的片段内位置。
                let split = if i < 8 { 0.5 } else { 0.375 };
                let local = i as f32 / 16. + if phase < 0.5 { phase * 2. * split }
                    else { split + (phase * 2. - 1.) * (1. - split) };
                let found = visible.iter().position(|p| {
                    let error = (p.time / p.duration - local).rem_euclid(1.);
                    Some(p.clip) == run.directional.clips[i / 8] && p.duration > 0.
                        && (p.weight - weight).abs() < 0.001 && error.min(1. - error) < 0.001
                        && (p.time - seconds.rem_euclid(p.duration)).abs() < 0.001
                }).ok_or_else(|| format!("{id} 的实际片段、权重或支撑相位与回执不符"))?;
                let p = visible.swap_remove(found);
                measured.push(json!([i, p.weight, p.time, p.duration]));
            }
            if !visible.is_empty() { return Err("二维混合留下多余的部位贡献".into()); }
        }
        if case + 1 == CASES.len() {
            let side = usize::from(phase >= 0.5);
            let labels = [["左脚支撑", "Left support"], ["右脚支撑", "Right support"]];
            // 实际播放和右栏可能相差一个调度阶段。等最后一次负角输入、支撑脚和四项贡献同时可见再截图。
            if !label.contains(&format!("{HEADING}={heading}°"))
                || !labels[side].iter().any(|word| label.contains(*word)) { return Ok(false); }
            if label.matches(HEADING).count() != 1 || label.matches("37.5%").count() != 2
                || label.matches("12.5%").count() != 2 {
                return Err(format!("方向输入重复或权重显示不完整：{label}"));
            }
            let Some(text) = visible(world, |_: &view::ActiveRules| true) else { return Ok(false); };
            let parent = world.get::<ChildOf>(text).ok_or("生效规则缺少滚动区")?.parent();
            let (Some(area), Some(content)) = (ui_bounds(world, parent), ui_bounds(world, text)) else { return Ok(false); };
            if !contains_bounds(area, content) {
                return Err(format!("八方向走跑的四个权重未能完整显示：{area:?} / {content:?}"));
            }
            run.directional.support[side] = true;
            run.checks.insert(format!("seam_support_{side}"), json!({"phase":phase, "samples":measured}));
            if !run.directional.support.iter().all(|seen| *seen) { return Ok(false); }
            let file = format!("controller-{}-seam.png", run.phase);
            if !screenshot(world, run, &file)? { return Ok(false); }
            for key in ["directional_ring", "directional_seam", "support_motion", "directional_feedback"] {
                run.checks.insert(key.into(), json!(true));
            }
        }
        Ok(true)
    }

    pub(in crate::validation) fn step(
        world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path,
    ) -> Result<bool, String> {
        let Some(stage) = run.stage.checked_sub(1) else {
            world.write_message(OpenManagedFile { path: assets.join(DOCUMENT) });
            return Ok(true);
        };
        if !ready_document(world, DOCUMENT) { return Ok(false); }
        let author_steps = if run.phase == "directional" { AUTHOR } else { 0 };
        if stage < author_steps { return author(world, run, window, stage); }
        let stage = stage - author_steps;
        let (_, group) = rule(world).ok_or("保存或重开后没有八方向走跑")?;
        let id = group.id.clone();
        if group.members.len() != 16 { return Err("二维规则的成员数发生变化".into()); }
        if stage == 0 {
            let doc = world.resource::<DocumentState>().current().unwrap();
            if doc.dirty() { return Err("二维文档没有停在已保存版本".into()); }
            let digest: String = doc.disk.digest.iter().map(|byte| format!("{byte:02x}")).collect();
            run.checks.insert("directional_id".into(), json!(id));
            run.checks.insert("disk_sha256".into(), json!(digest));
            run.baseline = Some(proof(world)?);
            return Ok(action(world, run, window, Action::RuleKind(RuleKind::Mixing)));
        }
        unchanged(world, run)?;
        // 独播两段原始状态实际绑定的片段，避免只拿控制器自己的回执证明控制器输出正确。
        if (1..=4).contains(&stage) {
            let ring = (stage - 1) / 2;
            let state = format!("p15-{}", ring * 8);
            if stage % 2 == 1 {
                return Ok(select(world, run, window, Action::LayerPlayback(LayerKind::Base, state)));
            }
            let Some(clip) = solo_clip(world, &state)? else { return Ok(false); };
            run.directional.clips[ring] = Some(clip);
            if ring == 1 && run.directional.clips[0] == run.directional.clips[1] {
                return Err("走跑夹具需要两段可以独立识别的动作".into());
            }
            return Ok(true);
        }
        Ok(match stage {
            5 => select(world, run, window, Action::Mix(LayerKind::Base, id)),
            6 => action(world, run, window, Action::EditRule),
            7 => {
                let Some(Dialog::Group(draft)) = &world.resource::<Studio>().dialog else { return Ok(false); };
                if draft.mode != crate::BlendMode::Directional || draft.parameter != "speed"
                    || draft.direction_parameter != HEADING || draft.sync_group != "gait" || draft.members.len() != 16
                    || draft.members.iter().enumerate().any(|(i, member)| {
                        let left = i as f32 / 16.;
                        let right = (left + if i < 8 { 0.5 } else { 0.375 }).fract();
                        member.threshold.parse::<f32>().ok() != Some(if i < 8 { 2. } else { 6. })
                            || member.degrees.parse::<f32>().ok() != Some(((i % 8) * 45) as f32)
                            || member.left_foot.parse::<f32>().ok() != Some(left)
                            || member.right_foot.parse::<f32>().ok() != Some(right)
                    })
                { return Err("重新编辑未回显速度、方向、同步组或落脚标记".into()); }
                verify_form(world, 16)? && action(world, run, window, Action::Cancel)
            }
            8 => action(world, run, window, Action::PlayMembers),
            _ => {
                let case = (stage - 9) / 4;
                let Some(&(speed, heading, _)) = CASES.get(case) else {
                    run.checks.insert("preview_unchanged".into(), json!(true));
                    return capture(world, run);
                };
                match (stage - 9) % 4 {
                    0 => action(world, run, window, Action::PreviewInputs),
                    1 => field(world, Field::TestValue("speed".into()), &speed.to_string())
                        && field(world, Field::TestValue(HEADING.into()), &heading.to_string()),
                    2 => action(world, run, window, Action::Confirm),
                    _ => observe(world, run, case)?,
                }
            }
        })
    }
}
