//! 自有沈照雪夹具的真窗口验收，走原按钮和鼠标手势，核对落盘、动作与多图元热力图。

use feathrise_editor_animation::{RigAnimationProbe, animation_overlay_submitted, rig_animation_identity};
use feathrise_editor_glb_model::weights::{SurfaceInfo, Tool, VertexWeights};
use super::super::{
    AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace, DocumentState, OpenAssetPreview,
    animation::{AnimationEditorState, rig_animation_probe},
    rigging::{RigAction, RiggingState},
    rigging_validation::{AnimationPickerStep, animation_picker_button, animation_picker_diagnostics,
        click_window_entity as click_fixture_window, moving_pose},
    types::{AssetPreviewCamera, AssetPreviewCanvas, AssetPreviewContent, AssetPreviewPhase},
};
use super::{
    panel::{Action, Field}, resources::WeightEditor,
};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    asset_catalog::{EditorAssetCatalog, request_asset_reveal},
    components::{SceneEditorActionButton, SceneEditorAssetRow},
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    types::{EditorAction, EditorView},
    ui::{
        actions::{HISTORY_READY, SAVE_PENDING},
        sidebars::{
            EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarState,
            SceneEditorSidebarTabButton,
        },
        viewport_toolbar::{ViewportToolbarExpandButton, ViewportToolbarScroll},
    },
    viewport::{components::ViewportHost, placement_move::MoveCamera, snapping::{SnapAction, SnapButton}},
    workbench::WorkbenchHeaderItem,
};
use bevy::{
    app::AppExit,
    input::{ButtonState, mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    math::DVec2,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk},
    ui::{InteractionDisabled, UiGlobalTransform},
    window::{PrimaryWindow, WindowEvent},
};
use feathrise_editor_ui::{EditorButtonClick, NumericInputDisabled, NumericInputValue};
use feathrise_scene_content::authoring_io::bytes_hash;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) mod tree;
mod large_skeleton;
mod pose_target;
mod shared_fixture;
mod shared_window;
#[cfg(test)]
mod transaction_tests;
#[cfg(test)]
mod batch_tests;
pub(crate) use pose_target::PoseTarget;

/// 写出可重排局部槽或复制共享网格；按实际节点和非零关节身份核对保存结果。
pub(super) fn saved_weights_match(document: &gltf::Gltf, surface: &SurfaceInfo, expected: &[VertexWeights]) -> Result<bool, String> {
    let node = document.nodes().nth(surface.node).ok_or("保存模型缺少来源节点")?;
    let saved_nodes: Vec<_> = node.skin().ok_or("保存节点缺少蒙皮")?.joints().map(|joint| joint.index()).collect();
    let primitive = node.mesh().and_then(|mesh| mesh.primitives().nth(surface.primitive)).ok_or("保存节点缺少目标图元")?;
    let reader = primitive.reader(|_| document.blob.as_deref());
    let joints = reader.read_joints(0).ok_or("保存模型缺少 JOINTS_0")?.into_u16();
    let weights = reader.read_weights(0).ok_or("保存模型缺少 WEIGHTS_0")?.into_f32();
    if joints.len() != expected.len() || weights.len() != expected.len() { return Ok(false); }
    Ok(joints.zip(weights).zip(expected).all(|((joints, weights), expected)| {
        weights == expected.weights && (0..4).all(|slot| {
            if weights[slot] == 0. { return true; }
            saved_nodes.get(usize::from(joints[slot])).zip(surface.skin.joints.get(expected.joints[slot]))
                .is_some_and(|(&saved, original)| saved == original.node)
        })
    }))
}

pub(crate) trait WeightObservation {
    fn pose_repair_diagnostic(&self, world: &World, time: f32) -> Value;
    fn pose_repair_drawn(&self, world: &World) -> bool;
    fn pose_repair_observation(&self) -> Option<(usize, usize, usize)>;
    fn pose_repair_selected_vertex(&self) -> Option<u32>;
}

impl WeightObservation for WeightEditor {

    /// 只记录本轮真实模型、书签和显示姿态，定位换代时哪一项身份失效。
    fn pose_repair_diagnostic(&self, world: &World, time: f32) -> Value {
        use super::super::animation::{AnimationPreviewRuntime, WeightBinding};
        let animation = world.resource::<AnimationEditorState>();
        let runtime = world.resource::<AnimationPreviewRuntime>();
        let binding = world.resource::<WeightBinding>();
        let preview = world.resource::<AssetPreviewState>();
        let target_matches = self.session.as_ref().is_some_and(|session| {
            world.get_resource::<AssetPreviewWorkspace>().zip(world.get_resource::<PresetWorkspaceState>())
                .zip(world.get_resource::<DocumentState>()).is_some_and(|((media, workspace), documents)|
                    super::systems::matches_key(&session.key, media, workspace, documents))
        });
        let session = self.session.as_ref().map(|session| {
            let asset = {
                let (source, owner) = (&session.source, session.owner);
                let model = animation.sessions.get(&session.key.root.join(&session.key.path));
                let shown = preview.displayed_model_document(source);
                let model_shown = model.and_then(|model| preview.displayed_model_document(&model.document));
                json!({"document":format!("{:p}", Arc::as_ptr(source)), "owner":format!("{owner:?}"),
                    "model_document":model.map(|model| format!("{:p}", Arc::as_ptr(&model.document))),
                    "same_document":model.is_some_and(|model| Arc::ptr_eq(source, &model.document)),
                    "source_conflict":super::systems::source_conflict(Some(animation), session),
                    "shown_source":shown.map(|shown| format!("{:?}/{}", shown.root, shown.generation)),
                    "shown_model":model_shown.map(|shown| format!("{:?}/{}", shown.root, shown.generation))})
            };
            json!({"key":format!("{:?}", session.key), "stale":session.stale, "asset":asset})
        });
        let pose = runtime.published_pose.as_ref().map(|pose| json!({
            "identity":format!("{:p}", Arc::as_ptr(pose)), "document":format!("{:p}", pose.document.as_ptr()),
            "clip":pose.clip, "time":pose.time,
            "matches_current":animation.current().is_some_and(|session| pose.matches_session(session))}));
        let entry = self.pose_return.as_ref().map(|entry| json!({
            "frame":format!("{:?}", entry.bookmark.frame), "current_frame":format!("{:?}", animation.weight_frame(entry.bookmark.frame.time)),
            "matches_frame":animation.matches_weight_frame(entry.bookmark.frame),
            "can_return":animation.can_return_to_pose(entry.bookmark.frame),
            "source_node":entry.source_node, "model_node":entry.model_node}));
        json!({"return":entry, "problem":self.problem.map(|problem| format!("{:?}", problem.frame)),
            "weight_rest":format!("{:?}", animation.weight_rest), "rest_active":animation.weight_rest_active(),
            "current_frame":format!("{:?}", animation.weight_frame(time)), "source":animation.source(),
            "source_revision":animation.source_revision(), "binding_request":animation.model_binding_revision,
            "binding_revision":binding.revision, "binding_ready":binding.ready(), "binding_active":binding.active,
            "binding_identity":binding.identity.as_ref().map(|id| json!({"source":id.source, "revision":id.revision,
                "request":id.request, "model":id.model, "embedded_generation":id.embedded_generation})),
            "published_binding":runtime.binding_revision, "published_root":format!("{:?}", runtime.in_place_hidden_scene),
            "frame_root":self.session.as_ref().and_then(|session| runtime.weight_frame_root(binding, &session.key.path))
                .map(|root| format!("{root:?}")),
            "published_pose":pose, "published_time":runtime.published_weight_time(animation),
            "can_edit_selected":animation.can_edit_selected(), "playing":animation.playing,
            "visible":animation.visible, "embedded_motion":animation.embedded_motion,
            "cursor":animation.current().map(|current| current.cursor),
            "source_changed":animation.current().map(|current| current.source_changed),
            "target_matches":target_matches, "session":session, "commit":self.commit.is_some(), "work":self.work.is_some(),
            "notice":self.notice})
    }

    /// 只在当前已显示的动作容器核对其 Mesh3d 实际使用的草稿网格。
    fn pose_repair_drawn(&self, world: &World) -> bool {
        use super::super::animation::{AnimationPreviewRuntime, WeightBinding};
        self.session.as_ref().and_then(|session| {
            world.get_resource::<AnimationPreviewRuntime>()?
                .weight_frame_root(world.get_resource::<WeightBinding>()?, &session.key.path)
        }).is_some_and(|root| super::preview::drawn(world, root, false))
    }

    /// 角色动作实窗夹具只读当前图元，核对选中的关节、顶点和真正改为该骨骼独占的权重。
    fn pose_repair_observation(&self) -> Option<(usize, usize, usize)> {
        let session = self.session.as_ref().filter(|session| !session.stale && !self.busy())?;
        let surface = session.doc.surface(session.surface);
        let draft = &session.drafts[session.surface];
        let assigned = draft.selection.iter().filter(|&&vertex| {
            let vertex = vertex as usize;
            draft.original[vertex].weight(session.joint) < 1.0
                && draft.weights[vertex].weight(session.joint) == 1.0
        }).count();
        Some((surface.skin.joints[usize::from(session.joint)].node, draft.selection.len(), assigned))
    }

    /// 验收只读业务系统实际提交的单点选择，不通过验收状态制造选区。
    fn pose_repair_selected_vertex(&self) -> Option<u32> {
        let session = self.session.as_ref().filter(|session| !session.stale && !self.busy())?;
        match session.drafts[session.surface].selection.as_ref() { [vertex] => Some(*vertex), _ => None }
    }
}

const MODEL: &str = "人形_已绑骨.glb";
const UNBOUND: &str = "人形.glb";
const MULTI_SURFACE_MODEL: &str = "沈照雪-蓝色衣服-tripo.glb";
const MULTI_SURFACE_IMAGE: &str = "weights-multi-surface-heat.png";
const IDLE: &str = "01-待机.glb";
const WALK: &str = "02-行走.glb";
const JOINT_COUNT: usize = 65;
const BRUSHES: [Tool; 3] = [Tool::Add, Tool::Subtract, Tool::Smooth];

#[derive(Clone, Copy, Debug)]
enum Phase {
    Locate,
    Open,
    EmbeddedSkeleton,
    RigLaunch,
    RigReference,
    RigBind,
    RigPublished,
    Enter,
    HideSkeleton,
    ShowSkeleton,
    ToolbarStart,
    ToolbarExpand,
    Toolbar,
    ToolbarApplied,
    BoneAim,
    BoneDown,
    BoneUp,
    BoneVerify,
    MultiSurfaceImage,
    MultiSurfaceClosed,
    SelectImage,
    LockBone,
    LockRender,
    LockImage,
    UnlockBone,
    LockCleared,
    PointTool,
    Aim,
    Press,
    Release,
    Set,
    ApplyValue,
    Verify,
    Undo,
    Redo,
    BrushSetup,
    BrushAim,
    BrushPress,
    BrushMove,
    BrushRelease,
    BrushVerify,
    TopView,
    SkeletonView,
    SkeletonImage,
    HeatImage,
    Save,
    IdlePicker,
    IdleSelect,
    IdlePlay,
    IdleConfirm,
    IdlePose,
    Compare,
    Restore,
    RestoreDraft,
    WalkPicker,
    WalkOpen,
    WalkSelect,
    WalkPlay,
    WalkConfirm,
    WalkPose,
    WalkImage,
    Finish,
}

#[derive(Resource)]
struct Run {
    root: PathBuf,
    assets: PathBuf,
    source: &'static str,
    inputs: Vec<(&'static str, String)>,
    generated: Option<(String, Vec<u8>)>,
    phase: Phase,
    started: Instant,
    phase_started: Instant,
    picker_snapshot: bool,
    click: Option<Entity>,
    window_click: Option<(Entity, bool)>,
    cursor: Vec2,
    bone_picks: usize,
    selected: usize,
    before: Option<Arc<[VertexWeights]>>,
    after: Option<Arc<[VertexWeights]>>,
    held: u32,
    brush_changes: Vec<usize>,
    frame_samples: Vec<f32>,
    /// 首次由真实保存回执确定，重开只接受上次报告记录且摘要相同的产物。
    output: Option<(String, String)>,
    reopen: bool,
    idle: Option<Value>,
    walk: Option<Value>,
    compare_time: Option<f32>,
    pose: Option<RigAnimationProbe>,
}

impl Run {
    fn evidence(&self, suffix: &str) -> PathBuf {
        let prefix = if self.reopen { "weights-reopen" } else { "weights" };
        self.root.join(format!("{prefix}{suffix}"))
    }
}

pub(in crate::ui::asset_preview) fn install(
    app: &mut App,
    root: PathBuf,
    assets: PathBuf,
) -> Result<(), String> {
    if std::env::var_os("FEATHRISE_RIG_VALIDATION_SHARED_MESH").is_some() {
        return shared_window::install(app, root, assets);
    }
    if std::env::var_os("FEATHRISE_RIG_VALIDATION_LARGE_SKELETON").is_some() {
        return large_skeleton::install(app, root, assets);
    }
    if std::env::var_os("FEATHRISE_RIG_VALIDATION_GLTF_TREE").is_some() {
        return tree::install(app, root, assets);
    }
    if std::env::var_os("FEATHRISE_RIG_VALIDATION_PROBLEM_FRAME").is_some() {
        return super::problem_validation::install(app, root, assets);
    }
    let reopen = std::env::var_os("FEATHRISE_RIG_VALIDATION_REOPEN").is_some();
    let source = if reopen {
        MODEL
    } else if std::env::var_os("FEATHRISE_RIG_VALIDATION_MULTI_SURFACE_HEAT").is_some() {
        MULTI_SURFACE_MODEL
    } else if std::env::var_os("FEATHRISE_RIG_VALIDATION_WEIGHTS_FROM_RIG").is_some() {
        UNBOUND
    } else {
        MODEL
    };
    let input_names = [source, IDLE, WALK];
    let names = if source == MULTI_SURFACE_MODEL { &input_names[..1] } else { &input_names[..] };
    let mut inputs: Vec<(&'static str, String)> = names.iter()
        .map(|&name| hash_input(&assets, name).map(|digest| (name, digest)))
        .collect::<Result<_, _>>()?;
    let output = if reopen {
        let bytes = fs::read(root.join("weights.json")).map_err(|error| error.to_string())?;
        let saved: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if saved["passed"] != true || saved["reopened"] != false || saved["output"] != MODEL
            || saved["process_id"].as_u64().is_none_or(|pid| pid == u64::from(std::process::id()))
            || saved["saved_sha256"] != inputs[0].1 || saved["motion_sha256"] != json!([inputs[1].1, inputs[2].1])
        {
            return Err("重开须使用上次调权成功的同一模型和动作，并另启编辑器进程".into());
        }
        if saved["source"] == UNBOUND {
            let digest = hash_input(&assets, UNBOUND)?;
            if saved["source_sha256"] != digest { return Err("重开前未绑骨原件已被改写".into()); }
            inputs.push((UNBOUND, digest));
        }
        Some((MODEL.to_owned(), inputs[0].1.clone()))
    } else { None };
    let run = Run {
        root,
        assets,
        source,
        inputs,
        generated: None,
        phase: Phase::Locate,
        started: Instant::now(),
        phase_started: Instant::now(),
        picker_snapshot: false,
        click: None,
        window_click: None,
        cursor: Vec2::ZERO,
        bone_picks: 0,
        selected: 0,
        before: None,
        after: None,
        held: 0,
        brush_changes: Vec::new(),
        frame_samples: Vec::new(),
        output,
        reopen,
        idle: None,
        walk: None,
        compare_time: None,
        pose: None,
    };
    if [".json", "-failure.json", "-heat.png", "-walk.png"].iter().any(|suffix| run.evidence(suffix).exists())
        || !reopen && ["weights-lock.png", MULTI_SURFACE_IMAGE].iter().any(|name| run.root.join(name).exists())
    {
        return Err("权重验收已有本阶段的报告或截图，请使用新夹具".into());
    }
    app.insert_resource(run)
    .add_systems(Update, focus.before(crate::SceneEditorSystemSet::Input))
    .add_systems(Last, drive.after(bevy::gizmos::GizmoMeshSystems));
    Ok(())
}

fn hash_input(assets: &Path, name: &str) -> Result<String, String> {
    fs::read(assets.join(name))
        .map(|bytes| bytes_hash(&bytes))
        .map_err(|error| format!("无法读取输入 GLB {name}：{error}"))
}

fn verify_inputs(run: &Run) -> Result<(), String> {
    for (name, digest) in &run.inputs {
        if run.output.as_ref().is_none_or(|(output, _)| output != *name) && hash_input(&run.assets, name)? != *digest {
            return Err(format!("输入 GLB 被改写：{name}"));
        }
    }
    Ok(())
}

pub(super) fn focus(mut window: Query<&mut Window, With<PrimaryWindow>>) {
    if let Ok(mut window) = window.single_mut()
        && !window.focused
    {
        window.focused = true;
    }
}

fn click<T: Component>(world: &mut World, run: &mut Run, matches: impl Fn(&T) -> bool) -> bool {
    let entity = world
        .query::<(
            Entity,
            &T,
            &ComputedNode,
            &Node,
            Option<&InteractionDisabled>,
            &EditorButtonClick,
        )>()
        .iter(world)
        .find(|(_, role, computed, node, disabled, _)| {
            matches(role)
                && computed.size().min_element() > 1.0
                && node.display != Display::None
                && disabled.is_none()
        })
        .map(|(entity, ..)| entity);
    let Some(entity) = entity else { return false };
    *world.get_mut::<EditorButtonClick>(entity).unwrap() = EditorButtonClick::triggered();
    run.click = Some(entity);
    true
}

fn button(world: &mut World, run: &mut Run, action: Action) -> bool {
    click(world, run, |button: &Action| *button == action)
}

/// 铅笔、骨骼锁和选骨箭头通过原窗口命中、按下、释放，等待布局切换后再操作。
fn click_weight_tool(world: &mut World, run: &mut Run, window: Entity, action: Action) -> bool {
    let entity = run.window_click.map(|(entity, _)| entity)
        .or_else(|| tree::visible(world, |candidate: &Action| *candidate == action));
    click_fixture_window(world, &mut run.window_click, window, entity)
}

/// 锁表和骨架分别异步发布。空骨架不能作为锁图标消失的证据。
fn lock_displayed(world: &World, locked: bool) -> bool {
    let state = world.resource::<WeightEditor>();
    let Some(session) = state.session.as_ref() else { return false };
    !state.busy() && session.tool == Tool::Point && session.show_skeleton
        && Some(session.joint) == joint_index(world, "LeftUpLeg")
        && session.current_locks()[session.joint] == locked
        && super::skeleton::joint_markers(world) == JOINT_COUNT
        && super::skeleton::lock_markers(world) == usize::from(locked)
}

fn header(world: &mut World, run: &mut Run, action: EditorAction) -> bool {
    click(world, run, |button: &SceneEditorActionButton| button.0 == action)
}

fn visible_fields(world: &mut World) -> Vec<(Field, Entity, Vec2, Vec2)> {
    let mut fields: Vec<_> = world
        .query_filtered::<
            (Entity, &Field, &ComputedNode, &UiGlobalTransform),
            (With<NumericInputValue>, Without<NumericInputDisabled>),
        >()
        .iter(world)
        // 右栏传递参数也复用相同数值控件，这里仅核对中央工具栏的布局与切换。
        .filter(|(entity, _, node, _)| !node.is_empty()
            && std::iter::successors(Some(*entity), |e| world.get::<ChildOf>(*e).map(ChildOf::parent))
                .any(|e| world.get::<ViewportToolbarScroll>(e).is_some()))
        .map(|(entity, field, node, transform)| {
            (*field, entity, transform.affine().translation, node.size())
        })
        .collect();
    fields.sort_by(|a, b| a.2.y.total_cmp(&b.2.y).then_with(|| a.2.x.total_cmp(&b.2.x)));
    fields
}

fn toolbar(world: &mut World) -> Option<Entity> {
    let button = world.query::<(Entity, &SceneEditorActionButton, &ViewportHost)>()
        .iter(world)
        .find(|(_, action, host)| **host == ViewportHost::Asset && action.0 == EditorAction::ViewPerspective)?.0;
    std::iter::successors(Some(button), |entity| world.get::<ChildOf>(*entity).map(ChildOf::parent))
        .find(|&entity| world.get::<ViewportToolbarScroll>(entity).is_some()
            && world.get::<ComputedNode>(entity).is_some_and(|node| !node.is_empty()))
}

fn ui_rect(world: &World, entity: Entity) -> Option<Rect> {
    let center = world.get::<UiGlobalTransform>(entity)?.affine().translation;
    Some(Rect::from_center_size(center, world.get::<ComputedNode>(entity)?.size()))
}

fn toolbar_contains(bar: Rect, control: Rect) -> bool {
    bar.min.x - 1.0 <= control.min.x && control.max.x <= bar.max.x + 1.0
}

fn toolbar_left_visible(world: &mut World, row: Entity) -> Option<bool> {
    let bar = ui_rect(world, row)?;
    let scroll = world.get::<ScrollPosition>(row)?.x;
    let views = world.query::<(Entity, &SceneEditorActionButton, &ViewportHost)>()
        .iter(world)
        .filter(|(_, action, host)| **host == ViewportHost::Asset && matches!(action.0,
            EditorAction::ViewPerspective | EditorAction::ViewTop | EditorAction::ViewFront))
        .map(|(entity, action, _)| (entity, action.0))
        .collect::<Vec<_>>();
    if views.len() != 3 {
        return None;
    }
    Some(scroll.abs() < 0.1 && views.into_iter().all(|(entity, action)| {
        ui_rect(world, entity).is_some_and(|button| {
            toolbar_contains(bar, button) && button.width() > 1.0
                && (action != EditorAction::ViewPerspective
                    || (button.min.x - bar.min.x).abs() <= 1.0)
        })
    }))
}

fn all_view_controls_fit(world: &mut World, row: Entity) -> Option<bool> {
    let bar = ui_rect(world, row)?;
    let computed = world.get::<ComputedNode>(row)?;
    let taller = computed.size().y * computed.inverse_scale_factor() > 32.5;
    let views = world.query::<(Entity, &SceneEditorActionButton, &ViewportHost)>()
        .iter(world).filter(|(_, action, host)| **host == ViewportHost::Asset && matches!(action.0,
            EditorAction::ViewPerspective | EditorAction::ViewTop | EditorAction::ViewFront
                | EditorAction::ViewSide | EditorAction::ToggleOrthographic | EditorAction::FocusSelected | EditorAction::FrameScene))
        .map(|(entity, ..)| entity).collect::<Vec<_>>();
    let snaps = world.query::<(Entity, &SnapButton, &ViewportHost)>()
        .iter(world).filter(|(_, _, host)| **host == ViewportHost::Asset)
        .map(|(entity, ..)| entity).collect::<Vec<_>>();
    if views.len() != 7 || snaps.len() != 4 { return None; }
    Some(taller && views.into_iter().chain(snaps).all(|entity| {
        ui_rect(world, entity).is_some_and(|button| {
            toolbar_contains(bar, button)
                && button.min.y >= bar.min.y - 1.0
                && button.max.y <= bar.max.y + 1.0
        })
    }))
}

fn wrap_button(world: &World, row: Entity) -> Option<Entity> {
    let parent = world.get::<ChildOf>(row)?.parent();
    world.get::<Children>(parent)?.iter().find(|&entity| {
        world.get::<ViewportToolbarExpandButton>(entity).is_some()
            && world.get::<ComputedNode>(entity).is_some_and(|node| !node.is_empty())
    })
}

fn scroll_toolbar(world: &mut World, window: Entity, row: Entity, y: f32) -> Option<()> {
    move_physical_cursor(world, window, ui_rect(world, row)?.center().as_dvec2())?;
    world.write_message(MouseWheel {
        unit: MouseScrollUnit::Pixel, x: 0.0, y, window, phase: TouchPhase::Moved,
    });
    Some(())
}

fn shown_fields(world: &mut World, expected: &[Field]) -> Option<Vec2> {
    let fields = visible_fields(world);
    if fields.iter().map(|field| field.0).ne(expected.iter().copied()) {
        return None;
    }
    let (_, entity, first, _) = *fields.first()?;
    let toolbar = std::iter::successors(Some(entity), |entity| {
        world.get::<ChildOf>(*entity).map(ChildOf::parent)
    })
    .find(|&entity| world.get::<ViewportToolbarScroll>(entity).is_some())?;
    let bar = ui_rect(world, toolbar)?;
    let snap_end = world.query::<(&SnapButton, &ViewportHost, &ComputedNode, &UiGlobalTransform)>()
        .iter(world)
        .find(|(button, host, node, _)| button.0 == SnapAction::Step && **host == ViewportHost::Asset && !node.is_empty())
        .map(|(_, _, node, transform)| transform.affine().translation + Vec2::X * node.size().x * 0.5)?;
    if first.y < snap_end.y - 1.0 || (first.y - snap_end.y).abs() <= 1.0 && first.x <= snap_end.x {
        return None;
    }
    fields.iter().all(|(_, _, center, size)| {
        let rect = Rect::from_center_size(*center, *size);
        toolbar_contains(bar, rect) && rect.min.y >= bar.min.y - 1.0 && rect.max.y <= bar.max.y + 1.0
    }).then_some(first)
}

fn header_feedback(world: &mut World, save: bool, undo: bool, redo: bool) -> bool {
    let mut buttons = world.query::<(&SceneEditorActionButton, &ChildOf, &BackgroundColor)>();
    [
        (EditorAction::Save, save, SAVE_PENDING.normal),
        (EditorAction::Undo, undo, HISTORY_READY.normal),
        (EditorAction::Redo, redo, HISTORY_READY.normal),
    ]
    .into_iter()
    .all(|(action, highlighted, active)| {
        buttons.iter(world).any(|(button, parent, color)| {
            button.0 == action && world.get::<WorkbenchHeaderItem>(parent.parent()).is_some()
                && if highlighted { color.0 == active } else { color.0 != active }
        })
    })
}

fn joint_index(world: &World, name: &str) -> Option<usize> {
    let session = world.resource::<WeightEditor>().session.as_ref()?;
    session.doc.surface(session.surface)
        .skin
        .joints
        .iter()
        .position(|joint| joint.name.rsplit(':').next() == Some(name))
}

fn rig(world: &mut World, run: &mut Run, action: RigAction) -> bool {
    click(world, run, |button: &RigAction| *button == action)
}

fn click_animation_picker(
    world: &mut World, run: &mut Run, window: Entity, path: &str, step: AnimationPickerStep,
) -> bool {
    let entity = run.window_click.map(|(entity, _)| entity)
        .or_else(|| animation_picker_button(world, &run.assets, path, step));
    click_fixture_window(world, &mut run.window_click, window, entity)
}

fn open_animation_picker(world: &mut World, run: &mut Run, window: Entity) -> bool {
    let entity = run.window_click.map(|(entity, _)| entity).or_else(|| world
        .query::<(Entity, &RigAction, &ComputedNode, Has<InteractionDisabled>)>()
        .iter(world)
        .find(|(_, action, node, disabled)| **action == RigAction::ChooseProjectMotion && !node.is_empty() && !disabled)
        .map(|(entity, ..)| entity));
    click_fixture_window(world, &mut run.window_click, window, entity)
}

fn sidebar(world: &mut World, run: &mut Run, tab: EditorRightSidebarTab) -> bool {
    click(world, run, |button: &SceneEditorSidebarTabButton| {
        button.0 == EditorSidebarTab::Right(tab)
    })
}

pub(super) fn move_cursor(world: &mut World, window: Entity, normalized: Vec2) -> Option<()> {
    let (size, center) = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .iter(world)
        .find(|(node, _)| node.size().min_element() > 16.0)
        .map(|(node, transform)| (node.size(), transform.affine().translation))?;
    move_physical_cursor(world, window, (center + normalized * size).as_dvec2())
}

pub(super) fn move_physical_cursor(
    world: &mut World,
    window: Entity,
    physical: DVec2,
) -> Option<()> {
    world.get::<Window>(window)?;
    super::super::rigging_validation::move_cursor(world, window, physical);
    Some(())
}

fn choose_reference(world: &mut World, run: &mut Run, window: Entity) -> Option<()> {
    let entity = match run.window_click {
        Some((entity, _)) => entity,
        None => {
            let index = world
                .resource::<EditorAssetCatalog>()
                .entries
                .iter()
                .position(|entry| entry.asset_path == IDLE)?;
            world
                .query::<(Entity, &SceneEditorAssetRow, &ComputedNode)>()
                .iter(world)
                .find(|(_, row, node)| row.entry_index == Some(index) && !node.is_empty())?
                .0
        }
    };
    click_fixture_window(world, &mut run.window_click, window, Some(entity)).then_some(())
}

fn click_view(world: &mut World, run: &mut Run, window: Entity, action: EditorAction) -> Option<()> {
    let button = run.window_click.map(|(entity, _)| entity).or_else(|| world
        .query::<(Entity, &SceneEditorActionButton, &ViewportHost, &ComputedNode, Has<InteractionDisabled>)>()
        .iter(world).find(|(_, value, host, node, disabled)| {
            value.0 == action && **host == ViewportHost::Asset && !node.is_empty() && !disabled
        }).map(|(entity, ..)| entity))?;
    click_fixture_window(world, &mut run.window_click, window, Some(button)).then_some(())
}

fn click_snap(world: &mut World, run: &mut Run, window: Entity, action: SnapAction) -> Option<()> {
    let button = run.window_click.map(|(entity, _)| entity).or_else(|| world
        .query::<(Entity, &SnapButton, &ViewportHost, &ComputedNode, Has<InteractionDisabled>)>()
        .iter(world).find(|(_, value, host, node, disabled)| {
            value.0 == action && **host == ViewportHost::Asset && !node.is_empty() && !disabled
        }).map(|(entity, ..)| entity))?;
    click_fixture_window(world, &mut run.window_click, window, Some(button)).then_some(())
}

pub(super) fn press(world: &mut World, window: Entity, state: ButtonState) {
    let event = MouseButtonInput {
        window,
        button: MouseButton::Left,
        state,
    };
    world.write_message(WindowEvent::from(event.clone()));
    world.write_message(event);
}

/// 场景验收夹具只读当前骨骼的权重，笔画仍在本地或切换模型根时不取样。
pub(crate) fn validation_weights(world: &World) -> Option<Vec<f32>> {
    let weights = current_weights(world)?;
    let state = world.resource::<WeightEditor>();
    let session = state.session.as_ref()?;
    if state.refresh || state.commit_failed || session.stale || session.dirty() { return None; }
    Some(weights.iter().map(|vertex| vertex.weight(session.joint)).collect())
}

fn current_weights(world: &World) -> Option<Arc<[VertexWeights]>> {
    let state = world.get_resource::<WeightEditor>()?;
    if state.busy() {
        return None;
    }
    let session = state.session.as_ref()?;
    let (source, owner) = (&session.source, session.owner);
    if super::systems::source_conflict(world.get_resource::<AnimationEditorState>(), session)
        || world.get_resource::<AssetPreviewState>()?.displayed_model_document(source)
            .is_none_or(|shown| shown.root != owner.root || shown.gltf != session.gltf)
    { return None; }
    Some(session.drafts[session.surface].weights.clone())
}

fn view(world: &mut World) -> Option<MoveCamera> {
    let (size, scale) = world
        .query_filtered::<&ComputedNode, With<AssetPreviewCanvas>>()
        .iter(world)
        .find(|node| node.size().min_element() > 16.0)
        .map(|node| (node.size(), node.inverse_scale_factor()))?;
    let (projection, transform) = world
        .query_filtered::<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>()
        .single(world)
        .ok()?;
    MoveCamera::from_projection(projection, transform, size, scale)
}

fn visible_point(world: &mut World) -> Option<Vec2> {
    let view = view(world)?;
    let session = world.resource::<WeightEditor>().session.as_ref()?;
    let draft = &session.drafts[session.surface];
    session.doc.rest_positions(session.surface)
        .iter()
        .enumerate()
        .step_by(17)
        .filter_map(|(index, &point)| {
            let projected = view.project(point)?;
            if projected.abs().max_element() > 0.30
                || draft.weights[index].weight(session.joint) > 0.90
            {
                return None;
            }
            let ray = view.ray(projected)?;
            session
                .doc
                .rest_visible(ray, point, 0.001)
                .then_some(projected)
        })
        .min_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
}

fn observed(world: &World, run: &mut Run, wanted: &str) -> Option<Value> {
    let pose = rig_animation_probe(world)?;
    let (model, _) = run.output.as_ref()?;
    let session = world.resource::<WeightEditor>().session.as_ref()?;
    if session.key.path != *model || pose.model_path != *model || pose.clip_index != 0
        || rig_animation_identity(world)? != (session.key.tab, model.as_str(), model.as_str(), wanted, 0)
        || pose.source.file_name()?.to_str()? != wanted || pose.joints.len() != JOINT_COUNT
        || !super::preview::drawn(world, pose.root, false)
    {
        return None;
    }
    let (pose, changed) = moving_pose(&mut run.pose, pose)?;
    Some(json!({"clip":pose.clip_name, "time":pose.time, "root":format!("{:?}", pose.root),
        "model":model, "bound_joints":pose.joints.len(), "changed_joints":changed}))
}

fn capture_heat_image(world: &mut World, path: PathBuf, retry: Phase) -> bool {
    let Some((size, center)) = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .iter(world)
        .next()
        .map(|(node, transform)| (node.size(), transform.affine().translation))
    else {
        return false;
    };
    let half = size * Vec2::new(0.2, 0.33);
    let region = URect::from_corners((center - half).as_uvec2(), (center + half).as_uvec2());
    let mut save = save_to_disk(path);
    world.spawn(Screenshot::primary_window()).observe(
        move |event: On<ScreenshotCaptured>, mut run: ResMut<Run>| {
            // 等待实际绘制的深蓝热力网格，跳过切换后的空画布和透视天空。
            let heat_pixels = (region.min.y..region.max.y)
                .step_by(12)
                .flat_map(|y| (region.min.x..region.max.x).step_by(12).map(move |x| (x, y)))
                .filter_map(|(x, y)| event.image.get_color_at(x, y).ok())
                .map(|color| color.to_srgba())
                .filter(|color| {
                    color.blue < 0.65
                        && color.blue > color.green + 0.06
                        && color.blue > color.red + 0.1
                })
                .take(12)
                .count();
            if heat_pixels == 12 {
                save(event);
            } else {
                run.phase = retry;
            }
        },
    );
    true
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        if let Some(entity) = run.click.take()
            && let Some(mut click) = world.get_mut::<EditorButtonClick>(entity)
        {
            click.invalidate();
        }
        let result = if run.started.elapsed() > Duration::from_secs(150)
            || run.phase_started.elapsed() > Duration::from_secs(18)
        {
            let state = world.resource::<WeightEditor>();
            let preview = world.resource::<AssetPreviewState>();
            let sidebar = world.resource::<SceneEditorSidebarState>();
            Err(format!(
                "权重验收等待 {:?} 超时，{:?} {:?}，草稿 {}，任务 {}，笔画 {}，骨骼起点 {}，{}",
                run.phase,
                sidebar.right,
                preview.selected_path,
                state.session.is_some(),
                state.work.is_some(),
                state.stroke.is_some(),
                super::skeleton::joint_markers(world),
                state.notice
            ))
        } else {
            advance(world, &mut run)
        };
        match result {
            Ok(Some(report)) => {
                let path = run.evidence(".json");
                if fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).is_ok() {
                    world.write_message(AppExit::Success);
                } else {
                    world.write_message(AppExit::error());
                }
            }
            Err(error) => {
                eprintln!("{error}");
                let picker = animation_picker_diagnostics(world, &run.assets);
                let state = world.resource::<WeightEditor>();
                let skeleton = state.session.as_ref().map(|session| json!({
                    "tool": format!("{:?}", session.tool), "joint": session.joint,
                    "locked": session.current_locks()[session.joint], "shown": session.show_skeleton,
                    "joints": super::skeleton::joint_markers(world), "locks": super::skeleton::lock_markers(world),
                    "settled": super::preview::settled(world, session.owner.root),
                    "source": state.pose_repair_diagnostic(world, world.resource::<AnimationEditorState>().position()),
                    "preview": super::preview::draw_diagnostic(world),
                    "submission": super::skeleton::draw_diagnostic(world)
                }));
                let _ = fs::write(
                    run.evidence("-failure.json"),
                    serde_json::to_vec_pretty(
                        &json!({"phase":format!("{:?}",run.phase),"error":error,"animation_picker":picker,"skeleton":skeleton}),
                    )
                    .unwrap(),
                );
                world.write_message(AppExit::error());
            }
            Ok(None) => {}
        }
    });
}

fn advance(world: &mut World, run: &mut Run) -> Result<Option<Value>, String> {
    let Some(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .iter(world)
        .next()
    else {
        return Ok(None);
    };
    let phase = run.phase;
    let step = match phase {
        Phase::Locate if world.resource::<SceneEditorState>().open => {
            world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                    request_asset_reveal(
                        &mut catalog,
                        &mut editor,
                        &mut world.resource_mut::<SceneEditorSidebarState>(),
                        run.source,
                    )
                })
            })?;
            Phase::Open
        }
        Phase::Open
            if world
                .resource::<SceneEditorState>()
                .selected_asset
                .as_deref()
                == Some(run.source) =>
        {
            world.write_message(OpenAssetPreview {
                path: run.source.into(),
            });
            if run.source == UNBOUND {
                Phase::RigLaunch
            } else if run.source == MULTI_SURFACE_MODEL {
                Phase::EmbeddedSkeleton
            } else {
                Phase::Enter
            }
        }
        // 先等带内嵌动作的原模型实际提交骨架，再进入权重工具验证显示归属切换。
        Phase::EmbeddedSkeleton if animation_overlay_submitted(world) => Phase::Enter,
        Phase::RigLaunch if rig(world, run, RigAction::Launch) => Phase::RigReference,
        Phase::RigReference => {
            if !world.resource::<RiggingState>().validation_status().open
                || choose_reference(world, run, window).is_none()
            {
                return Ok(None);
            }
            Phase::RigBind
        }
        Phase::RigBind => {
            let status = world.resource::<RiggingState>().validation_status();
            if !status.native
                || status.busy
                || status.reference != Some(IDLE)
                || status.landmarks != 17
                || !rig(world, run, RigAction::Bind)
            {
                return Ok(None);
            }
            Phase::RigPublished
        }
        Phase::RigPublished => {
            let status = world.resource::<RiggingState>().validation_status();
            if let Some(error) = status.error {
                return Err(error.to_owned());
            }
            let Some(path) = status.output.filter(|_| !status.busy) else {
                return Ok(None);
            };
            let bytes = fs::read(run.assets.join(path)).map_err(|error| error.to_string())?;
            run.generated = Some((path.to_owned(), Sha256::digest(bytes).to_vec()));
            Phase::Enter
        }
        Phase::Enter if button(world, run, Action::Open) => Phase::HideSkeleton,
        Phase::HideSkeleton => {
            let expected = run.generated.as_ref().map_or(run.source, |(path, _)| path);
            let Some(session) = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .filter(|session| session.key.path == expected)
            else {
                return Ok(None);
            };
            if !session.show_skeleton {
                return Err("进入权重页时骨架没有默认显示".into());
            }
            if !super::skeleton::submitted(world) {
                return Ok(None);
            }
            if animation_overlay_submitted(world) {
                return Err("调权视口同时提交了动画辅助绘制和蒙皮骨架".into());
            }
            if !button(world, run, Action::Skeleton) {
                return Ok(None);
            }
            Phase::ShowSkeleton
        }
        Phase::ShowSkeleton
            if world.resource::<WeightEditor>().session.as_ref()
                .is_some_and(|session| !session.show_skeleton)
                && !super::skeleton::submitted(world) =>
        {
            if animation_overlay_submitted(world) {
                return Err("关闭权重骨架后仍提交了动画辅助绘制".into());
            }
            if !button(world, run, Action::Skeleton) {
                return Ok(None);
            }
            if !visible_fields(world).is_empty()
                || !header_feedback(world, false, false, false)
                || world.query::<(&Action, &ComputedNode)>().iter(world).any(|(action, node)| {
                    *action == Action::Mode(Tool::Add) && !node.is_empty()
                })
            {
                return Err("选骨模式显示了编辑按钮、数值或历史高亮".into());
            }
            // 重开只检查已发布的权重、骨架和动作，不能再运行画笔或触发保存。
            if run.reopen { Phase::SkeletonView } else { Phase::BoneAim }
        }
        Phase::ToolbarStart => {
            let Some(row) = toolbar(world) else { return Ok(None) };
            if visible_fields(world).len() != 2 {
                return Ok(None);
            }
            if toolbar_left_visible(world, row) != Some(true) {
                return Err("启用画笔挤出了左侧视图按钮".into());
            }
            if shown_fields(world, &[Field::Radius, Field::Strength]).is_some() {
                // 宽视口直接留存首行证据，不能因没有溢出箭头再等待展开图。
                world.spawn(Screenshot::primary_window())
                    .observe(save_to_disk(run.root.join("weights-toolbar-paired.png")));
                Phase::Toolbar
            } else if wrap_button(world, row).is_some() {
                world.spawn(Screenshot::primary_window())
                    .observe(save_to_disk(run.root.join("weights-toolbar-single.png")));
                Phase::ToolbarExpand
            } else {
                return Ok(None);
            }
        }
        Phase::ToolbarExpand => {
            let Some(row) = toolbar(world) else { return Ok(None) };
            if world.get::<Node>(row).unwrap().flex_wrap == FlexWrap::Wrap {
                if shown_fields(world, &[Field::Radius, Field::Strength]).is_none()
                    || toolbar_left_visible(world, row) != Some(true)
                    || all_view_controls_fit(world, row) != Some(true)
                {
                    return Ok(None);
                }
                world.spawn(Screenshot::primary_window())
                    .observe(save_to_disk(run.root.join("weights-toolbar-wrap.png")));
                Phase::Toolbar
            } else {
                if run.root.join("weights-toolbar-single.png").is_file()
                    && let Some(button) = wrap_button(world, row)
                {
                    click_fixture_window(world, &mut run.window_click, window, Some(button));
                }
                return Ok(None);
            }
        }
        Phase::Toolbar => {
            if run.root.join("weights-toolbar-single.png").is_file()
                && !run.root.join("weights-toolbar-wrap.png").is_file()
            {
                return Ok(None);
            }
            let Some(radius) = shown_fields(world, &[Field::Radius, Field::Strength])
            else { return Ok(None) };
            let delta = 14.0 * world.get::<Window>(window).unwrap().scale_factor();
            // 按共享数值控件的有序窗口事件走一次真实拖动。
            move_physical_cursor(world, window, radius.as_dvec2());
            press(world, window, ButtonState::Pressed);
            move_physical_cursor(world, window, (radius + Vec2::X * delta).as_dvec2());
            press(world, window, ButtonState::Released);
            Phase::ToolbarApplied
        }
        Phase::ToolbarApplied
            if !world.resource::<SceneEditorNumericScrubMouseGuard>().blocked()
                && world.resource::<WeightEditor>().session.as_ref()
                .is_some_and(|session| session.radius > 32.0) =>
        {
            let Some(row) = toolbar(world) else { return Ok(None) };
            if world.get::<Node>(row).unwrap().flex_wrap == FlexWrap::Wrap {
                if let Some(button) = wrap_button(world, row) {
                    click_fixture_window(world, &mut run.window_click, window, Some(button));
                }
                return Ok(None);
            }
            if toolbar_left_visible(world, row) != Some(true) {
                return Err("收起工具栏后左侧视图按钮未恢复".into());
            }
            Phase::BrushSetup
        }
        Phase::BoneAim => {
            let point = if run.source == MULTI_SURFACE_MODEL {
                if world.resource::<WeightEditor>().busy() {
                    return Ok(None);
                }
                joint_index(world, "Head").and_then(|joint| super::skeleton::joint_point(world, joint))
            } else if run.bone_picks == 0 {
                joint_index(world, "LeftLeg").and_then(|joint| super::skeleton::bone_point(world, joint))
            } else {
                joint_index(world, "Hips").and_then(|joint| super::skeleton::joint_point(world, joint))
            };
            let Some(point) = point else { return Ok(None) };
            run.cursor = point;
            move_cursor(world, window, point);
            Phase::BoneDown
        }
        Phase::BoneDown => {
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Pressed);
            Phase::BoneUp
        }
        Phase::BoneUp => {
            press(world, window, ButtonState::Released);
            Phase::BoneVerify
        }
        Phase::BoneVerify => {
            let expected = if run.source == MULTI_SURFACE_MODEL {
                "Head"
            } else if run.bone_picks == 0 {
                "LeftUpLeg"
            } else {
                "Hips"
            };
            let state = world.resource::<WeightEditor>();
            let session = state.session.as_ref().unwrap();
            if state.stroke.is_some() || session.dirty() {
                return Err("画布选骨改写了顶点或草稿".into());
            }
            if Some(session.joint) != joint_index(world, expected)
                || state.busy()
                || world.resource::<SceneEditorNumericScrubMouseGuard>().blocked()
            {
                return Ok(None);
            }
            if run.source == MULTI_SURFACE_MODEL {
                // 同一蒙皮的三个真实图元都应发布头部热力材质，再采集 GPU 画面。
                let skin = &session.doc.surface(session.surface).skin;
                if session.key.path != run.source
                    || skin.joints.len() != 49
                    || session.doc.surface_count() != 3
                    || session.doc.surfaces().any(|surface| surface.skin.index != skin.index)
                {
                    return Err("多图元热力图夹具必须包含三个共用同一套 49 关节蒙皮的图元".into());
                }
                if animation_overlay_submitted(world) {
                    return Err("重新开启权重骨架后叠加了动画辅助绘制".into());
                }
                if super::skeleton::joint_markers(world) != skin.joints.len()
                    || !super::preview::heat_covers_skin(world)
                    || !capture_heat_image(world, run.root.join(MULTI_SURFACE_IMAGE), Phase::BoneVerify)
                {
                    return Ok(None);
                }
                Phase::MultiSurfaceImage
            } else if run.bone_picks == 0 {
                if !super::preview::settled(world, session.owner.root)
                    || super::skeleton::joint_markers(world) != JOINT_COUNT
                    || !capture_heat_image(world, run.root.join("weights-select.png"), Phase::BoneVerify)
                {
                    return Ok(None);
                }
                Phase::SelectImage
            } else {
                if !click_weight_tool(world, run, window, Action::Edit) {
                    return Ok(None);
                }
                Phase::PointTool
            }
        }
        Phase::MultiSurfaceImage if run.root.join(MULTI_SURFACE_IMAGE).is_file() => {
            if !super::preview::heat_covers_skin(world) {
                return Err("实际显示的三个蒙皮图元未同时保留热力材质".into());
            }
            if !button(world, run, Action::Close) {
                return Ok(None);
            }
            Phase::MultiSurfaceClosed
        }
        Phase::MultiSurfaceClosed
            if world.resource::<WeightEditor>().session.is_none()
                && !super::skeleton::submitted(world)
                && animation_overlay_submitted(world) =>
        {
            verify_inputs(run)?;
            return Ok(Some(json!({
                "passed": true, "os_input_verified": false,
                "source": run.source, "source_sha256": run.inputs[0].1, "source_unchanged": true,
                "picked_bone": "mixamorig:Head", "joint_count": 49, "heated_primitives": 3,
                "weight_skeleton_toggled": true, "animation_overlay_restored": true,
                "screenshots": [MULTI_SURFACE_IMAGE]
            })));
        }
        Phase::SelectImage
            if run.root.join("weights-select.png").is_file() && click_weight_tool(world, run, window, Action::Edit) =>
        {
            Phase::LockBone
        }
        Phase::LockBone if lock_displayed(world, false) && click_weight_tool(world, run, window, Action::Lock) => Phase::LockRender,
        Phase::LockRender if lock_displayed(world, true) => {
            // Last 提交的线段在下一帧才发布资产变更事件，截图等待实际渲染采用。
            Phase::LockImage
        }
        Phase::LockImage if lock_displayed(world, true) => {
            world.spawn(Screenshot::primary_window())
                .observe(save_to_disk(run.root.join("weights-lock.png")));
            Phase::UnlockBone
        }
        Phase::UnlockBone
            if run.root.join("weights-lock.png").is_file() && lock_displayed(world, true)
                && click_weight_tool(world, run, window, Action::Lock) =>
        {
            Phase::LockCleared
        }
        Phase::LockCleared
            if lock_displayed(world, false)
                && click_weight_tool(world, run, window, Action::Mode(Tool::Bone)) =>
        {
            run.bone_picks = 1;
            Phase::BoneAim
        }
        Phase::PointTool => {
            if world.resource::<AnimationEditorState>().weight_motion_active() {
                button(world, run, Action::Rest);
                return Ok(None);
            }
            if world.resource::<WeightEditor>().session.as_ref().is_some_and(|session| session.show_skeleton)
                && super::skeleton::submitted(world) && button(world, run, Action::Mode(Tool::Point)) {
                Phase::Aim
            } else { phase }
        }
        Phase::Aim => {
            let Some(cursor) = visible_point(world) else {
                return Ok(None);
            };
            run.cursor = cursor;
            move_cursor(world, window, cursor);
            Phase::Press
        }
        Phase::Press => {
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Pressed);
            Phase::Release
        }
        Phase::Release => {
            if world.resource::<WeightEditor>().stroke.is_none() {
                return Err("点选未捕获真实视口手势".into());
            }
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Released);
            Phase::Set
        }
        Phase::Set => {
            let Some(before) = current_weights(world) else {
                return Ok(None);
            };
            let session = world.resource::<WeightEditor>().session.as_ref().unwrap();
            let count = session.drafts[session.surface].selection.len();
            if count == 0 || !visible_fields(world).is_empty() || !button(world, run, Action::Apply) {
                return Ok(None);
            }
            run.selected = count;
            run.before = Some(before);
            Phase::ApplyValue
        }
        Phase::ApplyValue => {
            if shown_fields(world, &[Field::Amount]).is_none() {
                if let Some(row) = toolbar(world) {
                    scroll_toolbar(world, window, row, -10_000.0);
                }
                return Ok(None);
            }
            if !button(world, run, Action::Apply) {
                return Ok(None);
            }
            Phase::Verify
        }
        Phase::Verify => {
            let Some(after) = current_weights(world) else {
                return Ok(None);
            };
            let session = world.resource::<WeightEditor>().session.as_ref().unwrap();
            let selected = &session.drafts[session.surface].selection;
            let before = run.before.as_ref().unwrap();
            if before.as_ref() == after.as_ref() {
                return Ok(None);
            }
            if before
                .iter()
                .zip(after.iter())
                .enumerate()
                .any(|(index, (a, b))| a != b && selected.binary_search(&(index as u32)).is_err())
            {
                return Err("数值调权改变了未选中的顶点".into());
            }
            if !header_feedback(world, true, true, false)
                || !header(world, run, EditorAction::Undo)
            {
                return Ok(None);
            }
            run.after = Some(after);
            Phase::Undo
        }
        Phase::Undo
            if current_weights(world)
                .is_some_and(|value| value.as_ref() == run.before.as_ref().unwrap().as_ref())
                && header_feedback(world, false, false, true)
                && header(world, run, EditorAction::Redo) =>
        {
            Phase::Redo
        }
        Phase::Redo
            if current_weights(world)
                .is_some_and(|value| value.as_ref() == run.after.as_ref().unwrap().as_ref()) =>
        {
            Phase::BrushSetup
        }
        Phase::BrushSetup => {
            let Some(weights) = current_weights(world) else {
                return Ok(None);
            };
            let tool = BRUSHES[run.brush_changes.len()];
            let session = world.resource::<WeightEditor>().session.as_ref().unwrap();
            let mirror = run.generated.is_some() && tool == Tool::Subtract;
            if session.mirror != mirror {
                button(world, run, Action::Mirror);
                return Ok(None);
            }
            if session.tool != tool {
                if tool == Tool::Add && let Some(row) = toolbar(world)
                    && world.get::<ScrollPosition>(row).is_some_and(|scroll| scroll.x > 0.1)
                {
                    scroll_toolbar(world, window, row, 10_000.0);
                    return Ok(None);
                }
                button(world, run, Action::Mode(tool));
                return Ok(None);
            }
            if tool == Tool::Add && session.radius == 32.0 {
                Phase::ToolbarStart
            } else {
                run.after = Some(weights);
                run.held = 0;
                Phase::BrushAim
            }
        }
        Phase::BrushAim => {
            move_cursor(world, window, run.cursor);
            Phase::BrushPress
        }
        Phase::BrushPress => {
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Pressed);
            Phase::BrushMove
        }
        Phase::BrushMove => {
            if world.resource::<WeightEditor>().stroke.is_none() {
                return Err("画笔未捕获真实视口手势".into());
            }
            if let Some(time) = world.get_resource::<Time<Real>>() {
                run.frame_samples.push(time.delta_secs() * 1000.0);
            }
            run.held += 1;
            move_cursor(
                world,
                window,
                run.cursor + Vec2::X * (run.held as f32 * 0.002),
            );
            if run.held >= 18 {
                Phase::BrushRelease
            } else {
                return Ok(None);
            }
        }
        Phase::BrushRelease => {
            press(world, window, ButtonState::Released);
            Phase::BrushVerify
        }
        Phase::BrushVerify => {
            let Some(weights) = current_weights(world) else {
                return Ok(None);
            };
            let session = world.resource::<WeightEditor>().session.as_ref().unwrap();
            let tool = BRUSHES[run.brush_changes.len()];
            let before = run.after.as_ref().unwrap();
            let joint = session.joint;
            let changed = before
                .iter()
                .zip(weights.iter())
                .filter(|(a, b)| {
                    let delta = b.weight(joint) - a.weight(joint);
                    match tool {
                        Tool::Add => delta > 1e-6,
                        Tool::Subtract => delta < -1e-6,
                        Tool::Smooth => delta.abs() > 1e-6,
                        _ => false,
                    }
                })
                .count();
            let cursor = world.resource::<AnimationEditorState>().sessions
                .get(&session.key.root.join(&session.key.path)).map(|model| model.cursor);
            if changed == 0 || cursor != Some(run.brush_changes.len() + 2) {
                return Err(format!("{tool:?} 未修改权重或没有以一条历史提交"));
            }
            run.brush_changes.push(changed);
            if run.brush_changes.len() < BRUSHES.len() {
                run.phase_started = Instant::now();
                run.phase = Phase::BrushSetup;
                return Ok(None);
            }
            run.after = Some(weights);
            Phase::TopView
        }
        Phase::TopView => {
            // 仍在画笔模式时用真实窗口点击左端顶视。
            if world.resource::<AssetPreviewNavigation>().view.direction(0.0) != EditorView::Top {
                click_view(world, run, window, EditorAction::ViewTop);
                return Ok(None);
            }
            Phase::SkeletonView
        }
        Phase::SkeletonView => {
            let navigation = *world.resource::<AssetPreviewNavigation>();
            let view = navigation.view;
            let front_yaw = world.resource::<RiggingState>().front_yaw(
                world.resource::<DocumentState>().asset_root(),
                world.resource::<AssetPreviewState>(),
            );
            // 复现容易看成整条线的正交前视，使用真实工具条切换方向、投影和网格。
            if view.direction(front_yaw) != EditorView::Front {
                click_view(world, run, window, EditorAction::ViewFront);
                return Ok(None);
            } else if !view.orthographic {
                click_view(world, run, window, EditorAction::ToggleOrthographic);
                return Ok(None);
            } else if !world.resource::<feathrise_editor_core::EditorSettings>().editor_snapping.show_grid {
                click_snap(world, run, window, SnapAction::Grid);
                return Ok(None);
            }
            Phase::SkeletonImage
        }
        Phase::SkeletonImage
            if super::skeleton::joint_markers(world) == JOINT_COUNT
                && super::preview::heat_covers_skin(world)
                && capture_heat_image(world, run.evidence("-heat.png"), Phase::SkeletonImage) =>
        {
            Phase::HeatImage
        }
        Phase::HeatImage if run.evidence("-heat.png").is_file() => {
            if run.reopen {
                if current_weights(world).is_none() || !sidebar(world, run, EditorRightSidebarTab::Scene) {
                    return Ok(None);
                }
                Phase::IdlePicker
            } else if header(world, run, EditorAction::Save) {
                Phase::Save
            } else { return Ok(None); }
        }
        Phase::Save => {
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else { return Ok(None) };
            let path = session.key.path.clone();
            let absolute = session.key.root.join(&path);
            let animation = world.resource::<AnimationEditorState>();
            if !animation.project_save_receipt.as_ref().is_some_and(|(source, result)| source == &absolute && result.is_ok())
                || animation.sessions.get(&absolute).is_none_or(|model| model.dirty())
            { return Ok(None); }
            if !header_feedback(world, false, true, false)
                || !sidebar(world, run, EditorRightSidebarTab::Scene)
            {
                return Ok(None);
            }
            let digest = hash_input(&run.assets, &path)?;
            run.output = Some((path, digest));
            Phase::IdlePicker
        }
        Phase::IdlePicker if open_animation_picker(world, run, window) => Phase::IdleSelect,
        Phase::IdleSelect => {
            if !click_animation_picker(world, run, window, IDLE, AnimationPickerStep::OpenFile) {
                if !run.picker_snapshot && run.phase_started.elapsed() > Duration::from_secs(5) {
                    run.picker_snapshot = true;
                    world.spawn(Screenshot::primary_window()).observe(save_to_disk(run.evidence("-picker-wait.png")));
                }
                return Ok(None);
            }
            Phase::IdlePlay
        }
        Phase::IdlePlay if click_animation_picker(world, run, window, IDLE, AnimationPickerStep::SelectClip(0)) => {
            Phase::IdleConfirm
        }
        Phase::IdleConfirm if click_animation_picker(world, run, window, IDLE, AnimationPickerStep::Confirm) => {
            Phase::IdlePose
        }
        Phase::IdlePose => {
            let Some(idle) = observed(world, run, IDLE) else {
                return Ok(None);
            };
            if !sidebar(world, run, EditorRightSidebarTab::Tools) {
                return Ok(None);
            }
            run.idle = Some(idle);
            if run.reopen { Phase::WalkPicker } else { Phase::Compare }
        }
        Phase::Compare if button(world, run, Action::Compare) => Phase::Restore,
        Phase::Restore => {
            let Some(pose) = rig_animation_probe(world) else {
                return Ok(None);
            };
            if !world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .is_some_and(|session| session.original)
            {
                return Ok(None);
            }
            if !super::preview::drawn(world, pose.root, true) {
                return Ok(None);
            }
            if let Some(time) = run.compare_time {
                if (pose.time - time).abs() > 0.001 {
                    return Err("A/B 对照期间时间轴发生跳帧".into());
                }
                if !button(world, run, Action::Compare) {
                    return Ok(None);
                }
                Phase::RestoreDraft
            } else {
                run.compare_time = Some(pose.time);
                return Ok(None);
            }
        }
        Phase::RestoreDraft => {
            let Some(pose) = rig_animation_probe(world) else {
                return Ok(None);
            };
            if !super::preview::drawn(world, pose.root, false) {
                return Ok(None);
            }
            if (pose.time - run.compare_time.unwrap()).abs() > 0.001 {
                return Err(format!(
                    "切回草稿时发生跳帧：{} -> {}",
                    run.compare_time.unwrap(),
                    pose.time
                ));
            }
            Phase::WalkPicker
        }
        Phase::WalkPicker if sidebar(world, run, EditorRightSidebarTab::Scene) => Phase::WalkOpen,
        Phase::WalkOpen if open_animation_picker(world, run, window) => Phase::WalkSelect,
        Phase::WalkSelect if click_animation_picker(world, run, window, WALK, AnimationPickerStep::OpenFile) => {
            Phase::WalkPlay
        }
        Phase::WalkPlay if click_animation_picker(world, run, window, WALK, AnimationPickerStep::SelectClip(0)) => {
            Phase::WalkConfirm
        }
        Phase::WalkConfirm if click_animation_picker(world, run, window, WALK, AnimationPickerStep::Confirm) => {
            Phase::WalkPose
        }
        Phase::WalkPose => {
            if observed(world, run, WALK).is_none()
                || !sidebar(world, run, EditorRightSidebarTab::Tools)
            {
                return Ok(None);
            }
            Phase::WalkImage
        }
        Phase::WalkImage
            if world.resource::<SceneEditorSidebarState>().right == EditorRightSidebarTab::Weights
                && super::skeleton::joint_markers(world) == JOINT_COUNT =>
        {
            // 首次提交线条后继续等行走姿态推进，让截图覆盖完成渲染的骨架与模型。
            let Some(walk) = observed(world, run, WALK) else {
                return Ok(None);
            };
            run.walk = Some(walk);
            let path = run.evidence("-walk.png");
            world
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(path));
            Phase::Finish
        }
        Phase::Finish => {
            if !run.evidence("-walk.png").is_file() { return Ok(None); }
            let (path, digest) = run.output.as_ref().ok_or("缺少保存回执")?;
            let output = path.as_str();
            let current = world.resource::<AssetPreviewState>();
            if current.selected_path.as_deref() != Some(output)
                || !matches!(
                    current.content,
                    AssetPreviewContent::Model {
                        phase: AssetPreviewPhase::Ready,
                        ..
                    }
                )
            {
                return Ok(None);
            }
            let active = world.resource::<AssetPreviewWorkspace>();
            let workspace = world.resource::<PresetWorkspaceState>();
            if super::super::gltf_tree::central_glb(active, workspace.active_tab) != Some(output) {
                return Ok(None);
            }
            verify_inputs(run)?;
            if let Some((path, digest)) = &run.generated && path != output {
                let generated =
                    fs::read(run.assets.join(path)).map_err(|error| error.to_string())?;
                if Sha256::digest(generated).as_slice() != digest {
                    return Err("自动绑骨输出被改写".into());
                }
            }
            let bytes = fs::read(run.assets.join(output)).map_err(|error| error.to_string())?;
            if bytes_hash(&bytes) != *digest {
                return Err("播放动作后模型与调权保存回执的摘要不同".into());
            }
            let output_doc = gltf::Gltf::from_slice(&bytes).map_err(|error| error.to_string())?;
            if output_doc.skins().next().map(|skin| skin.joints().count()) != Some(JOINT_COUNT) {
                return Err("保存模型缺少 65 关节".into());
            }
            let session = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .ok_or("缺少已保存草稿")?;
            let surfaces: usize = output_doc.nodes().filter(|node| node.skin().is_some())
                .filter_map(|node| node.mesh()).map(|mesh| mesh.primitives().len()).sum();
            if session.key.path != output || session.stale || surfaces == 0
                || session.doc.surface_count() != surfaces || session.drafts.len() != surfaces
            {
                return Err("实际权重会话缺少已保存的蒙皮图元".into());
            }
            // 两个进程均用独立解析器遍历全部图元和顶点。重开时连未编辑基线也应等于落盘结果。
            let mut vertices = 0;
            for (surface, draft) in session.doc.surfaces().zip(&session.drafts) {
                if surface.skin.joints.len() != JOINT_COUNT
                    || !saved_weights_match(&output_doc, surface, &draft.weights)?
                    || run.reopen && (session.dirty() || draft.original != draft.weights || draft.saved != draft.weights)
                {
                    return Err(format!("已保存权重与实际会话不同，节点 {} 图元 {}", surface.node, surface.primitive));
                }
                vertices += draft.weights.len();
            }
            let mut report = json!({
                "passed":true, "os_input_verified":false, "process_id":std::process::id(), "reopened":run.reopen,
                "window_title":world.get::<Window>(window).map(|window| &window.title),
                "source":run.source, "source_sha256":run.inputs[0].1, "output":output, "saved_sha256":digest,
                "motion_sha256":[run.inputs[1].1, run.inputs[2].1], "idle":run.idle, "walk":run.walk,
                "joint_markers":{"front":JOINT_COUNT, "walk":JOINT_COUNT}, "checked_surfaces":surfaces,
                "checked_vertices":vertices, "screenshots":["weights-reopen-heat.png", "weights-reopen-walk.png"]
            });
            if !run.reopen {
                let actual = &session.drafts[session.surface].weights;
                if run.after.as_ref() != Some(actual) || run.before.as_ref() == Some(actual) {
                    return Err("保存后权重与最后一笔不同或退回了编辑前版本".into());
                }
                run.frame_samples.sort_by(f32::total_cmp);
                report["selected_vertices"] = json!(run.selected);
                report["generated"] = json!(run.generated.as_ref().map(|(path, _)| path));
                report["lock_verified"] = json!({"bone":"LeftUpLeg", "locked_markers":1, "unlocked_markers":0});
                report["toolbar_radius"] = json!(session.radius);
                report["picked_bones"] = json!(["LeftUpLeg", "Hips"]);
                report["brush_changes"] = json!({"add":run.brush_changes[0], "subtract":run.brush_changes[1], "smooth":run.brush_changes[2]});
                report["ab_paused_time"] = json!(run.compare_time);
                report["brush_frame_ms"] = json!(run.frame_samples);
                report["screenshots"] = json!([
                    "weights-select.png", "weights-heat.png", "weights-walk.png", "weights-lock.png",
                    "weights-toolbar-paired.png", "weights-toolbar-single.png", "weights-toolbar-wrap.png",
                ].into_iter().filter(|name| run.root.join(name).is_file()).collect::<Vec<_>>());
            }
            return Ok(Some(report));
        }
        _ => return Ok(None),
    };
    eprintln!("权重验收 {:?} -> {step:?}", run.phase);
    run.phase = step;
    run.phase_started = Instant::now();
    Ok(None)
}
