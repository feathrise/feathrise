//! 只对本轮新建、归属已确认的工程执行移源和二次启动。
use super::*;
use bevy::gltf::gltf::Gltf;
use feathrise_editor_animation_model::data::AnimationDocument;

const SOURCE: &str = "长剑与剑鞘.glb";
const EMPTY: &str = "空白.glb";
const TARGET: &str = "侠客.glb";

pub(super) fn exercise(mut command:Command, work:&Path, project:&Project, assets:&Path,
    mut original:std::collections::BTreeMap<String,String>, proof:&mut Value) -> Result<(), String> {
    let bytes = fixture::weapon_pair();
    let source = assets.join(SOURCE);
    let target = assets.join(TARGET);
    let blank = fixture::blank_scene();
    let actor = fixture::model(true, true);
    write_new(&source, &bytes)?;
    write_new(&assets.join(EMPTY), &blank)?;
    write_new(&target, &actor)?;
    original.insert(SOURCE.into(), sha256(&bytes));
    original.insert(EMPTY.into(), sha256(&blank));
    run_window(&command, work, proof)?;
    for image in ["objects-empty.png", "objects-actor.png", "objects-drawn.png"] { verify_capture(work, proof, image)?; }
    let steps = &proof["window"]["steps"];
    let rejected = &steps["objects_rejected"];
    if rejected["target_cursor"] != 0 || rejected["source_cursor"] != 0 || rejected["nodes"] != 0
        || !rejected["reason"].as_str().is_some_and(|message|
            message.contains("animations[0]") && message.contains("nodes[1]")) {
        return Err("只选长剑时缺少拆轨拒绝原因和原草稿回执".into());
    }
    if steps["objects_saved"] != json!({"Ok":null}) || steps["objects_undo"] != 0
        || steps["objects_redo"] != 1 || steps["objects_drag"] != 1 || steps["source_cursor"] != 0
        || steps["objects_publication"].as_u64().is_none_or(|n| n == 0)
    { return Err("模型复制缺少原始撤销、重做、来源或保存发布回执".into()); }
    let hash = |file:&Path| fs::read(file).map(|b| sha256(&b)).map_err(|e| e.to_string());
    for (file, expected) in &original {
        if hash(&assets.join(file))? != *expected { return Err(format!("复制改动了非目标文件 {file}")); }
    }
    let saved = hash(&target)?;
    if saved == sha256(&actor) { return Err("目标没有保存复制结果".into()); }
    if steps["objects_adopted"]["request"].as_u64().is_none()
        || steps["objects_adopted"]["sha256"].as_str() != Some(saved.as_str()) {
        return Err("磁盘角色与已采用保存回执的 GLB 字节不符".into());
    }
    let nodes = verify_disk(&target, &bytes)?;
    verify_playback(steps, nodes)?;
    let held = work.join("移出资产根的武器.glb");
    if source.canonicalize().ok().as_ref() != Some(&source) || source.parent() != Some(assets)
        || read_json(&work.join(OWNER))? != owner(project, work) || held.exists()
        || fs::read(&source).map_err(|e| e.to_string())? != bytes
    { return Err("移开来源前无法确认夹具归属".into()); }
    fs::rename(&source, &held).map_err(|e| e.to_string())?;
    let output = work.join("reopen");
    fs::create_dir(&output).map_err(|e| e.to_string())?;
    command.env(CHARACTER, "object-copy-reopen");
    crate::native_validation::isolate_author_command(&mut command, &output)?;
    proof["reopen"] = json!({});
    run_window(&command, &output, &mut proof["reopen"])?;
    verify_window_pair(proof)?;
    verify_capture(&output, &proof["reopen"], "objects-reopened.png")?;
    verify_capture(&output, &proof["reopen"], "objects-drawn.png")?;
    if source.exists() || hash(&held)? != original[SOURCE] || hash(&target)? != saved
        || proof["reopen"]["window"]["steps"]["objects_reopened"] != json!(["夹具动作","拔剑"])
    { return Err("移源重开没有保留独立的角色与武器动作".into()); }
    verify_playback(&proof["reopen"]["window"]["steps"], verify_disk(&target, &bytes)?)?;
    proof["object_copy"] = json!({"before":sha256(&actor),"saved":saved,"source":original[SOURCE],"held":held});
    Ok(())
}

/// 两次窗口的树行选择要能在实际落盘的 Scene0 找到。另核对两个播放帧中两件武器的运动方向。
fn verify_playback(steps: &Value, nodes: [usize; 2]) -> Result<(), String> {
    for (i, name) in ["长剑", "剑鞘"].into_iter().enumerate() {
        let selected = &steps[format!("objects_pick_{i}")];
        if selected["name"] != name || selected["node"].as_u64() != Some(nodes[i] as u64) {
            return Err(format!("窗口选择的{name}与磁盘 Scene0 节点不符"));
        }
    }
    let mut previous = [0.0, 0.2, 0.2];
    for step in ["objects_first", "objects_moving", "objects_end"] {
        let frame = &steps[step];
        let [Some(t), Some(sword), Some(sheath)] = [
            frame["time"].as_f64(), frame["sword"][1].as_f64(), frame["sheath"][1].as_f64(),
        ] else { return Err(format!("缺少 {step} 的前台动画帧")); };
        if t <= previous[0] || t > 1.0 || sword <= previous[1] || sheath >= previous[2]
            || (sword - (0.2 + 0.7 * t)).abs() > 1e-5 || (sheath - (0.2 - 0.1 * t)).abs() > 1e-5 {
            return Err(format!("{step} 的武器动画未分别推进或出现串绑"));
        }
        previous = [t, sword, sheath];
    }
    if previous[0] != 1.0 { return Err("拔剑动作未到达末帧".into()); }
    Ok(())
}

fn verify_disk(path:&Path, original:&[u8]) -> Result<[usize; 2],String> {
    let glb = Gltf::open(path).map_err(|e| e.to_string())?;
    let from = Gltf::from_slice(original).map_err(|e| e.to_string())?;
    let root = glb.scenes().next().ok_or("目标缺少 Scene0")?;
    let sword = root.nodes().find(|n| n.name()==Some("长剑")).ok_or("Scene0 缺少长剑")?;
    let sheath = root.nodes().find(|n| n.name()==Some("剑鞘")).ok_or("Scene0 缺少剑鞘")?;
    let mesh = sword.mesh().ok_or("长剑缺少网格")?;
    let primitive = mesh.primitives().next().ok_or("长剑缺少图元")?;
    let vertices = primitive.reader(|_| glb.blob.as_deref()).read_positions().ok_or("缺少顶点")?.collect::<Vec<_>>();
    let source = from.meshes().next().and_then(|m| m.primitives().next()).ok_or("来源缺少图元")?;
    let positions = source.reader(|_| from.blob.as_deref()).read_positions().ok_or("来源缺少顶点")?.collect::<Vec<_>>();
    let texture = primitive.material().pbr_metallic_roughness().base_color_texture().ok_or("缺少青钢贴图")?.texture();
    let bevy::gltf::gltf::image::Source::View { view, .. } = texture.source().source()
        else { return Err("纹理仍然引用外部文件".into()); };
    let image = glb.blob.as_deref().and_then(|data| data.get(view.offset()..view.offset()+view.length()));
    let doc = AnimationDocument::load(path)?;
    let clips = &doc.clips;
    if glb.default_scene().map(|s|s.index()) != Some(1) || glb.meshes().count()!=2 || glb.materials().count()!=2
        || glb.textures().count()!=1 || glb.images().count()!=1 || glb.samplers().count()!=1
        || sheath.mesh().map(|m|m.index())!=Some(mesh.index()) || vertices!=positions
        || sheath.transform().decomposed().2 != [1.2,0.9,1.]
        || !sword.children().any(|n|n.name()==Some("剑穗") && n.transform().decomposed().0==[0.,1.,0.])
        || image != Some(include_bytes!("../../tests/fixtures/scene/albedo.png").as_slice())
        || texture.sampler().wrap_s().as_gl_enum()!=33071 || texture.sampler().wrap_t().as_gl_enum()!=33648
        || clips.len()!=2 || clips[0].name!="夹具动作" || clips[1].name!="拔剑"
        || clips[1].events.first().is_none_or(|e|e.name!="出鞘")
        || !clips[1].channels.iter().any(|c|c.node==sword.index() && c.sample(1.)==[0.45,0.9,0.])
        || !clips[1].channels.iter().any(|c|c.node==sheath.index() && c.sample(1.)==[0.61,0.1,0.])
    { return Err("磁盘几何、共享资源、场景、变换或动作与来源不一致".into()); }
    Ok([sword.index(), sheath.index()])
}
