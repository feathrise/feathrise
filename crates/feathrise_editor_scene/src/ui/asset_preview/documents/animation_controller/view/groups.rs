//! 状态组草稿：每个成员分别设置范围、混合方式、权重和循环，确认后一次提交。

use super::*;
use super::super::GroupDraft;
use feathrise_scene::character_animation::ControllerDefinition;

pub(super) fn render(p: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, draft: &GroupDraft, definition: &ControllerDefinition) {
    if !draft.additions.is_empty() {
        caption(p, h, w.label("加入新组或已有组", "New or existing group"), c::TEXT_MUTED);
        p.spawn(row()).with_children(|p| {
            choice_button(p, h, w.label("新建状态组", "New group"), Action::GroupDestination(String::new()), !draft.existing);
            for group in &definition.groups {
                choice_button(p, h, &group.name, Action::GroupDestination(group.id.clone()), draft.existing && draft.id == group.id);
            }
        });
    }
    field(p, h, w.label("组名称", "Group name"), Field::Name, &draft.name);
    toggle(p, h, w, w.label("作为入口目标", "Initial target"), draft.initial, Action::ToggleInitial);
    paragraph(p, h, w.label("播放组时同时播放以下成员；切换目标或停止时整组退出。", "Play starts all members; switching or stopping exits the whole group."), c::TEXT_MUTED);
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
