//! 大骨架实窗验收：高编号关节驱动真实网格，并核对调权保存和新进程重开。

use super::{tree, *};
use crate::ui::asset_preview::{animation::workflow_validation::{self, AnimationCommand}, rigging_validation as input};
use bevy::{render::renderer::{RenderAdapterInfo, RenderDevice}, tasks::IoTaskPool};
use std::{io::Write, sync::{Mutex, mpsc}};

mod morph_transfer;

const MODEL: &str = "large-skeleton-fixture.glb";
const MOTION: &str = "large-skeleton-motion.glb";
const JOINTS: usize = 300;
const FAR: usize = JOINTS - 1;
const DENSE_WITNESS: usize = JOINTS - 2;
const MOTION_NODE_SHIFT: usize = 37;
const EXERCISE: &str = "large-skeleton-exercise.json";
const REOPEN: &str = "large-skeleton-reopen.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Morph(morph_transfer::Phase),
    Locate, Open, Enter, Ready, Tree, Scroll, Pick, Picked, Edit, PointTool,
    Aim, Press, Release, Set, RestReady, Apply, Changed, Save, Saved,
    Sidebar, Motion, File, Clip, Confirm, First, Low, HighSeek, High, Finish,
    PosedTools, PosedClear, PosedPrepare, PosedPointTool, PosedAim, PosedPress,
    PosedRelease, PosedRest, PosedReturn, PosedBrushTool, PosedBrushAim,
    PosedBrushPress, PosedBrushMove, PosedBrushRelease, PosedBrushSidebar,
    PosedBrushSidebarWait, PosedBrushVerify, PosedBrushBack,
    PosedSave, PosedSaved,
}

type PixelCentroid = (usize, [f32; 2]);
type Capture = Mutex<mpsc::Receiver<Result<(PixelCentroid, PixelCentroid), String>>>;

#[derive(Resource)]
struct LargeRun {
    morph: Option<morph_transfer::Evidence>,
    root: PathBuf,
    assets: PathBuf,
    reopen: bool,
    dense: bool,
    step: Step,
    started: Instant,
    changed: Instant,
    wheel: Instant,
    click: Option<(Entity, bool)>,
    cursor: Vec2,
    before: Option<Arc<[VertexWeights]>>,
    saved: Option<Arc<[VertexWeights]>>,
    initial_hash: String,
    motion_hash: String,
    saved_hash: Option<String>,
    capture: Option<Capture>,
    low: Option<PixelCentroid>,
    high: Option<PixelCentroid>,
    green_low: Option<PixelCentroid>,
    green_high: Option<PixelCentroid>,
    low_rotation: Option<f32>,
    high_rotation: Option<f32>,
    low_time: Option<f32>,
    high_time: Option<f32>,
    seek_time: Option<f32>,
    held_pose: Option<(Entity, f32, f32)>,
    held_frames: u32,
    camera_points: Option<[Vec2; 3]>,
    model_node: usize,
    motion_node: usize,
    pose_vertex: Option<usize>,
    pose_target: Option<PoseTarget>,
    pose_rest: Option<Vec2>,
    pose_root: Option<Entity>,
    pose_before: Option<Arc<[VertexWeights]>>,
    pose_history: Option<usize>,
    pose_held: u32,
    pose_edited: bool,
    pose_evidence: Option<Value>,
}

pub(super) fn install(app: &mut App, root: PathBuf, assets: PathBuf) -> Result<(), String> {
    let mode = std::env::var("FEATHRISE_RIG_VALIDATION_LARGE_SKELETON")
        .map_err(|_| "大骨架验收模式须为 exercise 或 reopen")?;
    let reopen = match mode.as_str() {
        "exercise" => false,
        "reopen" => true,
        _ => return Err("大骨架验收模式须为 exercise 或 reopen".into()),
    };
    let dense = std::env::var("FEATHRISE_RIG_VALIDATION_DENSE_JOINTS").as_deref() == Ok("1");
    let morph = match std::env::var("FEATHRISE_RIG_VALIDATION_MORPH_TRANSFER").as_deref() {
        Ok("1") => Some(false),
        Ok("motion") => Some(true),
        _ => None,
    };
    let report = root.join(if reopen { REOPEN } else { EXERCISE });
    if report.exists() {
        return Err("大骨架验收报告已存在，请使用新的独占夹具".into());
    }
    let (initial_hash, motion_hash) = if reopen {
        let bytes = fs::read(root.join(EXERCISE)).map_err(|error| error.to_string())?;
        let previous: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let saved = previous["saved_sha256"].as_str().ok_or("缺少上次保存摘要")?;
        let motion_hash = previous["motion_sha256"].as_str().ok_or("缺少动作文件摘要")?;
        if previous["passed"] != true || previous["dense_joint_influences"].as_bool().unwrap_or(false) != dense
            || previous["morph_transfer"]["motion"].as_bool() != morph
            || hash_input(&assets, MODEL)? != saved
            || hash_input(&assets, MOTION)? != motion_hash {
            return Err("重开文件与上次成功保存的文件不一致".into());
        }
        (saved.to_owned(), motion_hash.to_owned())
    } else {
        // 模型和动作都独占创建，避免验收覆盖工程中任何已有资产。
        for (name, reordered) in [(MODEL, false), (MOTION, true)] {
            let bytes = fixture(reordered, dense, morph.filter(|_| !reordered))?;
            fs::OpenOptions::new().write(true).create_new(true).open(assets.join(name))
                .and_then(|mut file| file.write_all(&bytes)).map_err(|error| error.to_string())?;
        }
        (hash_input(&assets, MODEL)?, hash_input(&assets, MOTION)?)
    };
    let model_node = fixture_joint(&assets.join(MODEL), morph.unwrap_or(true))?;
    let motion_node = fixture_joint(&assets.join(MOTION), true)?;
    if model_node != FAR || motion_node != (FAR + MOTION_NODE_SHIFT) % JOINTS
        || model_node == motion_node || initial_hash == motion_hash
    {
        return Err("模型和动作没有使用不同节点编号的同名高编号关节".into());
    }
    if dense {
        dense_plan(&gltf::Gltf::open(assets.join(MODEL)).map_err(|error| error.to_string())?)?;
        let motion = gltf::Gltf::open(assets.join(MOTION)).map_err(|error| error.to_string())?;
        let expected = (DENSE_WITNESS + MOTION_NODE_SHIFT) % JOINTS;
        if !motion.animations().flat_map(|clip| clip.channels()).any(|channel| channel.target().node().index() == expected) {
            return Err("异序动作缺少第二个可见见证骨骼".into());
        }
    }
    app.insert_resource(LargeRun {
        morph: morph.map(morph_transfer::Evidence::new),
        root, assets, reopen, dense, step: Step::Locate, started: Instant::now(), changed: Instant::now(),
        wheel: Instant::now(), click: None, cursor: Vec2::ZERO, before: None, saved: None,
        initial_hash, motion_hash, saved_hash: None, capture: None, low: None, high: None, green_low: None, green_high: None,
        low_rotation: None, high_rotation: None, low_time: None, high_time: None,
        seek_time: None, held_pose: None, held_frames: 0, camera_points: None,
        model_node, motion_node, pose_vertex: None, pose_target: None, pose_rest: None,
        pose_root: None, pose_before: None, pose_history: None, pose_held: 0, pose_edited: false, pose_evidence: None,
    })
    .add_systems(Update, focus.before(crate::SceneEditorSystemSet::Input))
    .add_systems(Last, drive.after(bevy::gizmos::GizmoMeshSystems));
    Ok(())
}

/// 独立读取文件证明动作通道和第 300 个 skin 槽都指向对应文件中的同名节点。
fn fixture_joint(path: &Path, animated: bool) -> Result<usize, String> {
    let document = gltf::Gltf::open(path).map_err(|error| error.to_string())?;
    let node = document.nodes().find(|node| node.name() == Some("mixamorig:TreeFarJoint"))
        .ok_or("夹具缺少高编号骨骼节点")?.index();
    if document.skins().next().and_then(|skin| skin.joints().nth(FAR)).map(|joint| joint.index()) != Some(node)
        || animated != document.animations().flat_map(|clip| clip.channels()).any(|channel| channel.target().node().index() == node)
    { return Err("夹具的高编号关节、蒙皮和动作通道不一致".into()); }
    Ok(node)
}

/// 分组计划只证明夹具要求两个不同绘制组，不代替生产代理的实际发布和 GPU 画面。
fn dense_plan(document: &gltf::Gltf) -> Result<Value, String> {
    use bevy::mesh::Indices;
    use feathrise_editor_glb_model::joint_palette::{partition, PrimitiveInput, Topology};
    use std::sync::atomic::AtomicBool;
    let primitive = document.meshes().next().and_then(|mesh| mesh.primitives().next()).ok_or("稠密夹具缺少图元")?;
    let reader = primitive.reader(|_| document.blob.as_deref());
    let positions: Vec<[f32; 3]> = reader.read_positions().ok_or("稠密夹具缺少顶点位置")?.collect();
    let joints: Vec<[u16; 4]> = reader.read_joints(0).ok_or("稠密夹具缺少关节")?.into_u16().collect();
    let weights: Vec<[f32; 4]> = reader.read_weights(0).ok_or("稠密夹具缺少权重")?.into_f32().collect();
    let indices: Vec<u32> = reader.read_indices().ok_or("稠密夹具缺少三角索引")?.into_u32().collect();
    if positions.len() != joints.len() || joints.len() != weights.len() || indices.len() % 3 != 0 {
        return Err("稠密夹具的顶点或三角形数量不一致".into());
    }
    let mut minimum_twice_area = f32::INFINITY;
    for face in indices.chunks_exact(3) {
        let (Some(&a), Some(&b), Some(&c)) = (positions.get(face[0] as usize),
            positions.get(face[1] as usize), positions.get(face[2] as usize)) else {
            return Err("稠密夹具三角形引用了不存在的顶点".into());
        };
        let area = (Vec3::from(b) - Vec3::from(a)).cross(Vec3::from(c) - Vec3::from(a)).length();
        if !area.is_finite() || area <= 0. { return Err("稠密夹具包含退化三角形".into()); }
        minimum_twice_area = minimum_twice_area.min(area);
    }
    let mut used = [false; JOINTS];
    for &index in &indices {
        let vertex = index as usize;
        let (Some(joints), Some(weights)) = (joints.get(vertex), weights.get(vertex)) else {
            return Err("稠密夹具索引超出顶点".into());
        };
        for (&joint, &weight) in joints.iter().zip(weights) {
            if weight > 0. {
                let Some(used) = used.get_mut(joint as usize) else { return Err("稠密夹具引用不存在的关节".into()); };
                *used = true;
            }
        }
    }
    if used.iter().any(|used| !used) { return Err("稠密夹具没有让 300 根关节产生非零影响".into()); }
    let face_count = indices.len() / 3;
    let indices = Indices::U32(indices);
    let input = PrimitiveInput { source: 0, topology: Topology::Triangles, vertex_count: joints.len(),
        indices: Some(&indices), restart: None, slots_per_vertex: 4 };
    let projection = partition(&[input], JOINTS, bevy::pbr::MAX_JOINTS, &AtomicBool::new(false),
        |_, vertex, slot| Some((usize::from(joints[vertex][slot]), weights[vertex][slot])))?;
    let far = projection.draws.iter().position(|draw| draw.joints.contains(&FAR)).ok_or("稠密夹具缺少红色绘制组")?;
    let witness = projection.draws.iter().position(|draw| draw.joints.contains(&DENSE_WITNESS)).ok_or("稠密夹具缺少绿色绘制组")?;
    if far == witness || projection.draws.len() < 2 { return Err("两种见证颜色没有落入不同绘制组".into()); }
    Ok(json!({"used_joints":JOINTS,"nondegenerate_faces":face_count,"minimum_twice_area":minimum_twice_area,
        "draw_count":projection.draws.len(),"red_planned_group":far,
        "green_planned_group":witness,"actual_groups_verified":false}))
}

/// 其中蓝色三角形归根骨骼，红色三角形的全部顶点归第 300 根骨骼。
/// 单独动作让该骨骼旋转，避免仅统计骨骼数量却未覆盖高编号 GPU 索引。
fn fixture(reordered: bool, dense: bool, morph_motion: Option<bool>) -> Result<Vec<u8>, String> {
    fn add(bin: &mut Vec<u8>, views: &mut Vec<Value>, data: &[u8]) {
        while bin.len() % 4 != 0 { bin.push(0); }
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":data.len()}));
        bin.extend_from_slice(data);
    }
    fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
        values.into_iter().flat_map(f32::to_le_bytes).collect()
    }
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut positions = vec![
        -1.2, -0.5, 0., -0.2, -0.5, 0., -0.7, 0.5, 0.,
         0.2, -0.5, 0.,  1.2, -0.5, 0.,  0.7, 0.5, 0.,
    ];
    let mut skin_slots = vec![0_u16, 0, 0, FAR as u16, FAR as u16, FAR as u16];
    let mut colors = vec![
        0., 0., 1., 1., 0., 0., 1., 1., 0., 0., 1., 1.,
        1., 0., 0., 1., 1., 0., 0., 1., 1., 0., 0., 1.,
    ];
    if dense {
        // 其余骨骼分别驱动顶部细条中的小型非退化三角形；两个大色块避开细条，
        // 让第 299 和第 300 根骨骼的实际屏幕运动能在不同绘制组中独立观察。
        for joint in 1..FAR {
            if joint == DENSE_WITNESS {
                positions.extend_from_slice(&[-0.16, -0.5, 0., 0.16, -0.5, 0., 0., 0.25, 0.]);
                colors.extend_from_slice(&[0., 1., 0., 1.].repeat(3));
            } else {
                let ordinal = joint - 1;
                let x = -0.6 + (ordinal % 20) as f32 * 0.06;
                let y = 0.38 + (ordinal / 20) as f32 * 0.007;
                positions.extend_from_slice(&[x, y, 0., x + 0.04, y, 0., x, y + 0.005, 0.]);
                colors.extend_from_slice(&[0.5, 0.5, 0.5, 1.].repeat(3));
            }
            skin_slots.extend_from_slice(&[joint as u16; 3]);
        }
    }
    let vertex_count = skin_slots.len();
    add(&mut bin, &mut views, &floats(positions));
    let triangles: Vec<u8> = (0..vertex_count).flat_map(|vertex| (vertex as u16).to_le_bytes()).collect();
    add(&mut bin, &mut views, &triangles);
    let indices: Vec<u8> = skin_slots.into_iter().flat_map(|joint| {
        [joint, 0, 0, 0].into_iter().flat_map(u16::to_le_bytes)
    }).collect();
    add(&mut bin, &mut views, &indices);
    add(&mut bin, &mut views, &floats([1., 0., 0., 0.].repeat(vertex_count)));
    add(&mut bin, &mut views, &floats(colors));
    let identity = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
    add(&mut bin, &mut views, &floats(identity.repeat(JOINTS)));
    add(&mut bin, &mut views, &floats([0., 2., 4.]));
    let quarter_turn = std::f32::consts::FRAC_1_SQRT_2;
    add(&mut bin, &mut views, &floats([
        0., 0., 0., 1., 0., 0., quarter_turn, quarter_turn, 0., 0., 0., 1.,
    ]));
    while bin.len() % 4 != 0 { bin.push(0); }
    // 工程动作重定向复用现有人形映射：两个肩膀提供朝向，其余高编号关节也保留真实身份。
    let core = ["Hips", "Spine", "Head", "LeftArm", "LeftForeArm", "LeftHand",
        "RightArm", "RightForeArm", "RightHand", "LeftUpLeg", "LeftLeg", "LeftFoot",
        "RightUpLeg", "RightLeg", "RightFoot"];
    let mut nodes: Vec<_> = (0..JOINTS).map(|index| {
        let name = if index == FAR { "TreeFarJoint".to_owned() }
            else if let Some(name) = core.get(index) { (*name).to_owned() }
            else { format!("TreeJoint{index:03}") };
        let shoulder = if name == "LeftArm" { 0.5 } else if name == "RightArm" { -0.5 } else { 0. };
        json!({"name":format!("mixamorig:{name}"),"translation":[shoulder,0.,0.]})
    }).collect();
    // 动作源重排节点表，但保留关节列表的语义顺序；原模型与动作编号不能碰巧相等。
    let node = |index: usize| if reordered { (index + MOTION_NODE_SHIFT) % JOINTS } else { index };
    if reordered { nodes.rotate_right(MOTION_NODE_SHIFT); }
    nodes[node(0)]["children"] = json!((1..JOINTS).map(node).collect::<Vec<_>>());
    nodes.push(json!({"name":"FixtureMesh","mesh":0,"skin":0}));
    let mut channels = vec![json!({"sampler":0,"target":{"node":node(FAR),"path":"rotation"}})];
    if dense { channels.push(json!({"sampler":0,"target":{"node":node(DENSE_WITNESS),"path":"rotation"}})); }
    let mut doc = json!({
        "asset":{"version":"2.0"},"extensionsUsed":["KHR_materials_unlit"],"scene":0,
        "scenes":[{"name":"LargeFixture","nodes":[node(0),JOINTS]}],"nodes":nodes,
        "meshes":[{"name":"FixtureMesh","primitives":[{"attributes":{
            "POSITION":0,"JOINTS_0":2,"WEIGHTS_0":3,"COLOR_0":4},"indices":1,"material":0}]}],
        "materials":[{"doubleSided":true,"extensions":{"KHR_materials_unlit":{}}}],
        "skins":[{"joints":(0..JOINTS).map(node).collect::<Vec<_>>(),"skeleton":node(0),"inverseBindMatrices":5}],
        "animations":[{"name":"HighJointMove","samplers":[{"input":6,"output":7}],"channels":channels}],
        "buffers":[{"byteLength":bin.len()}],"bufferViews":views,
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":vertex_count,"type":"VEC3","min":[-1.2,-0.5,0.],"max":[1.2,0.5,0.]},
            {"bufferView":1,"componentType":5123,"count":vertex_count,"type":"SCALAR"},
            {"bufferView":2,"componentType":5123,"count":vertex_count,"type":"VEC4"},
            {"bufferView":3,"componentType":5126,"count":vertex_count,"type":"VEC4"},
            {"bufferView":4,"componentType":5126,"count":vertex_count,"type":"VEC4"},
            {"bufferView":5,"componentType":5126,"count":JOINTS,"type":"MAT4"},
            {"bufferView":6,"componentType":5126,"count":3,"type":"SCALAR","min":[0.],"max":[4.]},
            {"bufferView":7,"componentType":5126,"count":3,"type":"VEC4"}
        ]
    });
    if let Some(motion) = morph_motion { morph_transfer::extend(&mut doc, &mut bin, vertex_count, motion); }
    let mut json = serde_json::to_vec(&doc).map_err(|error| error.to_string())?;
    while json.len() % 4 != 0 { json.push(b' '); }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2_u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    Ok(out)
}

fn click<T: Component>(world: &mut World, run: &mut LargeRun, window: Entity, matches: impl Fn(&T) -> bool) -> bool {
    let entity = run.click.map(|(entity, _)| entity).or_else(|| tree::visible(world, matches));
    input::click_window_entity(world, &mut run.click, window, entity)
}

fn button(world: &mut World, run: &mut LargeRun, window: Entity, action: Action) -> bool {
    click(world, run, window, |value: &Action| *value == action)
}

fn picker(world: &mut World, run: &mut LargeRun, window: Entity, step: AnimationPickerStep) -> bool {
    let entity = run.click.map(|(entity, _)| entity)
        .or_else(|| animation_picker_button(world, &run.assets, MOTION, step));
    input::click_window_entity(world, &mut run.click, window, entity)
}

/// 只读取已显示动画容器的关节实体，不能用尚未提交的后台姿态冒充实际变形。
fn high_joint_pose(world: &World) -> Option<(Entity, f32, f32)> {
    let pose = rig_animation_probe(world)?;
    if pose.source.file_name()?.to_str()? != MOTION
        || !super::super::preview::drawn(world, pose.root, false) { return None; }
    pose.joints.iter().find(|(name, _)| name == "mixamorig:TreeFarJoint")
        .map(|(_, rotation)| (pose.root, pose.time, rotation.z.abs()))
}

/// 截图期间持续确认暂停、时间、容器和高编号关节均未变化。
fn held_frame(world: &World, run: &mut LargeRun, time: f32, min: f32, max: f32) -> bool {
    let current = high_joint_pose(world).filter(|(_, at, rotation)| {
        !world.resource::<AnimationEditorState>().playing
            && (at - time).abs() < 0.001 && *rotation >= min && *rotation <= max
            && (!run.dense || rig_animation_probe(world).and_then(|pose| pose.joints.iter()
                .find(|(name, _)| name == "mixamorig:TreeJoint298").map(|(_, value)| value.z.abs()))
                .is_some_and(|green| (green - *rotation).abs() < 0.0001))
    });
    let same = current.zip(run.held_pose).is_some_and(|(current, old)| {
        current.0 == old.0 && (current.1 - old.1).abs() < 0.000_01
            && (current.2 - old.2).abs() < 0.000_01
    });
    run.held_frames = if same { run.held_frames.saturating_add(1) } else { 0 };
    run.held_pose = current;
    run.held_frames >= 4
}

/// 对照帧必须使用同一视角，避免相机移动被误判为蒙皮变形。
fn camera_points(world: &mut World) -> Option<[Vec2; 3]> {
    let view = view(world)?;
    Some([view.project(Vec3::ZERO)?, view.project(Vec3::X)?, view.project(Vec3::Y)?])
}

fn check_camera(world: &mut World, run: &LargeRun) -> Result<(), String> {
    let expected = run.camera_points.ok_or("缺少首帧相机")?;
    let actual = camera_points(world).ok_or("截图期间相机投影不可用")?;
    if actual.into_iter().zip(expected).any(|(a, b)| a.distance(b) > 0.002) {
        return Err("动作对照帧或截图期间的相机发生移动".into());
    }
    Ok(())
}

/// 记录相互独立的等待条件，不能把未截图直接归因于姿态或渲染。
fn diagnostic(world: &mut World, capture_pending: bool) -> Value {
    use crate::ui::asset_preview::animation::{WeightBinding, rig_animation_diagnostic};
    let pose = rig_animation_probe(world);
    let probe = pose.as_ref().map(|pose| json!({
        "model": pose.model_path, "source": pose.source, "clip": pose.clip_name,
        "time": pose.time, "root": format!("{:?}", pose.root),
        "root_visibility": world.get::<Visibility>(pose.root).map(|value| format!("{value:?}")),
        "drawn": super::super::preview::drawn(world, pose.root, false),
        "far_quaternion": pose.joints.iter().find(|(name, _)| name == "mixamorig:TreeFarJoint")
            .map(|(_, rotation)| rotation.to_array()),
        "joint_count": pose.joints.len(),
    }));
    let editor = world.resource::<AnimationEditorState>();
    let animation = json!({
        "source": editor.source(), "model": editor.preview_model_path(),
        "visible": editor.visible(), "playing": editor.playing, "position": editor.position(),
        "motion": editor.weight_motion_active(), "rest": editor.weight_rest_active(),
        "failed": editor.failed.as_ref(), "work": editor.work.is_some(), "pending": editor.pending.is_some(),
        "pending_model": editor.pending_model.is_some(),
        "save_receipt": editor.project_save_receipt.as_ref().map(|(path, result)| json!({
            "path":path, "ok":result.is_ok(), "error":result.as_ref().err(),
        })),
        "status": rig_animation_diagnostic(world),
    });
    let binding = world.resource::<WeightBinding>();
    let binding_state = json!({
        "active": binding.active, "ready": binding.ready(), "failed": binding.failed,
        "retiring": binding.retiring,
        "identity": binding.identity.as_ref().map(|id| json!({
            "source": id.source, "model": id.model, "retarget": id.retarget,
            "revision": id.revision, "request": id.request,
        })),
        "banks": binding.banks.iter().map(|bank| json!({
            "root": bank.root.map(|root| format!("{root:?}")),
            "visibility": bank.root.and_then(|root| world.get::<Visibility>(root)).map(|value| format!("{value:?}")),
            "ready": bank.ready, "scanned": bank.scanned, "mapped_nodes": bank.nodes.len(),
            "mapped_model_nodes": bank.model_nodes.len(),
        })).collect::<Vec<_>>(),
    });
    let session = world.resource::<WeightEditor>().session.as_ref().map(|session| {
        let source = session.key.root.join(&session.key.path);
        let model = editor.sessions.get(&source);
        let asset = {
            let (document, owner) = (&session.source, session.owner);
            let preview = world.resource::<AssetPreviewState>();
            let shown = preview.displayed_model_document(document);
            json!({
                "owner": format!("{owner:?}"), "source_conflict": super::super::systems::source_conflict(Some(editor), session),
                "document_same": model.map(|model| Arc::ptr_eq(&model.document, document)),
                "model_source_changed": model.map(|model| model.source_changed),
                "model_dirty": model.map(|model| model.dirty()),
                "external_change_confirmed": model.map(|model| model.external_change_confirmed),
                "model_cursor": model.map(|model| model.cursor),
                "model_saved_cursor": model.and_then(|model| model.saved_cursor),
                "model_generation": editor.model_generation.as_ref().map(|value| format!("{value:?}")),
                "render_visible": preview.render_visible,
                "projection_ready": shown.is_some_and(|shown| shown.root == owner.root
                    && shown.generation == owner.generation && shown.gltf == session.gltf),
                "displayed_root": shown.map(|shown| format!("{:?}", shown.root)),
                "displayed_generation": shown.map(|shown| shown.generation),
                "displayed_gltf": shown.map(|shown| format!("{:?}", shown.gltf.id())),
                "session_gltf": format!("{:?}", session.gltf.id()),
            })
        };
        json!({"key": format!("{:?}", session.key), "stale": session.stale, "asset":asset})
    });
    let draw = super::super::preview::draw_diagnostic(world);
    let device = world.get_resource::<RenderDevice>().map(|device| {
        let limits = device.limits();
        json!({"uniform":bevy::pbr::skins_use_uniform_buffers(&limits),
            "max_storage_buffers_per_shader_stage":limits.max_storage_buffers_per_shader_stage,
            "max_storage_buffer_binding_size":limits.max_storage_buffer_binding_size,
            "max_buffer_size":limits.max_buffer_size})
    });
    json!({"probe":probe, "animation":animation, "binding":binding_state, "session":session, "draw":draw, "device":device,
        "camera_points":camera_points(world).map(|points| points.map(|point| point.to_array())),
        "screenshot_pending":capture_pending})
}

/// 从同一真实 GPU 截图统计两个见证图元的重心，和已发布关节状态交叉核对。
fn capture(world: &mut World, run: &mut LargeRun, name: &'static str) -> Result<Option<(PixelCentroid, PixelCentroid)>, String> {
    if let Some(receiver) = &mut run.capture {
        return match receiver.get_mut().map_err(|error| error.to_string())?.try_recv() {
            Ok(result) => { run.capture = None; result.map(Some) }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err("GPU 截图没有保存回执".into()),
        };
    }
    let (size, center) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .iter(world).find(|(node, _)| node.size().min_element() > 16.)
        .map(|(node, transform)| (node.size(), transform.affine().translation)).ok_or("缺少模型画布")?;
    let region = URect::from_corners((center - size * 0.48).max(Vec2::ZERO).as_uvec2(), (center + size * 0.48).as_uvec2());
    let (sender, receiver) = mpsc::sync_channel(1);
    run.capture = Some(Mutex::new(receiver));
    let path = run.root.join(name);
    world.spawn(Screenshot::primary_window()).observe(move |event: On<ScreenshotCaptured>| {
        let mut count = 0usize;
        let mut sum = Vec2::ZERO;
        let mut green_count = 0usize;
        let mut green_sum = Vec2::ZERO;
        for y in (region.min.y..region.max.y).step_by(4) {
            for x in (region.min.x..region.max.x).step_by(4) {
                let Ok(color) = event.image.get_color_at(x, y) else { continue };
                let color = color.to_srgba();
                if color.red > 0.75 && color.green < 0.25 && color.blue < 0.25 {
                    count += 1;
                    sum += Vec2::new(x as f32, y as f32);
                }
                // 排除画布右上角的绿色方向球，绿色见证图元位于画布中央。
                if (x as f32 - center.x).abs() < size.x * 0.32
                    && color.green > 0.75 && color.red < 0.25 && color.blue < 0.25 {
                    green_count += 1;
                    green_sum += Vec2::new(x as f32, y as f32);
                }
            }
        }
        let centroid = if count == 0 { Vec2::ZERO } else { sum / count as f32 };
        let green_centroid = if green_count == 0 { Vec2::ZERO } else { green_sum / green_count as f32 };
        let (image, path, sender) = (event.image.clone(), path.clone(), sender.clone());
        IoTaskPool::get().spawn(async move {
            let result = image.try_into_dynamic().map_err(|error| error.to_string())
                .and_then(|image| image.save(path).map_err(|error| error.to_string()))
                .map(|()| ((count, centroid.to_array()), (green_count, green_centroid.to_array())));
            let _ = sender.send(result);
        }).detach();
    });
    Ok(None)
}

/// 只认可对应文档的正式保存回执及磁盘内容，二次保存还须等待摘要换代。
fn checked_save(world: &World, run: &LargeRun, previous: Option<&str>) -> Result<Option<String>, String> {
    let Some(session) = world.resource::<WeightEditor>().session.as_ref() else { return Ok(None) };
    let absolute = session.key.root.join(&session.key.path);
    let animation = world.resource::<AnimationEditorState>();
    if !animation.project_save_receipt.as_ref().is_some_and(|(source, result)| source == &absolute && result.is_ok())
        || animation.sessions.get(&absolute).is_none_or(|model| model.dirty()) { return Ok(None); }
    let saved_hash = hash_input(&run.assets, MODEL)?;
    if previous == Some(saved_hash.as_str()) { return Ok(None); }
    if saved_hash == run.initial_hash { return Err("保存回执未改变源文件".into()); }
    let document = gltf::Gltf::open(&absolute).map_err(|error| error.to_string())?;
    if document.skins().next().map(|skin| skin.joints().count()) != Some(JOINTS) {
        return Err("磁盘 GLB 缺少完整骨架".into());
    }
    let expected = run.saved.as_ref().ok_or("缺少保存草稿")?;
    if !saved_weights_match(&document, session.doc.surface(session.surface), expected)? {
        return Err("磁盘权重与编辑草稿不同".into());
    }
    Ok(Some(saved_hash))
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<LargeRun>| {
        let result = if run.started.elapsed() > Duration::from_secs(240)
            || run.changed.elapsed() > Duration::from_secs(45)
        {
            let state = world.resource::<WeightEditor>();
            let selection = state.session.as_ref().map(|session| {
                session.drafts[session.surface].selection.iter().take(8).copied().collect::<Vec<_>>()
            });
            // 错误提示可能来自较早的姿态采集，同时记录当前选区与后台状态以便区分失败阶段。
            Err(format!("大骨架验收等待 {:?} 超时：{}；关节={:?}，选区前八项={selection:?}，工作={}，笔划={}，姿态采集={}",
                run.step, state.notice, state.session.as_ref().map(|session| session.joint),
                state.work.is_some(), state.stroke.is_some(), state.capture.is_some()))
        } else { advance(world, &mut run) };
        match result {
            Ok(Some(report)) => {
                let path = run.root.join(if run.reopen { REOPEN } else { EXERCISE });
                let result = serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())
                    .and_then(|bytes| fs::OpenOptions::new().create_new(true).write(true).open(path)
                        .and_then(|mut file| file.write_all(&bytes)).map_err(|error| error.to_string()));
                world.write_message(if result.is_ok() { AppExit::Success } else { AppExit::error() });
            }
            Err(error) => {
                eprintln!("{error}");
                let path = run.root.join(if run.reopen { "large-skeleton-reopen-failure.json" } else { "large-skeleton-failure.json" });
                let details = diagnostic(world, run.capture.is_some());
                let _ = fs::write(path, serde_json::to_vec_pretty(&json!({
                    "step":format!("{:?}",run.step),"error":error,"diagnostic":details,
                    "fixture_nodes":{"model":run.model_node,"motion":run.motion_node},
                    "posed_repair":run.pose_evidence.as_ref(),"pose_edited":run.pose_edited,
                    "last_saved_sha256":run.saved_hash.as_deref(),"motion_sha256":&run.motion_hash,
                })).unwrap());
                world.write_message(AppExit::error());
            }
            Ok(None) => {}
        }
    });
}

fn advance(world: &mut World, run: &mut LargeRun) -> Result<Option<Value>, String> {
    let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next() else { return Ok(None) };
    let step = run.step;
    let next = match step {
        Step::Morph(phase) => return morph_transfer::advance(world, run, window, phase),
        Step::Locate if world.resource::<SceneEditorState>().open => {
            world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                    request_asset_reveal(&mut catalog, &mut editor,
                        &mut world.resource_mut::<SceneEditorSidebarState>(), MODEL)
                })
            })?;
            Step::Open
        }
        Step::Open if world.resource::<SceneEditorState>().selected_asset.as_deref() == Some(MODEL) => {
            world.write_message(OpenAssetPreview { path: MODEL.into() });
            Step::Enter
        }
        Step::Enter if run.morph.is_some() && world.resource::<AnimationEditorState>().current().is_none_or(|model|
            world.resource::<AssetPreviewState>().displayed_model_document(&model.document).is_none()) => step,
        Step::Enter if button(world, run, window, Action::Open) => Step::Ready,
        Step::Ready => {
            let Some(session) = world.resource::<WeightEditor>().session.as_ref().filter(|session| session.key.path == MODEL) else { return Ok(None) };
            let skin = &session.doc.surface(session.surface).skin;
            if skin.joints.len() != JOINTS || skin.joints[FAR].name != "mixamorig:TreeFarJoint" {
                return Err("实际权重会话的高编号关节不完整".into());
            }
            let weights = session.drafts[session.surface].weights.clone();
            let expected_vertices = if run.dense { JOINTS * 3 } else { 6 };
            if weights.len() != expected_vertices || !(3..6).all(|index| weights[index].weight(FAR) > 0.99) {
                return Err("红色图元未被第 300 根关节实际影响".into());
            }
            if run.reopen && run.morph.is_some() {
                Step::Morph(morph_transfer::Phase::Reopen)
            } else if run.reopen {
                let exercise: Value = serde_json::from_slice(&fs::read(run.root.join(EXERCISE)).map_err(|error| error.to_string())?)
                    .map_err(|error| error.to_string())?;
                let expected: Vec<Value> = weights.iter().map(|value| json!({"joints":value.joints,"weights":value.weights})).collect();
                if exercise["saved_weights"] != json!(expected) || !weights[..3].iter().any(|value| value.weight(FAR) > 0.) {
                    return Err("新进程读回的高编号骨骼权重与已保存草稿不同".into());
                }
                if exercise["posed_repair"]["point_rest_outside"] != true
                    || exercise["posed_repair"]["brush_changed"] != true
                    || exercise["fixture_nodes"]["model"] != run.model_node
                    || exercise["fixture_nodes"]["motion"] != run.motion_node
                { return Err("上次验收缺少异序动作帧点选和画笔凭据".into()); }
                run.pose_evidence = Some(exercise["posed_repair"].clone());
                run.saved = Some(weights);
                run.saved_hash = Some(run.initial_hash.clone());
                Step::Sidebar
            } else {
                run.before = Some(weights);
                Step::Tree
            }
        }
        Step::Tree => {
            if world.resource::<SceneEditorSidebarState>().scene_tree_visible() { Step::Scroll }
            else if click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0 == EditorSidebarTab::Navigator(crate::ui::sidebars::EditorNavigatorTab::SceneTree)
            }) { Step::Scroll } else { step }
        }
        Step::Scroll => {
            let Some(view) = tree::tree_view(world) else { return Ok(None) };
            let target = tree::row(world, "TreeFarJoint").and_then(|row| ui_rect(world, row.text));
            let rect = ui_rect(world, view).ok_or("缺少场景树滚动区")?;
            if target.is_some_and(|target| target.center().y > rect.min.y && target.center().y < rect.max.y) {
                Step::Pick
            } else {
                if run.wheel.elapsed() > Duration::from_millis(120) {
                    input::move_cursor(world, window, Vec2::new(rect.center().x, rect.max.y - 12.).as_dvec2());
                    input::window_event(world, MouseWheel { unit: MouseScrollUnit::Pixel, x: 0., y: -240., window, phase: TouchPhase::Moved });
                    run.wheel = Instant::now();
                }
                step
            }
        }
        Step::Pick => {
            let Some(row) = tree::row(world, "TreeFarJoint") else { return Ok(None) };
            if tree::click_row(world, &mut run.click, window, row) { Step::Picked } else { step }
        }
        Step::Picked if world.resource::<WeightEditor>().session.as_ref().is_some_and(|session| session.joint == FAR) => Step::Edit,
        Step::Edit if button(world, run, window, Action::Edit) => Step::PointTool,
        Step::PointTool if button(world, run, window, Action::Mode(Tool::Point)) => {
            if run.morph.is_some() { Step::Morph(morph_transfer::Phase::Aim) } else { Step::Aim }
        }
        Step::Aim => {
            let Some(view) = view(world) else { return Ok(None) };
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else { return Ok(None) };
            let cursor = session.doc.rest_positions(session.surface)[..3].iter().filter_map(|&point| {
                let projected = view.project(point)?;
                let ray = view.ray(projected)?;
                (projected.abs().max_element() < 0.45 && session.doc.rest_visible(ray, point, 0.001))
                    .then_some(projected)
            }).min_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
            let Some(cursor) = cursor else { return Ok(None) };
            run.cursor = cursor;
            move_cursor(world, window, cursor);
            Step::Press
        }
        Step::Press => { move_cursor(world, window, run.cursor); press(world, window, ButtonState::Pressed); Step::Release }
        Step::Release => {
            if world.resource::<WeightEditor>().stroke.is_none() { return Err("点选未捕获真实视口手势".into()); }
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Released);
            Step::Set
        }
        Step::Set => {
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else { return Ok(None) };
            if !session.drafts[session.surface].selection.iter().any(|&index| index < 3) {
                step
            } else if world.resource::<AnimationEditorState>().weight_motion_active() {
                // 动作帧点选后用原入口返回静置，再应用数值；选中的顶点必须沿途保留。
                if button(world, run, window, Action::Rest) { Step::RestReady } else { step }
            } else if button(world, run, window, Action::Apply) { Step::Apply } else { step }
        }
        Step::RestReady if !world.resource::<AnimationEditorState>().weight_motion_active() => {
            let Some(session) = world.resource::<WeightEditor>().session.as_ref() else { return Ok(None) };
            if !session.drafts[session.surface].selection.iter().any(|&index| index < 3) {
                return Err("返回静置后丢失了第 300 根关节的选区".into());
            }
            Step::Set
        }
        Step::Apply => {
            if shown_fields(world, &[Field::Amount]).is_none() {
                if let Some(row) = toolbar(world) { scroll_toolbar(world, window, row, -10_000.); }
                return Ok(None);
            }
            if button(world, run, window, Action::Apply) { Step::Changed } else { step }
        }
        Step::Changed => {
            let Some(after) = current_weights(world) else { return Ok(None) };
            let before = run.before.as_ref().ok_or("缺少修改前权重")?;
            if after[..3].iter().zip(&before[..3]).any(|(a, b)| a.weight(FAR) > b.weight(FAR)) {
                if hash_input(&run.assets, MODEL)? != run.initial_hash { return Err("保存前源文件发生变化".into()); }
                run.saved = Some(after);
                Step::Save
            } else { step }
        }
        Step::Save if click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) => Step::Saved,
        Step::Saved => {
            let Some(saved_hash) = checked_save(world, run, None)? else { return Ok(None) };
            run.saved_hash = Some(saved_hash);
            Step::Sidebar
        }
        Step::Sidebar if click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
            tab.0 == EditorSidebarTab::Right(EditorRightSidebarTab::Scene)
        }) => Step::Motion,
        Step::Motion if click(world, run, window, |action: &RigAction| *action == RigAction::ChooseProjectMotion) => Step::File,
        Step::File if picker(world, run, window, AnimationPickerStep::OpenFile) => Step::Clip,
        Step::Clip if picker(world, run, window, AnimationPickerStep::SelectClip(0)) => Step::Confirm,
        Step::Confirm if picker(world, run, window, AnimationPickerStep::Confirm) => Step::First,
        Step::First => {
            let entity = run.click.map(|(entity, _)| entity).or_else(|| {
                workflow_validation::original_button(world, AnimationCommand::FirstFrame)
            });
            if input::click_window_entity(world, &mut run.click, window, entity) { Step::Low } else { step }
        }
        Step::Low => {
            if !held_frame(world, run, 0., 0., 0.05) {
                if run.capture.is_some() { return Err("低姿态截图期间已发布动作帧发生变化".into()); }
                return Ok(None);
            }
            if run.capture.is_none() {
                let (_, time, rotation) = run.held_pose.ok_or("缺少稳定低姿态")?;
                run.low_time = Some(time);
                run.low_rotation = Some(rotation);
                run.camera_points = camera_points(world);
                if run.camera_points.is_none() { return Ok(None) }
            }
            check_camera(world, run)?;
            let name = if run.reopen { "large-reopen-low.png" } else { "large-low.png" };
            if let Some((red, green)) = capture(world, run, name)? {
                run.low = Some(red); run.green_low = Some(green); Step::HighSeek
            } else { step }
        }
        Step::HighSeek => {
            // 原帧尺中心对应动作中点，真实鼠标事件会定位并暂停播放。
            let Some((ruler, time)) = workflow_validation::timeline_ruler(world) else { return Ok(None) };
            if (time - 2.).abs() > 0.05 { return Err("动作帧尺中点不再对应高姿态".into()); }
            if input::click_window_entity(world, &mut run.click, window, Some(ruler)) {
                run.seek_time = Some(time);
                run.held_pose = None;
                run.held_frames = 0;
                Step::High
            } else { step }
        }
        Step::High => {
            let time = run.seek_time.ok_or("缺少高姿态帧尺时间")?;
            if !held_frame(world, run, time, 0.65, 1.) {
                if run.capture.is_some() { return Err("高姿态截图期间已发布动作帧发生变化".into()); }
                return Ok(None);
            }
            if run.capture.is_none() {
                let (_, time, rotation) = run.held_pose.ok_or("缺少稳定高姿态")?;
                run.high_time = Some(time);
                run.high_rotation = Some(rotation);
            }
            check_camera(world, run)?;
            let name = if run.reopen { "large-reopen-high.png" } else { "large-high.png" };
            if let Some((red, green)) = capture(world, run, name)? {
                run.high = Some(red); run.green_high = Some(green);
                if run.reopen || run.pose_edited { Step::Finish } else { Step::PosedTools }
            } else { step }
        }
        Step::PosedTools if click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
            tab.0 == EditorSidebarTab::Right(EditorRightSidebarTab::Tools)
        }) => Step::PosedClear,
        Step::PosedClear => {
            let state = world.resource::<WeightEditor>();
            let Some(session) = state.session.as_ref().filter(|_| !state.busy()) else { return Ok(None) };
            if session.joint != FAR || session.doc.surface(session.surface).skin.joints[FAR].node != run.model_node {
                return Err("动作帧丢失了高编号关节或来源节点".into());
            }
            if session.drafts[session.surface].selection.is_empty() && run.click.is_none() { Step::PosedPrepare }
            else { button(world, run, window, Action::Clear); step }
        }
        Step::PosedPrepare => {
            let Some((root, time, _)) = high_joint_pose(world) else { return Ok(None) };
            if world.resource::<AnimationEditorState>().playing
                || run.seek_time.is_none_or(|expected| (time - expected).abs() > 0.001) { return Ok(None); }
            if run.pose_target.is_none() {
                run.pose_target = PoseTarget::start(world, JOINTS, true, 12., None)?;
                return Ok(None);
            }
            let target = run.pose_target.as_mut().expect("已准备点选目标");
            let Some(point) = target.poll(world)? else { return Ok(None) };
            if target.root() != root || point.vertex >= 3 { return Err("动作帧点选目标不属于已编辑图元".into()); }
            run.pose_vertex = Some(point.vertex as usize);
            run.cursor = point.cursor;
            run.pose_rest = Some(point.rest);
            run.pose_root = Some(root);
            Step::PosedPointTool
        }
        Step::PosedPointTool if button(world, run, window, Action::Mode(Tool::Point)) => Step::PosedAim,
        Step::PosedAim => {
            move_cursor(world, window, run.cursor);
            Step::PosedPress
        }
        Step::PosedPress => {
            if run.pose_target.as_ref().is_none_or(|target| !target.current(world)) {
                return Err("动作帧点选前的姿态或来源已换代".into());
            }
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Pressed);
            Step::PosedRelease
        }
        Step::PosedRelease => {
            if run.pose_target.as_ref().is_none_or(|target| !target.current(world) || !target.gesture_matches(world)) {
                return Err("动作帧点选手势与计算目标不属于同一姿态".into());
            }
            let Some(stroke) = world.resource::<WeightEditor>().stroke.as_ref() else {
                return Err("动作帧点选未捕获真实画布手势".into());
            };
            if stroke.problem.as_ref().is_none_or(|gesture| Some(gesture.root) != run.pose_root) {
                return Err("点选没有冻结外部动作的实际显示容器".into());
            }
            let reached = ((stroke.latest - run.cursor) * stroke.view.size * stroke.view.inverse_scale).length() < 2.;
            move_cursor(world, window, run.cursor);
            if !reached { return Ok(None); }
            press(world, window, ButtonState::Released);
            run.pose_target = None;
            Step::PosedRest
        }
        Step::PosedRest => {
            let camera = view(world).ok_or("缺少点选画布相机")?;
            let state = world.resource::<WeightEditor>();
            let Some(problem) = state.problem.filter(|_| !state.busy()) else { return Ok(None) };
            let Some(session) = state.session.as_ref() else { return Ok(None) };
            let vertex = run.pose_vertex.ok_or("缺少动作帧目标顶点")?;
            let rest = run.pose_rest.ok_or("缺少静置顶点坐标")?;
            let selected = &session.drafts[session.surface].selection;
            let distance = ((rest - run.cursor) * camera.size * camera.inverse_scale).length();
            let outside = distance > 10.;
            if !world.resource::<AnimationEditorState>().weight_rest_active() || session.joint != FAR
                || run.seek_time.is_none_or(|time| (problem.frame.time - time).abs() > 0.001)
                || selected.as_ref() != [vertex as u32] || !outside
            { return Err("动作帧点选未保留精确帧、关节或变形顶点".into()); }
            run.pose_evidence = Some(json!({
                "vertex":vertex,"frame_seconds":problem.frame.time,"model_node":run.model_node,"motion_node":run.motion_node,
                "pose_root":format!("{:?}",run.pose_root.unwrap()),"posed_position":run.cursor.to_array(),
                "rest_position":rest.to_array(),"rest_distance_pixels":distance,"point_rest_outside":outside,
                "selected":selected.as_ref(),
            }));
            Step::PosedReturn
        }
        Step::PosedReturn if button(world, run, window, Action::Rest) => Step::PosedBrushTool,
        Step::PosedBrushTool => {
            let state = world.resource::<WeightEditor>();
            let session = state.session.as_ref().ok_or("返回问题帧后缺少权重会话")?;
            let vertex = run.pose_vertex.ok_or("缺少动作帧目标顶点")?;
            if session.drafts[session.surface].selection.as_ref() != [vertex as u32] {
                return Err("返回问题帧后丢失点选顶点".into());
            }
            if session.tool != Tool::Add {
                if let Some(row) = toolbar(world)
                    && world.get::<ScrollPosition>(row).is_some_and(|scroll| scroll.x > 0.1)
                {
                    scroll_toolbar(world, window, row, 10_000.);
                    return Ok(None);
                }
                button(world, run, window, Action::Mode(Tool::Add));
                return Ok(None);
            }
            if run.pose_target.is_none() {
                run.pose_target = PoseTarget::start(world, JOINTS, true, 12., Some(vertex as u32))?;
                return Ok(None);
            }
            let target = run.pose_target.as_mut().expect("已准备画笔目标");
            let Some(point) = target.poll(world)? else { return Ok(None) };
            if Some(target.root()) != run.pose_root || point.vertex as usize != vertex {
                return Err("返回问题帧时动作容器或原顶点发生变化".into());
            }
            let state = world.resource::<WeightEditor>();
            let session = state.session.as_ref().ok_or("返回问题帧后缺少权重会话")?;
            let path = session.key.root.join(&session.key.path);
            run.pose_history = world.resource::<AnimationEditorState>().sessions.get(&path).map(|model| model.cursor);
            if run.pose_history.is_none() { return Ok(None); }
            run.pose_before = Some(session.drafts[session.surface].weights.clone());
            run.cursor = point.cursor;
            run.pose_held = 0;
            Step::PosedBrushAim
        }
        Step::PosedBrushAim => { move_cursor(world, window, run.cursor); Step::PosedBrushPress }
        Step::PosedBrushPress => {
            if run.pose_target.as_ref().is_none_or(|target| !target.current(world)) {
                return Err("动作帧画笔前的姿态或来源已换代".into());
            }
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Pressed);
            Step::PosedBrushMove
        }
        Step::PosedBrushMove => {
            if let Some(target) = run.pose_target.as_ref() {
                if !target.current(world) || !target.gesture_matches(world) {
                    return Err("动作帧画笔手势与计算目标不属于同一姿态".into());
                }
                run.pose_target = None;
            }
            let Some(stroke) = world.resource::<WeightEditor>().stroke.as_ref() else {
                return Err("动作帧画笔未捕获真实画布手势".into());
            };
            if stroke.problem.as_ref().is_none_or(|gesture| Some(gesture.root) != run.pose_root) {
                return Err("画笔未使用已发布的外部动作帧".into());
            }
            run.pose_held += 1;
            // 在同一顶点附近来回真实拖动，形成多个后台批次后再验证松手切页。
            let offset = if run.pose_held % 2 == 0 { 0.035 } else { -0.035 };
            move_cursor(world, window, run.cursor + Vec2::X * offset);
            if run.pose_held >= 18 { Step::PosedBrushRelease } else { step }
        }
        Step::PosedBrushRelease => { press(world, window, ButtonState::Released); Step::PosedBrushSidebar }
        Step::PosedBrushSidebar => {
            // 先让真实输入系统接收松手，再通过原属性页按钮切换侧栏。
            let state = world.resource::<WeightEditor>();
            let stroke = state.stroke.as_ref().ok_or("切侧栏前笔画已提前完成")?;
            if stroke.cancelled { return Err("切侧栏前笔画已被取消".into()); }
            if !stroke.released { return Ok(None); }
            if click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0 == EditorSidebarTab::Right(EditorRightSidebarTab::Scene)
            }) { Step::PosedBrushSidebarWait } else { step }
        }
        Step::PosedBrushSidebarWait => {
            if world.resource::<SceneEditorSidebarState>().right == EditorRightSidebarTab::Weights { return Ok(None); }
            let state = world.resource::<WeightEditor>();
            if !state.stroke.as_ref().is_some_and(|stroke| stroke.released && !stroke.cancelled)
                && state.confirmed_pose_stroke.is_none()
            {
                return Err("切侧栏时笔画已提前完成，未覆盖在途交接".into());
            }
            let evidence = run.pose_evidence.as_mut().ok_or("缺少动作帧凭据")?;
            evidence["sidebar_switched_during_stroke"] = json!(true);
            Step::PosedBrushVerify
        }
        Step::PosedBrushVerify => {
            let Some(weights) = current_weights(world) else { return Ok(None) };
            let vertex = run.pose_vertex.ok_or("缺少画笔目标顶点")?;
            let before = run.pose_before.as_ref().ok_or("缺少画笔修改前权重")?;
            if weights[vertex].weight(FAR) <= before[vertex].weight(FAR) + 1e-6 { return Ok(None); }
            let session = world.resource::<WeightEditor>().session.as_ref().ok_or("画笔提交后缺少会话")?;
            let path = session.key.root.join(&session.key.path);
            let cursor = world.resource::<AnimationEditorState>().sessions.get(&path).map(|model| model.cursor);
            let expected = run.pose_history.ok_or("缺少画笔前历史位置")? + 1;
            if cursor != Some(expected) { return Ok(None); }
            if hash_input(&run.assets, MODEL)? != *run.saved_hash.as_ref().ok_or("缺少首次保存摘要")? {
                return Err("动作帧画笔保存前改写了源文件".into());
            }
            let evidence = run.pose_evidence.as_mut().ok_or("缺少点选凭据")?;
            evidence["brush_changed"] = json!(true);
            evidence["brush_frames"] = json!(run.pose_held);
            evidence["weight_before"] = json!(before[vertex].weight(FAR));
            evidence["weight_after"] = json!(weights[vertex].weight(FAR));
            evidence["history_before"] = json!(expected - 1);
            evidence["history_after"] = json!(expected);
            run.saved = Some(weights);
            run.pose_edited = true;
            Step::PosedBrushBack
        }
        Step::PosedBrushBack if click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
            tab.0 == EditorSidebarTab::Right(EditorRightSidebarTab::Tools)
        }) => Step::PosedSave,
        Step::PosedSave if click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) => Step::PosedSaved,
        Step::PosedSaved => {
            let Some(saved_hash) = checked_save(world, run, run.saved_hash.as_deref())? else { return Ok(None) };
            run.saved_hash = Some(saved_hash);
            run.low = None;
            run.high = None;
            run.green_low = None;
            run.green_high = None;
            run.held_pose = None;
            run.held_frames = 0;
            // 重新走真实动作选择，截图必须来自第二次保存后的同一版本。
            Step::Sidebar
        }
        Step::Finish => {
            let (low_count, low) = run.low.ok_or("缺少低姿态截图")?;
            let (high_count, high) = run.high.ok_or("缺少高姿态截图")?;
            let delta = Vec2::from_array(high).distance(Vec2::from_array(low));
            if low_count < 20 || high_count < 20 || delta < 5. {
                return Err(format!("GPU 红色图元没有随高编号关节明显移动：{low_count} {high_count} {delta}"));
            }
            if hash_input(&run.assets, MOTION)? != run.motion_hash { return Err("动作文件在验收中发生变化".into()); }
            // 保存后必须保留同一源文档、绑定根与实际绘制句柄的证据，不能仅凭截图判断代次。
            let display = diagnostic(world, run.capture.is_some());
            if display["session"]["asset"]["document_same"] != true
                || display["session"]["asset"]["projection_ready"] != true
                || display["session"]["asset"]["source_conflict"] != false
                || display["probe"]["drawn"] != true
                || display["binding"]["active"] != true || display["binding"]["ready"] != true
                || display["animation"]["playing"] != false
            { return Err("保存后动作、源文档和实际显示根未同时认领同一版本".into()); }
            let device = world.resource::<RenderDevice>();
            let limits = device.limits();
            let uniform = bevy::pbr::skins_use_uniform_buffers(&limits);
            let simulated_uniform = std::env::var("FEATHRISE_RIG_VALIDATION_FORCE_UNIFORM").as_deref() == Ok("1");
            if simulated_uniform && !uniform { return Err("受限设备申请未进入真实 uniform 蒙皮路径".into()); }
            let adapter = world.resource::<RenderAdapterInfo>();
            let saved = run.saved.as_ref().ok_or("缺少已保存权重")?;
            let repair = run.pose_evidence.as_ref().ok_or("缺少动作帧编辑凭据")?;
            if repair["point_rest_outside"] != true || repair["brush_changed"] != true {
                return Err("异序动作帧点选和画笔验收不完整".into());
            }
            let dense = if run.dense {
                let (green_low_count, green_low) = run.green_low.ok_or("缺少绿色低姿态截图")?;
                let (green_high_count, green_high) = run.green_high.ok_or("缺少绿色高姿态截图")?;
                let green_delta = Vec2::from_array(green_high).distance(Vec2::from_array(green_low));
                if green_low_count < 10 || green_high_count < 10 || green_delta < 5. {
                    return Err(format!("GPU 绿色图元没有随另一关节明显移动：{green_low_count} {green_high_count} {green_delta}"));
                }
                let plan = dense_plan(&gltf::Gltf::open(run.assets.join(MODEL)).map_err(|error| error.to_string())?)?;
                // 实际代理尚未接入：分组算法通过和两块像素变化不能冒充生产分组通过。
                if uniform { return Err("uniform 生产绘制尚无实际分组身份与发布凭据".into()); }
                Some(json!({"plan":plan,"green_pixels":[green_low_count,green_high_count],
                    "green_centroids":[green_low,green_high],"green_motion_pixels":green_delta}))
            } else { None };
            return Ok(Some(json!({"passed":true,"os_input_verified":false,"reopened":run.reopen,"process_id":std::process::id(),
                "joints":JOINTS,"animated_joint":FAR,"dense_joint_influences":run.dense,"dense":dense,
                "saved_sha256":run.saved_hash,"motion_sha256":run.motion_hash,
                "fixture_nodes":{"model":run.model_node,"motion":run.motion_node},"posed_repair":repair,
                "saved_weights":saved.iter().map(|value| json!({"joints":value.joints,"weights":value.weights})).collect::<Vec<_>>(),
                "gpu":{"name":adapter.name,"backend":format!("{:?}",adapter.backend),
                    "skin_buffer":if uniform {"uniform"} else {"storage"},
                    "simulated_uniform":simulated_uniform,
                    "max_storage_buffers_per_shader_stage":limits.max_storage_buffers_per_shader_stage,
                    "max_storage_buffer_binding_size":limits.max_storage_buffer_binding_size,
                    "max_buffer_size":limits.max_buffer_size},
                "actual_joint_quaternion_abs_z":[run.low_rotation,run.high_rotation],
                "paused_frame_seconds":[run.low_time,run.high_time],
                "gpu_red_pixels":[low_count,high_count],"gpu_red_centroids":[low,high],"gpu_motion_pixels":delta,
                "display_diagnostic":display,
                "screenshots":if run.reopen { ["large-reopen-low.png","large-reopen-high.png"] } else { ["large-low.png","large-high.png"] }})));
        }
        _ => step,
    };
    if next != step { run.step = next; run.changed = Instant::now(); }
    Ok(None)
}

#[cfg(test)]
mod dense_tests {
    use super::*;

    #[test]
    fn morph_transfer_has_independent_garment_and_nonzero_position_target() {
        let bytes = fixture(false, false, Some(false)).unwrap();
        let doc = gltf::Gltf::from_slice(&bytes).unwrap();
        assert_eq!(doc.meshes().count(), 2);
        let body = doc.nodes().nth(JOINTS).unwrap();
        let garment = doc.nodes().nth(JOINTS + 1).unwrap();
        assert_eq!(body.skin().unwrap().index(), garment.skin().unwrap().index());
        let mesh = body.mesh().unwrap();
        assert_eq!(mesh.weights().unwrap(), &[0.75]);
        let primitive = mesh.primitives().next().unwrap();
        let mut morphs = primitive.reader(|_| doc.blob.as_deref()).read_morph_targets();
        assert_eq!(morphs.next().unwrap().0.unwrap().nth(1), Some([0.0, 0.4, 0.0]));
        assert_eq!(garment.mesh().unwrap().primitives().next().unwrap()
            .reader(|_| doc.blob.as_deref()).read_positions().unwrap().len(), 3);
    }

    #[test]
    fn dense_fixture_uses_every_joint_and_separates_visible_witnesses() {
        for reordered in [false, true] {
            let bytes = fixture(reordered, true, None).unwrap();
            let document = gltf::Gltf::from_slice(&bytes).unwrap();
            let plan = dense_plan(&document).unwrap();
            assert_eq!(plan["used_joints"], JOINTS);
            assert_eq!(plan["nondegenerate_faces"], JOINTS);
            assert_eq!(plan["draw_count"], 2);
            assert_ne!(plan["red_planned_group"], plan["green_planned_group"]);
            let expected = if reordered { (DENSE_WITNESS + MOTION_NODE_SHIFT) % JOINTS } else { DENSE_WITNESS };
            assert!(document.animations().flat_map(|clip| clip.channels())
                .any(|channel| channel.target().node().index() == expected));
        }
    }
}
