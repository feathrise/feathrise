//! 同名决策与目标骨架都属于本次冻结的导入。只在需要确认时展示，取消不会触碰历史。

use super::*;
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::{
    resources::{ImportProposal, TransferWork},
    types::{ClipImportAction as Choice, ClipImportPlan},
};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_ui::localization::EditorLocale;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Prev, Next, Skip, Append, Replace, PrevTarget, NextTarget,
    PrevRig, NextRig, Rig(usize), Play, Apply, Cancel,
}

#[derive(Default)]
pub(super) struct Review {
    row: usize,
    page: usize,
    target: usize,
    skipped: usize,
    replaced: usize,
    names: HashMap<usize, String>,
    preview_ticket: std::sync::Weak<()>,
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct ReviewName;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct Pane;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct Summary;

pub(super) fn scene() -> impl Scene {
    use view::{button, wrap};
    bsn! { Pane Node { display:Display::None, width:percent(100), min_width:px(0),
        flex_direction:FlexDirection::Column, row_gap:px(3) }
    Children [
        Summary Text("") Pickable::IGNORE TextColor(colors::TEXT_PRIMARY)
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size:px(metrics::FONT_CONTROL) }--
        ~{wrap()} Children [
            @button(Button::Import(Action::PrevRig), "上一组骨架")--
            @button(Button::Import(Action::Rig(0)), "选骨架 A")--
            @button(Button::Import(Action::Rig(1)), "选骨架 B")--
            @button(Button::Import(Action::NextRig), "下一组骨架")
        ]--
        ReviewName EditorTextInput ~{EditableText { allow_newlines:false, ..EditableText::new("") }}
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size:px(metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY) TextLayout::no_wrap() Node { width:percent(100), height:px(25), overflow:Overflow::clip() }
            BackgroundColor(colors::INPUT_BG)--
        ~{wrap()} Children [
            @button(Button::Import(Action::Prev), "上一项动作")--
            @button(Button::Import(Action::Next), "下一项动作")--
            @button(Button::Import(Action::Append), "保留并追加")--
            @button(Button::Import(Action::Skip), "跳过此项")--
            @button(Button::Import(Action::Replace), "替换指定动作")--
            @button(Button::Import(Action::PrevTarget), "上个替换目标")--
            @button(Button::Import(Action::NextTarget), "下个替换目标")--
            @button(Button::Import(Action::Play), "试播当前项")--
            @button(Button::Import(Action::Apply), "确认导入")--
            @button(Button::Import(Action::Cancel), "取消导入")
        ]
    ] }
}

pub(super) fn plan(state: &mut AnimationEditorState, source: Copied, transfer: Arc<TransferWork>, adapt: bool)
    -> Result<(), String>
{
    if !state.can_create_clip() || state.ready_import.is_some() { return Err("请先打开可接收动作的目标模型".into()); }
    let target = transfer.target.version.document.upgrade().ok_or("目标已变化")?;
    let path = transfer.target.path.clone();
    let generation = transfer.model.1;
    let ticket = Arc::downgrade(state.composition_ticket.insert(Arc::new(())));
    state.transfer_work = Some(transfer.clone());
    state.playing = false;
    state.status = "正在核对动作名称和目标骨架".into();
    let verify = transfer.clone();
    state.work = Some(Work { path, generation, task: verify.verify_edit(AsyncComputeTaskPool::get().spawn(async move {
        let result = source.document.tree_rows_checked(&source.spans, || super::super::active(&ticket, &transfer.cancel).is_err())
            .and_then(|rows| {
                let plan = crate::editing::clip_import_plan(&target, &source.document, &rows, adapt, &ticket, transfer.cancel.clone())?;
                Ok(ImportProposal { transfer, source:source.document, rows:rows.into(), plan:Arc::new(plan) })
            });
        TaskResult::ImportPlanned(result)
    })) });
    state.changed();
    Ok(())
}

fn preview(state: &mut AnimationEditorState, proposal:&ImportProposal, review:&mut Review) -> Result<(),String> {
    if state.current().is_some_and(|s| s.model_path.is_some()) {
        return Err("请取消导入并解除手动模型绑定后再试播".into());
    }
    let request = &proposal.transfer;
    let target = request.target.version.document.upgrade().ok_or("目标已变化")?;
    let source = proposal.source.clone();
    let rows = proposal.rows.clone();
    let plan = proposal.plan.clone();
    let ticket = Arc::downgrade(state.composition_ticket.insert(Arc::new(())));
    review.preview_ticket = ticket.clone();
    let row = review.row;
    state.transfer_work = Some(request.clone());
    state.work = Some(Work {
        path: request.target.path.clone(), generation: request.model.1,
        task: request.clone().verify_edit(AsyncComputeTaskPool::get().spawn(async move {
            TaskResult::ImportPreview(crate::editing::prepare_clip_preview(&target, &source, &rows, &plan, row, &ticket))
        })),
    });
    state.status = "正在准备整组动作，试播当前项".into();
    Ok(())
}

fn set_name(field: &mut EditableText, row:usize, plan:&ClipImportPlan, review:&Review) {
    let name = match &plan.rows[row].action {
        Choice::Append(name) => name.as_str(),
        _ => review.names.get(&row).map_or("", String::as_str),
    };
    field.clear();
    field.editor.set_text(name);
    field.queue_edit(TextEdit::SelectAll);
}

fn choose(review: &mut Review, plan: &mut ClipImportPlan, target: &AnimationDocument, action: Action) {
    use Action::*;
    let count = plan.rows.len();
    let current = &mut plan.rows[review.row];
    let update = match action {
        Prev => { review.row = review.row.saturating_sub(1); None }
        Next => { review.row = (review.row+1).min(count-1); None }
        PrevRig => { review.page = review.page.saturating_sub(1); None }
        NextRig => { if (review.page+1)*2 < plan.skins.len() { review.page += 1; } None }
        Rig(slot) => { plan.skin = plan.skins.get(review.page*2+slot).copied(); None }
        PrevTarget | NextTarget | Replace if !target.clips.is_empty() => {
            if action == NextTarget { review.target = (review.target+1).min(target.clips.len()-1); }
            if action == PrevTarget { review.target = review.target.saturating_sub(1); }
            Some(Choice::Replace(target.clips[review.target].source_index))
        }
        Skip => Some(Choice::Skip),
        Append if !matches!(current.action,Choice::Append(_)) => review.names.get(&review.row).cloned().map(Choice::Append),
        _ => None,
    };
    if let Some(next) = update {
        review.skipped -= usize::from(current.action == Choice::Skip);
        review.replaced -= usize::from(matches!(current.action, Choice::Replace(_)));
        if let Choice::Append(name) = &current.action { review.names.insert(review.row, name.clone()); }
        current.action = next;
        review.skipped += usize::from(current.action == Choice::Skip);
        review.replaced += usize::from(matches!(current.action, Choice::Replace(_)));
    }
    if matches!(action, Prev | Next) {
        review.target = match plan.rows[review.row].action {
            Choice::Replace(id) => target.clip_position(id).unwrap_or(0), _ => 0,
        };
    }
}

pub(super) fn input(panel:&mut State, state:&mut AnimationEditorState, pressed:Option<Action>,
    mut field:Option<&mut EditableText>, retirement:&mut AuthoringRetirement,
    check_preview: impl FnOnce(&AnimationEditorState) -> Result<(), String>)
{
    if pressed == Some(Action::Cancel) || state.ready_import.is_none() {
        if let Some(proposal) = state.ready_import.take() {
            proposal.transfer.cancel.store(true, std::sync::atomic::Ordering::Release);
            // 待确认时没有运行中的命令。只有由本方案发起的试播才有可撤销的计算票据。
            if state.transfer_work.as_ref().is_some_and(|work| Arc::ptr_eq(work, &proposal.transfer))
                && panel.review.as_ref().zip(state.composition_ticket.as_ref())
                    .is_some_and(|(review, ticket)| review.preview_ticket.ptr_eq(&Arc::downgrade(ticket)))
            {
                state.composition_ticket = None;
            }
            if state.mix.as_ref().and_then(|m| m.import.as_ref())
                .is_some_and(|trial| Arc::ptr_eq(&trial.transfer, &proposal.transfer))
            {
                crate::mix::dismiss(state);
            }
            retirement.push(proposal);
        }
        retirement.push(panel.review.take());
        state.status = "导入已取消或文档已变化，原草稿保留".into();
        state.changed();
        return;
    }
    if state.task_busy() { return; }
    // 在跳过行按确认时，worker 会挑选真正保留的片段，面板跟随实际试播行。
    if let Some(review) = panel.review.as_ref() {
        if let Some(trial) = state.trial_draft().and_then(|draft| draft.import.as_ref())
            && trial.row != review.row && let Some(proposal) = &state.ready_import
            && Arc::ptr_eq(&trial.transfer, &proposal.transfer)
        {
            let review = panel.review.as_mut().unwrap();
            review.row = trial.row;
            review.target = match proposal.plan.rows[review.row].action {
                Choice::Replace(id) => state.current().and_then(|s| s.document.clip_position(id)).unwrap_or(0),
                _ => 0,
            };
            if let Some(edit) = field.as_deref_mut() { set_name(edit, review.row, &proposal.plan, review); }
        }
        if pressed.is_none() { return; }
    }
    let mut proposal = state.ready_import.take().unwrap();
    let Some(target) = proposal.transfer.target.version.document.upgrade() else {
        retirement.push(proposal);
        return;
    };
    let first = panel.review.is_none();
    // 预检时重复粘贴留下的忙碌提示不能遮住已交回的方案和试播反馈。
    panel.dependency_busy = false;
    let review = panel.review.get_or_insert_with(Review::default);
    panel.show_feedback = true;
    let decision = if first && !proposal.plan.requires_confirmation() { Some(Action::Apply) }
        else if first { None } else { pressed };
    let result = (|| -> Result<bool,String> {
        if first && decision.is_none() {
            set_name(field.ok_or("导入名称输入框未就绪")?, review.row, &proposal.plan, review);
            state.status = "请核对名称和目标骨架，再确认导入".into();
            return Ok(false);
        }
        let Some(action) = decision else { return Ok(false); };
        let mut renamed = false;
        let mut field = field;
        if !first && let Some(edit) = field.as_deref_mut() {
            if edit.is_composing() { return Ok(false); }
            let plan = Arc::get_mut(&mut proposal.plan).ok_or("正在准备试播，请稍候")?;
            if let Choice::Append(name) = &mut plan.rows[review.row].action {
                let value = edit.value().to_string();
                renamed = value != *name;
                *name = value;
            }
        }
        let mut prepared = None;
        if state.mix.as_ref().is_some_and(|m| m.import.is_some()) {
            if action == Action::Apply && !renamed {
                check_preview(state)?;
            }
            let (request, edit) = crate::mix::take_clip_preview(state, retirement).ok_or("试播已过期，请重新选择")?;
            if action == Action::Apply && !renamed && Arc::ptr_eq(&request, &proposal.transfer) {
                prepared = Some(edit);
            } else { retirement.push(edit); }
        }
        if !matches!(action, Action::Apply | Action::Play) {
            choose(review, Arc::get_mut(&mut proposal.plan).ok_or("导入方案正在使用")?, &target, action);
            if let Some(edit) = field { set_name(edit, review.row, &proposal.plan, review); }
            return Ok(false);
        }
        if review.skipped == proposal.plan.rows.len() && action == Action::Apply {
            state.status = "已跳过全部动作，目标未改变".into();
            return Ok(true);
        }
        if !proposal.plan.skins.is_empty() && proposal.plan.skin.is_none() { return Err("请先选择目标骨架".into()); }
        // 改变动作语义的适配、替换必须确认已经试播的整笔曲线，不会重新猜测或覆盖别的动作。
        if action == Action::Play || prepared.is_none() && (proposal.plan.adapt || review.replaced > 0) {
            preview(state, &proposal, review)?;
            return Ok(false);
        }
        if !state.can_create_clip() { return Err("当前目标无法写入动画".into()); }
        state.transfer_work = Some(proposal.transfer.clone());
        state.pending = Some(PendingAction::Command(Command::ImportClips {
            source: proposal.source.clone(), rows:proposal.rows.clone(), adapt:proposal.plan.adapt,
            plan:Some(proposal.plan.clone()), prepared,
            ticket: Arc::downgrade(state.composition_ticket.insert(Arc::new(()))),
        }));
        state.playing = false;
        Ok(true)
    })();
    if let Err(error) = &result { state.status = error.clone(); }
    if matches!(result, Ok(true)) {
        retirement.push(proposal);
        retirement.push(panel.review.take());
    } else { state.ready_import = Some(proposal); }
    state.changed();
}

pub(super) fn button(panel:&State, state:&AnimationEditorState, action:Action) -> (bool,bool) {
    use Action::*;
    let Some((review, proposal)) = panel.review.as_ref().zip(state.ready_import.as_ref()) else { return (false,false); };
    let plan = &proposal.plan;
    let choice = &plan.rows[review.row].action;
    let targets = panel.shown.as_ref().map_or(0, |doc| doc.clips.len());
    match action {
        Prev => (review.row > 0, false),
        Next => (review.row+1 < plan.rows.len(), false),
        PrevRig => (review.page>0, false),
        NextRig => ((review.page+1)*2 < plan.skins.len(), false),
        Rig(slot) => {
            let id = plan.skins.get(review.page*2+slot);
            (plan.skins.len()>1 && id.is_some(), id.is_some() && id.copied()==plan.skin)
        }
        Append => (true, matches!(choice, Choice::Append(_))),
        Skip => (true, matches!(choice, Choice::Skip)),
        Replace => (targets>0, matches!(choice, Choice::Replace(_))),
        PrevTarget => (matches!(choice, Choice::Replace(_)) && review.target>0,false),
        NextTarget => (matches!(choice, Choice::Replace(_)) && review.target+1<targets,false),
        Play => (!matches!(choice, Choice::Skip), state.mix.as_ref().is_some_and(|m| m.import.is_some())),
        Cancel | Apply => (true,false),
    }
}

pub(super) fn labels(panel:Res<State>, state:Res<AnimationEditorState>, locale:Option<Res<EditorLocale>>,
    mut panes:Query<&mut Node, With<Pane>>, mut summaries:Query<&mut Text, With<Summary>>,
    mut names:Query<&mut Node,(With<ReviewName>,Without<Pane>)>)
{
    if !panel.is_changed() && !locale.as_ref().is_some_and(|l| l.is_changed()) { return; }
    let active = panel.review.as_ref().zip(state.ready_import.as_ref()).zip(panel.shown.as_ref());
    for mut node in &mut panes { node.display = if active.is_some() { Display::Flex } else { Display::None }; }
    let Some(((review, proposal),target)) = active else { return; };
    let plan = &proposal.plan;
    let row = &plan.rows[review.row];
    let en = locale.as_deref() == Some(&EditorLocale::English);
    let name = |id| target.content_at(ContentKind::Skin,id).map_or_else(|| format!("#{id}"), |(_, n)| format!("#{id} {n}"));
    let index = review.row+1;
    let total = plan.rows.len();
    let source = proposal.source.clip_position(row.source).map(|i| proposal.source.clips[i].name.as_str()).unwrap_or("?");
    let mut value = format!("{index}/{total} · #{} {source}",row.source);
    if row.conflict { value.push_str(if en { " · name conflict" } else { " · 同名" }); }
    if let Choice::Replace(id) = row.action {
        let old = target.clip_position(id).map_or("?", |i| target.clips[i].name.as_str());
        value.push_str(&format!("\n{} #{id} {old}",if en {"Replace"} else {"替换"}));
    }
    if !plan.skins.is_empty() {
        let selected = plan.skin.map(name).unwrap_or_else(|| if en {"choose a skeleton".into()} else {"请选择骨架".into()});
        value.push_str(&format!("\n{} · {selected}",if en {"Target"} else {"目标"}));
        if plan.skins.len()>1 {
            for (slot,id) in ["A","B"].iter().zip(plan.skins.iter().skip(review.page*2).take(2)) {
                value.push_str(&format!("\n{slot} · {}", name(*id)));
            }
        }
    }
    let (skip, replace) = (review.skipped, review.replaced);
    let add = total-skip-replace;
    value.push_str(&if en { format!("\nAppend {add} · Replace {replace} · Skip {skip}") }
        else { format!("\n追加 {add} · 替换 {replace} · 跳过 {skip}") });
    if plan.adapt {
        value.push_str(&if en { format!("\nIn-place rotation. Translation and scale tracks filtered in this clip: {}", row.filtered) }
            else { format!("\n原地旋转适配，本项过滤 {} 条平移与缩放轨道", row.filtered) });
    }
    if plan.adapt || replace>0 {
        value.push_str(if en { "\nPreview first, then confirm the entire batch." } else { "\n先试播，再确认整组动作。" });
    }
    for mut label in &mut summaries { label.0.clone_from(&value); }
    for mut node in &mut names { node.display = if matches!(row.action, Choice::Append(_)) { Display::Flex } else { Display::None }; }
}

#[cfg(feature="validation")]
pub(super) fn validation_action(world:&World, key:&str) -> Option<Action> {
    use Action::*;
    Some(match key {
        "p3-apply" => Apply, "p3-cancel" => Cancel, "p3-play" => Play,
        "p3-prev" => Prev, "p3-next" => Next,
        "p3-skip" => Skip, "p3-append" => Append, "p3-replace" => Replace,
        "p3-previous-target" => PrevTarget, "p3-next-target" => NextTarget,
        "p3-rig-prev" => PrevRig, "p3-rig-next" => NextRig,
        _ => {
            let id = key.strip_prefix("p3-rig-")?.parse::<usize>().ok()?;
            let page = world.resource::<State>().review.as_ref()?.page;
            let request = world.resource::<AnimationEditorState>().ready_import.as_ref()?;
            Rig(request.plan.skins.iter().skip(page*2).take(2).position(|i| *i==id)?)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data::tests::test_document, types::ClipImportRow};

    #[test]
    fn row_choices_restore_the_entered_name_and_use_stable_target_ids_across_pages() {
        let mut doc = test_document();
        doc.clips[1].source_index = 27;
        let row = |id, name:&str| ClipImportRow { source:id, conflict:true, filtered:0, action:Choice::Append(name.into()) };
        let mut plan = ClipImportPlan {
            rows:vec![row(4,"上挑_2"),row(8,"横斩_2")], skins:vec![1,3,8], skin:None,
            filtered:0, conflicts:true, adapt:false, cancel:Arc::default(), source_identity:std::sync::Weak::new(),
            target_identity:Arc::downgrade(&doc.source_identity),
        };
        let mut review = Review::default();
        for action in [Action::NextRig, Action::Rig(0), Action::Skip, Action::Next,
            Action::Replace, Action::NextTarget, Action::Prev] {
            choose(&mut review,&mut plan,&doc,action);
        }
        assert_eq!(plan.skin,Some(8));
        assert_eq!((review.skipped,review.replaced),(1,1));
        assert_eq!(plan.rows[1].action,Choice::Replace(27));
        choose(&mut review,&mut plan,&doc,Action::Append);
        assert_eq!(plan.rows[0].action,Choice::Append("上挑_2".into()));
        choose(&mut review,&mut plan,&doc,Action::Next);
        assert_eq!(review.target,1);
        choose(&mut review,&mut plan,&doc,Action::Append);
        assert_eq!((review.skipped,review.replaced),(0,0));
        assert_eq!(plan.rows[1].action,Choice::Append("横斩_2".into()));
    }

    #[test]
    fn selected_material_cannot_escape_an_incomplete_skin_projection() {
        use crate::{composition::tests::MODEL, data::ContentItem};
        let path = PathBuf::from("侠客.glb");
        let shown = AnimationDocument::from_glb_bytes(&path, MODEL.to_vec()).unwrap();
        let panel = State { tab:Some(1), path:Some(path.clone()), shown:Some(Arc::new(shown)), ..default() };
        let material = ContentItem { kind:ContentKind::Material, id:0 };
        let skin = ContentItem { kind:ContentKind::Skin, id:0 };
        let mut spans = [material, skin].map(|item| ContentSpan { kind:item.kind, first:item.id, last:item.id });
        spans.sort_by_key(|s| s.kind);
        let mut pick = GlbTreeSelection::default();
        pick.select(path.clone(), Some(skin), false, false, false);
        let row = |item| GlbTreeRow { path:path.clone(), item };
        // Ctrl 加选不对应 ContentItem 的分组，树保留另外两行供绘制，但不能交付任何子集。
        pick.begin_visible();
        pick.finish_visible(Arc::from(spans), 2, false);
        for item in [material, skin] {
            assert!(pick.contains(&path, item));
            assert!(panel.freeze_row(&pick, &row(item)).is_none());
        }
        let node = ContentItem { kind:ContentKind::Node, id:5 };
        assert_eq!(panel.freeze_row(&pick, &row(node)).unwrap().spans.len(), 1);
        pick.begin_visible();
        pick.finish_visible(Arc::from(spans), 2, true);
        let group = panel.freeze_row(&pick, &row(material)).unwrap();
        assert_eq!((group.kind(), group.spans.len()), (ContentKind::Node, 2));
        pick.select(path.clone(), Some(skin), false, false, false);
        let single = panel.freeze_row(&pick, &row(material)).unwrap();
        assert_eq!((single.kind(), single.spans.len()), (ContentKind::Material, 1));
    }

    #[test]
    fn explicit_skin_mesh_material_and_both_clips_are_one_copy_regardless_of_first_row() {
        use crate::{composition::tests::{ACTION, MODEL}, data::{ContentItem, tests::TemporaryDirectory}};
        use std::{fs, sync::atomic::AtomicBool};
        let dir = TemporaryDirectory::new();
        let hero = dir.0.join("侠客.glb");
        fs::write(&hero, MODEL).unwrap();
        let mut combined = AnimationDocument::load(&hero).unwrap();
        for name in ["拔剑","归鞘"] {
            let path = dir.0.join(format!("{name}.glb"));
            fs::write(&path,ACTION).unwrap();
            let mut motion = AnimationDocument::load(&path).unwrap();
            motion.clips[0].name = name.into();
            let edit = crate::composition::import(&combined,&motion,
                &[ContentSpan { kind:ContentKind::Animation, first:0, last:0 }],false).unwrap();
            edit.apply(&mut combined,true).unwrap();
        }
        let combined = Arc::new(combined);
        let panel = State { tab:Some(7), root:dir.0.clone(), path:Some(hero.clone()), shown:Some(combined.clone()), ..default() };
        let target = dir.0.join("目标.glb");
        fs::write(&target, crate::data::tests::copied_objects::weapons()).unwrap();
        let destination = AnimationDocument::load(&target).unwrap();
        let mut items = [
            ContentItem {kind:ContentKind::Node,id:5}, ContentItem {kind:ContentKind::Skin,id:0},
            ContentItem {kind:ContentKind::Animation,id:combined.clips[0].source_index},
            ContentItem {kind:ContentKind::Animation,id:combined.clips[1].source_index},
            ContentItem {kind:ContentKind::Material,id:0},
        ];
        // 只有明确选择 Skin 才能一起复制蒙皮。普通节点入口继续拒绝隐式改绑。
        let mesh_only = ContentSpan { kind:ContentKind::Node, first:5, last:5 };
        assert!(destination.edit_structure_if_changed(|glb| {
            super::super::transfer::copy_objects(&combined,&[mesh_only],&dir.0,glb,&AtomicBool::new(false))
        }).is_err());
        for _ in 0..items.len() {
            let mut pick = GlbTreeSelection::default();
            for (i,item) in items.iter().enumerate() { pick.select(hero.clone(),Some(*item),i>0,false,false); }
            let row = GlbTreeRow { path:hero.clone(), item:items[0] };
            let source = panel.freeze_row(&pick, &row).unwrap();
            assert_eq!(source.kind(),ContentKind::Node);
            assert_eq!(copy_info(&source,true,None).count,5);
            let after = destination.edit_structure_if_changed(|glb| {
                super::super::transfer::copy_objects(&combined,&source.spans,&dir.0,glb,&AtomicBool::new(false))
            }).unwrap().unwrap();
            assert_eq!(after.clips.len(),destination.clips.len()+2);
            assert_eq!(after.content_count(ContentKind::Skin),1);
            assert_eq!(after.content_count(ContentKind::Material),destination.content_count(ContentKind::Material)+1);
            assert_eq!(fs::read(&hero).unwrap(),MODEL);
            items.rotate_left(1);
        }
    }
}
