//! 多来源组合验收只操作原控件、文件打开消息和窗口事件。状态由草稿、真实任务、磁盘与可见姿态提供。
use super::object_copy::{active, adopted_digest, control, open};
use super::*;
use crate::standalone::{glb_tree_validation, scene_format_validation};
use feathrise_editor_animation_model::{
    data::{AnimationDocument, ContentItem, ContentKind},
    request::GlbTreeSelection,
    resources::{AnimationDocumentVersion, Edit, Session, StructureOrigin},
};
use workflow_validation::multi_source::*;

#[derive(Default)]
pub(super) struct Witness {
    // 取消、跳过、另存与跨标签复制都不得替换这笔已经提交的目标草稿。
    before: Option<AnimationDocumentVersion>,
    origins: [Option<AnimationDocumentVersion>; 2],
    read: Option<Task<Result<String, String>>>,
    previous_save: u64,
    playback_generation: Option<u64>,
    playback: Option<(AnimationDocumentVersion, [usize; 3])>,
    first: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Attempt {
    Cancel,
    First,
    Skip,
    Second,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Start,
    Source(usize),
    Copy(usize),
    Copied(usize),
    Paste(Attempt),
    Rig(Attempt),
    Decision(Attempt),
    PreviewFirst,
    ConfirmImport(Attempt),
    Applied(Attempt),
    Undo(usize),
    Undone(usize),
    Redo(usize),
    Redone(usize),
    FullTree,
    Materials,
    Select(usize),
    OpenExport(u8),
    Confirm(u8),
    ResultOf(u8),
    Dismiss,
    RemoveBad,
    CopyGroup,
    CopiedGroup,
    PasteGroup,
    Group,
    ResetBlank,
    Return,
    Save,
    Saved,
    Reopen,
    Playback(usize),
    Timeline(usize),
    Play(usize),
    Pose(usize),
    Shot(usize),
}

// 先保留一个未支持扩展的材质。其余五项有效，整批必须拒绝。随后 Ctrl 单击仅去掉该项。
const ITEMS: [ContentItem; 6] = [
    ContentItem { kind: ContentKind::Node, id: 5 },
    ContentItem { kind: ContentKind::Skin, id: 1 },
    ContentItem { kind: ContentKind::Animation, id: 0 },
    ContentItem { kind: ContentKind::Animation, id: 1 },
    ContentItem { kind: ContentKind::Material, id: 0 },
    ContentItem { kind: ContentKind::Material, id: 1 },
];

fn button(world: &mut World, run: &mut Run, window: Entity, name: &str) -> bool {
    let entity = workflow_validation::composition_button(world, name);
    character::click_control(world, run, window, entity)
}

fn tree_ready(world: &mut World, run: &mut Run, window: Entity, path: &str) -> bool {
    if active(world, run, path).is_none() {
        return false;
    }
    if run.click.is_some() || !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
        click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
            tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
        });
        return false;
    }
    gltf_tree::validation_tree_settled(world, &run.assets.join(path))
}

/// 复用已绑定当前修订的真实树行。只点材质分组的独立箭头，保留选区。
fn show_materials(world: &mut World, run: &mut Run, window: Entity) -> bool {
    use crate::ui::gltf_browser::content::Kind;
    if gltf_tree::validation_row(world, |kind, id| kind == Kind::Material && id == ITEMS[5].id).is_some() {
        return true;
    }
    let arrow = gltf_tree::validation_row(world, |kind, _| kind == Kind::Resources(ContentKind::Material))
        .and_then(|row| scene_format_validation::tree_branch_arrow(world, row));
    click_entity(world, run, window, arrow);
    false
}

fn history(s: &Session, cursor: usize, len: usize, blank: bool) -> Result<Value, String> {
    if s.cursor != cursor || s.history.len() != len || s.dirty() != (cursor != 0) || s.saved_cursor != Some(0) {
        return Err("撤销、重做或组合改变了不应修改的历史／保存点".into());
    }
    for (i, edit) in s.history.iter().enumerate() {
        match edit {
            Edit::Structure { origin: StructureOrigin::ObjectImport, .. } if blank => {}
            Edit::AppendClips { position, clips, cross_file: true, replacements, review: None, .. }
                if !blank && *position == i && clips.len() == 1 && replacements.is_empty() => {}
            _ => return Err(format!("第 {} 笔历史没有归属到实际的跨文件导入", i + 1)),
        }
    }
    if blank && cursor == 0 {
        let json = s.document.source_structure().json();
        if !s.document.nodes.is_empty()
            || !s.document.clips.is_empty()
            || ["meshes", "materials", "textures", "images", "samplers", "skins", "accessors", "bufferViews", "buffers"]
                .iter()
                .any(|&table| json[table].as_array().is_some_and(|items| !items.is_empty()))
        {
            return Err("单步撤销后空白草稿仍残留导入资源".into());
        }
    } else {
        check_model(&s.document, if blank { 2 } else { cursor }, blank)?;
    }
    Ok(json!({"cursor":s.cursor,"history":s.history.len(),"clips":s.document.clips.len(),"dirty":s.dirty()}))
}

fn same_draft(run: &Run, s: &Session) -> Result<(), String> {
    if !run.multi.before.as_ref().is_some_and(|doc| doc.matches(s)) {
        return Err("取消、跳过、复制或所选另存替换了当前草稿".into());
    }
    Ok(())
}

fn selection(world: &World, run: &Run, count: usize) -> Result<Value, String> {
    let path = run.assets.join(TARGET);
    let selected = world.resource::<GlbTreeSelection>();
    // 直接核对真实树投影。稳定编号由目录任务提供，这里不重新映射原文档。
    let spans = selected.frozen_spans(&path);
    if spans.is_empty() || selected.visible_count() != Some(count)
        || !ITEMS[..count].iter().all(|&item| selected.contains(&path, item))
    {
        return Err(format!("实际混选项不符：{spans:?}"));
    }
    let rows = spans.iter().flat_map(|s| (s.first..=s.last).map(move |id| (s.kind.key(), id)));
    Ok(json!(rows.take(count + 1).collect::<Vec<_>>()))
}

/// 另存不能代替保存原稿。取消、拒绝、成功三次都按输入字节核对原稿，成功还需匹配真实副本回执。
fn check_output(run: &mut Run, doc: &AnimationDocument, expected: Option<&str>) -> Result<Option<String>, String> {
    if run.multi.read.is_none() {
        let assets = run.assets.clone();
        let baseline = doc.disk_bytes().clone();
        let expected = expected.map(str::to_owned);
        run.multi.read = Some(IoTaskPool::get().spawn(async move {
            let original = fs::read(assets.join(TARGET)).map_err(|e| e.to_string())?;
            if original.as_slice() != baseline.as_ref() {
                return Err("所选另存改写了原稿".into());
            }
            let path = assets.join(OUTPUT);
            if let Some(digest) = expected {
                if evidence::sha256(&fs::read(path).map_err(|e| e.to_string())?) != digest {
                    return Err("副本落盘字节与发布回执不符".into());
                }
            } else if path.try_exists().map_err(|e| e.to_string())? {
                return Err("取消或预检失败却发布了文件".into());
            }
            Ok(evidence::sha256(&original))
        }));
    }
    let Some(result) = run.multi.read.as_mut().and_then(check_ready) else {
        return Ok(None);
    };
    run.multi.read = None;
    result.map(Some)
}

fn playback_generation(world: &World, run: &Run) -> Option<u64> {
    let (path, generation) = world.resource::<AnimationEditorState>().model_generation.as_ref()?;
    (*path == run.assets.join(OUTPUT)).then_some(*generation)
}

/// 文件读取、重做和切签都可能先换文档，再换画布根。提案、保存和播放都要等当前文档完整显示。
fn displayed<'a>(world: &'a World, run: &Run, file: &str) -> Option<&'a Session> {
    let session = active(world, run, file)?;
    world.resource::<AssetPreviewState>().displayed_model_document(&session.document)?;
    Some(session)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    use Step::*;
    // 控件失效或实际姿态迟迟未发布时，保存对应现场。正式截图仍须单独通过颜色和状态检查。
    let waiting = "multi-waiting.png";
    if run.stage_started.elapsed() > Duration::from_secs(4) && !run.screenshots.contains_key(waiting)
        && !matches!(step, PreviewFirst | Decision(Attempt::Second) | Shot(_))
        && !capture(world, run, waiting)?
    {
        return Ok(None);
    }
    let action = |world: &mut World, run: &mut Run, value| {
        click(world, run, window, |button: &SceneEditorActionButton| button.0 == value)
    };
    let next = match step {
        Start | Reopen => {
            if !world.get_resource::<SceneEditorState>().is_some_and(|s| s.open && s.pending_scene_transition.is_none())
                || !world.contains_resource::<FileManagerState>()
                || world
                    .get_resource::<crate::workbench::WorkbenchModel>()
                    .is_some_and(|m| !m.visible || m.modal || m.busy)
            {
                return Ok(None);
            }
            if step == Reopen {
                open(world, run, OUTPUT);
                Playback(0)
            } else {
                open(world, run, SOURCES[0]);
                Source(0)
            }
        }
        Source(i) => {
            if !tree_ready(world, run, window, SOURCES[i])
                || !glb_tree_validation::select_item(world, &mut run.object_pointer, ITEMS[2])?
            {
                return Ok(None);
            }
            Copy(i)
        }
        Copy(i) => {
            if !button(world, run, window, "copy") {
                return Ok(None);
            }
            Copied(i)
        }
        Copied(i) => {
            let Some(s) = active(world, run, SOURCES[i]) else {
                return Ok(None);
            };
            if !world.resource::<AnimationEditorState>().status.contains("已复制所选动画") {
                return Ok(None);
            }
            if s.document.clips.len() != 1 || s.document.clips[0].name != CLIPS[0] || s.dirty() {
                return Err("来源动作应同名且从未编辑".into());
            }
            check_tracks(&s.document.clips[0], i, 0, 1)?;
            run.multi.origins[i] = Some(AnimationDocumentVersion::capture(s));
            open(world, run, TARGET);
            Paste(if i == 0 { Attempt::Cancel } else { Attempt::Skip })
        }
        Paste(attempt) => {
            // 按下即可启动预检。已开始的点击必须继续给原控件发送松开，不能等它解除忙碌。
            if run.click.is_none() {
                let Some(s) = displayed(world, run, TARGET) else { return Ok(None); };
                run.multi.before = Some(AnimationDocumentVersion::capture(s));
            }
            if !button(world, run, window, "paste") {
                return Ok(None);
            }
            Rig(attempt)
        }
        Rig(attempt) => {
            if !button(world, run, window, "p3-rig-1") {
                return Ok(None);
            }
            Decision(attempt)
        }
        Decision(attempt) => {
            if run.click.is_none() {
                let editor = world.resource::<AnimationEditorState>();
                let Some(proposal) = editor.ready_import.as_ref().filter(|_| !editor.task_busy()) else {
                    return Ok(None);
                };
                let plan = &proposal.plan;
                if plan.skins != [0, 1] || plan.skin != Some(1) || plan.rows.len() != 1
                    || plan.conflicts != matches!(attempt, Attempt::Skip | Attempt::Second)
                {
                    return Err(format!("导入所选骨架或同名冲突不符：{plan:?}"));
                }
                run.steps.insert(format!("plan_{attempt:?}"), json!({"skin":plan.skin, "conflicts":plan.conflicts}));
            }
            if attempt == Attempt::Second && run.click.is_none() {
                let Some(field) = workflow_validation::composition_button(world, "p3-name") else {
                    return Ok(None);
                };
                let name = world.get::<EditableText>(field).ok_or("缺少默认动作名输入框")?.value().to_string();
                if name != CLIPS[1] {
                    return Err(format!("同名动作未预填 Move_2，实际为 {name}"));
                }
                run.steps.insert("prefill".into(), json!(name));
                if !run.screenshots.contains_key("multi-choice.png") && !capture_canvas(world, run, "multi-choice.png", evidence::Region::Weapons)? {
                    return Ok(None);
                }
            }
            let key = match attempt {
                Attempt::Cancel => "p3-cancel",
                Attempt::First => "p3-play",
                Attempt::Skip => "p3-skip",
                Attempt::Second => "p3-apply",
            };
            if !button(world, run, window, key) {
                return Ok(None);
            }
            match attempt {
                Attempt::First => PreviewFirst,
                Attempt::Skip => ConfirmImport(attempt),
                _ => Applied(attempt),
            }
        }
        PreviewFirst => {
            // 预案自身仍占用目标。按确认按钮的正式条件等待试播画面，不能等待整个文档解除忙碌。
            let editor = world.resource::<AnimationEditorState>();
            if editor.task_busy() || !workflow_validation::clip_import_preview_published(world) {
                return Ok(None);
            }
            let s = editor.current().ok_or("试播目标已关闭")?;
            same_draft(run, s)?;
            let trial = editor.trial_draft().and_then(|d| d.import.as_ref()).ok_or("导入试播已失效")?;
            let proposal = editor.ready_import.as_ref().ok_or("试播时导入提案已丢失")?;
            if !std::sync::Arc::ptr_eq(&proposal.transfer, &trial.transfer) || trial.row != 0
                || proposal.plan.skin != Some(1) || author::active_file(world, TARGET).is_none()
            {
                return Err("试播没有使用所选目标、骨架和动作".into());
            }
            if run.capture.is_none() {
                let ids = check_model(&s.document, 0, false)?;
                let Some((time, x)) = displayed_pose(world, run, TARGET, 0, ids)? else { return Ok(None); };
                if !editor.playing || x < 0.14 { return Ok(None); }
                let mut proof = history(s, 0, 0, false)?;
                proof["preview"] = json!({"skin":proposal.plan.skin,"row":trial.row,"nodes":ids,"time":time,"x":x});
                run.steps.insert("preview_first".into(), proof);
            }
            if !capture_canvas(world, run, "multi-preview.png", evidence::Region::Weapons)? { return Ok(None); }
            ConfirmImport(Attempt::First)
        }
        ConfirmImport(attempt) => {
            if !button(world, run, window, "p3-apply") {
                return Ok(None);
            }
            Applied(attempt)
        }
        Applied(attempt) => {
            if workflow_validation::composition_button(world, "p3-apply").is_some() {
                return Ok(None);
            }
            let Some(s) = active(world, run, TARGET) else {
                return Ok(None);
            };
            let count = match attempt {
                Attempt::Cancel => 0,
                Attempt::First | Attempt::Skip => 1,
                Attempt::Second => 2,
            };
            if s.cursor != count && matches!(attempt, Attempt::First | Attempt::Second) {
                return Ok(None);
            }
            let mut proof = history(s, count, count, false)?;
            let next = match attempt {
                Attempt::Cancel | Attempt::Skip => {
                    same_draft(run, s)?;
                    let status = &world.resource::<AnimationEditorState>().status;
                    let expected = if attempt == Attempt::Cancel { "导入已取消" } else { "已跳过全部动作" };
                    if !status.contains(expected) {
                        return Err(format!("未收到{expected}回执，实际为 {status}"));
                    }
                    proof["status"] = json!(status);
                    Paste(if attempt == Attempt::Cancel { Attempt::First } else { Attempt::Second })
                }
                _ => Undo(count),
            };
            run.steps.insert(format!("import_{attempt:?}"), proof);
            next
        }
        Undo(n) => {
            if !action(world, run, EditorAction::Undo) {
                return Ok(None);
            }
            Undone(n)
        }
        Redo(n) => {
            if !action(world, run, EditorAction::Redo) {
                return Ok(None);
            }
            Redone(n)
        }
        Undone(n) | Redone(n) => {
            // 前两笔是两个外部动作，第三笔是在空白标签粘贴整组模型、骨架和动作。
            let blank = n == 3;
            let file = if blank { BLANK } else { TARGET };
            let len = if blank { 1 } else { n };
            let undo = step == Undone(n);
            let cursor = len - usize::from(undo);
            let Some(s) = active(world, run, file).filter(|s| s.cursor == cursor) else {
                return Ok(None);
            };
            let proof = history(s, cursor, len, blank)?;
            run.steps.insert(format!("{}_{n}", if undo { "undo" } else { "redo" }), proof);
            if undo {
                Redo(n)
            } else if blank {
                ResetBlank
            } else if n == 1 {
                open(world, run, SOURCES[1]);
                Source(1)
            } else {
                run.multi.before = Some(AnimationDocumentVersion::capture(s));
                FullTree
            }
        }
        FullTree => {
            if !tree_ready(world, run, window, TARGET) || !author::tree_compact(world, run, window, false) {
                return Ok(None);
            }
            if displayed(world, run, TARGET).is_none() { return Ok(None); }
            Materials
        }
        Materials => {
            if !tree_ready(world, run, window, TARGET) || !show_materials(world, run, window) {
                return Ok(None);
            }
            Select(0)
        }
        Select(i) => {
            if !glb_tree_validation::select_item(world, &mut run.object_pointer, ITEMS[i])? {
                return Ok(None);
            }
            if i == 0 {
                control(world, window, ButtonState::Pressed);
            }
            if i + 1 == ITEMS.len() {
                control(world, window, ButtonState::Released);
                OpenExport(0)
            } else {
                Select(i + 1)
            }
        }
        OpenExport(n) => {
            if run.click.is_none() {
                if world.resource::<GlbTreeSelection>().projecting {
                    return Ok(None);
                }
                let items = selection(world, run, if n == 2 { 5 } else { 6 })?;
                run.steps.insert(format!("selection_{n}"), items);
            }
            if !button(world, run, window, "export") {
                return Ok(None);
            }
            Confirm(n)
        }
        Confirm(n) => {
            // 0 取消，1 在同一选择上触发真实拒绝，2 去掉坏项后重试。
            if !button(world, run, window, if n == 0 { "export-cancel" } else { "confirm" }) {
                return Ok(None);
            }
            ResultOf(n)
        }
        ResultOf(n) => {
            if n == 0 && workflow_validation::composition_button(world, "confirm").is_some() {
                return Ok(None);
            }
            let Some(s) = active(world, run, TARGET) else {
                return Ok(None);
            };
            same_draft(run, s)?;
            history(s, 2, 2, false)?;
            let editor = world.resource::<AnimationEditorState>();
            if n == 2 {
                let Some(receipt) = editor.selection_receipt.as_ref() else {
                    return Ok(None);
                };
                if !editor.selection_written
                    || receipt.path != run.assets.join(OUTPUT)
                    || receipt.clips != 2
                    || receipt.resources == 0
                    || receipt.readback_error.is_some()
                {
                    return Err(format!("另存回执不完整：{}", editor.status));
                }
                let Some(original) = check_output(run, &s.document, Some(&receipt.digest))? else {
                    return Ok(None);
                };
                run.steps.insert(
                    "export".into(),
                    json!({"path":receipt.path,"digest":receipt.digest,
                    "resources":receipt.resources,"clips":receipt.clips,"status":editor.status,
                    "dirty":s.dirty(),"cursor":s.cursor,"original_sha256":original}),
                );
                CopyGroup
            } else {
                if editor.selection_written || editor.selection_receipt.is_some() {
                    return Err("未通过的批次却报告发布".into());
                }
                if n == 1 && !editor.status.contains(PROBE) {
                    return Ok(None);
                }
                let Some(original) = check_output(run, &s.document, None)? else {
                    return Ok(None);
                };
                run.steps.insert(format!("unwritten_{n}"), json!({"status":editor.status,"cursor":s.cursor,
                    "original_sha256":original}));
                if n == 0 { OpenExport(1) } else { Dismiss }
            }
        }
        Dismiss => {
            if !button(world, run, window, "export-cancel") {
                return Ok(None);
            }
            control(world, window, ButtonState::Pressed);
            RemoveBad
        }
        RemoveBad => {
            if !glb_tree_validation::select_item(world, &mut run.object_pointer, ITEMS[5])? {
                return Ok(None);
            }
            control(world, window, ButtonState::Released);
            OpenExport(2)
        }
        CopyGroup => {
            if run.click.is_none() { selection(world, run, 5)?; }
            if !button(world, run, window, "copy-objects") {
                return Ok(None);
            }
            CopiedGroup
        }
        CopiedGroup => {
            if !world.resource::<AnimationEditorState>().status.contains("已复制所选模型") {
                return Ok(None);
            }
            open(world, run, BLANK);
            PasteGroup
        }
        PasteGroup => {
            if run.click.is_none() {
                let Some(s) = active(world, run, BLANK) else { return Ok(None); };
                history(s, 0, 0, true)?;
            }
            if !button(world, run, window, "paste-objects") {
                return Ok(None);
            }
            Group
        }
        Group => {
            let Some(s) = active(world, run, BLANK).filter(|s| s.cursor == 1) else {
                return Ok(None);
            };
            history(s, 1, 1, true)?;
            Undo(3)
        }
        ResetBlank => {
            if !action(world, run, EditorAction::Undo) {
                return Ok(None);
            }
            Return
        }
        Return => {
            let Some(s) = active(world, run, BLANK).filter(|s| s.cursor == 0) else {
                return Ok(None);
            };
            history(s, 0, 1, true)?;
            open(world, run, TARGET);
            Save
        }
        Save => {
            if run.click.is_none() {
                // 切回脏标签会先恢复会话，模型换代时仍须核对来源，不能在此期间抢发保存。
                let Some(s) = displayed(world, run, TARGET) else { return Ok(None); };
                same_draft(run, s)?;
                history(s, 2, 2, false)?;
                let editor = world.resource::<AnimationEditorState>();
                run.multi.previous_save = editor.save_request_id;
                run.steps.insert("before_save".into(), json!({"request":editor.save_request_id,
                    "model":editor.model_generation,"revision":editor.source_revision()}));
            }
            if !action(world, run, EditorAction::Save) {
                return Ok(None);
            }
            Saved
        }
        Saved => {
            let editor = world.resource::<AnimationEditorState>();
            if editor.save_request_id == run.multi.previous_save { return Ok(None); }
            let Some(s) = active(world, run, TARGET) else {
                return Ok(None);
            };
            let Some((_, result)) =
                editor.project_save_receipt.as_ref().filter(|(path, _)| *path == run.assets.join(TARGET))
            else {
                return Ok(None);
            };
            result.as_ref().map_err(Clone::clone)?;
            if s.dirty() || s.adopted_disk_save().is_none() {
                return Ok(None);
            }
            let Some((request, digest)) = adopted_digest(run, s)? else {
                return Ok(None);
            };
            if request != editor.save_request_id
                || s.cursor != 2
                || s.history.len() != 2
                || s.saved_cursor != Some(2)
                || editor.glb_publication_sequence == 0
            {
                return Err("原稿保存未保留历史或没有发布版本".into());
            }
            check_model(&s.document, 2, false)?;
            for (i, name) in SOURCES.iter().enumerate() {
                let source = editor.sessions.get(&run.assets.join(name)).ok_or("来源会话丢失")?;
                if !run.multi.origins[i].as_ref().is_some_and(|version| version.matches(source))
                    || source.dirty()
                    || !source.history.is_empty()
                    || source.source_changed
                    || source.document.clips.len() != 1
                {
                    return Err(format!("复制改变了来源 {name}"));
                }
                check_tracks(&source.document.clips[0], i, 0, 1)?;
            }
            run.steps.insert(
                "saved".into(),
                json!({"receipt":result,"cursor":s.cursor,"request":request,
                "publication":editor.glb_publication_sequence,"sha256":digest}),
            );
            return Ok(Some(Stage::Complete));
        }
        Playback(i) => {
            if run.object_pointer.is_none() {
                if !tree_ready(world, run, window, OUTPUT) {
                    return Ok(None);
                }
                if displayed(world, run, OUTPUT).is_none() { return Ok(None); }
                let Some(generation) = playback_generation(world, run) else { return Ok(None); };
                run.multi.playback_generation = Some(generation);
            }
            if !glb_tree_validation::select_item(world, &mut run.object_pointer, ITEMS[2 + i])? {
                return Ok(None);
            }
            Timeline(i)
        }
        // 观察器可能在按下和松开之间重载文件。先释放点击，仅对同一路径换代后丢失的操作重选。
        Timeline(i) | Play(i) | Pose(i) | Shot(i) if run.click.is_none() && run.capture.is_none()
            && playback_generation(world, run).is_some_and(|g| Some(g) != run.multi.playback_generation)
            && active(world, run, OUTPUT).is_some_and(|s| s.clip != i || !s.timeline_open
                || matches!(step, Pose(_) | Shot(_)) && !world.resource::<AnimationEditorState>().playing) =>
        {
            run.steps.insert(format!("reloaded_{i}"), json!({"step":format!("{step:?}"),
                "before":run.multi.playback_generation, "after":playback_generation(world, run)}));
            Playback(i)
        }
        Timeline(i) => {
            if !button(world, run, window, "open-clip") {
                return Ok(None);
            }
            Play(i)
        }
        Play(i) => {
            if run.click.is_none() {
                let Some(s) = active(world, run, OUTPUT).filter(|s| s.clip == i && s.timeline_open) else {
                    return Ok(None);
                };
                if s.dirty() || !s.history.is_empty() || s.cursor != 0 || s.saved_cursor != Some(0) {
                    return Err("重开继承了旧的会话历史".into());
                }
                if world.resource::<AnimationEditorState>().playing
                    || embedded_frame(world, &run.assets, OUTPUT).is_none_or(|(_, _, pose, _)| pose.time != 0.)
                {
                    return Ok(None);
                }
                run.multi.playback = Some((AnimationDocumentVersion::capture(s), check_model(&s.document, 2, true)?));
            }
            if !click_animation(world, run, window, AnimationCommand::TogglePlayback) {
                return Ok(None);
            }
            run.multi.first = None;
            Pose(i)
        }
        Pose(i) => {
            let Some((time, x)) = observed(world, run, i)? else {
                return Ok(None);
            };
            let (first, offset) = *run.multi.first.get_or_insert((time, x));
            if time < first {
                run.multi.first = Some((time, x));
            }
            if time <= first || (x - offset).abs() < 0.02 {
                return Ok(None);
            }
            run.steps
                .insert(format!("play_{i}"), json!({"clip":i,"name":CLIPS[i],"times":[first,time],"x":[offset,x]}));
            Shot(i)
        }
        Shot(i) => {
            // 等到可见角色偏离静置位置再请求截图。等待 GPU 回读期间无需重新启动播放。
            if run.capture.is_none() && observed(world, run, i)?.is_none_or(|(_, x)| x.abs() < 0.14) {
                return Ok(None);
            }
            if !capture_canvas(world, run, IMAGES[i], evidence::Region::Weapons)? {
                return Ok(None);
            }
            if i == 1 {
                return Ok(Some(Stage::Complete));
            }
            Playback(1)
        }
    };
    Ok(Some(Stage::MultiSource(next)))
}

fn observed(world: &World, run: &Run, index: usize) -> Result<Option<(f32, f32)>, String> {
    let Some(s) = active(world, run, OUTPUT).filter(|s| s.clip == index) else {
        return Ok(None);
    };
    if !world.resource::<AnimationEditorState>().playing {
        return Ok(None);
    }
    let Some((_, ids)) = run.multi.playback.as_ref().filter(|(version, _)| version.matches(s)) else {
        return Err("播放期间重开文档发生替换".into());
    };
    displayed_pose(world, run, OUTPUT, index, *ids)
}

/// 导入试播和重开播放共读前台蒙皮容器、实际关节实体与相机可见的网格。
fn displayed_pose(world: &World, run: &Run, file: &str, index: usize, [root, joint, mesh]: [usize; 3])
    -> Result<Option<(f32, f32)>, String>
{
    let Some((binding, front, pose, _)) = embedded_frame(world, &run.assets, file) else {
        return Ok(None);
    };
    if pose.clip != index || pose.draft.is_some() || !(0.0..=1.0).contains(&pose.time)
        || pose.rig.error.is_some() || pose.rig.mix != (file == TARGET)
        || file == OUTPUT && pose.rig.trial_clip.strong_count() != 0
    {
        return Err("当前显示的动作、试播状态或姿态不符".into());
    }
    let Some(surface) = binding
        .model_node(front, mesh)
        .and_then(|node| skin::surface_at(world, node, 2))
        .filter(|surface| surface.visible_skinned && surface.in_view)
    else {
        return Ok(None);
    };
    let Some(skin) = world.get::<bevy::mesh::skinning::SkinnedMesh>(surface.entity) else {
        return Ok(None);
    };
    let (Some(a), Some(b)) = (binding.node(front, root), binding.node(front, joint)) else {
        return Ok(None);
    };
    if skin.joints != [a, b] {
        return Err("实际可见网格未按输出顺序绑定这套关节".into());
    }
    let local = |id| {
        binding
            .node(front, id)
            .filter(|&entity| world.get::<InheritedVisibility>(entity).is_some_and(|v| v.get()))
            .and_then(|entity| world.get::<Transform>(entity))
            .zip(pose.local.get(id))
            .filter(|(shown, published)| shown.to_matrix().abs_diff_eq(published.to_matrix(), 1e-5))
            .map(|(shown, _)| shown)
    };
    let (Some(root), Some(joint)) = (local(root), local(joint)) else {
        return Ok(None);
    };
    if file == TARGET {
        let (Some(other_root), Some(other_joint)) = (local(0), local(1)) else { return Ok(None); };
        if !other_root.rotation.abs_diff_eq(Quat::IDENTITY, 1e-5)
            || !other_joint.translation.abs_diff_eq(Vec3::new(0., 0.65, 0.), 1e-5)
        {
            return Err("试播误驱动未选角色的同名关节".into());
        }
    }
    let (point, axes) = expected(index, pose.time);
    if !joint.translation.abs_diff_eq(point, 1e-5) || !root.rotation.abs_diff_eq(axes, 1e-5) {
        return Err(format!("片段 {index} 实际发布的局部姿态不符，播放时间 {}", pose.time));
    }
    Ok(Some((pose.time, joint.translation.x)))
}
