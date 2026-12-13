//! 在独占工程窗口从两种入口操作同一个 GLB，逐行对照实际加载的目录并核对可见属性。

use super::{preview_ready_for, request_open_scene, scene_format_validation, validation_fixture};
use crate::{
    resources::SceneEditorState,
    ui::{
        asset_preview::{self, AnimationEditorState, gltf_tree},
        file_manager_validation::pointer_click,
        gltf_browser::{
            self, EditorGltfBrowserState, SceneEditorGltfBrowserRow, SceneEditorGltfBrowserRowText,
            content::{Index, Kind},
        },
        scene_motion::validation::{request_screenshot, screenshot_result},
    },
};
use bevy::{app::AppExit, math::DVec2, prelude::*, ui::UiGlobalTransform, window::PrimaryWindow};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind},
    request::{GlbNodeTransform, GlbTreeRow, GlbTreeSelection},
};
use feathrise_scene_content::SceneId;
use feathrise_editor_ui::localization::EditorLocale;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const SCENE: &str = "M1-SAMPLE";
const PLACEMENT: &str = "sample-model";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    OpenScene,
    SaveMigration(u64),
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
    WaitForFile,
    EnterEdit,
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
    direct: bool,
    joint: bool,
    clicks: usize,
    pointer: Option<(DVec2, u8)>,
    entries: Vec<Value>,
    clip: Option<(ContentItem, String)>,
    bone: Option<(ContentItem, String)>,
    mesh: Option<MeshSample>,
    mesh_fields: Vec<Vec<String>>,
    pose_targets: Vec<Value>,
    rest: Option<GlbNodeTransform>,
    fields: Vec<Vec<String>>,
    diagnostic: String,
}

pub fn install(app: &mut App, output: PathBuf, path: PathBuf) {
    app.insert_resource(Run {
        output,
        path,
        start: Instant::now(),
        step: Step::OpenScene,
        direct: false,
        joint: false,
        clicks: 0,
        pointer: None,
        entries: Vec::new(),
        clip: None,
        bone: None,
        mesh: None,
        mesh_fields: Vec::new(),
        pose_targets: Vec::new(),
        rest: None,
        fields: Vec::new(),
        diagnostic: String::new(),
    })
    .add_systems(Last, drive);
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        let result = if run.step == Step::FailureImage {
            if screenshot_result(world).is_none() && run.start.elapsed() < Duration::from_secs(10) { return; }
            Err(run.diagnostic.clone())
        } else if run.start.elapsed() > Duration::from_secs(120) {
            Err(format!("等待 {:?} 超时（独立标签 {}，骨骼 {}）：{}", run.step, run.direct, run.joint, run.diagnostic))
        } else { advance(world, &mut run) };
        let report = match result {
            Ok(false) => return,
            Ok(true) => json!({"passed":true, "rows":run.entries, "clip":run.clip.as_ref().map(|p| &p.1),
                "joint":run.bone.as_ref().map(|p| &p.1), "inspected_fields":run.fields,
                "mesh":run.mesh.as_ref().map(|m| &m.name), "mesh_inspected_fields":run.mesh_fields,
                "pose_targets":run.pose_targets, "physical_input":false}),
            Err(error) if run.step != Step::FailureImage => {
                // 保留出错时的实际窗口和选区，便于区分鼠标未命中、目录换代或属性未刷新。
                let selection = world.resource::<GlbTreeSelection>();
                run.diagnostic = format!("{error}；实际选区 {:?} {:?}，属性 {:?}", selection.path,
                    selection.item, selection.properties.as_ref().map(|p| &p.name));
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
                let sequence = session.successful_save_sequence;
                let at = scene_format_validation::action_button(world, crate::types::EditorAction::Save)
                    .and_then(|entity| world.get::<UiGlobalTransform>(entity))
                    .map(|transform| transform.translation.as_dvec2());
                if click(world, run, at) { run.step = Step::SaveMigration(sequence); }
            } else if validation_fixture::open_scene_tree(world)? {
                run.step = Step::ExpandReference;
            }
        }
        Step::SaveMigration(before) => {
            let session = world.resource::<crate::authoring::EditorAuthoringSession>();
            let editor = world.resource::<SceneEditorState>();
            if !session.saving && !editor.save_requested && !editor.dirty
                && session.successful_save_sequence == before.wrapping_add(1)
            {
                run.step = Step::OpenScene;
            } else {
                run.diagnostic = editor.status.clone();
            }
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
            // 蒙皮夹具走范围高亮。等到本帧只有选中实例的一份边框，再截取两个入口的实际结果。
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
                return Ok(false);
            }
            run.mesh_fields.push(fields);
            request_screenshot(world, run.output.join(if run.direct { "file-mesh.png" } else { "scene-mesh.png" }));
            run.step = Step::MeshPicture;
        }
        Step::MeshPicture => {
            if let Some(result) = screenshot_result(world) { result?; run.step = Step::ClickItem; }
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
                        run.step = Step::WaitForFile;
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
            let texts = asset_preview::validation_item_fields(world);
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
        Step::WaitForFile => {
            if !gltf_tree::validation_tree_settled(world, &run.path) { return Ok(false); }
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
                    return Err("双击场景树中的源 GLB 动画应先进入预览".into());
                }
                run.step = Step::EnterEdit;
            }
        }
        Step::EnterEdit => {
            use crate::ui::asset_preview::animation::workflow_validation as bridge;
            if run.pointer.is_none() && world.resource::<AnimationEditorState>().editing_animation() {
                run.direct = true;
                run.step = Step::ReadTree;
            } else {
                let point = bridge::original_button(world, bridge::AnimationCommand::ToggleEditing)
                    .and_then(|button| world.get::<UiGlobalTransform>(button)).map(|t| t.translation.as_dvec2());
                click(world, run, point);
            }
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
pub(in crate::standalone) fn caption_point(world: &World, row: Entity) -> Option<DVec2> {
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
