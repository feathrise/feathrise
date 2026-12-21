//! 将当前演出追加到工程触发规则，规则表单负责采用与后续显式保存。
use feathrise_editor_documents_model::project_rules::{ActionForm, RuleEdit, RuleForm, RulesForm, TriggerForm, apply_pages};
use feathrise_editor_documents_model::session::{
    DocumentNotice, cinematic::components::{Bind, BindingField, ToggleBinding},
    rules::{StageBoundRule, load_sidebar_project_rules_document, open_or_create},
    source::is_project,
};
use feathrise_editor_scene_model::sidebars::EditorRightSidebarTab;
use super::*;
use bevy::{
    input_focus::InputFocus,
    tasks::IoTaskPool,
    text::{EditableText, FontSourceTemplate},
};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, colors as c};
use std::{path::PathBuf, sync::atomic::{AtomicBool, Ordering}};
#[derive(Component, Clone, Default)]
struct BindingOptions;

pub(super) fn toggle_button() -> impl Scene {
    bsn! {ToggleBinding InteractionButton
    Node{height:px(22),padding:UiRect::horizontal(px(5)),align_items:AlignItems::Center,border:px(1),border_radius:BorderRadius::all(px(3))}
    BackgroundColor(c::SLOT_BG) BorderColor::all(c::COPPER_BORDER_WEAK)
    Children[Text("绑定触发规则…") TextColor(c::TEXT_PRIMARY) TextFont{font:FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),font_size:px(11)} Pickable::IGNORE]}
}
fn field(kind: BindingField, label: &'static str, initial: &'static str) -> impl Scene {
    bsn! {Node{width:percent(100),column_gap:px(3),height:px(24),flex_shrink:0.0,align_items:AlignItems::Center}
    Children[Text(label) TextColor(c::TEXT_MUTED) TextFont{font:FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),font_size:px(11)}
    -- ~{kind} feathrise_editor_core::EditorTextInput ~{bevy::input_focus::tab_navigation::TabIndex(0)} ~{bevy::ui::FocusPolicy::Block}
    bevy::text::TextCursorStyle::default() ~{EditableText{allow_newlines:false,..EditableText::new(initial)}}
    TextLayout::no_wrap() TextFont{font:FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),font_size:px(11)}
    TextColor(c::TEXT_VALUE) BackgroundColor(c::INPUT_BG) BorderColor::all(c::COPPER_BORDER_WEAK)
    Node{flex_grow:1.0,min_width:px(25),height:px(22),border:px(1),padding:UiRect::horizontal(px(3)),overflow:Overflow::clip()}]}
}
pub(super) fn panel() -> impl Scene {
    bsn! {BindingOptions Node{display:Display::None,width:percent(100),flex_direction:FlexDirection::Column,flex_shrink:0.0,row_gap:px(2)}
    Children[
    @field(BindingField::Event,"事件","location.entered")-- @field(BindingField::Target,"目标（可选）","")
    ]}
}
pub(super) fn create_button() -> impl Scene {
    bsn! { Bind InteractionButton
        Node { display: Display::None, height: px(22), padding: UiRect::horizontal(px(5)),
            align_items: AlignItems::Center, border: px(1), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(c::SLOT_BG) BorderColor::all(c::COPPER_BORDER_WEAK)
        Children [Text("创建触发规则") TextColor(c::TEXT_PRIMARY)
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),
                font_size: px(11) } Pickable::IGNORE]
    }
}
/// 选项属于展开它的演出文件。切到另一个演出，旧目标不会被当成当前绑定。
fn toggle(
    docs: Res<DocumentState>,
    buttons: Query<&EditorButtonClick, (Changed<EditorButtonClick>, With<ToggleBinding>)>,
    mut nodes: Query<
        (&mut Node, Has<ToggleBinding>),
        Or<(With<ToggleBinding>, With<BindingOptions>, With<Bind>)>,
    >,
    mut fields: Query<(&BindingField, &mut EditableText)>,
    mut opened: Local<Option<(String, u64)>>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
) {
    let doc = docs.current().filter(|d| {
        in_scene(&docs) && !is_project(&d.path)
    });
    let owns = |opened: &Option<(String, u64)>| {
        doc.is_some_and(|d| {
            opened
                .as_ref()
                .is_some_and(|(p, g)| p == &d.path && *g == d.generation)
        })
    };
    if buttons.iter().any(EditorButtonClick::is_clicked)
        && let Some(d) = doc
    {
        let current = owns(&opened);
        if current && sidebar.right == EditorRightSidebarTab::Cinematic {
            *opened = None;
        } else {
            *opened = Some((d.path.clone(), d.generation));
            sidebar.reveal_cinematic_properties();
            if !current {
                for (kind, mut text) in &mut fields {
                    let initial = if *kind == BindingField::Event { "location.entered" } else { "" };
                    feathrise_editor_ui::replace_single_line_value(&mut text, initial, None);
                }
            }
        }
    }
    for (mut node, button) in &mut nodes {
        let display = if if button { doc.is_some() } else {
            owns(&opened) && sidebar.right == EditorRightSidebarTab::Cinematic
        } {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
}
struct Intent {
    root: PathBuf,
    project: PathBuf,
    id: String,
    event: String,
    target: String,
}
struct Pending {
    film: Identity,
    intent: Intent,
    cancelled: Arc<AtomicBool>,
    phase: Phase,
}
enum Phase {
    Open(Task<Result<(PathBuf, bool), String>>),
    Waiting(PathBuf),
    Edit {
        key: Identity,
        result: Task<Result<InsertedRule, String>>,
    },
}
pub(super) struct InsertedRule {
    pub index: usize,
    pub source: Arc<str>,
    pub pages: Vec<Arc<str>>,
}
pub(super) fn insert(
    source: &str,
    pages: &[Arc<str>],
    event: &str,
    target: &str,
    id: &str,
) -> Result<InsertedRule, String> {
    let rules = RulesForm::parse(source)?.rules;
    let when = TriggerForm::Event { event: event.into(), target: (!target.is_empty()).then(|| target.into()) };
    let action = ActionForm::Request { request: "cinematic.play".into(), target: id.into() };
    if rules.iter().any(|rule| rule.when == when && rule.actions.contains(&action)) {
        return Err("这个事件已经绑定到所选演出".into());
    }
    let value = RuleForm {
        id: format!("play_{}", bevy::asset::uuid::Uuid::new_v4().simple()),
        when, actions: vec![action], tag: None, once: false, conditions: Vec::new(),
    };
    let content = apply_pages(pages, None, RuleEdit::Rule { original: None, value })?
        .ok_or("工程规则未产生新绑定")?;
    Ok(InsertedRule { index: rules.len(), source: content.text, pages: content.pages })
}
pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        (toggle, drive).chain()
            .in_set(SceneEditorSystemSet::Tasks)
            .in_set(CinematicStage::Bind)
            .after(super::sync),
    );
}
fn drive(
    s: Res<Studio>,
    mut docs: ResMut<DocumentState>,
    editor: Res<DocumentContext>,
    mut notice: MessageWriter<DocumentNotice>,
    mut focus: ResMut<InputFocus>,
    buttons: Query<&EditorButtonClick, (With<Bind>, Changed<EditorButtonClick>)>,
    fields: Query<(&BindingField, &EditableText)>,
    mut stage: MessageWriter<StageBoundRule>,
    mut pending: Local<Option<Pending>>,
) {
    let open = editor.open && !editor.close_requested;
    if let Some(job) = pending.as_mut() {
        if !open || docs.root != job.intent.root
            || docs.project_root.as_ref() != Some(&job.intent.project)
            || active(&docs).as_ref() != Some(&job.film)
        {
            // 首次创建仍由公共规则入口原子发布。切走后拒绝旧文件发布，也不让迟到结果占用新表单。
            job.cancelled.store(true, Ordering::Release);
        }
        if job.cancelled.load(Ordering::Acquire) {
            // 取消不能抢占正在运行的任务，实际结束后才归还唯一的绑定槽。
            let finished = match &mut job.phase {
                Phase::Open(work) => check_ready(work).is_some(),
                Phase::Waiting(_) => true,
                Phase::Edit { result, .. } => check_ready(result).is_some(),
            };
            if finished { pending.take(); }
            return;
        }
        match &mut job.phase {
            Phase::Open(work) => {
                if let Some(r) = check_ready(work) {
                    match r.and_then(|(path, _)| {
                        load_sidebar_project_rules_document(&mut docs, &path)?;
                        Ok(path)
                    }) {
                        Ok(path) => job.phase = Phase::Waiting(path),
                        Err(e) => {
                            notice.write(DocumentNotice(e));
                            pending.take();
                        }
                    }
                }
            }
            Phase::Waiting(path) => {
                if let Some(d) = docs
                    .rules_sidebar_document()
                    .filter(|d| d.disk.path == *path)
                {
                    let src = d.source.clone();
                    let err = docs.file_change_pending(&d.path) || docs.is_loading(&d.path);
                    if err {
                        notice.write(DocumentNotice("规则文件正在重新载入或移动，请重试".into()));
                        pending.take();
                        return;
                    }
                    let pages = d.pages.clone();
                    let (e, t, id) = (
                        job.intent.event.clone(),
                        job.intent.target.clone(),
                        job.intent.id.clone(),
                    );
                    let key = Identity::of(d);
                    job.phase = Phase::Edit {
                        key,
                        result: AsyncComputeTaskPool::get()
                            .spawn(async move { insert(&src, &pages, &e, &t, &id) }),
                    };
                } else if !docs.sidebar_rules.error.is_empty() {
                    notice.write(DocumentNotice(docs.sidebar_rules.error.clone()));
                    pending.take();
                }
            }
            Phase::Edit { key, result } => {
                if let Some(result) = check_ready(result) {
                    match result {
                        Ok(added) => {
                            // 规则表单接收时再次校验两份文档的确切修订，避免覆盖期间的新输入。
                            stage.write(StageBoundRule {
                                film: job.film.clone(),
                                target: key.clone(),
                                source: added.source,
                                pages: added.pages,
                                index: added.index,
                            });
                        }
                        Err(error) => { notice.write(DocumentNotice(error)); }
                    }
                    pending.take();
                }
            }
        }
        return;
    }
    if !open || !buttons.iter().any(EditorButtonClick::is_clicked) {
        return;
    }
    // 绑定的是此刻展示的有效修订。标签刚切换或源文件重载时不能沿用上个演出的 ID。
    let current = active(&docs)
        .filter(|k| !is_project(&k.path) && s.key.as_ref() == Some(k));
    let Some((owner, film)) = current.zip(s.timeline.as_ref()) else {
        notice.write(DocumentNotice("请等当前工程演出载入后再绑定触发规则".into()));
        return;
    };
    let Some(project) = docs.project_root.clone() else {
        return;
    };
    let root = docs.root.clone();
    let mut event = String::new();
    let mut target = String::new();
    for (k, input) in &fields {
        if feathrise_editor_documents_model::ui_layout::input_pending(input) {
            notice.write(DocumentNotice("请先完成当前输入".into()));
            return;
        }
        let value = input.value().to_string().trim().to_owned();
        match k {
            BindingField::Event => event = value,
            BindingField::Target => target = value,
        }
    }
    if event.is_empty() {
        notice.write(DocumentNotice("请输入触发事件名称".into()));
        return;
    }
    focus.clear();
    let (p, a) = (project.clone(), root.clone());
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel = cancelled.clone();
    let work = IoTaskPool::get().spawn(async move { open_or_create(&p, &a, &cancel) });
    *pending = Some(Pending {
        intent: Intent {
            project,
            root,
            id: film.film.id.clone(),
            event,
            target,
        },
        film: owner,
        cancelled,
        phase: Phase::Open(work),
    });
}
