//! 可选的形态键与服装验收。原大骨架夹具继续覆盖异序动作，这里专验静置形态与真实图元传递。
use super::*;
use feathrise_editor_glb_model::weights::Geometry;

const INDEX: usize = 1;
const BASE: Vec3 = Vec3::new(-0.2, -0.5, 0.0);
const DELTA: f32 = 0.4;
const WEIGHT: f32 = 0.75;

#[derive(Default)]
pub(super) struct Evidence {
    motion: bool,
    distance: f32,
    sampled: bool,
    body: Option<Arc<[VertexWeights]>>,
    garment: Option<Arc<[VertexWeights]>>,
    history: usize,
}

impl Evidence {
    pub(super) fn new(motion: bool) -> Self { Self { motion, ..default() } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Aim, Down, Up, Picked, ShowPoint, Brush, AimBrush, BrushDown, BrushUp, Painted, ShowBrush, ShowTransfer,
    Source, Next, Target, Transfer, Transferred, Undo, Undone, Redo, Redone, Save, Saved, Reopen,
}

/// 蓝色三角形的一个角随默认形态移动。独立的衣服位于红色三角形内侧，三个顶点初始全归根骨骼。
pub(super) fn extend(doc: &mut Value, bin: &mut Vec<u8>, vertex_count: usize, motion: bool) {
    // 静置和动作容器使用同一套输入与断言。动作模式在第零帧保留形态，再返回静置做传递。
    if !motion { doc.as_object_mut().unwrap().remove("animations"); }
    let mut add = |data: Vec<u8>, mut accessor: Value| {
        let offset = bin.len();
        bin.extend_from_slice(&data);
        while bin.len() % 4 != 0 { bin.push(0); }
        let views = doc["bufferViews"].as_array_mut().unwrap();
        accessor["bufferView"] = json!(views.len());
        views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":data.len()}));
        let accessors = doc["accessors"].as_array_mut().unwrap();
        accessors.push(accessor);
        accessors.len() - 1
    };
    let floats = |values: &[f32]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let mut deltas = vec![0.0; vertex_count * 3];
    deltas[INDEX * 3 + 1] = DELTA;
    let target = add(floats(&deltas), json!({"componentType":5126,"count":vertex_count,"type":"VEC3",
        "min":[0.,0.,0.],"max":[0.,DELTA,0.]}));
    let garment = add(floats(&[0.5,-0.3,0.02, 0.9,-0.3,0.02, 0.7,0.2,0.02]),
        json!({"componentType":5126,"count":3,"type":"VEC3","min":[0.5,-0.3,0.02],"max":[0.9,0.2,0.02]}));
    let joints = add(vec![0; 24], json!({"componentType":5123,"count":3,"type":"VEC4"}));
    let weights = add(floats(&[1.,0.,0.,0.].repeat(3)), json!({"componentType":5126,"count":3,"type":"VEC4"}));
    let faces = add(vec![0,0,1,0,2,0], json!({"componentType":5123,"count":3,"type":"SCALAR"}));
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    doc["meshes"][0]["weights"] = json!([WEIGHT]);
    doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":target}]);
    doc["meshes"].as_array_mut().unwrap().push(json!({"name":"Garment","primitives":[{"attributes":{
        "POSITION":garment,"JOINTS_0":joints,"WEIGHTS_0":weights},"indices":faces,"material":0}]}));
    doc["nodes"].as_array_mut().unwrap().push(json!({"name":"Garment","mesh":1,"skin":0}));
    doc["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(JOINTS+1));
}

fn rows(weights: &[VertexWeights]) -> Value {
    Value::Array(weights.iter().map(|w| json!({"joints":w.joints,"weights":w.weights})).collect())
}

fn report(world: &World, run: &LargeRun, hash: &str) -> Result<Value, String> {
    let editor = world.resource::<WeightEditor>();
    let session = editor.session.as_ref().ok_or("缺少验收权重会话")?;
    let doc = gltf::Gltf::open(run.assets.join(MODEL)).map_err(|error| error.to_string())?;
    let body_mesh = doc.nodes().nth(JOINTS).and_then(|node| node.mesh()).ok_or("缺少身体网格")?;
    let body = body_mesh.primitives().next().ok_or("缺少身体图元")?;
    let reader = body.reader(|_| doc.blob.as_deref());
    if body_mesh.weights() != Some(&[WEIGHT][..])
        || reader.read_morph_targets().next().and_then(|(values, _, _)| values?.nth(INDEX)) != Some([0., DELTA, 0.])
        || reader.read_positions().and_then(|mut p| p.nth(INDEX)) != Some(BASE.to_array()) {
        return Err("身体基础点位、形态默认值或形态位移未能往返".into());
    }
    if session.doc.surface_count() != 2 || !session.doc.has_position_morph(Geometry::Skin(0)) {
        return Err("权重会话没有重新识别身体形态与服装".into());
    }
    for surface in 0..2 {
        let info = session.doc.surface(surface);
        if info.node != JOINTS + surface || info.skin.joints.len() != JOINTS
            || !saved_weights_match(&doc, info, &session.drafts[surface].weights)? {
            return Err("身体或服装的骨架、权重与磁盘不一致".into());
        }
    }
    let body = &session.drafts[0].weights;
    let garment = &session.drafts[1].weights;
    if body[INDEX].weight(FAR) <= 0. || garment.len() != 3 || garment.iter().any(|row| row.weight(FAR) < 0.999) {
        return Err("身体画笔结果或服装整图元的第 300 关节权重未保留".into());
    }
    let mut evidence = json!({"motion":run.morph.as_ref().unwrap().motion,
        "base":BASE.to_array(),"position_delta":DELTA,"morph_weight":WEIGHT,
        "body":rows(body),"garment":rows(garment)});
    if run.reopen {
        let previous: Value = serde_json::from_slice(&fs::read(run.root.join(EXERCISE))
            .map_err(|e| e.to_string())?).map_err(|e|e.to_string())?;
        if previous["pid"] == std::process::id() || previous["morph_transfer"]["body"] != evidence["body"]
            || previous["morph_transfer"]["garment"] != evidence["garment"] {
            return Err("新进程重开后的身体或服装与保存时不符".into());
        }
        evidence["previous_pid"] = previous["pid"].clone();
    } else {
        let proof = run.morph.as_ref().unwrap();
        evidence["selected_vertex"] = json!(INDEX);
        evidence["brush_weight"] = json!(body[INDEX].weight(FAR));
        evidence["offset_pixels"] = json!(proof.distance);
        evidence["transfer_undo_redo"] = json!(true);
    }
    Ok(json!({"passed":true,"pid":std::process::id(),"reopen":run.reopen,"saved_sha256":hash,
        "motion_sha256":run.motion_hash,"dense_joint_influences":run.dense,"morph_transfer":evidence,
        "os_input_verified":false}))
}

pub(super) fn advance(world: &mut World, run: &mut LargeRun, window: Entity, phase: Phase) -> Result<Option<Value>, String> {
    use self::Phase::*;
    let motion = run.morph.as_ref().unwrap().motion;
    let next = match phase {
        Aim => {
            if !shared_window::settled(world) || motion != world.resource::<AnimationEditorState>().weight_motion_active() {
                return Ok(None);
            }
            let Some(camera) = view(world) else { return Ok(None) };
            let editor = world.resource::<WeightEditor>();
            let Some(session) = editor.session.as_ref().filter(|s| !editor.busy() && s.tool == Tool::Point)
                else { return Ok(None) };
            if session.surface != 0 || !session.doc.has_position_morph(Geometry::Skin(0))
                || session.doc.surface_count() != 2 || session.joint != FAR {
                return Err("没有选中已显示的身体形态图元或高编号关节".into());
            }
            // 独立按夹具计算屏幕坐标，防止用待测的拾取结果反推目标。
            run.cursor = camera.project(BASE + Vec3::Y * DELTA * WEIGHT).ok_or("形态点投影失败")?;
            let base = camera.project(BASE).ok_or("基础点投影失败")?;
            let distance = ((run.cursor - base) * camera.size * camera.inverse_scale).length();
            if distance < 40.0 { return Err(format!("形态位移只有 {distance} 像素，无法排除基础位置命中")); }
            run.morph.as_mut().unwrap().distance = distance;
            move_cursor(world, window, run.cursor);
            Down
        }
        AimBrush => {
            let state = world.resource::<WeightEditor>();
            if !shared_window::settled(world) || state.active_tool() != Some(Tool::Add)
                || motion != world.resource::<AnimationEditorState>().weight_motion_active() { return Ok(None); }
            move_cursor(world, window, run.cursor);
            BrushDown
        }
        Down | BrushDown => {
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Pressed);
            if phase == Down { Up } else { BrushUp }
        }
        Up | BrushUp => {
            let state = world.resource::<WeightEditor>();
            let stroke = state.stroke.as_ref().ok_or("形态顶点按下未产生真实手势")?;
            if motion != stroke.problem.is_some() { return Err("形态手势没有使用当前显示的动作或静置容器".into()); }
            // 第一笔可能已在按下帧发出采样，等松开再观测会漏掉快速返回的画笔请求。
            run.morph.as_mut().unwrap().sampled = state.capture.is_some();
            move_cursor(world, window, run.cursor);
            press(world, window, ButtonState::Released);
            if phase == Up { Picked } else { Painted }
        }
        Picked | Painted => {
            let state = world.resource::<WeightEditor>();
            let proof = run.morph.as_mut().unwrap();
            if state.capture.is_some() { proof.sampled = true; }
            let Some(after) = current_weights(world) else { return Ok(None) };
            let session = state.session.as_ref().ok_or("形态点选后缺失权重会话")?;
            if !proof.sampled { return Err(format!("{phase:?} 未采集渲染形态缓冲，{}",state.notice)); }
            proof.sampled = false;
            if session.drafts[0].selection.as_ref() != [INDEX as u32] {
                return Err(format!("未选中形态顶点，{}",state.notice));
            }
            if phase == Picked {
                ShowPoint
            } else {
                let before = run.before.as_ref().ok_or("缺少笔画前权重")?;
                if after[INDEX].weight(FAR) <= 0. || after.iter().zip(before.iter()).enumerate()
                    .any(|(i,(a,b))| i != INDEX && a.weight(FAR) != b.weight(FAR)) {
                    return Err(format!("画笔未只改变可见形态顶点，{}",state.notice));
                }
                proof.body = Some(after);
                ShowBrush
            }
        }
        ShowPoint | ShowBrush | ShowTransfer => {
            // 业务回执先于热图、着色管线与侧栏显示。等到全部实际图元换代并跨过渲染帧再截图。
            if !shared_window::settled(world) || !super::super::super::preview::heat_covers_skin(world) {
                run.held_frames = 0;
                return Ok(None);
            }
            run.held_frames += 1;
            if run.held_frames < 8 { return Ok(None); }
            run.held_frames = 0;
            let (name, next) = match phase {
                ShowPoint => ("morph-point.png", Brush),
                ShowBrush => ("morph-brush.png", Source),
                _ => ("garment-transfer.png", Save),
            };
            world.spawn(Screenshot::primary_window()).observe(save_to_disk(run.root.join(name)));
            next
        }
        Brush if motion && world.resource::<AnimationEditorState>().weight_rest_active() => {
            button(world, run, window, Action::Rest);
            phase
        }
        Brush if button(world, run, window, Action::Mode(Tool::Add)) => AimBrush,
        Source if world.resource::<AnimationEditorState>().weight_motion_active() => {
            button(world, run, window, Action::Rest);
            phase
        }
        Source if button(world, run, window, Action::TransferSource) => Next,
        Next => {
            if world.resource::<WeightEditor>().session.as_ref().is_none_or(|s| s.transfer_source != Some(0)) {
                return Ok(None);
            }
            if button(world, run, window, Action::Mesh(1)) { Target } else { phase }
        }
        Target => {
            let Some(garment) = current_weights(world) else { return Ok(None) };
            let session = world.resource::<WeightEditor>().session.as_ref().unwrap();
            if session.surface != 1 || session.transfer_source != Some(0) { return Ok(None); }
            if garment.len() != 3 || garment.iter().any(|vertex| vertex.weight(0) != 1.) {
                return Err("传递前的服装没有完全绑定根骨骼".into());
            }
            let proof = run.morph.as_mut().unwrap();
            proof.garment = Some(garment);
            let Some(model) = world.resource::<AnimationEditorState>().sessions.get(&session.key.root.join(&session.key.path))
                else { return Ok(None) };
            proof.history = model.cursor;
            Transfer
        }
        Transfer if button(world, run, window, Action::Transfer) => Transferred,
        Transferred | Undone | Redone => {
            let Some(rows) = current_weights(world) else { return Ok(None) };
            let session = world.resource::<WeightEditor>().session.as_ref().unwrap();
            let proof = run.morph.as_ref().unwrap();
            let Some(model) = world.resource::<AnimationEditorState>().sessions.get(&session.key.root.join(&session.key.path))
                else { return Ok(None) };
            if session.surface != 1 || model.cursor != proof.history + usize::from(phase != Undone) { return Ok(None); }
            if session.drafts[0].weights.as_ref() != proof.body.as_ref().unwrap().as_ref()
                || hash_input(&run.assets, MODEL)? != run.initial_hash { return Err("传递改写了来源草稿或提前落盘".into()); }
            if phase == Undone {
                if rows != *proof.garment.as_ref().unwrap() { return Err("撤销没有恢复整件衣服".into()); }
                Redo
            } else {
                if rows.iter().any(|row| row.weight(FAR) < 0.999) { return Err("服装未全部继承邻近红色三角形的权重".into()); }
                if phase == Transferred {
                    if session.transfer_source != Some(0) { return Err("传递后未保留身体来源".into()); }
                    run.saved = Some(rows);
                    Undo
                } else {
                    if run.saved.as_ref() != Some(&rows) { return Err("重做没有恢复原传递结果".into()); }
                    ShowTransfer
                }
            }
        }
        Undo | Redo | Save => {
            let (action, next) = match phase {
                Undo => (EditorAction::Undo, Undone), Redo => (EditorAction::Redo, Redone), _ => (EditorAction::Save, Saved),
            };
            if click(world, run, window, |button: &SceneEditorActionButton| button.0 == action) { next } else { phase }
        }
        Saved => {
            let Some(hash) = checked_save(world, run, None)? else { return Ok(None) };
            return report(world, run, &hash).map(Some);
        }
        Reopen => {
            if current_weights(world).is_none() { return Ok(None); }
            return report(world, run, &run.initial_hash).map(Some);
        }
        _ => phase,
    };
    if next != phase { run.step = Step::Morph(next); run.changed = Instant::now(); }
    Ok(None)
}
