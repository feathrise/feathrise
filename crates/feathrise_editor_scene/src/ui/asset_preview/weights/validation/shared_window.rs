//! 共享网格实窗验收：经原入口编辑目标节点并独立回读同源旁例。

use super::{shared_fixture, tree, *};
use crate::ui::asset_preview::rigging_validation as input;
use bevy::tasks::IoTaskPool;
use std::{
    io::Write,
    sync::{Mutex, mpsc},
};

const MODEL: &str = "shared-skin-fixture.glb";
const EXERCISE: &str = "shared-skin-exercise.json";
const REOPEN: &str = "shared-skin-reopen.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Locate,
    Open,
    Enter,
    Ready,
    Surface,
    Tree,
    Joint,
    Selected,
    DisableSkeleton,
    DisableVisible,
    Edit,
    Point,
    Aim,
    Press,
    Release,
    Set,
    Fields,
    Before,
    Apply,
    Changed,
    Undo,
    Undone,
    Redo,
    Redone,
    After,
    Save,
    Saved,
    ReopenCapture,
    Finish,
}

type Pixels = Vec<Vec<[u8; 4]>>;
type Capture = Mutex<mpsc::Receiver<Result<Pixels, String>>>;

#[derive(Resource)]
struct SharedRun {
    root: PathBuf,
    assets: PathBuf,
    reopen: bool,
    step: Step,
    started: Instant,
    changed: Instant,
    click: Option<(Entity, bool)>,
    cursor: Vec2,
    original_hash: String,
    expected: Option<Value>,
    original_target: Option<Value>,
    peers: Option<Value>,
    capture: Option<Capture>,
    regions: Option<[URect; 3]>,
    before: Option<Pixels>,
    changed_pixels: Option<[usize; 3]>,
    saved_hash: Option<String>,
}

pub(super) fn install(app: &mut App, root: PathBuf, assets: PathBuf) -> Result<(), String> {
    let reopen = match std::env::var("FEATHRISE_RIG_VALIDATION_SHARED_MESH").as_deref() {
        Ok("exercise") => false,
        Ok("reopen") => true,
        _ => return Err("共享网格验收模式须为 exercise 或 reopen".into()),
    };
    let report = root.join(if reopen { REOPEN } else { EXERCISE });
    if report.exists() {
        return Err("共享网格报告已存在，请使用新的独占夹具".into());
    }
    let (original_hash, expected, peers) = if reopen {
        let previous: Value = serde_json::from_slice(
            &fs::read(root.join(EXERCISE)).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        let hash = previous["saved_sha256"]
            .as_str()
            .ok_or("缺少前次保存摘要")?;
        if previous["passed"] != true || hash_input(&assets, MODEL)? != hash {
            return Err("重开模型与已保存夹具不一致".into());
        }
        (
            hash.to_owned(),
            Some(previous["target"].clone()),
            Some(previous["peers"].clone()),
        )
    } else {
        let bytes = shared_fixture::fixture()?;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(assets.join(MODEL))
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(|error| error.to_string())?;
        (hash_input(&assets, MODEL)?, None, None)
    };
    app.insert_resource(SharedRun {
        root,
        assets,
        reopen,
        step: Step::Locate,
        started: Instant::now(),
        changed: Instant::now(),
        click: None,
        cursor: Vec2::ZERO,
        original_hash,
        expected,
        original_target: None,
        peers,
        capture: None,
        regions: None,
        before: None,
        changed_pixels: None,
        saved_hash: None,
    })
    .add_systems(Update, focus.before(crate::SceneEditorSystemSet::Input))
    .add_systems(Last, drive.after(bevy::gizmos::GizmoMeshSystems));
    Ok(())
}

/// 用真实关节节点而非可重排的局部槽位比较每个顶点的非零影响。
fn rows<'a>(nodes: &[usize], values: impl Iterator<Item = ([u16; 4], [f32; 4])> + 'a) -> Value {
    json!(
        values
            .map(|(joints, weights)| {
                let mut row: Vec<_> = joints
                    .into_iter()
                    .zip(weights)
                    .filter(|(_, weight)| *weight > 0.)
                    .map(|(joint, weight)| (nodes[usize::from(joint)], weight))
                    .collect();
                row.sort_by_key(|(node, _)| *node);
                row
            })
            .collect::<Vec<_>>()
    )
}

fn session_rows(session: &super::super::resources::Session, node: usize) -> Result<Value, String> {
    let index = session
        .doc
        .surfaces()
        .position(|surface| surface.node == node)
        .ok_or("权重会话缺少来源节点")?;
    let skin = &session.doc.surface(index).skin;
    let nodes: Vec<_> = skin.joints.iter().map(|joint| joint.node).collect();
    let values = session.drafts[index].weights.iter().map(|row| {
        (
            row.joints
                .map(|joint| u16::try_from(joint).expect("验收夹具槽位为 u16")),
            row.weights,
        )
    });
    Ok(rows(&nodes, values))
}

fn file_rows(document: &gltf::Gltf, node: usize) -> Result<Value, String> {
    let node = document.nodes().nth(node).ok_or("保存文件缺少来源节点")?;
    let nodes: Vec<_> = node
        .skin()
        .ok_or("保存节点缺少 skin")?
        .joints()
        .map(|joint| joint.index())
        .collect();
    let primitive = node
        .mesh()
        .and_then(|mesh| mesh.primitives().next())
        .ok_or("保存节点缺少图元")?;
    let reader = primitive.reader(|_| document.blob.as_deref());
    let joints = reader.read_joints(0).ok_or("保存文件缺少关节")?.into_u16();
    let weights = reader.read_weights(0).ok_or("保存文件缺少权重")?.into_f32();
    if joints.len() != weights.len() {
        return Err("保存关节和权重数量不同".into());
    }
    Ok(rows(&nodes, joints.zip(weights)))
}

/// 逐通道回读关键帧数据，避免只凭动画数量声称原动作及附件形态保留。
fn animations(document: &gltf::Gltf) -> Result<Value, String> {
    use gltf::animation::util::ReadOutputs;
    let mut channels = Vec::new();
    for clip in document.animations() {
        for channel in clip.channels() {
            let reader = channel.reader(|_| document.blob.as_deref());
            let times: Vec<_> = reader.read_inputs().ok_or("动作缺少时间数据")?.collect();
            let values = match reader.read_outputs().ok_or("动作缺少输出数据")? {
                ReadOutputs::Rotations(values) => json!(values.into_f32().collect::<Vec<_>>()),
                ReadOutputs::MorphTargetWeights(values) => {
                    json!(values.into_f32().collect::<Vec<_>>())
                }
                _ => return Err("夹具包含预期外的动作通道".into()),
            };
            channels.push(json!({"node":channel.target().node().index(),
                "property":format!("{:?}",channel.target().property()),"times":times,"values":values}));
        }
    }
    Ok(json!(channels))
}

fn rigid_morph(document: &gltf::Gltf) -> Result<Value, String> {
    let node = document
        .nodes()
        .nth(shared_fixture::RIGID)
        .ok_or("缺少刚性附件")?;
    let mesh = node.mesh().ok_or("刚性附件缺少网格")?;
    let primitive = mesh.primitives().next().ok_or("刚性附件缺少图元")?;
    let reader = primitive.reader(|_| document.blob.as_deref());
    let positions: Vec<_> = reader.read_positions().ok_or("刚性附件缺少位置")?.collect();
    let (delta, _, _) = reader
        .read_morph_targets()
        .next()
        .ok_or("刚性附件缺少形态目标")?;
    let delta: Vec<_> = delta.ok_or("刚性附件缺少形态位置")?.collect();
    Ok(
        json!({"transform":node.transform().matrix(),"node_weights":node.weights(),
        "mesh_weights":mesh.weights(),"positions":positions,"delta":delta}),
    )
}

fn click<T: Component>(
    world: &mut World,
    run: &mut SharedRun,
    window: Entity,
    matches: impl Fn(&T) -> bool,
) -> bool {
    let entity = run
        .click
        .map(|(entity, _)| entity)
        .or_else(|| tree::visible(world, matches));
    input::click_window_entity(world, &mut run.click, window, entity)
}

fn button(world: &mut World, run: &mut SharedRun, window: Entity, action: Action) -> bool {
    click(world, run, window, |value: &Action| *value == action)
}

fn settled(world: &World) -> bool {
    use crate::ui::asset_preview::animation::{AnimationPreviewRuntime, WeightBinding};
    let Some(session) = world.resource::<WeightEditor>().session.as_ref() else { return false };
    let Some((_, owner)) = session.asset_source() else { return false };
    // 动作开启时原模型根被隐藏，只能核对当前已发布的动作容器。
    let root = world.get_resource::<AnimationPreviewRuntime>().zip(world.get_resource::<WeightBinding>())
        .and_then(|(runtime, binding)| runtime.weight_frame_root(binding, &session.key.path))
        .unwrap_or(owner.root);
    super::super::preview::settled(world, root)
}

/// 画面比较只检查模型：骨架叠加通过原按钮关闭，并等待旧线条实际撤离。
fn comparable(world: &mut World) -> bool {
    settled(world)
        && world.resource::<WeightEditor>().session.as_ref().is_some_and(|session| !session.show_skeleton)
        && super::super::skeleton::joint_markers(world) == 0
        && shown_fields(world, &[Field::Amount]).is_some()
}

/// 三个区域分别覆盖目标、同 skin 的旁例和带形态的刚性附件；投影交叠时拒绝充当证据。
fn regions(world: &mut World) -> Result<[URect; 3], String> {
    let view = view(world).ok_or("缺少画布相机")?;
    let (size, center) = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .iter(world)
        .find(|(node, _)| node.size().min_element() > 16.)
        .map(|(node, transform)| (node.size(), transform.affine().translation))
        .ok_or("缺少模型画布")?;
    let session = world
        .resource::<WeightEditor>()
        .session
        .as_ref()
        .ok_or("缺少权重会话")?;
    let points = |node| -> Result<Vec<Vec3>, String> {
        let index = session
            .doc
            .surfaces()
            .position(|surface| surface.node == node)
            .ok_or("缺少截图节点")?;
        Ok(session.doc.rest_positions(index).to_vec())
    };
    let groups = [
        points(shared_fixture::TARGET)?,
        points(shared_fixture::PEER)?,
        vec![
            Vec3::new(-3., 0., 0.),
            Vec3::new(-2., 0., 0.),
            Vec3::new(-2.5, 1., 0.),
        ],
    ];
    let mut output = Vec::with_capacity(3);
    for group in groups {
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        for point in group {
            let projected = view.project(point).ok_or("见证顶点未进入画布")?;
            if projected.abs().max_element() >= 0.48 {
                return Err("见证顶点位于画布外侧".into());
            }
            let pixel = center + projected * size;
            min = min.min(pixel);
            max = max.max(pixel);
        }
        if (max - min).min_element() < 8. {
            return Err("见证图元过小，无法核对像素".into());
        }
        output.push(URect::from_corners(
            min.max(Vec2::ZERO).as_uvec2(),
            max.max(Vec2::ZERO).as_uvec2(),
        ));
    }
    let overlap = |a: URect, b: URect| {
        a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y
    };
    if overlap(output[0], output[1])
        || overlap(output[0], output[2])
        || overlap(output[1], output[2])
    {
        return Err("目标与旁例的截图区域重叠".into());
    }
    output.try_into().map_err(|_| "截图区域数量错误".into())
}

fn capture(
    world: &mut World,
    run: &mut SharedRun,
    name: &'static str,
) -> Result<Option<Pixels>, String> {
    if let Some(receiver) = &mut run.capture {
        return match receiver
            .get_mut()
            .map_err(|error| error.to_string())?
            .try_recv()
        {
            Ok(result) => {
                run.capture = None;
                result.map(Some)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err("共享网格截图没有回执".into()),
        };
    }
    let regions = run.regions.ok_or("截图前缺少见证区域")?;
    let (sender, receiver) = mpsc::sync_channel(1);
    run.capture = Some(Mutex::new(receiver));
    let path = run.root.join(name);
    world
        .spawn(Screenshot::primary_window())
        .observe(move |event: On<ScreenshotCaptured>| {
            let (image, path, sender) = (event.image.clone(), path.clone(), sender.clone());
            IoTaskPool::get()
                .spawn(async move {
                    let result = image
                        .try_into_dynamic()
                        .map_err(|error| error.to_string())
                        .and_then(|image| {
                            let image = image.into_rgba8();
                            if regions.iter().any(|region| {
                                region.max.x > image.width() || region.max.y > image.height()
                            }) {
                                return Err("见证区域超出截图".into());
                            }
                            let pixels = regions
                                .iter()
                                .map(|region| {
                                    (region.min.y..region.max.y)
                                        .step_by(2)
                                        .flat_map(|y| {
                                            (region.min.x..region.max.x)
                                                .step_by(2)
                                                .map(move |x| (x, y))
                                        })
                                        .map(|(x, y)| image.get_pixel(x, y).0)
                                        .collect::<Vec<_>>()
                                })
                                .collect();
                            image.save(path).map_err(|error| error.to_string())?;
                            Ok(pixels)
                        });
                    let _ = sender.send(result);
                })
                .detach();
        });
    Ok(None)
}

/// 失败时记录真实活动图元和按钮布局，区分未进入编辑、不可见和动作未消费。
fn diagnostic(world: &mut World) -> Value {
    let state = world.resource::<WeightEditor>();
    let owner = state.session.as_ref().and_then(|session| session.asset_source())
        .map(|(_, owner)| owner.root);
    let session = state.session.as_ref().map(|session| {
        let surface = session.doc.surface(session.surface);
        json!({"surface":session.surface,"node":surface.node,"mesh":surface.mesh,
            "skin":surface.skin.index,"joint":session.joint,"tool":format!("{:?}",session.tool),
            "show_skeleton":session.show_skeleton,
            "surfaces":session.doc.surfaces().take(8).map(|value|
                json!([value.node,value.mesh,value.primitive,value.skin.index])).collect::<Vec<_>>(),
            "selection":session.drafts[session.surface].selection.as_ref(),"stale":session.stale})
    });
    let status = json!({"session":session,"busy":state.busy(),"refresh":state.refresh,"notice":state.notice.as_str()});
    // 同时记录动作根与实际网格句柄，避免把静置网格和权重热图混作同一画面。
    let time = world.resource::<AnimationEditorState>().position();
    let pose = state.pose_repair_diagnostic(world, time);
    let preview = super::super::preview::draw_diagnostic(world);
    let markers = super::super::skeleton::joint_markers(world);
    let owner = owner.map(|root| json!({"root":format!("{root:?}"),
        "visible":world.get::<InheritedVisibility>(root).map(|visible| visible.get())}));
    let buttons = world.query::<(&Action, &Node, &ComputedNode, &InheritedVisibility,
        Option<&InteractionDisabled>, Option<&feathrise_editor_ui::UiInteraction>)>()
        .iter(world).filter(|(action, ..)| matches!(action, Action::Edit | Action::Mesh(_)))
        .map(|(action, node, computed, visible, disabled, interaction)| json!({
            "action":format!("{action:?}"),"display":format!("{:?}",node.display),
            "size":computed.size().to_array(),"visible":visible.get(),"disabled":disabled.is_some(),
            "interaction":format!("{interaction:?}")
        })).collect::<Vec<_>>();
    json!({"weights":status,"owner":owner,"pose":pose,"preview":preview,"joint_markers":markers,"buttons":buttons})
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<SharedRun>| {
        let result = if run.started.elapsed() > Duration::from_secs(240)
            || run.changed.elapsed() > Duration::from_secs(45)
        {
            let state = world.resource::<WeightEditor>();
            Err(format!(
                "共享网格验收等待 {:?} 超时：{}",
                run.step, state.notice
            ))
        } else {
            advance(world, &mut run)
        };
        match result {
            Ok(Some(report)) => {
                let path = run.root.join(if run.reopen { REOPEN } else { EXERCISE });
                let written = serde_json::to_vec_pretty(&report)
                    .ok()
                    .and_then(|bytes| {
                        fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(path)
                            .ok()
                            .and_then(|mut file| file.write_all(&bytes).ok())
                    })
                    .is_some();
                world.write_message(if written {
                    AppExit::Success
                } else {
                    AppExit::error()
                });
            }
            Err(error) => {
                eprintln!("{error}");
                let state = diagnostic(world);
                let path = run.root.join(if run.reopen {
                    "shared-skin-reopen-failure.json"
                } else {
                    "shared-skin-failure.json"
                });
                let _ = fs::write(
                    path,
                    serde_json::to_vec_pretty(
                        &json!({"step":format!("{:?}",run.step),"error":error,"state":state}),
                    )
                    .unwrap(),
                );
                world.write_message(AppExit::error());
            }
            Ok(None) => {}
        }
    });
}

fn advance(world: &mut World, run: &mut SharedRun) -> Result<Option<Value>, String> {
    let Some(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .iter(world)
        .next()
    else {
        return Ok(None);
    };
    let step = run.step;
    let next = match step {
        Step::Locate if world.resource::<SceneEditorState>().open => {
            world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                    request_asset_reveal(
                        &mut catalog,
                        &mut editor,
                        &mut world.resource_mut::<SceneEditorSidebarState>(),
                        MODEL,
                    )
                })
            })?;
            Step::Open
        }
        Step::Open
            if world
                .resource::<SceneEditorState>()
                .selected_asset
                .as_deref()
                == Some(MODEL) =>
        {
            world.write_message(OpenAssetPreview { path: MODEL.into() });
            Step::Enter
        }
        Step::Enter if button(world, run, window, Action::Open) => Step::Ready,
        Step::Ready => {
            let Some(session) = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .filter(|session| session.key.path == MODEL)
            else {
                return Ok(None);
            };
            if session.doc.surface_count() != 3 {
                return Err("共享网格未加载三个蒙皮节点".into());
            }
            let peers = json!([
                session_rows(session, shared_fixture::FIRST)?,
                session_rows(session, shared_fixture::PEER)?
            ]);
            if run.reopen && run.peers.as_ref() != Some(&peers) {
                return Err("重开后同源旁例发生变化".into());
            }
            run.peers = Some(peers);
            Step::Edit
        }
        Step::Surface => {
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else {
                return Ok(None);
            };
            if session.doc.surface(session.surface).node == shared_fixture::TARGET {
                if session
                    .doc
                    .surface(session.surface)
                    .skin
                    .joints
                    .first()
                    .map(|joint| joint.node)
                    != Some(64)
                {
                    return Err("目标节点未使用反序 skin".into());
                }
                if run.reopen {
                    if run.expected.as_ref()
                        != Some(&session_rows(session, shared_fixture::TARGET)?)
                    {
                        return Err("重开后的目标权重与保存回执不同".into());
                    }
                    Step::ReopenCapture
                } else {
                    run.original_target = Some(session_rows(session, shared_fixture::TARGET)?);
                    Step::Tree
                }
            } else {
                button(world, run, window, Action::Mesh(1));
                step
            }
        }
        Step::Tree => {
            if world
                .resource::<SceneEditorSidebarState>()
                .scene_tree_visible()
            {
                Step::Joint
            } else if click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0
                    == EditorSidebarTab::Navigator(
                        crate::ui::sidebars::EditorNavigatorTab::SceneTree,
                    )
            }) {
                Step::Joint
            } else {
                step
            }
        }
        Step::Joint => {
            let Some(row) = tree::row(world, "TreeRoot") else {
                return Ok(None);
            };
            if tree::click_row(world, &mut run.click, window, row) {
                Step::Selected
            } else {
                step
            }
        }
        Step::Selected
            if world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .is_some_and(|session| {
                    session.doc.surface(session.surface).skin.joints[session.joint].node == 0
                }) =>
        {
            Step::DisableSkeleton
        }
        Step::Edit if button(world, run, window, Action::Edit) => Step::Surface,
        Step::DisableSkeleton => {
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else {
                return Ok(None);
            };
            if !session.show_skeleton {
                Step::DisableVisible
            } else {
                button(world, run, window, Action::Skeleton);
                step
            }
        }
        Step::DisableVisible => {
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else {
                return Ok(None);
            };
            if !session.visible_only {
                Step::Point
            } else {
                button(world, run, window, Action::Visible);
                step
            }
        }
        Step::Point if button(world, run, window, Action::Mode(Tool::Point)) => Step::Aim,
        Step::Aim => {
            let Some(view) = view(world) else {
                return Ok(None);
            };
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else {
                return Ok(None);
            };
            let cursor = session
                .doc
                .rest_positions(session.surface)
                .iter()
                .filter_map(|&point| {
                    let projected = view.project(point)?;
                    let ray = view.ray(projected)?;
                    (projected.abs().max_element() < 0.45
                        && session.doc.rest_visible(ray, point, 0.001))
                    .then_some(projected)
                })
                .min_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
            let Some(cursor) = cursor else {
                return Ok(None);
            };
            run.cursor = cursor;
            move_cursor(world, window, cursor);
            Step::Press
        }
        Step::Press => {
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Pressed);
            Step::Release
        }
        Step::Release => {
            if world.resource::<WeightEditor>().stroke.is_none() {
                return Err("点选未捕获真实手势".into());
            }
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Released);
            Step::Set
        }
        Step::Set => {
            let selected = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .is_some_and(|session| !session.drafts[session.surface].selection.is_empty());
            if selected && button(world, run, window, Action::Apply) {
                Step::Fields
            } else {
                step
            }
        }
        Step::Fields => {
            if shown_fields(world, &[Field::Amount]).is_some() {
                Step::Before
            } else {
                if let Some(row) = toolbar(world) {
                    scroll_toolbar(world, window, row, -10_000.);
                }
                step
            }
        }
        Step::Before => {
            if !comparable(world) {
                return Ok(None);
            }
            if run.regions.is_none() {
                run.regions = Some(regions(world)?);
            }
            if let Some(pixels) = capture(world, run, "shared-skin-before.png")? {
                run.before = Some(pixels);
                Step::Apply
            } else {
                step
            }
        }
        Step::Apply if button(world, run, window, Action::Apply) => Step::Changed,
        Step::Changed => {
            let Some(values) = current_weights(world) else {
                return Ok(None);
            };
            let session = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .ok_or("目标会话已关闭")?;
            if !values.iter().any(|value| value.weight(session.joint) > 0.) {
                return Ok(None);
            }
            if hash_input(&run.assets, MODEL)? != run.original_hash {
                return Err("保存前源文件发生变化".into());
            }
            let peers = json!([
                session_rows(session, shared_fixture::FIRST)?,
                session_rows(session, shared_fixture::PEER)?
            ]);
            if run.peers.as_ref() != Some(&peers) {
                return Err("目标编辑影响同源旁例草稿".into());
            }
            run.expected = Some(session_rows(session, shared_fixture::TARGET)?);
            Step::Undo
        }
        Step::Undo
            if click(world, run, window, |button: &SceneEditorActionButton| {
                button.0 == EditorAction::Undo
            }) =>
        {
            Step::Undone
        }
        Step::Undone => {
            if current_weights(world).is_none() {
                return Ok(None);
            }
            let session = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .ok_or("撤销后缺少权重会话")?;
            if session.doc.surface(session.surface).node != shared_fixture::TARGET
                || run.original_target.as_ref()
                    != Some(&session_rows(session, shared_fixture::TARGET)?)
            {
                return Ok(None);
            }
            let peers = json!([
                session_rows(session, shared_fixture::FIRST)?,
                session_rows(session, shared_fixture::PEER)?
            ]);
            if run.peers.as_ref() != Some(&peers) {
                return Err("撤销改变了同源旁例".into());
            }
            Step::Redo
        }
        Step::Redo
            if click(world, run, window, |button: &SceneEditorActionButton| {
                button.0 == EditorAction::Redo
            }) =>
        {
            Step::Redone
        }
        Step::Redone => {
            if current_weights(world).is_none() {
                return Ok(None);
            }
            let session = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .ok_or("重做后缺少权重会话")?;
            if session.doc.surface(session.surface).node != shared_fixture::TARGET
                || run.expected.as_ref() != Some(&session_rows(session, shared_fixture::TARGET)?)
            {
                return Ok(None);
            }
            let peers = json!([
                session_rows(session, shared_fixture::FIRST)?,
                session_rows(session, shared_fixture::PEER)?
            ]);
            if run.peers.as_ref() != Some(&peers)
                || hash_input(&run.assets, MODEL)? != run.original_hash
            {
                return Err("重做改变了旁例或保存前源文件".into());
            }
            Step::After
        }
        Step::After => {
            if !comparable(world) {
                return Ok(None);
            }
            if run.regions != Some(regions(world)?) {
                return Err("编辑前后相机或见证区域发生变化".into());
            }
            if let Some(after) = capture(world, run, "shared-skin-after.png")? {
                let before = run.before.as_ref().ok_or("缺少编辑前的 GPU 画面")?;
                let changed: Vec<_> = before
                    .iter()
                    .zip(&after)
                    .map(|(before, after)| {
                        before
                            .iter()
                            .zip(after)
                            .filter(|(a, b)| {
                                a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 8)
                            })
                            .count()
                    })
                    .collect();
                if changed[0] < 6
                    || changed[1] > (before[1].len() / 200).max(4)
                    || changed[2] > (before[2].len() / 200).max(4)
                {
                    return Err(format!("目标与旁例的 GPU 像素变化不符合预期：{changed:?}"));
                }
                run.changed_pixels = Some(changed.try_into().map_err(|_| "截图区域数量错误")?);
                Step::Save
            } else {
                step
            }
        }
        Step::Save
            if click(world, run, window, |button: &SceneEditorActionButton| {
                button.0 == EditorAction::Save
            }) =>
        {
            Step::Saved
        }
        Step::Saved => {
            let path = run.assets.join(MODEL);
            let animation = world.resource::<AnimationEditorState>();
            if !animation
                .project_save_receipt
                .as_ref()
                .is_some_and(|(source, result)| source == &path && result.is_ok())
                || animation
                    .sessions
                    .get(&path)
                    .is_none_or(|model| model.dirty())
            {
                return Ok(None);
            }
            let hash = hash_input(&run.assets, MODEL)?;
            if hash == run.original_hash {
                return Err("保存回执未写出修改".into());
            }
            let document = gltf::Gltf::open(&path).map_err(|error| error.to_string())?;
            let peers = json!([
                file_rows(&document, shared_fixture::FIRST)?,
                file_rows(&document, shared_fixture::PEER)?
            ]);
            if run.expected.as_ref() != Some(&file_rows(&document, shared_fixture::TARGET)?)
                || run.peers.as_ref() != Some(&peers)
            {
                return Err("独立回读的目标或旁例权重不一致".into());
            }
            let target = document
                .nodes()
                .nth(shared_fixture::TARGET)
                .and_then(|node| node.mesh())
                .ok_or("目标缺少网格")?
                .index();
            let peer = document
                .nodes()
                .nth(shared_fixture::PEER)
                .and_then(|node| node.mesh())
                .ok_or("旁例缺少网格")?
                .index();
            let first = document
                .nodes()
                .nth(shared_fixture::FIRST)
                .and_then(|node| node.mesh())
                .ok_or("原节点缺少网格")?
                .index();
            let original_bytes = shared_fixture::fixture()?;
            let original =
                gltf::Gltf::from_slice(&original_bytes).map_err(|error| error.to_string())?;
            if target == peer
                || first != peer
                || animations(&document)? != animations(&original)?
                || rigid_morph(&document)? != rigid_morph(&original)?
                || document
                    .nodes()
                    .nth(shared_fixture::RIGID)
                    .and_then(|node| node.mesh())
                    .is_none()
            {
                return Err("保存未隔离共享网格或丢失附件、动作".into());
            }
            run.saved_hash = Some(hash);
            Step::Finish
        }
        Step::ReopenCapture => {
            if !settled(world) {
                return Ok(None);
            }
            if run.regions.is_none() {
                run.regions = Some(regions(world)?);
            }
            if capture(world, run, "shared-skin-reopen.png")?.is_some() {
                Step::Finish
            } else {
                step
            }
        }
        Step::Finish => {
            let state = world.resource::<WeightEditor>();
            let Some(session) = state.session.as_ref() else {
                return Ok(None);
            };
            if session.asset_source().is_none() {
                return Ok(None);
            }
            if !settled(world) {
                return Ok(None);
            }
            return Ok(Some(
                json!({"passed":true,"reopened":run.reopen,"os_input_verified":false,
            "saved_sha256":run.saved_hash.as_ref().unwrap_or(&run.original_hash),"target":run.expected,"peers":run.peers,
                "changed_pixels":run.changed_pixels,"undo_redo_verified":!run.reopen,
                "visible_only":false,"dynamic_morph_verified":false,
            "screenshots":if run.reopen { vec!["shared-skin-reopen.png"] } else { vec!["shared-skin-before.png","shared-skin-after.png"] }}),
            ));
        }
        _ => step,
    };
    if next != step {
        run.step = next;
        run.changed = Instant::now();
    }
    Ok(None)
}
