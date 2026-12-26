//! 挂载蒙皮权重右栏，在共用画布工具栏上绑定选骨和修权动作。

use feathrise_editor_glb_model::weights::{Geometry, Tool, VertexWeights};
use super::animation::{AnimationEditorState, AnimationPreviewRuntime};
use super::{
    resources::{Draft, Session, WeightEditor},
    systems::{Gate, Target},
};
use feathrise_editor_scene_model::{
    sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    tree::asset::PoseWeightSelection,
    viewport::ViewportHost,
    workbench::{EditorTooltipTarget, TooltipAction},
};
use feathrise_editor_core::viewport::ViewportMode;
use feathrise_editor_weights_model::host::WeightHost;
use bevy::{
    ecs::system::SystemParam,
    gltf::Gltf,
    prelude::*,
    ui::InteractionDisabled,
};
use feathrise_editor_ui::{
    colors, ButtonColors, EditorChecked, UiInteraction, localization::EditorLocale,
    viewport_tools::{Tool as ViewportTool, ToolRail},
};
use feathrise_editor_weights_model::components::PanelPart;
pub(super) use feathrise_editor_weights_model::components::{Action, EditControls, Entry, Label, Field};

const NORMAL: ButtonColors = ButtonColors::new(
    colors::BUTTON_DEV_SMALL_NORMAL,
    colors::BUTTON_DEV_SMALL_HOVERED,
    colors::BUTTON_DEV_SMALL_PRESSED,
);
const SELECTED: ButtonColors = ButtonColors::new(
    colors::SELECT_BG,
    colors::SELECT_BG_HOVER,
    colors::SELECT_BG_PRESSED,
);
const CHECK: ButtonColors = ButtonColors::new(
    Color::NONE,
    colors::BUTTON_DEV_SMALL_HOVERED,
    colors::BUTTON_DEV_SMALL_PRESSED,
);
const DANGER: ButtonColors = ButtonColors::new(
    colors::DANGER_BG,
    colors::DANGER_BORDER,
    colors::DANGER_BG,
);

/// 当前文档始终使用同一根工具栏。权重只接管两项操作，显隐和选中样式由模式栏统一刷新。
#[derive(SystemParam)]
pub struct ViewportTools<'w, 's> {
    rail: Query<'w, 's, (&'static ViewportHost, &'static mut ToolRail)>,
    buttons: Query<'w, 's, (Entity, &'static ViewportTool, &'static mut EditorTooltipTarget, Has<Action>, Has<InteractionDisabled>)>,
}

impl ViewportTools<'_, '_> {
    pub fn bind(&mut self, commands: &mut Commands, current: Option<(ViewportHost, ViewportMode)>, busy: bool) {
        let Ok((owner, mut rail)) = self.rail.single_mut() else { return; };
        let active = current.filter(|(host, _)| host == owner).map(|(_, mode)| mode);
        if active.is_none() && rail.weights.is_none() { return; }
        if rail.weights != active { rail.weights = active; }
        for (entity, tool, mut tooltip, bound, disabled) in &mut self.buttons {
            let (action, hint) = match tool.0 {
                ViewportMode::Select => (Action::Mode(Tool::Bone), TooltipAction::WeightSelect),
                ViewportMode::Edit => (Action::Edit, TooltipAction::WeightEdit),
                _ => continue,
            };
            if active.is_none() {
                commands.entity(entity).remove::<(Action, InteractionDisabled)>();
                if tooltip.0 == hint { tooltip.0 = TooltipAction::ViewportMode(tool.0); }
                continue;
            }
            if !bound { commands.entity(entity).insert(action); }
            if tooltip.0 != hint { tooltip.0 = hint; }
            set_enabled(commands, entity, !busy, disabled);
        }
    }
}

fn set_enabled(commands: &mut Commands, entity: Entity, enabled: bool, disabled: bool) {
    if enabled != disabled { return; }
    if enabled { commands.entity(entity).remove::<InteractionDisabled>(); }
    else { commands.entity(entity).insert(InteractionDisabled); }
}

pub(super) fn tr(
    locale: EditorLocale,
    chinese: &'static str,
    english: &'static str,
) -> &'static str {
    if locale == EditorLocale::English {
        english
    } else {
        chinese
    }
}

fn caption(action: Action, session: Option<&Session>, locale: EditorLocale) -> &'static str {
    let (zh, en) = match action {
        Action::Open => ("编辑蒙皮权重", "Edit skin weights"),
        Action::OpenFromPose => ("在此帧修权", "Edit weights at this frame"),
        Action::FinishPose => ("完成并返回动作", "Finish and return to animation"),
        Action::Discard => ("丢弃草稿", "Discard draft"),
        Action::Close => ("关闭工具", "Close tool"),
        Action::Rest => ("静置编辑", "Rest pose"),
        Action::Compare if session.is_some_and(|session| session.original) => {
            ("查看草稿", "Show draft")
        }
        Action::Compare => ("查看原始", "Show original"),
        Action::Heat => ("热力图", "Heatmap"),
        Action::Skeleton => ("骨架", "Skeleton"),
        Action::Visible => ("可见面", "Visible only"),
        Action::Mirror => ("镜像", "Mirror"),
        Action::Mask => ("仅选区", "Selection only"),
        Action::Mesh(-1) => ("上一图元", "Previous primitive"),
        Action::Mesh(_) => ("下一图元", "Next primitive"),
        Action::Lock
            if session.is_some_and(|session| session.current_locks()[session.joint as usize]) =>
        {
            ("解锁", "Unlock")
        }
        Action::Lock => ("锁定", "Lock"),
        Action::Clear => ("清选", "Clear"),
        Action::Edit => ("编辑权重", "Edit weights"),
        Action::Mode(Tool::Bone) => ("选骨骼", "Pick bone"),
        Action::Mode(Tool::Point) => ("选点", "Vertex"),
        Action::Mode(Tool::Set) => ("设定权重", "Set weight"),
        Action::Mode(Tool::Add) => ("增重", "Add"),
        Action::Mode(Tool::Subtract) => ("减重", "Subtract"),
        Action::Mode(Tool::Smooth) => ("平滑", "Smooth"),
        Action::Apply if session.is_some_and(|session| session.tool == Tool::Set) => {
            ("应用数值", "Apply value")
        }
        Action::Apply => ("设定权重", "Set weight"),
        Action::Assign => ("指定归属", "Assign"),
        Action::TransferSource => ("设为来源", "Use as source"),
        Action::Transfer if session.is_some_and(|s| s.mask) => ("传递到选区", "Transfer to selection"),
        Action::Transfer => ("传递到整个图元", "Transfer to primitive"),
        Action::BindGarment => ("绑定已复制服装", "Bind copied garment"),
        Action::MarkGarment if session.is_some_and(super::garment::marked) => ("更新部件", "Update garment"),
        Action::MarkGarment => ("标记为服装", "Mark as garment"),
        Action::UnmarkGarment => ("移除标记", "Remove marker"),
        Action::Inspect => ("选中微小权重", "Select weak weights"),
        Action::Clean if session.is_some_and(|s| s.mask) => ("清理选区", "Clean selection"),
        Action::Clean => ("清理整个图元", "Clean primitive"),
        Action::Remove => ("移除影响", "Remove"),
    };
    tr(locale, zh, en)
}

/// 对照时名称、百分比和条宽都取视口正在显示的那份权重。多选没有唯一的影响表。
fn selected_vertex(draft: &Draft, original: bool) -> Option<VertexWeights> {
    let [index] = draft.selection.as_ref() else { return None };
    let weights = if original { &draft.original } else { &draft.weights };
    weights.get(*index as usize).copied()
}

fn influence(vertex: Option<VertexWeights>, slot: usize) -> Option<(usize, f32)> {
    let row = vertex?;
    let weight = row.weights[slot];
    (weight > 0.).then_some((row.joints[slot], weight * 100.))
}

pub(super) fn present(
    mut commands: Commands,
    state: Res<WeightEditor>,
    target: Target,
    gate: Gate,
    editor: Res<WeightHost>,
    sidebar: Res<SceneEditorSidebarState>,
    locale: Option<Res<EditorLocale>>,
    animation: Option<Res<AnimationEditorState>>,
    motion_preview: Option<Res<AnimationPreviewRuntime>>,
    selection: PoseWeightSelection,
    gltfs: Option<Res<Assets<Gltf>>>,
    mut tools: ViewportTools,
    mut buttons: Query<(
        Entity,
        &Action,
        &UiInteraction,
        &mut ButtonColors,
        &mut BackgroundColor,
        Has<InteractionDisabled>,
        Option<&mut EditorChecked>,
    )>,
    mut roots: Query<
        (&mut Node, Option<&Entry>, Has<EditControls>, Option<&PanelPart>),
        (Without<Label>, Or<(With<Entry>, With<EditControls>, With<PanelPart>)>),
    >,
    mut labels: Query<(&Label, &mut Text, &mut Node)>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    let entry = sidebar.right == EditorRightSidebarTab::Assets
        && target
            .entry(gltfs.as_deref())
            .is_some() && editor.target_selected;
    let pose_entry = entry && animation.as_deref().is_some_and(|animation|
        animation.can_begin_pose_weights() && selection.joint(animation).is_some());
    let frame_ready = pose_entry && match (animation.as_deref(), motion_preview.as_deref(), selection.binding(), target.path()) {
        (Some(animation), Some(motion), Some(binding), Some(path)) => {
            target.key().and_then(|key| target.owner(&key).and_then(|owner|
                super::systems::frozen_source(animation, &key, owner)))
                .is_some_and(|source| target.pose_projection_ready(&source, binding))
                && motion.displayed_weight_frame(animation, binding, path).is_some()
        }
        _ => false,
    };
    let session = state
        .session
        .as_ref()
        .filter(|session| target.matches(&session.key));
    let rail = sidebar.right == EditorRightSidebarTab::Weights
        && gate.open(&editor)
        && state.pose_handoff.is_none()
        && session.is_some_and(|session| target.visible(session) && !session.stale && target.projection_ready(session)
            && !super::systems::source_conflict(animation.as_deref(), session));
    let working = state.busy();
    let motion = session.is_some() && animation.as_deref().is_some_and(AnimationEditorState::weight_motion_active);
    let returning = session.is_some()
        && animation.as_ref().is_some_and(|animation| animation.weight_rest_active());
    let editable = rail && session.is_some_and(|session| !session.original) && !motion;
    let editing = rail && session.is_some_and(|session| session.tool != Tool::Bone);
    tools.bind(&mut commands, rail.then_some(
        (target.host(), if editing { ViewportMode::Edit } else { ViewportMode::Select })), working);
    let finish = state.pose_handoff.is_none() && state.pose_return.as_ref().is_some_and(|entry|
        animation.as_deref().is_some_and(|animation| animation.can_return_to_pose(entry.bookmark.frame)));
    let exit = session.map(|s| Action::exit_for(s.dirty()));
    let vertex = session.and_then(|s| selected_vertex(&s.drafts[s.surface], s.original));
    for (mut node, group, is_edit, part) in &mut roots {
        let visible = match group.map(|entry| entry.0) {
            Some(Action::Open) => entry,
            Some(Action::OpenFromPose) => pose_entry,
            Some(Action::FinishPose) => finish,
            Some(action @ (Action::Close | Action::Discard)) => exit == Some(action),
            _ if is_edit => editing,
            _ => match part.copied() {
                Some(PanelPart::Legend) => session.is_some_and(|s| s.heat && !s.original),
                Some(PanelPart::Wearable) => editable && editing,
                Some(PanelPart::LockIcon(locked)) => session.is_some_and(|s| s.current_locks()[s.joint as usize] == locked),
                Some(PanelPart::Influence(slot)) => influence(vertex, slot).is_some(),
                Some(PanelPart::Fill(slot)) => {
                    let width = percent(influence(vertex, slot).map_or(0., |(_, value)| value.clamp(0., 100.)));
                    if node.width != width { node.width = width; }
                    continue;
                }
                None => rail,
            }
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    for (entity, action, interaction, mut palette, mut background, disabled, checked) in &mut buttons {
        let enabled = !working
            && match *action {
                Action::Open => entry && gate.can_press(&editor),
                Action::OpenFromPose => frame_ready && gate.can_press(&editor),
                Action::FinishPose => finish && gate.can_press(&editor),
                Action::Close | Action::Discard => exit == Some(*action),
                Action::Rest => session.is_some() && (motion || returning),
                Action::Mode(Tool::Bone) | Action::Edit => rail,
                Action::Mode(tool) => session.is_some_and(|session| !motion || tool == Tool::Point
                    || tool.paint() && !session.original),
                Action::Apply | Action::Assign | Action::Remove => {
                    editable
                        && session.is_some_and(|session| {
                            !session.drafts[session.surface].selection.is_empty()
                                && !session.current_locks()[session.joint as usize]
                        })
                }
                Action::Mirror => session.is_some_and(|session| {
                    session.doc.surface(session.surface).skin.mirror.is_some()
                }),
                Action::Mesh(_) => session.is_some_and(|session| session.doc.surface_count() > 1),
                Action::TransferSource => editable,
                Action::Transfer | Action::Inspect | Action::Clean => editable && session.is_some_and(|s|
                    (!s.mask || !s.drafts[s.surface].selection.is_empty())
                        && (*action != Action::Transfer || s.transfer_source.is_some_and(|from| from != s.surface)
                            || state.external_body(s).is_some())),
                Action::BindGarment | Action::MarkGarment | Action::UnmarkGarment => editable && editing
                    && session.is_some_and(|s| !s.dirty() && (*action != Action::UnmarkGarment || super::garment::marked(s)))
                    && (*action != Action::BindGarment || target.garment().is_some())
                    && animation.as_ref().is_some_and(|a| !a.busy()),
                _ => session.is_some(),
            };
        set_enabled(&mut commands, entity, enabled, disabled);
        let selected = session.is_some_and(|session| match *action {
            Action::Mode(tool) => session.tool == tool,
            Action::Edit => editing,
            Action::Apply => session.tool == Tool::Set,
            Action::Compare => session.original,
            Action::Heat => session.heat,
            Action::Skeleton => session.show_skeleton,
            Action::Visible => session.visible_only,
            Action::Mirror => session.mirror,
            Action::Mask => session.mask,
            Action::Lock => session.current_locks()[session.joint as usize],
            Action::TransferSource => session.transfer_source == Some(session.surface),
            _ => false,
        });
        let desired = if let Some(mut checked) = checked {
            checked.set_if_neq(EditorChecked(selected));
            CHECK
        } else if *action == Action::Discard {
            DANGER
        } else if selected { SELECTED } else { NORMAL };
        if *palette != desired {
            *palette = desired;
            background.0 = match *interaction {
                UiInteraction::None => desired.normal,
                UiInteraction::Hovered => desired.hovered,
                UiInteraction::Pressed => desired.pressed,
            };
        }
    }
    for (&label, mut text, mut node) in &mut labels {
        let next = match label {
            Label::Caption(zh, en) => tr(locale, zh, en).into(),
            Label::Button(Action::Rest) if returning && (state.problem.is_some() || state.pose_return.is_some()) => {
                tr(locale, "返回问题帧", "Return to issue").into()
            }
            Label::Button(Action::Rest) if returning => {
                tr(locale, "返回动作", "Return to animation").into()
            }
            Label::Button(Action::Rest) if motion && state.problem.is_some() => {
                tr(locale, "继续修权", "Edit selection").into()
            }
            Label::Button(action) => caption(action, session, locale).to_owned(),
            Label::TransferSource if let Some(body) = session.and_then(|s| state.external_body(s)) => {
                let from = body.doc.surface(body.surface);
                format!("{}  {} · {} #{}", tr(locale, "来源快照", "Source snapshot"), body.key.path, from.name, from.primitive)
            }
            Label::Wearable => session.map_or_else(String::new, |s| {
                let node = s.doc.surface(s.surface).node;
                let status = if super::garment::marked(s) { tr(locale, "已标记服装", "Garment") }
                    else { tr(locale, "未标记服装", "Unmarked") };
                format!("{status} · #{node} {}", s.source.nodes.get(node).map_or("", |n| n.name.as_str()))
            }),
            Label::Garment => if let Some(copy) = target.garment() {
                let source = copy.document.source_path().strip_prefix(&copy.root).unwrap_or(copy.document.source_path());
                format!("{}  {} #{}", tr(locale, "服装 → 当前身体图元", "Garment → active body"), source.display(), copy.node)
            } else {
                tr(locale, "先在 GLB 树选网格，点「复制为服装」", "Select a mesh in the GLB tree and copy it as a garment").into()
            },
            Label::EntryNotice if pose_entry && state.notice.is_empty() && session.is_some_and(Session::dirty) => tr(
                locale,
                "权重草稿已保留，请处理当前草稿后再保存。",
                "Weight changes are kept in the draft. Resolve the draft before saving.",
            ).into(),
            Label::EntryNotice if (entry && session.is_none()) || pose_entry => state.notice.clone(),
            Label::EntryNotice => String::new(),
            Label::Notice if !state.notice.is_empty() => state.notice.clone(),
            Label::Notice if session.and_then(|s| s.doc.source_fallback_reason()).is_some() => tr(
                locale,
                "原作者关联已失效，当前按标准 GLB 中的实际节点编辑。",
                "The authoring links are stale. Editing the actual nodes in the standard GLB.",
            ).into(),
            Label::Notice if editing && session.is_some_and(|s| s.doc.has_position_morph(Geometry::Skin(s.surface))) => tr(
                locale,
                "按画面中的形态选点和涂画，采样时请保持当前视角。",
                "Pick or paint the displayed shape. Keep the view still while sampling.",
            ).into(),
            Label::Notice if motion && state.pose_return.is_some() && session.is_some_and(|s| s.tool == Tool::Point) => tr(
                locale,
                "点击当前姿势的顶点后进入静置；返回问题帧时可按住 Shift 增选。",
                "Click a vertex to edit in the rest pose. Return to this pose and Shift-click to add vertices.",
            ).into(),
            Label::Notice if motion && session.is_some_and(|session| session.tool.paint()) => tr(
                locale,
                "画笔会暂停并编辑当前显示的动作帧。",
                "The brush pauses and edits the currently displayed animation frame.",
            ).into(),
            Label::Notice if motion && editing => tr(
                locale,
                "选择「选点」后点击当前帧的顶点，进入静置修权。",
                "Choose Vertex, then click a vertex on this pose to edit its weights.",
            )
            .into(),
            Label::Notice => String::new(),
            _ => session
                .map(|session| session_label(label, session, vertex, locale))
                .unwrap_or_default(),
        };
        if matches!(label, Label::Notice | Label::EntryNotice) {
            let display = if next.is_empty() { Display::None } else { Display::Flex };
            if node.display != display { node.display = display; }
        }
        if text.0 != next {
            text.0 = next;
        }
    }
}

fn session_label(label: Label, session: &Session, vertex: Option<VertexWeights>, locale: EditorLocale) -> String {
    let surface = session.doc.surface(session.surface);
    let joint = &surface.skin.joints[session.joint as usize];
    let draft = &session.drafts[session.surface];
    match label {
        Label::Target => {
            if session.dirty() {
                format!(
                    "{}  ·  {}",
                    session.key.path,
                    tr(locale, "未保存", "Unsaved")
                )
            } else {
                session.key.path.clone()
            }
        }
        Label::Mode if session.tool == Tool::Bone => tr(locale, "选骨", "Pick bone").into(),
        Label::Mode => tr(locale, "修权", "Weights").into(),
        Label::Geometry => format!(
            "{} {} / {} {} · {} {}",
            tr(locale, "网格", "Mesh"), surface.mesh,
            tr(locale, "图元", "Part"), surface.primitive,
            draft.weights.len(), tr(locale, "顶点", "verts")
        ),
        Label::Surface => format!("{}  {} #{}", tr(locale, "图元", "Primitive"), surface.name, surface.primitive),
        Label::TransferSource => match session.transfer_source {
            Some(index) => {
                let source = session.doc.surface(index);
                format!("{}  {} #{}", tr(locale, "来源", "Source"), source.name, source.primitive)
            }
            None => tr(locale, "传递权重 · 先选身体，再选服装图元", "Select a body, then a garment primitive").into(),
        },
        Label::Joint => joint.name.clone(),
        Label::JointIndex => format!("{} / {}", usize::from(session.joint) + 1, surface.skin.joints.len()),
        Label::Displayed if session.original => tr(locale, "当前显示原始", "Showing original").into(),
        Label::Displayed => tr(locale, "当前显示草稿", "Showing draft").into(),
        Label::Influence(slot) => influence(vertex, slot)
            .and_then(|(index, _)| surface.skin.joints.get(index))
            .map(|bone| bone.name.rsplit(':').next().unwrap_or_default().to_owned())
            .unwrap_or_default(),
        Label::Percent(slot) => influence(vertex, slot)
            .map(|(_, value)| format!("{value:.2}%"))
            .unwrap_or_default(),
        Label::Selection => {
            if let [index] = draft.selection.as_ref() {
                format!("{}  {}", tr(locale, "选中顶点", "Selected vertex"), index)
            } else {
                format!(
                    "{} {}",
                    draft.selection.len(),
                    tr(locale, "个顶点已选", "vertices selected")
                )
            }
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn influences_follow_the_displayed_vertex_and_ignore_empty_slots_or_multiple_vertices() {
        let original = VertexWeights { joints: [5, 0, 0, 0], weights: [1., 0., 0., 0.] };
        let edited = VertexWeights { joints: [2, 5, 1, 0], weights: [0.5, 0.46, 0.04, 0.] };
        let mut draft = Draft {
            weights: Arc::from([original, edited]),
            saved: Arc::from([original, edited]),
            original: Arc::from([original; 2]),
            selection: Arc::from([1]),
            shaded: None,
        };
        let vertex = selected_vertex(&draft, false);
        assert_eq!(influence(vertex, 0), Some((2, 50.)));
        assert_eq!(influence(vertex, 1), Some((5, 46.)));
        assert_eq!(influence(vertex, 2), Some((1, 4.)));
        assert_eq!(influence(vertex, 3), None);
        assert_eq!(influence(selected_vertex(&draft, true), 0), Some((5, 100.)));
        draft.selection = Arc::from([0, 1]);
        assert!(selected_vertex(&draft, false).is_none());
        draft.selection = Arc::from([]);
        assert!(selected_vertex(&draft, false).is_none());
    }

    #[test]
    fn panel_separates_exclusive_tools_checkboxes_and_destructive_exit() {
        use bevy::input_focus::{AcquireFocus, InputFocus, tab_navigation::TabNavigationPlugin};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::scene::ScenePlugin, TabNavigationPlugin))
            .init_resource::<InputFocus>()
            .init_asset::<Font>()
            .init_asset::<Image>();
        let world = app.world_mut();
        world.spawn_scene(crate::scene::sidebar_page()).unwrap();
        let buttons: Vec<_> = world.query::<(&Action, &ChildOf, Has<EditorChecked>)>().iter(world)
            .map(|(&action, parent, check)| (action, parent.parent(), check)).collect();
        let button = |action| buttons.iter().find(|item| item.0 == action).unwrap();
        for tool in [Tool::Point, Tool::Add, Tool::Subtract, Tool::Smooth] {
            assert!(!button(Action::Mode(tool)).2);
        }
        for toggle in [Action::Visible, Action::Mirror, Action::Mask, Action::Heat, Action::Skeleton] {
            assert!(button(toggle).2);
        }
        for command in [Action::TransferSource, Action::Transfer, Action::BindGarment, Action::MarkGarment,
            Action::UnmarkGarment, Action::Inspect, Action::Clean] {
            assert!(!button(command).2);
        }
        let slots = world.query::<&feathrise_editor_weights_model::components::Slot>()
            .iter(world).map(|slot| slot.0).collect::<Vec<_>>();
        assert!(slots.contains(&Field::TransferStrength) && slots.contains(&Field::CleanThreshold));
        use feathrise_editor_weights_model::components::GarmentField;
        let window = world.spawn(Window::default()).id();
        let fields = world.query::<(Entity, &GarmentField, &bevy::text::EditableText)>()
            .iter(world).map(|(id, field, text)| (id, *field, text.allow_newlines)).collect::<Vec<_>>();
        for (kind, multiline) in [(GarmentField::Hide, true), (GarmentField::Tint, false)] {
            let &(focused_entity, _, _) = fields.iter().find(|(_, f, m)| *f == kind && *m == multiline).unwrap();
            world.trigger(AcquireFocus { focused_entity, window });
            assert_eq!(world.resource::<InputFocus>().get(), Some(focused_entity));
        }
        assert_eq!(Action::exit_for(false), Action::Close);
        assert_eq!(Action::exit_for(true), Action::Discard);
        assert_ne!(button(Action::Close).1, button(Action::Discard).1);
        assert_eq!(caption(Action::Close, None, EditorLocale::Chinese), "关闭工具");
        assert_eq!(caption(Action::Discard, None, EditorLocale::English), "Discard draft");
    }
}
