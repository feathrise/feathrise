//! 混合规则只配置成员的范围、权重和方式，不创建播放目标；列表顺序即覆盖优先级。

use super::*;
use super::super::GroupDraft;
use feathrise_scene::character_animation::ControllerDefinition;

pub(super) fn render(p: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, draft: &GroupDraft, definition: &ControllerDefinition) {
    if !draft.additions.is_empty() {
        caption(p, h, w.label("新建或加入已有规则", "New or existing rule"), c::TEXT_MUTED);
        p.spawn(row()).with_children(|p| {
            choice_button(p, h, w.label("新建混合规则", "New mixing rule"), Action::GroupDestination(String::new()), !draft.existing);
            for group in &definition.groups {
                choice_button(p, h, &group.name, Action::GroupDestination(group.id.clone()), draft.existing && draft.id == group.id);
            }
        });
    }
    field(p, h, w.label("规则名称", "Rule name"), Field::Name, &draft.name);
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
    // 先编号再筛选，保留规则在完整优先列表中的位置。
    for (index, rule) in rules {
        p.spawn((RuleRow, Action::Mix(rule.id.clone()), InteractionButton, FocusPolicy::Block,
            Node { min_height: px(60), flex_shrink: 0., padding: UiRect::all(px(10)), ..column() },
            BackgroundColor(c::SLOT_BG), BorderColor::all(Color::NONE))).with_children(|p| {
                heading(p, h, &format!("{}. {}", index + 1, rule.name));
                for member in &rule.members {
                    let region = match member.mask {
                        GroupMask::FullBody => w.label("全身", "Full body"), GroupMask::UpperBody => w.label("上半身", "Upper body"),
                        GroupMask::LowerBody => w.label("下半身", "Lower body"), GroupMask::Custom { .. } => w.label("自定义骨骼", "Custom bones"),
                    };
                    paragraph(p, h, format!("{} · {region} · {}% · {}", state_name(definition, member.layer, &member.state), member.weight * 100.,
                        if member.blend == GroupBlend::Add { w.label("加法", "Add") } else { w.label("权重", "Blend") }), c::TEXT_MUTED);
                }
            });
    }
}
