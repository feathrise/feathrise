//! 固定权重、一维阈值和速度方向采样共用同一份成员草稿，列表顺序决定区域优先级。

use super::*;
use super::super::{BlendMode, GroupDraft};
use feathrise_character::character_animation::ControllerDefinition;

pub(super) fn render(p: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, draft: &GroupDraft, definition: &ControllerDefinition) {
    if !draft.additions.is_empty() {
        caption(p, h, w.label("新建或加入已有规则", "New or existing rule"), c::TEXT_MUTED);
        p.spawn(row()).with_children(|p| {
            choice_button(p, h, w.label("新建混合规则", "New mixing rule"), Action::GroupDestination(None), !draft.existing);
            for group in &definition.groups {
                choice_button(p, h, &group.name, Action::GroupDestination(Some((group.layer, group.id.clone()))),
                    draft.existing && draft.kind == group.layer && draft.id == group.id);
            }
        });
    }
    field(p, h, w.label("规则名称", "Rule name"), Field::Name, &draft.name);
    super::graph_canvas::render(p, h, w, draft, definition);
    p.spawn(row()).with_children(|p| {
        choice_button(p, h, w.label("固定权重", "Fixed weights"), Action::BlendSpace(false), draft.mode == BlendMode::Fixed);
        choice_button(p, h, w.label("一维混合空间", "1D blend space"), Action::BlendSpace(true), draft.mode == BlendMode::Linear);
        choice_button(p, h, w.label("二维混合空间", "2D blend space"), Action::DirectionalBlend, draft.mode == BlendMode::Directional);
    });
    let sampled = draft.mode != BlendMode::Fixed;
    let directional = draft.mode == BlendMode::Directional;
    if sampled {
        let mut axis = |label: &str, key: Field, value: &str, choose: fn(String) -> Action| {
            field(p, h, label, key, value);
            p.spawn(row()).with_children(|p| {
                for param in definition.parameters.iter().filter(|p| matches!(p.default, Value::Float(_))) {
                    choice_button(p, h, &param.name, choose(param.id.clone()), param.id == value);
                }
            });
        };
        axis(if directional { w.label("速度参数 ID", "Speed parameter ID") } else { w.label("浮点参数 ID", "Float parameter ID") },
            Field::AxisParameter, &draft.parameter, Action::AxisParameter);
        if directional {
            axis(w.label("方向参数 ID", "Direction parameter ID"), Field::DirectionParameter, &draft.direction_parameter, Action::DirectionParameter);
            paragraph(p, h, w.label("速度不小于 0。正前方为 0°，向右为正。同速可配多个方向，零速只需一个待机样本。",
                "Use nonnegative speeds. Forward is 0° and right is positive. Add directions at each speed and only one idle at zero."), c::TEXT_MUTED);
        } else {
            paragraph(p, h, w.label("新参数默认值为 0。在「预览输入」调整数值，按相邻阈值混合，超出范围保持端点。",
                "New parameters default to 0. Preview inputs blend adjacent thresholds and clamp to the end points."), c::TEXT_MUTED);
        }
        field(p, h, w.label("同步组（可选）", "Sync group (optional)"), Field::SyncGroup, &draft.sync_group);
        paragraph(p, h, w.label("同组循环动作按左右落脚对齐。相位从 0 到小于 1，例如 0.1 和 0.6。两项留空的成员独立播放。",
            "Looping clips in a group align at foot contacts. Use phases in [0, 1), e.g. 0.1 and 0.6. Leave both blank to play independently."), c::TEXT_MUTED);
    }
    paragraph(p, h, w.label("以下状态都在播放时自动匹配；部位冲突时列表靠上的规则优先。", "Matches when all members are playing; higher rules take priority per region."), c::TEXT_MUTED);
    for (index, draft) in draft.members.iter().enumerate() {
        let member = &draft.member;
        p.spawn((GroupMemberCard, Node { flex_shrink: 0., padding: UiRect::all(px(10)), ..column() }, BackgroundColor(c::SLOT_BG))).with_children(|p| {
            p.spawn(row()).with_children(|p| {
                heading(p, h, definition.target_name(member.layer, &member.state).unwrap_or(&member.state));
                p.spawn(Node { flex_grow: 1., ..default() });
                link_button(p, h, w.label("移除", "Remove"), Action::RemoveMember(index));
            });
            caption(p, h, w.label("播放部位", "Body region"), c::TEXT_MUTED);
            p.spawn(row()).with_children(|p| {
                for (label, mask) in [(w.label("全身", "Full body"), GroupMask::FullBody),
                    (w.label("上半身", "Upper body"), GroupMask::UpperBody), (w.label("下半身", "Lower body"), GroupMask::LowerBody),
                    (w.label("自定义骨骼", "Custom bones"), GroupMask::Custom { bones: Vec::new(), descendants: true, invert: false })] {
                    let selected = std::mem::discriminant(&member.mask) == std::mem::discriminant(&mask);
                    choice_button(p, h, label, Action::MemberMask(index, mask), selected);
                }
            });
            if let GroupMask::Custom { descendants, invert, .. } = member.mask {
                field(p, h, w.label("骨骼名称或完整路径（分号分隔）", "Bone names or paths (semicolon separated)"), Field::MemberBones(index), &draft.bones);
                toggle(p, h, w, w.label("包含子骨骼", "Include descendants"), descendants, Action::MemberDescendants(index));
                toggle(p, h, w, w.label("反选范围", "Invert region"), invert, Action::MemberInvert(index));
            }
            if sampled {
                // 相邻字段沿用工作台文本框与 Tab 顺序，每组只占一行。
                let pair = || Node { display: Display::Grid, width: percent(100), flex_shrink: 0.,
                    grid_template_columns: vec![RepeatedGridTrack::flex(2, 1.)], column_gap: px(8), ..default() };
                if directional {
                    p.spawn(pair()).with_children(|p| {
                        field(p, h, w.label("速度", "Speed"), Field::AxisThreshold(index), &draft.threshold);
                        field(p, h, w.label("方向（°）", "Direction (°)"), Field::AxisDegrees(index), &draft.degrees);
                    });
                } else {
                    field(p, h, w.label("采样阈值", "Sample threshold"), Field::AxisThreshold(index), &draft.threshold);
                }
                p.spawn(pair()).with_children(|p| {
                    field(p, h, w.label("左脚落地相位", "Left foot contact"), Field::LeftFoot(index), &draft.left_foot);
                    field(p, h, w.label("右脚落地相位", "Right foot contact"), Field::RightFoot(index), &draft.right_foot);
                });
            } else {
                p.spawn(row()).with_children(|p| {
                    caption(p, h, w.label("混合方式", "Mixing"), c::TEXT_MUTED);
                    choice_button(p, h, w.label("权重混合", "Weighted blend"), Action::MemberBlend(index, GroupBlend::Blend), member.blend == GroupBlend::Blend);
                    choice_button(p, h, w.label("加法混合", "Additive blend"), Action::MemberBlend(index, GroupBlend::Add), member.blend == GroupBlend::Add);
                });
                field(p, h, w.label("权重（%）", "Weight (%)"), Field::MemberWeight(index), &draft.weight);
                if member.blend == GroupBlend::Add {
                    paragraph(p, h, w.label("按增量相加，不归一化；请使用适合加法混合的动画。", "Adds weighted motion without normalization; use suitable additive animation."), c::TEXT_MUTED);
                } else {
                    paragraph(p, h, w.label("同一骨骼上的权重按比例归一化；不同部位可分别播放。", "Weights sharing a bone are normalized; separate body regions can play independently."), c::TEXT_MUTED);
                }
            }
            toggle(p, h, w, w.label("循环播放", "Loop"), member.looping, Action::MemberLoop(index));
        });
    }
    field(p, h, w.label("上半身根骨骼（留空自动识别）", "Upper root bone (empty for auto)"), Field::UpperBodyRoot, &draft.upper_body_root);
}

pub(super) fn list(p: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, definition: &ControllerDefinition, studio: &Studio) {
    paragraph(p, h, w.label("成员都在播放即匹配；靠上优先，只接管所配部位。", "All members playing matches a rule; top rules take priority in their regions."), c::TEXT_MUTED);
    let mut rules = definition.groups.iter().enumerate().filter(|(_, rule)| studio.mix_visible(rule)).peekable();
    if rules.peek().is_none() { empty_list(p, h, if studio.mix_filter == MixFilter::All {
        w.label("多选状态后新建混合规则。", "Select states to create a mixing rule.")
    } else { w.label("没有包含当前状态的混合规则。", "No mixing rules contain the current state.") }); }
    let bindings: std::collections::HashMap<_, _> = definition.blend_graphs.iter().flat_map(|graph|
        graph.bindings.iter().map(move |key| ((key.layer, key.rule.as_str()), graph))).collect();
    // 先编号再筛选，保留规则在完整优先列表中的位置。
    for (index, rule) in rules {
        p.spawn((RuleRow, Action::Mix(rule.layer, rule.id.clone()), InteractionButton, FocusPolicy::Block,
            Node { min_height: px(60), flex_shrink: 0., padding: UiRect::all(px(10)), ..column() },
            BackgroundColor(c::SLOT_BG), BorderColor::all(Color::NONE))).with_children(|p| {
                heading(p, h, &format!("{}. {}", index + 1, rule.name));
                if let Some(graph) = bindings.get(&(rule.layer, rule.id.as_str())) {
                    caption(p, h, format!("{} · {}", w.label("混合图", "Blend graph"), graph.name), c::TEXT_MUTED);
                }
                if let Some(space) = &rule.blend_space {
                    let mut axes = if let Some(axis) = &space.direction {
                        format!("{} · {} / {}", w.label("二维混合空间", "2D blend space"), space.parameter, axis.parameter)
                    } else { format!("{} · {}", w.label("一维混合空间", "1D blend space"), space.parameter) };
                    if let Some(sync) = &space.sync { axes.push_str(&format!(" · {} {}", w.label("同步组", "Sync"), sync.group)); }
                    paragraph(p, h, axes, c::TEXT_MUTED);
                }
                for (i, member) in rule.members.iter().enumerate() {
                    let region = match member.mask {
                        GroupMask::FullBody => w.label("全身", "Full body"), GroupMask::UpperBody => w.label("上半身", "Upper body"),
                        GroupMask::LowerBody => w.label("下半身", "Lower body"), GroupMask::Custom { .. } => w.label("自定义骨骼", "Custom bones"),
                    };
                    let effect = if let Some(space) = &rule.blend_space {
                        let mut effect = if let Some(axis) = &space.direction {
                            format!("{} {} · {}°", w.label("速度", "Speed"), space.thresholds[i], axis.degrees[i])
                        } else { format!("{} {}", w.label("阈值", "Threshold"), space.thresholds[i]) };
                        if let Some(markers) = space.sync.as_ref().and_then(|s| s.markers[i].as_ref()) {
                            effect.push_str(&format!(" · {} {} / {}", w.label("左 / 右", "L / R"), markers.left, markers.right));
                        }
                        effect
                    } else {
                        format!("{}% · {}", member.weight * 100.,
                            if member.blend == GroupBlend::Add { w.label("加法", "Add") } else { w.label("权重", "Blend") })
                    };
                    paragraph(p, h, format!("{} · {region} · {effect}", state_name(definition, member.layer, &member.state)), c::TEXT_MUTED);
                }
            });
    }
}
