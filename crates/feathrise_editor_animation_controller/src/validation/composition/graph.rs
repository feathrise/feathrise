//! 原弹框的端口拖放、保存和独立重开。直接核对 Bevy 播放节点与骨骼，不把规则命中当成图求值。
use super::*;
use crate::graph::GraphAction as G;
use feathrise_editor_file_manager_model::validation::mouse;
use feathrise_character::character_animation::{BlendGraph, BlendLink, BlendOp, BlendPort};

const FILE: &str = "混合图验收.animation_controller.json";
const STATES: [&str; 3] = ["move", "slash", "breath"];
const AUTHOR: usize = 22;

#[derive(Default)]
pub(in crate::validation) struct Proof {
    clips: [Option<AssetId<AnimationClip>>; 3],
    pose: Option<[Quat; 3]>,
}

fn active_graph(world: &World) -> Option<&BlendGraph> {
    let Dialog::Group(draft) = world.resource::<Studio>().dialog.as_ref()? else { return None; };
    draft.graph.active()
}

fn output(world: &World) -> Option<&BlendGraph> {
    let doc = world.resource::<Studio>().definition.as_ref()?;
    doc.blend_graph(doc.group(LayerKind::Base, "ensemble")?)
}

fn port_position(world: &mut World, id: &str, port: Option<BlendPort>) -> Option<Vec2> {
    let entity = visible(world, |p: &view::GraphPort| p.0 == id && p.1 == port)?;
    Some(ui_bounds(world, entity)?.center())
}

/// 先滚动原弹框，再分帧发送位置与鼠标事件。不可见的输入端口不能接线。
fn wire(world: &mut World, run: &mut Run, window: Entity, stage: usize) -> Result<bool, String> {
    let Some(graph) = active_graph(world) else { return Ok(false); };
    let id = |op: BlendOp| graph.nodes.iter().find(|n| n.op == op).map(|n| n.id.clone()).ok_or("找不到新建的图节点");
    // 裁剪区松开不捕获文本，第一次有效改接时系数才进入草稿。
    let add = graph.nodes.iter().find(|n| matches!(n.op, BlendOp::Mix { blend: GroupBlend::Add, .. }))
        .ok_or("缺少加法节点")?.id.clone();
    let (from, to, port) = match stage {
        9 | 15 => (id(BlendOp::Member { layer: LayerKind::Base, state: "breath".into() })?, add,
            if stage == 9 { BlendPort::A } else { BlendPort::B }),
        10 => (add.clone(), add, BlendPort::B),
        11 => (id(BlendOp::Subgraph { graph: "body".into() })?, add, BlendPort::A),
        12 => (add, id(BlendOp::Output)?, BlendPort::Pose),
        _ => unreachable!(),
    };
    let link = BlendLink { from, to, port };
    let phase = run.right.map_or(0, |(_, i)| i);
    if phase == 4 {
        run.right = None;
        if stage == 9 {
            if !graph.links.is_empty() { return Err("松开在裁剪区仍然接线".into()); }
            run.checks.insert("clipped_release".into(), json!(true));
        } else if !graph.links.contains(&link) {
            return Err(format!("原画布没有接入端口 {link:?}"));
        }
        return Ok(true);
    }
    let Some(start) = port_position(world, &link.from, None) else { return Ok(false); };
    let Some(end) = port_position(world, &link.to, Some(port)) else { return Ok(false); };
    let Some(body) = visible(world, |_: &view::DialogBody| true).and_then(|e| ui_bounds(world, e)) else { return Ok(false); };
    if phase == 0 {
        // 将正文上沿移至两端之间。其余连线则让两端都留在可见正文内。
        let lines = if stage == 9 {
            if end.y >= body.min.y - 2. { -1. } else if start.y <= body.min.y + 2. { 1. } else { 0. }
        } else if start.y.min(end.y) < body.min.y + 8. { 1. }
          else if start.y.max(end.y) > body.max.y - 8. { -1. } else { 0. };
        if lines != 0. { scroll(world, window, body, lines); return Ok(false); }
        if !body.contains(start) || body.contains(end) == (stage == 9) {
            return Err("端口的实际可见范围与拖动场景不符".into());
        }
    }
    let at = if phase < 2 { start } else { end }.as_dvec2();
    move_cursor(world, window, at);
    if phase == 1 { mouse(world, window, ButtonState::Pressed); }
    if phase == 3 { mouse(world, window, ButtonState::Released); }
    run.right = Some((at, phase + 1));
    Ok(false)
}

fn author(world: &mut World, run: &mut Run, window: Entity, stage: usize) -> Result<bool, String> {
    if stage >= 18 {
        let present = output(world).is_some();
        return history(world, run, window, stage - 18, present);
    }
    Ok(match stage {
        0 => {
            run.baseline = Some(proof(world)?);
            action(world, run, window, Action::RuleKind(RuleKind::Mixing))
        }
        1 => select(world, run, window, Action::Mix(LayerKind::Base, "ensemble".into())),
        2 => action(world, run, window, Action::EditRule),
        3 => select(world, run, window, Action::Graph(G::New)),
        4 => field(world, Field::GraphName, "移动挥剑叠加呼吸"),
        5 => select(world, run, window, Action::Graph(G::Subgraph("body".into()))),
        6 => select(world, run, window, Action::Graph(G::Member(LayerKind::Base, "breath".into()))),
        7 => select(world, run, window, Action::Graph(G::Mix(GroupBlend::Add))),
        8 => field(world, Field::GraphFactor, "0.25"),
        9..=12 | 15 => return wire(world, run, window, stage),
        13 | 17 => action(world, run, window, Action::Confirm),
        14 => {
            unchanged(world, run)?;
            let message = &world.resource::<Studio>().notice;
            if !message.contains("图「移动挥剑叠加呼吸」循环引用 叠加 4 → 叠加 4") || active_graph(world).is_none() {
                return Err("自环没有保留可修复草稿或未报告闭环".into());
            }
            // 等弹框实际显示诊断，再在同一份草稿上改接。仅后台校验失败不能证明用户看到了原因。
            let Some(notice) = visible(world, |_: &view::DialogNotice| true) else { return Ok(false); };
            if world.get::<Text>(notice).is_none_or(|label| label.0 != world.resource::<Studio>().notice)
                || !screenshot(world, run, "controller-graph-cycle.png")? { return Ok(false); }
            run.checks.insert("cycle_rejected".into(), json!(true));
            true
        }
        16 => unchanged(world, run)? && screenshot(world, run, "controller-graph-dialog.png")?,
        _ => unreachable!(),
    })
}

fn observe(world: &mut World, run: &mut Run) -> Result<bool, String> {
    let Some((player, layer)) = preview_layer(world) else { return Ok(false); };
    if layer.state != STATES[0] || layer.blend_progress < 1.
        || !status(world).is_some_and(|s| s.active_mixing_rule_indices == [0] && s.overlays.len() == 2) {
        return Ok(false);
    }
    let leg = bone(world, player, "LeftUpLeg").ok_or("缺少移动腿骨")?;
    let arm = bone(world, player, "RightForeArm").ok_or("缺少挥剑前臂")?;
    let spine = bone(world, player, "Spine").ok_or("缺少呼吸脊柱")?;
    let handle = world.get::<AnimationGraphHandle>(player).ok_or("联播缺少动画图")?;
    let graph = world.resource::<Assets<AnimationGraph>>().get(&handle.0).ok_or("联播图尚未采用")?;
    let Some(playing) = samples(world, player, graph) else { return Ok(false); };
    if !matches!(graph[graph.root].node_type, AnimationNodeType::Add) { return Err("未使用原生加法根节点".into()); }
    let mut actual = [[0.; 3]; 3];
    for (row, target) in actual.iter_mut().zip([leg.0, arm.0, spine.0]) {
        let mask = graph.mask_groups.get(&target).copied().unwrap_or_default();
        for p in playing.iter().filter(|p| p.mask & mask == 0) {
            let member = run.graph.clips.iter().position(|clip| *clip == Some(p.clip)).ok_or("出现未独播过的片段")?;
            row[member] += p.weight;
        }
    }
    // 上身两个片段共用遮罩，只有呼吸轨实际驱动脊柱。旧规则呼吸为 1，必须能识别未采用图的旧输出。
    let expected = [[1., 0., 0.], [0., 1., 0.25], [0., 1., 0.25]];
    if actual.iter().flatten().zip(expected.into_iter().flatten()).any(|(a, b)| !a.is_finite() || (*a - b).abs() > 0.001) {
        return Err(format!("实播区域权重 {actual:?} 与图输出 {expected:?} 不符"));
    }
    let pose = [leg.1, arm.1, spine.1];
    if pose.iter().any(|q| !q.is_finite()) { return Err("实际关节旋转无效".into()); }
    let first = *run.graph.pose.get_or_insert(pose);
    let delta = std::array::from_fn::<_, 3, _>(|i| first[i].angle_between(pose[i]).abs());
    if delta.iter().any(|d| !d.is_finite() || *d < 0.002) { return Ok(false); }
    run.checks.insert("graph_weights".into(), json!(actual));
    run.checks.insert("joint_deltas".into(), json!(delta));
    Ok(true)
}

pub(in crate::validation) fn step(
    world: &mut World, run: &mut Run, window: Entity, assets: &std::path::Path,
) -> Result<bool, String> {
    let Some(stage) = run.stage.checked_sub(1) else {
        world.write_message(OpenManagedFile { path: assets.join(FILE) });
        return Ok(true);
    };
    if !ready_document(world, FILE) { return Ok(false); }
    let count = if run.phase == "graph" { AUTHOR } else { 0 };
    if stage < count { return author(world, run, window, stage); }
    let stage = stage - count;
    let root = output(world).ok_or("保存或重开后缺少混合图")?;
    if stage == 0 {
        let doc = world.resource::<DocumentState>().current().ok_or("控制器已关闭")?;
        if doc.dirty() { return Err("混合图文档没有停在保存版本".into()); }
        let digest: String = doc.disk.digest.iter().map(|byte| format!("{byte:02x}")).collect();
        run.checks.insert("graph_id".into(), json!(root.id));
        run.checks.insert("disk_sha256".into(), json!(digest));
        run.baseline = Some(proof(world)?);
        return Ok(action(world, run, window, Action::RuleKind(RuleKind::Mixing)));
    }
    unchanged(world, run)?;
    if (1..=6).contains(&stage) {
        let i = (stage - 1) / 2;
        if stage % 2 == 1 { return Ok(select(world, run, window, Action::LayerPlayback(LayerKind::Base, STATES[i].into()))); }
        let Some(clip) = solo_clip(world, STATES[i])? else { return Ok(false); };
        if run.graph.clips[..i].contains(&Some(clip)) { return Err("独播没有得到三个可区分的真实片段".into()); }
        run.graph.clips[i] = Some(clip);
        return Ok(true);
    }
    Ok(match stage {
        7 => select(world, run, window, Action::Mix(LayerKind::Base, "ensemble".into())),
        8 => action(world, run, window, Action::EditRule),
        9 => {
            if active_graph(world) != Some(root) { return Err("重新编辑时图或端口未回显".into()); }
            action(world, run, window, Action::Cancel)
        }
        10 => action(world, run, window, Action::PlayMembers),
        11 => observe(world, run)?,
        _ => {
            run.checks.insert("preview_unchanged".into(), json!(true));
            return capture(world, run);
        }
    })
}
