//! 在独占工程窗口从两种入口操作同一个 GLB，逐行对照实际加载的目录并核对可见属性。

use super::{preview_ready_for, request_open_scene, scene_format_validation, validation_fixture};
use validation_fixture::scene_tree::source_glb_entry;
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    types::EditorAction,
    ui::{
        asset_preview::{self, AnimationEditorState, AssetPreviewWorkspace, gltf_tree,
            animation::workflow_validation::{self as bridge, AnimationCommand}},
        file_manager_validation::pointer_click,
        gltf_browser::{
            self, EditorGltfBrowserState, SceneEditorGltfBrowserRow, SceneEditorGltfBrowserRowText,
            content::{Index, Kind},
        },
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
        scene_motion::validation::{check_object_axes, request_screenshot, screenshot_result, visible_keyed_track},
    },
};
use bevy::{app::AppExit, math::DVec2, prelude::*, ui::UiGlobalTransform, window::PrimaryWindow};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind},
    host::AnimationHost,
    preview::PreviewRuntime,
    resources::BindingState,
    request::{GlbNodeTransform, GlbTreeRow, GlbTreeSelection},
    types::{PoseGizmo, PoseTool},
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_scene_content::SceneId;
use feathrise_editor_ui::localization::EditorLocale;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const SCENE: &str = "M1-SAMPLE";
const PLACEMENT: &str = "sample-model";

#[derive(Clone, Copy, Debug, PartialEq)]
enum ObjectView { Normal, Preview, Edit }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    OpenScene,
    SaveScene { before: u64, migration: bool },
    FullTree(u8),
    ExpandReference,
    ReadTree,
    SelectJointBeforeMesh,
    CheckJointBeforeMesh,
    ClickMesh,
    InspectMesh,
    MeshPicture,
    ClickItem,
    Inspect,
    ScenePicture,
    DoubleClick,
    WaitForPreview,
    PreviewPicture,
    SelectPreviewTrack,
    InspectPreviewTrack,
    EnterEdit,
    SelectObject(ObjectView),
    InspectObject(ObjectView),
    ObjectPicture(ObjectView),
    SceneJoint,
    SelectTransform,
    SceneEditPicture,
    WaitForScenePicture,
    ManageClip,
    DuplicateClip,
    SeekCopy,
    DragCopy,
    SaveClip,
    SaveReceipt,
    CloseClip,
    CheckScene,
    ReferenceMenu(SceneMenuAction, u8),
    ReferenceAction(SceneMenuAction),
    UndoRemoval(SceneMenuAction),
    Restored(SceneMenuAction),
    SourceMenu(u8),
    EditSource(u8),
    OpenFile,
    Capture,
    Finish,
    FailureImage,
}

#[derive(Resource)]
struct Run {
    output: PathBuf,
    path: PathBuf,
    start: Instant,
    step: Step,
    trace: Option<(Step, Instant)>,
    direct: bool,
    save_from_scene: bool,
    clip_count: usize,
    saved_clip: Option<String>,
    drag: Option<(DVec2, DVec2, u8)>,
    key_time: f32,
    before: Vec3,
    after: Vec3,
    joint: bool,
    clicks: usize,
    pointer: Option<(DVec2, u8)>,
    entries: Vec<Value>,
    clip: Option<(ContentItem, String)>,
    bone: Option<(ContentItem, String)>,
    mesh: Option<MeshSample>,
    object_axes: Option<[Entity; 9]>,
    object_sections: Option<Vec<Entity>>,
    object_borders: Vec<Value>,
    mesh_fields: Vec<Vec<String>>,
    pose_targets: Vec<Value>,
    rest: Option<GlbNodeTransform>,
    fields: Vec<Vec<String>>,
    diagnostic: String,
}

pub fn install(app: &mut App, output: PathBuf, path: PathBuf, save_from_scene: bool) {
    app.insert_resource(Run {
        output,
        path,
        start: Instant::now(),
        step: Step::OpenScene,
        trace: None,
        direct: false,
        save_from_scene,
        clip_count: 0,
        saved_clip: None,
        drag: None,
        key_time: 0.,
        before: Vec3::ZERO,
        after: Vec3::ZERO,
        joint: false,
        clicks: 0,
        pointer: None,
        entries: Vec::new(),
        clip: None,
        bone: None,
        mesh: None,
        object_axes: None,
        object_sections: None,
        object_borders: Vec::new(),
        mesh_fields: Vec::new(),
        pose_targets: Vec::new(),
        rest: None,
        fields: Vec::new(),
        diagnostic: String::new(),
    })
    .add_systems(Last, drive);
}

/// 只在验收进程记录阶段切换和等待现场，保留被异步重绑或关闭清理前的实际状态。
fn trace(world: &World, run: &mut Run) -> Result<(), String> {
    if run.trace.is_some_and(|(step, at)| step == run.step && at.elapsed() < Duration::from_secs(2)) {
        return Ok(());
    }
    run.trace = Some((run.step, Instant::now()));
    let media = world.resource::<AssetPreviewWorkspace>();
    let preview = world.resource::<asset_preview::AssetPreviewState>();
    let state = world.resource::<AnimationEditorState>();
    let binding = world.resource::<BindingState>();
    let runtime = world.resource::<PreviewRuntime>();
    let frame = world.resource::<PoseGizmo>().frame.as_ref();
    let target = media.scene_animation.as_ref().map(|t|
        (t.id, &t.instance, t.root, world.get::<Visibility>(t.root), t.world.w_axis.truncate()));
    let mut log = std::fs::OpenOptions::new().create(true).append(true)
        .open(run.output.join("glb-tree-progress.log")).map_err(|e| e.to_string())?;
    writeln!(log, "{:.2} {:?} scene={target:?} camera={} preview={:?}/{:?} {:?} visible={} document={} model={} status={}\n  source={:?} revision={} clip={} timeline={} editing={} node={:?} tool={:?} handles={:?} binding={:?} active={} failed={} ready={} banks={:?} front={} pose={:?}\n  {} / {} / {}",
        run.start.elapsed().as_secs_f32(), run.step, world.resource::<AnimationHost>().scene_view.is_some(),
        preview.selected_path, preview.selected_tab, preview.content, preview.render_visible,
        preview.displayed_document.is_some(), preview.model.is_some(), preview.status,
        state.source(), state.source_revision(), state.active_clip(), state.timeline_shown(), state.editing_animation(),
        state.current().and_then(|s| s.selected_node), state.pose_tool, frame.map(|f| (f.mode, f.origin)),
        binding.identity.as_ref().map(|id| (&id.model, id.revision, id.embedded_generation)),
        binding.active, binding.failed, binding.ready(),
        binding.banks.each_ref().map(|bank| (bank.root, bank.ready, bank.scanned, bank.nodes.len())),
        runtime.front, runtime.published_pose.as_ref().map(|p| (p.clip, p.time)),
        state.status, world.resource::<SceneEditorState>().status, run.diagnostic).map_err(|e| e.to_string())
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        let result = if run.step == Step::FailureImage {
            if screenshot_result(world).is_none() && run.start.elapsed() < Duration::from_secs(10) { return; }
            Err(run.diagnostic.clone())
        } else if run.start.elapsed() > Duration::from_secs(120) {
            Err(format!("等待 {:?} 超时（独立标签 {}，骨骼 {}）：{}", run.step, run.direct, run.joint, run.diagnostic))
        } else { trace(world, &mut run).and_then(|()| advance(world, &mut run)) };
        let report = match result {
            Ok(false) => return,
            Ok(true) => json!({"passed":true, "rows":run.entries, "clip":run.clip.as_ref().map(|p| &p.1),
                "joint":run.bone.as_ref().map(|p| &p.1), "inspected_fields":run.fields,
                "mesh":run.mesh.as_ref().map(|m| &m.name), "mesh_inspected_fields":run.mesh_fields,
                "object_transform_axes":run.object_axes.map(|axes| axes.map(Entity::to_bits)),
                "scene_object_sections":run.object_sections.as_ref().map(|ids| ids.iter().map(|e| e.to_bits()).collect::<Vec<_>>()),
                "scene_object_borders":run.object_borders,
                "pose_targets":run.pose_targets, "scene_preview_and_edit":true, "scene_restored":true,
                "animated_placement_remove_delete_undo":!run.save_from_scene,
                "saved_clip":run.saved_clip, "physical_input":false,
                "drag":run.save_from_scene.then(|| json!({"node":run.bone.as_ref().unwrap().0.id,
                    "time":run.key_time,"before":run.before.to_array(),"after":run.after.to_array()}))}),
            Err(error) if run.step != Step::FailureImage => {
                // 保留出错时的实际窗口和选区，便于区分鼠标未命中、目录换代或属性未刷新。
                let selection = world.resource::<GlbTreeSelection>();
                let animation = world.resource::<AnimationEditorState>();
                let scene = world.resource::<SceneEditorState>();
                run.diagnostic = format!("{error}；选区 {:?} {:?}，属性 {:?}，动画 {:?}，时间轴 {}，编辑 {}，选骨 {:?}，状态 {} / {}",
                    selection.path, selection.item, selection.properties.as_ref().map(|p| &p.name),
                    animation.source(), animation.timeline_shown(), animation.editing_animation(),
                    animation.current().and_then(|session| session.selected_node), animation.status, scene.status);
                request_screenshot(world, run.output.join("glb-tree-failure.png"));
                run.start = Instant::now();
                run.step = Step::FailureImage;
                return;
            }
            Err(error) => json!({"passed":false, "error":error}),
        };
        let write = std::fs::write(run.output.join("glb-tree.json"), report.to_string());
        world.write_message(if report["passed"] == true && write.is_ok() { AppExit::Success } else { AppExit::error() });
    });
}

fn advance(world: &mut World, run: &mut Run) -> Result<bool, String> {
    // 只有显式打开文件这一步可以切标签。即使内部动画状态正确，误开模型页也必须失败。
    if !run.direct && !matches!(run.step, Step::OpenScene | Step::SaveScene { .. } | Step::EditSource(_) | Step::OpenFile)
        && (world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::Scene
            || world.resource::<AssetPreviewWorkspace>().has_tabs())
    {
        return Err("场景引用动画切换了工作台或新建了文件标签".into());
    }
    match run.step {
        Step::OpenScene => {
            if !world.resource::<SceneEditorState>().open {
                return Ok(false);
            }
            if !preview_ready_for(world, SCENE) {
                let editor = world.resource::<SceneEditorState>();
                if editor.pending_scene_transition.is_none() && editor.selected_scene_id.is_none() {
                    if let Err(error) = request_open_scene(world, SCENE) {
                        run.diagnostic = error;
                    }
                }
                return Ok(false);
            }
            if world.resource::<SceneEditorState>().dirty {
                // 旧示例场景可能需要首次补登记水域。使用正式保存并等待回执，再双击源片段。
                let session = world.resource::<crate::authoring::EditorAuthoringSession>();
                if session.loaded_migration_revision != Some(session.revision) {
                    return Err("打开夹具时出现非迁移的场景改动".into());
                }
                save_scene(world, run, true);
            } else if validation_fixture::open_scene_tree(world)? {
                run.step = Step::FullTree(0);
            }
        }
        Step::SaveScene { before, migration } => {
            let session = world.resource::<crate::authoring::EditorAuthoringSession>();
            let editor = world.resource::<SceneEditorState>();
            if !session.saving && !editor.save_requested && !editor.dirty
                && session.successful_save_sequence == before.wrapping_add(1)
            {
                run.step = if migration { Step::OpenScene } else { Step::CheckScene };
            } else {
                run.diagnostic = editor.status.clone();
            }
        }
        Step::FullTree(frame) => {
            run.step = validation_fixture::scene_tree::set_compact(world, false, frame)?
                .map_or(Step::ExpandReference, Step::FullTree);
        }
        Step::ExpandReference => {
            let scene = SceneId::parse(SCENE)?;
            let row = scene_format_validation::visible_placement_row(world, &scene, PLACEMENT);
            let arrow =
                row.and_then(|(row, _)| scene_format_validation::tree_branch_arrow(world, row));
            let at = arrow
                .and_then(|entity| world.get::<UiGlobalTransform>(entity))
                .map(|t| t.translation.as_dvec2());
            if click(world, run, at) {
                run.step = Step::ReadTree;
            }
        }
        Step::ReadTree => {
            let index = if run.direct {
                gltf_tree::validation_file_index(world, &run.path)
            } else {
                gltf_browser::validation_file_index(world, &run.path)
            };
            let Some(index) = index else { return Ok(false) };
            // 取本入口已采用的索引。深度、直属父项、资源编号、同名节点和顺序逐项比较。
            let rows: Vec<_> = (0..index.len())
                .map(|raw| {
                    let row = index.get(raw).unwrap();
                    json!([
                        format!("{:?}", row.kind),
                        row.index,
                        row.name,
                        row.depth,
                        index.parent(raw)
                    ])
                })
                .collect();
            if run.direct {
                if rows != run.entries {
                    return Err("同一 GLB 的场景引用和独立标签目录不一致".into());
                }
            } else {
                run.clip = item(index, Kind::Animation, false);
                run.bone = item(index, Kind::Joint, true);
                run.mesh = Some(MeshSample::first(index, world.get_resource::<EditorLocale>().copied().unwrap_or_default())
                    .ok_or("夹具必须有挂在场景节点上的网格")?);
                if run.clip.is_none() || run.bone.is_none() {
                    return Err("夹具必须同时有内嵌动画和蒙皮关节".into());
                }
                run.entries = rows;
            }
            let node = run.bone.as_ref().unwrap().0.id;
            let rest = index.node_row(node).and_then(|row| index.properties(row)).and_then(|item| item.local)
                .ok_or("所选骨骼缺少静置局部变换")?;
            if run.direct && run.rest != Some(rest) { return Err("两入口所选骨骼的文件静置变换不同".into()); }
            run.rest = Some(rest);
            run.joint = false;
            run.step = if run.direct { Step::SelectJointBeforeMesh } else { Step::ClickMesh };
        }
        Step::SelectJointBeforeMesh => {
            let node = run.bone.as_ref().unwrap().0;
            let point = visible_item(world, &run.path, node).and_then(|row| caption_point(world, row));
            if click(world, run, point) { run.step = Step::CheckJointBeforeMesh; }
        }
        Step::CheckJointBeforeMesh => {
            let node = run.bone.as_ref().unwrap().0.id;
            if !check_pose_target(world, run, Some(node)) { return Ok(false); }
            run.step = Step::ClickMesh;
        }
        Step::ClickMesh => {
            let mesh = run.mesh.as_ref().unwrap();
            let row = mesh.visible_row(world, &run.path, run.direct);
            let point = row.and_then(|entity| caption_point(world, entity));
            run.diagnostic = format!("网格 {}，可见行 {row:?}，文字坐标 {point:?}", mesh.name);
            if click(world, run, point) { run.step = Step::InspectMesh; }
        }
        Step::InspectMesh => {
            let mesh = run.mesh.as_ref().unwrap();
            let fields = asset_preview::validation_item_fields(world);
            let selection = world.resource::<GlbTreeSelection>();
            // 公共子项属性在类型行显示帮助按钮，末尾显示来源和复制路径。以本轮夹具路径核对两处完整读数。
            let relative = run.path.strip_prefix(world.resource::<asset_preview::DocumentState>().asset_root())
                .map_err(|_| "场景树验收模型不在当前资产根内")?;
            let expected = [mesh.name.clone(), "网格".into(), "?".into(), "网格属性".into(), "图元".into(),
                format!("{} 个", mesh.primitives), "资源编号".into(), format!("Mesh{}", mesh.id),
                format!("assets/{}", relative.to_string_lossy().replace('\\', "/")), "复制路径".into()];
            if selection.path.as_deref() != Some(&run.path) || selection.item.is_some()
                || fields != expected || (run.direct && run.mesh_fields.first() != Some(&fields)) {
                run.diagnostic = format!("网格 {} 应显示 {expected:?}，右栏显示 {fields:?}", mesh.name);
                return Ok(false);
            }
            if !run.direct {
                let browser = world.resource::<EditorGltfBrowserState>();
                if browser.selected_placement_id.as_deref() != Some(PLACEMENT)
                    || browser.selection.as_ref().is_none_or(|picked| picked.placement_id != PLACEMENT
                        || picked.node_index != Some(mesh.owner) || picked.mesh_index.map(|id| id as usize) != Some(mesh.id))
                {
                    return Err("网格检查未保留实际摆放、源节点和网格编号".into());
                }
            }
            if run.direct && !check_pose_target(world, run, None) { return Ok(false); }
            if selected_border(world, run).is_none() { return Ok(false); }
            run.mesh_fields.push(fields);
            // 夹具角色 A、B 相隔三米，预置取景只改变镜头，不依赖资源数据行是否支持聚焦。
            if !run.direct && let Some(a) = placement_origin(world, PLACEMENT)
                && let Some(b) = placement_origin(world, "second-model")
            {
                let mut view = world.resource_mut::<crate::resources::SceneEditorViewportState>();
                view.center = (a + b) * 0.5 + Vec3::Y * 0.5;
                view.extent = 8.0;
            }
            request_screenshot(world, run.output.join(if run.direct { "file-mesh.png" } else { "scene-mesh.png" }));
            run.step = Step::MeshPicture;
        }
        Step::MeshPicture => {
            if let Some(result) = screenshot_result(world) {
                result?;
                run.step = if run.direct { Step::ClickItem } else { Step::SelectObject(ObjectView::Normal) };
            }
        }
        Step::ClickItem | Step::DoubleClick => {
            let (item, name) = if run.joint {
                run.bone.as_ref()
            } else {
                run.clip.as_ref()
            }
            .unwrap();
            // 只使用发布到公共行池且确实在窗口内的按钮。查询不到时不能代写选区。
            let button = visible_item(world, &run.path, *item);
            let point = button.and_then(|entity| caption_point(world, entity));
            run.diagnostic = format!("目标 {name}，可见行 {button:?}，文字坐标 {point:?}");
            if click(world, run, point) {
                if run.step == Step::ClickItem {
                    run.step = Step::Inspect;
                } else {
                    run.clicks += 1;
                    if run.clicks == 2 {
                        run.step = Step::WaitForPreview;
                    }
                }
            }
        }
        Step::Inspect => {
            let (_, name) = if run.joint {
                run.bone.as_ref()
            } else {
                run.clip.as_ref()
            }
            .unwrap();
            let mut texts = asset_preview::validation_item_fields(world);
            if !run.joint {
                // 初次单击时尚未打开时间轴；独立标签回到同一片段时已经打开。只对比其余属性。
                let open = texts.iter().position(|text| text == "打开时间轴");
                if open.is_some() == run.direct {
                    run.diagnostic = format!("片段属性中的时间轴入口状态不符：{texts:?}");
                    return Ok(false);
                }
                if let Some(index) = open { texts.remove(index); }
            }
            let joined = texts.join(" ");
            let fields = if run.joint {
                &["父级", "来源信息"][..]
            } else {
                &["时长", "通道", "目标节点"][..]
            };
            if !joined.contains(name) || !fields.iter().all(|field| joined.contains(field)) {
                run.diagnostic = format!("选中 {name}，右栏显示 {texts:?}");
                return Ok(false);
            }
            if !run.direct
                && world
                    .resource::<EditorGltfBrowserState>()
                    .selected_placement_id
                    .as_deref()
                    != Some(PLACEMENT)
            {
                return Err("场景树点击的文件子项未归属实际展开的实例".into());
            }
            if run.joint {
                // 同一组九轴在场景里显示局部静置姿势，在源动画中显示可编辑的实际发布帧。
                let transform = if run.direct {
                    let animation = world.resource::<AnimationEditorState>();
                    let runtime = world.resource::<feathrise_editor_animation_model::preview::PreviewRuntime>();
                    let Some(pose) = runtime.published_pose.as_ref().filter(|pose|
                        animation.current().is_some_and(|session| pose.matches_session(session))) else { return Ok(false); };
                    let node = run.bone.as_ref().unwrap().0.id;
                    *pose.local.get(node).ok_or("已发布姿势缺少选中骨骼")?
                } else {
                    let Some(GlbNodeTransform::Trs(rest)) = run.rest else { return Err("验收骨骼缺少局部 TRS".into()); };
                    rest
                };
                let writable = crate::ui::scene_source_glb::source_position_field_for_validation(world);
                if run.direct != writable.is_some()
                    || crate::ui::scene_source_glb::file_axes_for_validation(world, name, Some(transform)).is_none() {
                    run.diagnostic = format!("等待 {name} 的九轴属性与当前姿势、编辑权限一致，位置框 {writable:?}");
                    return Ok(false);
                }
            }
            if run.direct {
                let expected = &run.fields[usize::from(run.joint)];
                if &texts != expected {
                    run.diagnostic = format!("选中 {name}，应显示 {expected:?}，实际为 {texts:?}");
                    return Ok(false);
                }
            }
            if run.direct && run.joint {
                let node = run.bone.as_ref().unwrap().0.id;
                if !check_pose_target(world, run, Some(node)) { return Ok(false); }
            }
            run.fields.push(texts);
            if !run.joint && !run.direct {
                request_screenshot(world, run.output.join("scene-animation.png"));
                run.step = Step::ScenePicture;
            } else if !run.joint {
                run.joint = true;
                run.step = Step::ClickItem;
            } else if run.direct {
                run.step = Step::Capture;
            } else {
                run.joint = false;
                run.step = Step::DoubleClick;
            }
        }
        Step::ScenePicture => {
            if let Some(result) = screenshot_result(world) {
                result?;
                run.joint = true;
                run.step = Step::ClickItem;
            }
        }
        Step::WaitForPreview => {
            if !run.direct {
                let Some(target) = &world.resource::<AssetPreviewWorkspace>().scene_animation else {
                    run.diagnostic = world.resource::<SceneEditorState>().status.clone();
                    return Ok(false);
                };
                if target.scene != SceneId::parse(SCENE)? || target.instance != PLACEMENT
                    || !run.path.ends_with(&target.path) {
                    return Err("动画预览未绑定被双击的场景实例".into());
                }
            }
            if bridge::timeline_ruler(world).is_none() || visible_keyed_track(world, 0).is_none() { return Ok(false); }
            let animation = world.resource::<AnimationEditorState>();
            let clip = run.clip.as_ref().unwrap();
            if animation.source() == Some(run.path.as_path())
                && animation.visible()
                && animation.current().is_some_and(|s| {
                    s.document
                        .clips
                        .get(s.clip)
                        .is_some_and(|c| c.source_index == clip.0.id)
                })
            {
                if !animation.timeline_shown() || !animation.can_edit_selected() || animation.busy() { return Ok(false); }
                if animation.editing_animation() || feathrise_editor_animation::animation_handles_submitted(world) {
                    return Err("双击源 GLB 动画应先进入预览".into());
                }
                // 等第一帧姿势发布后再检查，防止默认通道稍后把片段属性挤进对象的「来源信息」。
                if !world.resource::<PreviewRuntime>().published_pose.as_ref().is_some_and(|p| p.can_start_edit(animation)) {
                    return Ok(false);
                }
                run.clip_count = animation.active_document().unwrap().clips.len();
                let fields = asset_preview::validation_item_fields(world);
                if world.resource::<GlbTreeSelection>().single_item() != Some(clip.0)
                    || fields != run.fields[0] || asset_preview::validation_object_info_toggle(world).is_some()
                {
                    run.diagnostic = format!("预览应只显示片段属性 {:?}，实际为 {fields:?}", run.fields[0]);
                    return Ok(false);
                }
                request_screenshot(world, run.output.join(if run.direct { "file-clip-preview.png" } else { "scene-clip-preview.png" }));
                run.step = Step::PreviewPicture;
            }
        }
        Step::PreviewPicture => {
            if let Some(result) = screenshot_result(world) {
                result?;
                // 场景保存专项先在只读预览中实点同一个普通对象，再与编辑态对照。
                run.step = if run.save_from_scene { Step::SelectObject(ObjectView::Preview) } else { Step::SelectPreviewTrack };
            }
        }
        Step::SelectPreviewTrack => {
            // 点的就是默认高亮通道，节点号不变也必须把右栏从片段切到对应节点。
            let track = visible_keyed_track(world, 0);
            if click_button(world, run, track) { run.step = Step::InspectPreviewTrack; }
        }
        Step::InspectPreviewTrack => {
            let animation = world.resource::<AnimationEditorState>();
            let session = animation.current().ok_or("点击通道后丢失片段")?;
            let node = session.document.clips[session.clip].channels[0].node;
            let name = session.document.nodes[node].name.clone();
            if animation.editing_animation() { return Err("单击通道不应进入编辑模式".into()); }
            if world.resource::<GlbTreeSelection>().single_item() != Some(ContentItem { kind: ContentKind::Node, id: node })
                || asset_preview::validation_object_info_toggle(world).is_none()
                || !asset_preview::validation_item_fields(world).contains(&name)
                || crate::ui::scene_source_glb::file_axes_for_validation(world, &name, None).is_none()
                || crate::ui::scene_source_glb::source_position_field_for_validation(world).is_some() {
                run.diagnostic = format!("单击默认通道后应显示节点 {node} 的属性");
                return Ok(false);
            }
            run.step = Step::EnterEdit;
        }
        Step::EnterEdit => {
            if run.pointer.is_none() && world.resource::<AnimationEditorState>().editing_animation() {
                run.step = Step::SelectObject(ObjectView::Edit);
            } else {
                let button = if run.save_from_scene {
                    crate::ui::scene_source_glb::edit_animation_button_for_validation(world)
                } else { bridge::original_button(world, AnimationCommand::ToggleEditing) };
                click_button(world, run, button);
            }
        }
        Step::SelectObject(_) | Step::SceneJoint => {
            // 网格数据行只显示资源信息。动画中要点击挂载网格的普通对象节点。
            let (item, next) = if let Step::SelectObject(view) = run.step {
                (ContentItem { kind: ContentKind::Node, id: run.mesh.as_ref().unwrap().owner }, Step::InspectObject(view))
            } else { (run.bone.as_ref().unwrap().0, Step::SelectTransform) };
            let row = visible_item(world, &run.path, item).and_then(|row| caption_point(world, row));
            if click(world, run, row) { run.step = next; }
        }
        Step::InspectObject(view) => {
            let node = run.mesh.as_ref().unwrap().owner;
            let animation = world.resource::<AnimationEditorState>();
            if animation.editing_animation() != (view == ObjectView::Edit) {
                return Err("点击对象时意外切换了动画编辑状态".into());
            }
            if view != ObjectView::Normal && animation.current().and_then(|s| s.selected_node) != Some(node) {
                return Ok(false);
            }
            let selection = world.resource::<GlbTreeSelection>();
            if selection.single_item() != Some(ContentItem { kind: ContentKind::Node, id: node }) { return Ok(false); }
            let Some(name) = selection.properties.as_ref().map(|p| p.name.clone()) else { return Ok(false); };
            run.diagnostic = format!("等待 {name} 的普通属性分组和九轴输入框，状态 {view:?}");
            if asset_preview::validation_object_info_toggle(world).is_none()
                || !asset_preview::validation_item_fields(world).contains(&name)
                || crate::ui::scene_source_glb::file_axes_for_validation(world, &name, None).is_none()
                || !check_object_axes(world, &mut run.object_axes, view != ObjectView::Preview)? { return Ok(false); }
            let Some(groups) = crate::ui::scene_source_glb::object_sections_for_validation(world, !run.direct)
                else { return Ok(false); };
            if !run.direct && *run.object_sections.get_or_insert_with(|| groups.clone()) != groups {
                return Err("打开动画后替换了场景引用的对象属性分组".into());
            }
            if !run.direct {
                let Some(border) = selected_border(world, run) else { return Ok(false); };
                let browser = world.resource::<EditorGltfBrowserState>();
                let mesh = run.mesh.as_ref().unwrap();
                let Some(picked) = browser.transform_source_node() else { return Ok(false); };
                let frame = world.resource::<crate::viewport::SelectedPlacementViewportState>().frame;
                run.diagnostic = format!("等待 {view:?} 的节点 {node} 与当前选框一致，实际 {}", border.target);
                if picked.placement_id != PLACEMENT || picked.node_index != Some(node)
                    || picked.mesh_index.map(|id| id as usize) != Some(mesh.id)
                    || border.target != format!("placement:{SCENE}/{PLACEMENT}/{}/{}", picked.node_path.join("/"), picked.mesh_name)
                    || frame.is_none_or(|f| f.center.to_array() != border.center)
                    || placement_origin(world, "second-model").is_none()
                { return Ok(false); }
                // 两个实例共享模型。动画中必须是角色 A 的可见替身，不能沿用普通视图的旧边框。
                if view != ObjectView::Normal {
                    let binding = world.resource::<BindingState>();
                    let bank = &binding.banks[world.resource::<PreviewRuntime>().front];
                    let target = world.resource::<AssetPreviewWorkspace>().scene_animation.as_ref();
                    if !binding.active || target.is_none_or(|t| t.instance != PLACEMENT || t.scene.as_str() != SCENE
                        || t.model_tool || world.get::<Visibility>(t.root) != Some(&Visibility::Hidden))
                        || !bank.primitives.get(&(node, 0)).and_then(|&e| world.get::<InheritedVisibility>(e)).is_some_and(|v| v.get())
                    { return Ok(false); }
                }
                run.object_borders.push(json!({"view":format!("{view:?}"),"node":node,
                    "target":border.target,"center":border.center,"half_axes":border.half_axes}));
            }
            let shot = match view {
                ObjectView::Normal => "scene-glb-object-normal.png",
                ObjectView::Preview => "scene-glb-object-preview.png",
                ObjectView::Edit if run.direct => "file-object-edit.png",
                ObjectView::Edit => "scene-glb-object-edit.png",
            };
            request_screenshot(world, run.output.join(shot));
            run.step = Step::ObjectPicture(view);
        }
        Step::ObjectPicture(view) => {
            if let Some(result) = screenshot_result(world) {
                result?;
                run.step = match view {
                    ObjectView::Normal => Step::ClickItem,
                    ObjectView::Preview => Step::SelectPreviewTrack,
                    ObjectView::Edit if run.direct => Step::ReadTree,
                    ObjectView::Edit => Step::SceneJoint,
                };
            }
        }
        Step::SelectTransform => {
            let button = bridge::original_button(world, AnimationCommand::TransformPose);
            if click_button(world, run, button) { run.step = Step::SceneEditPicture; }
        }
        Step::SceneEditPicture => {
            let node = run.bone.as_ref().unwrap().0.id;
            if !scene_pose_visible(world, run, node) || !check_pose_target(world, run, Some(node)) { return Ok(false); }
            request_screenshot(world, run.output.join(if run.save_from_scene { "glb-tree.png" } else { "scene-clip-edit.png" }));
            run.step = Step::WaitForScenePicture;
        }
        Step::WaitForScenePicture => {
            if let Some(result) = screenshot_result(world) {
                result?;
                run.step = if run.save_from_scene { Step::ManageClip }
                    else { Step::ReferenceMenu(SceneMenuAction::RemoveGlb, 0) };
            }
        }
        Step::ReferenceMenu(action, frame) => {
            if action != SceneMenuAction::EditSourceGlbAnimation
                && (!world.resource::<AssetPreviewWorkspace>().scene_animation.as_ref()
                    .is_some_and(|target| target.instance == PLACEMENT && !target.model_tool)
                    || bridge::timeline_ruler(world).is_none() || !world.resource::<BindingState>().active)
            { return Ok(false); }
            run.step = source_glb_entry::open_menu(world, PLACEMENT, frame)?
                .map_or(Step::ReferenceAction(action), |next| Step::ReferenceMenu(action, next));
        }
        Step::ReferenceAction(action) => {
            let button = visible_action_for_validation(world, action);
            if click_button(world, run, button) {
                run.step = if action == SceneMenuAction::EditSourceGlbAnimation {
                    Step::ReferenceMenu(SceneMenuAction::DeleteGlbFile, 0)
                } else { Step::UndoRemoval(action) };
            }
        }
        Step::UndoRemoval(action) => {
            // 动画显示本身会隐藏原根，必须同时核对作者记录、源文件删除票据和另一个同源实例。
            let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("缺少场景草稿")?;
            if draft.placements.placements.iter().any(|item| item.id == PLACEMENT)
                || world.resource::<AssetPreviewWorkspace>().scene_animation.is_some()
                || world.resource::<BindingState>().active || bridge::timeline_ruler(world).is_some()
                || placement_origin(world, PLACEMENT).is_some() || placement_origin(world, "second-model").is_none()
            { return Ok(false); }
            let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap();
            if draft.glb_deletions.contains_key(PLACEMENT) != (action == SceneMenuAction::DeleteGlbFile)
                || !world.resource::<SceneEditorState>().dirty || !run.path.is_file()
            { return Err(format!("动画面板内 {action:?} 后源文件或删除票据不符")); }
            let button = scene_format_validation::action_button(world, EditorAction::Undo);
            if click_button(world, run, button) { run.step = Step::Restored(action); }
        }
        Step::Restored(action) => {
            let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("缺少撤销后的场景草稿")?;
            if placement_origin(world, PLACEMENT).is_none() { return Ok(false); }
            if !draft.placements.placements.iter().any(|item| item.id == PLACEMENT && run.path.ends_with(&item.asset_path))
                || draft.glb_deletions.contains_key(PLACEMENT) || !run.path.is_file()
            { return Err(format!("撤销 {action:?} 后未恢复同一个 GLB 摆放")); }
            if action == SceneMenuAction::RemoveGlb {
                run.step = Step::ReferenceMenu(SceneMenuAction::EditSourceGlbAnimation, 0);
            } else if world.resource::<SceneEditorState>().dirty {
                save_scene(world, run, false);
            } else { run.step = Step::CheckScene; }
        }
        Step::ManageClip => {
            let button = bridge::original_manage_button(world);
            if click_button(world, run, button) { run.step = Step::DuplicateClip; }
        }
        Step::DuplicateClip => {
            let button = bridge::original_duplicate_button(world);
            if run.pointer.is_none() {
                let Some(button) = button else { return Ok(false); };
                let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
                if !crate::ui::file_manager_validation::reveal_rules_control(world, window, button, &mut None) {
                    return Ok(false);
                }
            }
            if click_button(world, run, button) { run.step = Step::SeekCopy; }
        }
        Step::SeekCopy => {
            let state = world.resource::<AnimationEditorState>();
            if state.active_clip() != run.clip_count || !state.editable() { return Ok(false); }
            let Some((ruler, midpoint)) = bridge::timeline_ruler(world) else { return Ok(false); };
            if click_button(world, run, Some(ruler)) {
                run.key_time = midpoint;
                run.step = Step::DragCopy;
            }
        }
        Step::DragCopy => {
            // 副本、实际关节和当前帧全部发布后，在组合工具的真实箭杆上拖动，松开走自动插帧。
            if run.drag.is_none() {
                let node = run.bone.as_ref().unwrap().0.id;
                let state = world.resource::<AnimationEditorState>();
                if !state.auto_key { return Err("夹具自动插帧未启用".into()); }
                if !scene_pose_visible(world, run, node) { return Ok(false); }
                let Some(pose) = world.resource::<PreviewRuntime>().published_pose.as_ref()
                    .filter(|p| p.clip == run.clip_count && (p.time - run.key_time).abs() < 1e-4)
                    else { return Ok(false); };
                run.before = pose.local[node].translation;
                let Some((_, start, end)) = super::pose_group_validation::hip_targets(world, node) else { return Ok(false); };
                run.drag = Some((start, end, 0));
            }
            if super::pose_group_validation::advance_drag(world, &mut run.drag)? { run.step = Step::SaveClip; }
        }
        Step::SaveClip => {
            let editor = world.resource::<AnimationEditorState>();
            let Some(session) = editor.current() else { return Ok(false); };
            run.diagnostic = editor.status.clone();
            // 按下前核对目标；发出释放后即使已经保存完毕，仍要完成同一点击的收尾。
            if run.pointer.is_none() {
                if editor.busy() || !session.dirty() || session.document.clips.len() != run.clip_count + 1
                    || session.clip != run.clip_count { return Ok(false); }
                let node = run.bone.as_ref().unwrap().0.id;
                let clip = &session.document.clips[session.clip];
                let Some(key) = clip.channels.iter().find(|channel| channel.node == node && channel.path == "translation")
                    .and_then(|channel| channel.keys.iter().find(|key| (key.time - run.key_time).abs() < 1e-4))
                    else { return Ok(false); };
                run.after = Vec3::from_slice(&key.value);
                if run.after.abs_diff_eq(run.before, 1e-5) { return Ok(false); }
                run.saved_clip = Some(clip.name.clone());
            }
            let button = scene_format_validation::action_button(world, crate::types::EditorAction::Save);
            if click_button(world, run, button) { run.step = Step::SaveReceipt; }
        }
        Step::SaveReceipt => {
            let editor = world.resource::<AnimationEditorState>();
            run.diagnostic = format!("{} / {}", editor.status, world.resource::<SceneEditorState>().status);
            let Some((path, result)) = &editor.project_save_receipt else { return Ok(false); };
            if path != &run.path { return Err("顶栏保存目标不是当前引用源文件".into()); }
            result.as_ref().map_err(Clone::clone)?;
            if !editor.busy() && editor.current().is_some_and(|session| !session.dirty()) { run.step = Step::CloseClip; }
        }
        Step::CloseClip => {
            let button = bridge::original_button(world, AnimationCommand::CloseTimeline);
            if click_button(world, run, button) { run.step = Step::CheckScene; }
        }
        Step::CheckScene => {
            if world.resource::<AssetPreviewWorkspace>().scene_animation.is_some()
                || world.resource::<BindingState>().active || feathrise_editor_animation::animation_handles_submitted(world)
                || world.resource::<AnimationEditorState>().timeline_shown()
                || placement_origin(world, PLACEMENT).is_none() || placement_origin(world, "second-model").is_none()
                || !preview_ready_for(world, SCENE) || world.resource::<SceneEditorState>().dirty {
                run.diagnostic = "关闭源动画后等待原场景恢复".into();
                return Ok(false);
            }
            if run.save_from_scene { return Ok(true); }
            // 跨入口对照必须独立打开文件，不能再依赖双击场景引用动画隐式创建文件标签。
            run.step = Step::SourceMenu(0);
        }
        Step::SourceMenu(frame) => {
            run.step = source_glb_entry::open_menu(world, PLACEMENT, frame)?
                .map_or(Step::EditSource(0), Step::SourceMenu);
        }
        Step::EditSource(3) => run.step = Step::OpenFile,
        Step::EditSource(frame) => {
            run.step = source_glb_entry::choose_action(world, frame)?.map_or(Step::OpenFile, Step::EditSource);
        }
        Step::OpenFile => {
            // 树行先于 Scene0 发布。若首击还在 RevealPending，随后显示完整模型会清除双击身份。
            let state = world.resource::<AnimationEditorState>();
            let preview = world.resource::<asset_preview::AssetPreviewState>();
            if !bridge::input_ready(world)
                || state.current().is_none_or(|session| preview.displayed_model_document(&session.document).is_none())
                || !gltf_tree::validation_tree_settled(world, &run.path) { return Ok(false); }
            run.direct = true;
            run.clicks = 0;
            run.step = Step::DoubleClick;
        }
        Step::Capture => {
            request_screenshot(world, run.output.join("glb-tree.png"));
            run.step = Step::Finish;
        }
        Step::Finish => {
            if let Some(result) = screenshot_result(world) {
                result?;
                return Ok(true);
            }
        }
        Step::FailureImage => unreachable!(),
    }
    Ok(false)
}

fn save_scene(world: &mut World, run: &mut Run, migration: bool) {
    let before = world.resource::<EditorAuthoringSession>().successful_save_sequence;
    let button = scene_format_validation::action_button(world, EditorAction::Save);
    if click_button(world, run, button) { run.step = Step::SaveScene { before, migration }; }
}

fn click_button(world: &mut World, run: &mut Run, button: Option<Entity>) -> bool {
    let point = button.and_then(|button| world.get::<UiGlobalTransform>(button)).map(|t| t.translation.as_dvec2());
    click(world, run, point)
}

/// 蒙皮夹具走范围高亮。网格行和对象行都等到本帧只有选中实例的一份边框再截图。
fn selected_border<'a>(world: &'a World, run: &mut Run) -> Option<&'a feathrise_author_tools::SelectionPreview> {
    let color = crate::viewport::selection_outline::selection_color(world.get_resource()).to_f32_array();
    let frame = world.resource::<crate::viewport::tool_preview::AuthorToolFrame>();
    let mut borders = frame.preview.items.iter().filter_map(|item| match item {
        feathrise_author_tools::AuthorTool::Selection(border) => Some(border),
        _ => None,
    });
    let border = borders.next();
    if !border.is_some_and(|b| b.color == color && if run.direct {
        b.target.starts_with("node:")
    } else { b.target.starts_with(&format!("placement:{SCENE}/{PLACEMENT}/")) }) || borders.next().is_some() {
        run.diagnostic = format!("当前选中网格未产生唯一高亮，第一处 {:?}，编辑器颜色 {color:?}",
            border.map(|b| (&b.target, b.color)));
        return None;
    }
    border
}

/// 保存后的热重载可以更换实体，按夹具摆放身份查找实际活动的根，不能让原根消失冒充恢复。
fn placement_origin(world: &World, id: &str) -> Option<Vec3> {
    let scene = world.resource::<SceneEditorState>().selected_scene_id.as_ref()?;
    let roots = world.resource::<crate::ui::placement_instances::PlacementInstanceIndex>().roots_for(scene, id);
    let root = roots.iter().copied().find(|&root|
        world.get::<feathrise_scene::ScenePlacementInstance>(root).is_some_and(|p| p.is_active())
            && world.get::<Visibility>(root).is_some_and(|v| *v != Visibility::Hidden))?;
    Some(world.get::<GlobalTransform>(root)?.translation())
}

/// 姿势被动画系统接受不等于在场景正确显示。核对实际发布的关节实体、相机和手柄原点。
fn scene_pose_visible(world: &World, run: &mut Run, node: usize) -> bool {
    let runtime = world.resource::<PreviewRuntime>();
    let binding = world.resource::<BindingState>();
    let joint = binding.node(runtime.front, node).and_then(|e| world.get::<GlobalTransform>(e));
    let handle = world.resource::<PoseGizmo>().frame.as_ref();
    let view = world.resource::<AnimationHost>().scene_view.as_ref();
    run.diagnostic = format!("场景关节 {node}，绑定 {}，手柄 {:?}，渲染位置 {:?}",
        binding.active, handle.map(|h| h.origin), joint.map(|t| t.translation()));
    let target = world.resource::<AssetPreviewWorkspace>().scene_animation.as_ref();
    binding.active && target.is_some_and(|t| world.get::<Visibility>(t.root) == Some(&Visibility::Hidden))
        && placement_origin(world, "second-model").is_some()
        && handle.zip(view).is_some_and(|(h, v)| h.mode == PoseTool::Transform && h.camera == v.camera
            && joint.is_some_and(|t| h.origin.abs_diff_eq(t.translation(), 1e-4)))
}

/// 使用原窗口提交的姿势手柄组核对可写目标，检查网格时常驻的骨架绘制不计入。
fn check_pose_target(world: &World, run: &mut Run, expected: Option<usize>) -> bool {
    let animation = world.resource::<AnimationEditorState>();
    let Some(session) = animation.current() else { return false; };
    let handles = feathrise_editor_animation::animation_handles_submitted(world);
    if !animation.editable() || session.selected_node != expected || handles != expected.is_some()
        || (expected.is_none() && session.channel.is_some()) {
        run.diagnostic = format!("预期姿势目标 {expected:?}，实际 {:?}，手柄 {handles}，通道 {:?}", session.selected_node, session.channel);
        return false;
    }
    run.pose_targets.push(json!({"node":session.selected_node,"handles":handles}));
    true
}

fn item(index: &Index, kind: Kind, prefer_hips: bool) -> Option<(ContentItem, String)> {
    let mut rows = (0..index.len())
        .filter_map(|raw| index.get(raw))
        .filter(|row| row.kind == kind);
    let first = rows.next()?;
    let row = if prefer_hips && !first.name.ends_with("Hips") {
        rows.find(|row| row.name.ends_with("Hips")).unwrap_or(first)
    } else {
        first
    };
    let item = row.content_item()?;
    let label = if row.name.is_empty() {
        format!(
            "{} {}",
            if item.kind == ContentKind::Animation {
                "动画片段"
            } else {
                "骨骼"
            },
            row.index
        )
    } else {
        row.name.clone()
    };
    Some((item, label))
}

struct MeshSample {
    raw: usize,
    id: usize,
    owner: usize,
    primitives: usize,
    name: String,
    caption: String,
}

impl MeshSample {
    fn first(index: &Index, locale: EditorLocale) -> Option<Self> {
        (0..index.len()).find_map(|raw| {
            let row = index.get(raw)?;
            let Kind::Mesh(primitives) = row.kind else { return None; };
            Some(Self { raw, id: row.index, owner: index.owner_node(raw)?, primitives,
                name: if row.name.is_empty() { format!("网格 {}", row.index) } else { row.name.clone() },
                caption: row.label(locale).0 })
        })
    }

    /// 网格数据行没有可组合导出的 ContentItem。按引用的摆放与源节点或独立标签的原行定位，再核对实际文字。
    fn visible_row(&self, world: &mut World, path: &Path, direct: bool) -> Option<Entity> {
        let index = if direct { gltf_tree::validation_file_index(world, path) } else { gltf_browser::validation_file_index(world, path) }?;
        let row = index.get(self.raw)?;
        if row.kind != Kind::Mesh(self.primitives) || row.index != self.id || index.owner_node(self.raw) != Some(self.owner) { return None; }
        let mut rows = world.query::<(Entity, &gltf_tree::Slot, &SceneEditorGltfBrowserRow)>();
        let browser = world.resource::<EditorGltfBrowserState>();
        rows.iter(world).find_map(|(entity, slot, scene_row)| {
            let bound = if direct { slot.bound.is_some_and(|(_, raw, ..)| raw == self.raw) } else {
                scene_row.mounted_row(browser, PLACEMENT).is_some_and(|(_, raw)| raw == self.raw)
            };
            if !bound || !validation_fixture::ui_visible(world, entity) { return None; }
            let (_, text) = row_caption(world, entity)?;
            (world.get::<Text>(text)?.0 == self.caption).then_some(entity)
        })
    }
}

/// 工作台、材质和组合验收都等正式树行绑定完成再点名称，释放后检查实际属性选中结果。
pub(crate) fn select_item(world: &mut World, click: &mut Option<(DVec2, u8)>, item: ContentItem) -> Result<bool, String> {
    let Some(path) = world.resource::<AnimationEditorState>().source().map(Path::to_owned) else { return Ok(false); };
    let position = if let Some((point, _)) = *click { point } else {
        if !gltf_tree::validation_tree_settled(world, &path) { return Ok(false); }
        let Some(point) = visible_item(world, &path, item).and_then(|row| caption_point(world, row)) else { return Ok(false); };
        point
    };
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    if !pointer_click(world, click, window, position, MouseButton::Left) { return Ok(false); }
    let tree = world.resource::<GlbTreeSelection>();
    Ok(tree.path.as_deref() == Some(&path) && tree.item == Some(item) && tree.properties.is_some())
}

pub(in crate::standalone) fn visible_item(
    world: &mut World,
    path: &Path,
    item: ContentItem,
) -> Option<Entity> {
    world
        .query::<(Entity, &GlbTreeRow)>()
        .iter(world)
        .find_map(|(entity, row)| {
            (row.path == path && row.item == item && validation_fixture::ui_visible(world, entity))
                .then_some(entity)
        })
}

fn row_caption(world: &World, row: Entity) -> Option<(Entity, Entity)> {
    world.get::<Children>(row)?.iter().find_map(|caption| {
        let text = world.get::<Children>(caption)?.iter().find(|&child| world.get::<SceneEditorGltfBrowserRowText>(child).is_some())?;
        Some((caption, text))
    })
}

/// 行中心可能正好是深层节点的展开箭头或行内控件。名称取文字与裁剪区的交集。
pub(crate) fn caption_point(world: &World, row: Entity) -> Option<DVec2> {
    let (caption, text) = row_caption(world, row)?;
    let bounds = |entity| Some(Rect::from_center_size(world.get::<UiGlobalTransform>(entity)?.translation, world.get::<ComputedNode>(entity)?.size()));
    let visible = bounds(caption)?.intersect(bounds(text)?);
    (!visible.is_empty()).then(|| visible.center().as_dvec2())
}

fn click(world: &mut World, run: &mut Run, at: Option<DVec2>) -> bool {
    let position = run.pointer.map(|(position, _)| position).or(at);
    let (Some(position), Ok(window)) = (
        position,
        world
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(world),
    ) else {
        return false;
    };
    pointer_click(world, &mut run.pointer, window, position, MouseButton::Left)
}
