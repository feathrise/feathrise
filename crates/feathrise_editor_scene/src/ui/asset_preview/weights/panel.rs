//! 挂载蒙皮权重右栏，构造画布选骨入口，并用原会话回显工具状态。

use feathrise_editor_glb_model::weights::Tool;
use super::super::{
    animation::{AnimationEditorState, AnimationPreviewRuntime}, gltf_tree::PoseWeightSelection, rigging::RiggingState,
};
use super::{
    resources::{Session, WeightEditor},
    systems::{Gate, Target},
};
use crate::{
    components::SceneEditorRightPanelScroll,
    resources::SceneEditorState,
    ui::{
        sidebars::{
            EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage,
            SceneEditorSidebarState,
        },
        theme as colors,
        tooltips::{EditorTooltipTarget, TooltipAction},
    },
    viewport::{components::ViewportHost, modes::ViewportMode},
};
use bevy::{
    gltf::Gltf,
    prelude::*,
    ui::{InteractionDisabled, RelativeCursorPosition},
};
use feathrise_editor_ui::{
    ButtonColors, UiInteraction, localization::EditorLocale,
};
use feathrise_editor_weights_model::WeightPanelScenes;
pub(super) use feathrise_editor_weights_model::components::{Action, EditControls, Entry, Label};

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

#[derive(Component, Clone, Default)]
pub(crate) struct BoneToolRail;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Amount,
    Radius,
    Strength,
}

pub(crate) fn viewport_tools(host: ViewportHost) -> impl Scene {
    let rail = feathrise_editor_ui::viewport_tools::rail(|mode| {
        let (action, tooltip) = match mode {
            ViewportMode::Select => (Action::Mode(Tool::Bone), TooltipAction::WeightSelect),
            ViewportMode::Edit => (Action::Edit, TooltipAction::WeightEdit),
            _ => return None,
        };
        Some(Box::new(bsn! { ~{action} ~{NORMAL} EditorTooltipTarget(tooltip) }))
    });
    bsn! { @rail BoneToolRail ~{host} }
}

/// 在原右栏页根合成布局，页签身份、滚轮命中和布局子树共用同一个实体。
pub(crate) fn sidebar_page(scenes: &WeightPanelScenes) -> impl Scene + use<> {
    let panel = (scenes.panel)();
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Weights))
        SceneEditorRightPanelScroll RelativeCursorPosition::default() ScrollPosition::default()
        @panel
    }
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
        Action::Open | Action::OpenScene => ("编辑蒙皮权重", "Edit skin weights"),
        Action::OpenFromPose => ("在此帧修权", "Edit weights at this frame"),
        Action::FinishPose => ("完成并返回动作", "Finish and return to animation"),
        Action::Discard if session.is_some_and(Session::dirty) => ("丢弃草稿", "Discard draft"),
        Action::Discard => ("关闭工具", "Close tool"),
        Action::Rest => ("静置编辑", "Rest pose"),
        Action::Compare if session.is_some_and(|session| session.original) => {
            ("查看草稿", "Show draft")
        }
        Action::Compare => ("查看原始", "Show original"),
        Action::Heat => ("热力图", "Heatmap"),
        Action::Skeleton => ("骨架", "Skeleton"),
        Action::Visible => ("可见面", "Visible only"),
        Action::Mirror => ("镜像", "Mirror"),
        Action::Mask => ("仅选区", "Selection mask"),
        Action::Mesh(-1) => ("上一图元", "Previous primitive"),
        Action::Mesh(_) => ("下一图元", "Next primitive"),
        Action::Lock
            if session.is_some_and(|session| session.current_locks()[session.joint as usize]) =>
        {
            ("解锁权重", "Unlock weights")
        }
        Action::Lock => ("锁定权重", "Lock weights"),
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
        Action::Remove => ("移除影响", "Remove"),
    };
    tr(locale, zh, en)
}

pub(super) fn present(
    mut commands: Commands,
    state: Res<WeightEditor>,
    target: Target,
    gate: Gate,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    locale: Option<Res<EditorLocale>>,
    animation: Option<Res<AnimationEditorState>>,
    motion_preview: Option<Res<AnimationPreviewRuntime>>,
    selection: PoseWeightSelection,
    rigging: Option<Res<RiggingState>>,
    gltfs: Option<Res<Assets<Gltf>>>,
    mut buttons: Query<(
        Entity,
        &Action,
        &UiInteraction,
        &mut ButtonColors,
        &mut BackgroundColor,
        Has<InteractionDisabled>,
    )>,
    mut roots: Query<
        (&mut Node, Option<&Entry>, Has<EditControls>, Option<&ViewportHost>),
        Or<(With<Entry>, With<BoneToolRail>, With<EditControls>)>,
    >,
    mut labels: Query<(&Label, &mut Text)>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    let entry = sidebar.right == EditorRightSidebarTab::Assets
        && target
            .entry(rigging.as_deref(), gltfs.as_deref())
            .is_some_and(|path| editor.selected_asset.as_deref() == Some(path));
    let scene_entry = sidebar.right == EditorRightSidebarTab::Scene && target.scene_candidate();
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
            && !target.source_conflict(animation.as_deref(), session));
    let working = state.busy();
    let motion = session.is_some_and(|session| session.asset_motion_active(animation.as_deref()));
    let returning = session.is_some_and(|session| session.asset_source().is_some())
        && animation.as_ref().is_some_and(|animation| animation.weight_rest_active());
    let editable = rail && session.is_some_and(|session| !session.original) && !motion;
    let editing = rail && session.is_some_and(|session| session.tool != Tool::Bone);
    let finish = state.pose_handoff.is_none() && state.pose_return.as_ref().is_some_and(|entry|
        animation.as_deref().is_some_and(|animation| animation.can_return_to_pose(entry.bookmark.frame)));
    for (mut node, group, is_edit, host) in &mut roots {
        let visible = match group.map(|entry| entry.0) {
            Some(Action::Open) => entry,
            Some(Action::OpenScene) => scene_entry,
            Some(Action::OpenFromPose) => pose_entry,
            Some(Action::FinishPose) => finish,
            _ if is_edit => editing,
            _ => rail && host.is_none_or(|host| session.is_some_and(|session| session.host() == *host)),
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    for (entity, action, interaction, mut palette, mut background, disabled) in &mut buttons {
        let enabled = !working
            && match *action {
                Action::Open => entry && gate.can_press(&editor),
                Action::OpenScene => scene_entry && state.awaiting_scene.is_none() && gate.can_press(&editor),
                Action::OpenFromPose => frame_ready && gate.can_press(&editor),
                Action::FinishPose => finish && gate.can_press(&editor),
                Action::Discard => session.is_some(),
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
                _ => session.is_some(),
            };
        if enabled == disabled {
            if enabled {
                commands.entity(entity).remove::<InteractionDisabled>();
            } else {
                commands.entity(entity).insert(InteractionDisabled);
            }
        }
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
            _ => false,
        });
        let desired = if selected { SELECTED } else { NORMAL };
        if *palette != desired {
            *palette = desired;
            background.0 = match *interaction {
                UiInteraction::None => desired.normal,
                UiInteraction::Hovered => desired.hovered,
                UiInteraction::Pressed => desired.pressed,
            };
        }
    }
    for (&label, mut text) in &mut labels {
        let next = match label {
            Label::Button(Action::Rest) if returning && (state.problem.is_some() || state.pose_return.is_some()) => {
                tr(locale, "返回问题帧", "Return to issue").into()
            }
            Label::Button(Action::Rest) if returning => {
                tr(locale, "返回动作", "Return to animation").into()
            }
            Label::Button(Action::Rest) if motion && state.problem.is_some() => {
                tr(locale, "继续修权", "Edit selection").into()
            }
            Label::Button(Action::Mode(Tool::Point)) if motion => {
                tr(locale, "点选问题帧", "Pick on pose").into()
            }
            Label::Button(action) => caption(action, session, locale).to_owned(),
            Label::EntryNotice if pose_entry && state.notice.is_empty() && session.is_some_and(Session::dirty) => tr(
                locale,
                "权重草稿已保留，请处理当前草稿后再保存。",
                "Weight changes are kept in the draft. Resolve the draft before saving.",
            ).into(),
            Label::EntryNotice if (entry && session.is_none()) || scene_entry || pose_entry => state.notice.clone(),
            Label::EntryNotice => String::new(),
            Label::Notice if !state.notice.is_empty() => state.notice.clone(),
            Label::Notice if session.and_then(|s| s.doc.source_fallback_reason()).is_some() => tr(
                locale,
                "原作者关联已失效，当前按标准 GLB 中的实际节点编辑。",
                "The authoring links are stale. Editing the actual nodes in the standard GLB.",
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
                "选择「点选问题帧」后点击顶点，进入静置修权。",
                "Choose Pick on pose, then click a vertex to edit its weights.",
            )
            .into(),
            Label::Notice => String::new(),
            _ => session
                .map(|session| session_label(label, session, locale))
                .unwrap_or_default(),
        };
        if text.0 != next {
            text.0 = next;
        }
    }
}

fn session_label(label: Label, session: &Session, locale: EditorLocale) -> String {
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
        Label::Geometry => format!(
            "{}\nMesh {}/{} · {} {}",
            surface.name,
            surface.mesh,
            surface.primitive,
            draft.weights.len(),
            tr(locale, "顶点", "vertices")
        ),
        Label::Joint => format!(
            "{}  {}/{}",
            joint.name,
            usize::from(session.joint) + 1,
            surface.skin.joints.len()
        ),
        Label::Legend if session.heat && !session.original => tr(
            locale,
            "蓝 0 · 红 1 · 粉色为选区",
            "Blue 0 · Red 1 · Pink selection",
        )
        .into(),
        Label::Selection => {
            if let [index] = draft.selection.as_ref() {
                let row = draft.weights[*index as usize];
                let values = row
                    .joints
                    .into_iter()
                    .zip(row.weights)
                    .filter(|(_, weight)| *weight > 0.0)
                    .map(|(joint, weight)| {
                        format!(
                            "{}  {:.2}%",
                            surface.skin.joints[joint as usize].name,
                            weight * 100.0
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("{} {}\n{values}", tr(locale, "顶点", "Vertex"), index)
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
