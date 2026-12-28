//! 父进程独占本轮夹具，验证真实保存回执和标准 GLB，再移开全部组合输入，启动第二个窗口。
use super::*;
use bevy::{gltf::gltf, prelude::Mat4};
use feathrise_editor_animation::workflow_validation::multi_source::*;
use feathrise_editor_animation_model::data::AnimationDocument;
use fixture::multi_source::{actor, motion};
use std::collections::BTreeMap;

pub(super) fn exercise(
    mut command: Command,
    work: &Path,
    project: &Project,
    assets: &Path,
    mut original: BTreeMap<String, String>,
    proof: &mut Value,
) -> Result<(), String> {
    if !project.name.split_once('-').is_some_and(|(tree, purpose)| !tree.is_empty() && !purpose.is_empty())
        || read_json(&work.join(OWNER))? != owner(project, work)
    {
        return Err("请为当前工作树指定独占工程名，如 aaa-多来源组合验收".into());
    }
    let model = actor();
    write_new(&assets.join(TARGET), &model)?;
    for (name, bytes) in [(SOURCES[0], motion(0)), (SOURCES[1], motion(1)), (BLANK, fixture::blank_scene())] {
        write_new(&assets.join(name), &bytes)?;
        original.insert(name.into(), sha256(&bytes));
    }
    let baseline = sha256(&model);
    proof["inputs"] = json!({"actor":baseline,"actions":SOURCES.map(|name|&original[name])});
    proof["before_sha256"] = json!(original);
    run_window(&command, work, proof)?;
    for image in ["multi-preview.png", "multi-choice.png"] {
        verify_capture(work, proof, image)?;
        if proof["window"]["screenshots"][image]["weapon_cyan_pixels"].as_u64().unwrap_or(0) == 0 {
            return Err(format!("截图 {image} 缺少组合角色的贴图像素"));
        }
    }
    let steps = &proof["window"]["steps"];
    let trial = &steps["preview_first"];
    let shown = &trial["preview"];
    let time = shown["time"].as_f64().ok_or("缺少导入试播的实际发布时间")?;
    let x = shown["x"].as_f64().ok_or("缺少导入试播的实际位移")?;
    if trial["cursor"] != 0 || trial["history"] != 0 || trial["clips"] != 0 || trial["dirty"] != false
        || shown["skin"] != 1 || shown["row"] != 0 || shown["nodes"] != json!([3, 4, 5])
        || !(0.0..=1.0).contains(&time) || x < 0.14 || (x - f64::from(expected(0, time as f32).0.x)).abs() > 1e-5
    {
        return Err("首次试播改写了空动作草稿或目标角色没有实际运动".into());
    }
    let saved = &steps["saved"];
    let export = &steps["export"];
    if steps["import_Cancel"]["cursor"] != 0
        || !steps["import_Cancel"]["status"].as_str().is_some_and(|s| s.contains("导入已取消"))
        || steps["import_Skip"]["cursor"] != 1
        || !steps["import_Skip"]["status"].as_str().is_some_and(|s| s.contains("已跳过全部动作"))
        || steps["plan_First"] != json!({"skin":1,"conflicts":false})
        || steps["plan_Second"] != json!({"skin":1,"conflicts":true})
        || steps["prefill"] != CLIPS[1]
        || steps["unwritten_0"]["cursor"] != 2
        || steps["unwritten_1"]["cursor"] != 2
        || ["unwritten_0", "unwritten_1", "export"].iter().any(|&key| steps[key]["original_sha256"] != baseline)
        || !steps["unwritten_1"]["status"].as_str().is_some_and(|s| s.contains(PROBE))
        || steps["selection_0"] != steps["selection_1"]
        || steps["selection_1"].as_array().map(Vec::len) != Some(6)
        || steps["selection_2"].as_array().map(Vec::len) != Some(5)
        || saved["receipt"] != json!({"Ok":null})
        || saved["cursor"] != 2
        || saved["request"].as_u64().is_none_or(|id| id == 0)
        || saved["publication"].as_u64().is_none_or(|id| id == 0)
        || export["dirty"] != true
        || export["cursor"] != 2
        || export["clips"] != 2
        || export["path"] != json!(assets.join(OUTPUT))
    {
        return Err("映射、冲突、拒绝或原稿／所选保存回执缺失".into());
    }
    for (i, count) in [1, 2, 1].into_iter().enumerate() {
        let undo = &steps[format!("undo_{}", i + 1)];
        let redo = &steps[format!("redo_{}", i + 1)];
        if undo["cursor"] != count - 1
            || redo["cursor"] != count
            || undo["history"] != count
            || redo["history"] != count
            || undo["clips"] != count - 1
            || redo["clips"] != if i == 0 { 1 } else { 2 }
        {
            return Err(format!("第 {} 笔导入未完整撤销和重做", i + 1));
        }
    }
    for (name, digest) in &original {
        if hash(&assets.join(name))? != *digest {
            return Err(format!("非目标文件 {name} 被改动"));
        }
    }
    let output = assets.join(OUTPUT);
    let saved_hash = hash(&assets.join(TARGET))?;
    let output_hash = hash(&output)?;
    if saved_hash == baseline || saved["sha256"] != saved_hash || export["digest"] != output_hash {
        return Err("原稿或所选副本回执不对应实际落盘字节".into());
    }
    let whole = verify_disk(&assets.join(TARGET), false)?;
    let selected = verify_disk(&output, true)?;
    if selected["resources"] != export["resources"] {
        return Err("所选导出资源数与回执不符".into());
    }
    proof["disk"] = json!({"original":whole,"exported":selected,"original_sha256":saved_hash,"exported_sha256":output_hash});
    // 先核对全部归属和基线，再移出两动作及刚保存的原稿。不会处理工程里的其他文件。
    let held = work.join("held");
    fs::create_dir(&held).map_err(|e| e.to_string())?;
    let inputs = [(SOURCES[0], &original[SOURCES[0]]), (SOURCES[1], &original[SOURCES[1]]), (TARGET, &saved_hash)];
    if read_json(&work.join(OWNER))? != owner(project, work)
        || assets != project.root.join("assets")
        || held.canonicalize().ok().as_ref() != Some(&held)
    {
        return Err("移开输入前工程归属发生变化".into());
    }
    for (name, digest) in inputs {
        let path = assets.join(name);
        if path.parent() != Some(assets)
            || path.canonicalize().ok().as_ref() != Some(&path)
            || hash(&path)? != *digest
            || held.join(name).try_exists().map_err(|e| e.to_string())?
        {
            return Err(format!("移开前无法确认 {name} 归属或版本"));
        }
    }
    for (name, _) in inputs {
        fs::rename(assets.join(name), held.join(name)).map_err(|e| e.to_string())?;
    }
    proof["held"] = json!(held);
    let second = work.join("reopen");
    fs::create_dir(&second).map_err(|e| e.to_string())?;
    command.env(CHARACTER, "multi-source-reopen");
    crate::native_validation::isolate_author_command(&mut command, &second)?;
    proof["reopen"] = json!({});
    run_window(&command, &second, &mut proof["reopen"])?;
    let reopened = &proof["reopen"];
    verify_window_pair(proof)?;
    if hash(&output)? != output_hash || verify_disk(&output, true)? != proof["disk"]["exported"] {
        return Err("独立重开改变了输出".into());
    }
    for (name, digest) in inputs {
        if assets.join(name).try_exists().map_err(|e| e.to_string())? || hash(&held.join(name))? != *digest {
            return Err(format!("独立播放期间来源 {name} 发生变化"));
        }
    }
    for (name, digest) in &original {
        if !SOURCES.contains(&name.as_str()) && hash(&assets.join(name))? != *digest {
            return Err(format!("独立播放期间非目标文件 {name} 被改动"));
        }
    }
    for (i, name) in IMAGES.into_iter().enumerate() {
        verify_capture(&second, reopened, name)?;
        let clip = &reopened["window"]["steps"][format!("play_{i}")];
        let number = |key: &str, slot: usize| clip[key][slot].as_f64().ok_or("播放采样缺失");
        let first = number("times", 0)?;
        let last = number("times", 1)?;
        let a = number("x", 0)?;
        let b = number("x", 1)?;
        if reopened["window"]["screenshots"][name]["weapon_cyan_pixels"].as_u64().unwrap_or(0) == 0
            || clip["clip"] != i
            || clip["name"] != CLIPS[i]
            || !(0.0 <= first && first < last && last <= 1.0)
            || (a - b).abs() < 0.019
            || (a - f64::from(expected(i, first as f32).0.x)).abs() > 1e-5
            || (b - f64::from(expected(i, last as f32).0.x)).abs() > 1e-5
        {
            return Err(format!("动作 {i} 未在新进程独立推进"));
        }
    }
    Ok(())
}

fn hash(path: &Path) -> Result<String, String> {
    fs::read(path).map(|bytes| sha256(&bytes)).map_err(|e| format!("读取 {} 失败：{e}", path.display()))
}

/// glTF 标准读取器独立检查网格、图像、蒙皮及真实通道；作者读取器再核对键值、事件和采样。
fn verify_disk(path: &Path, compact: bool) -> Result<Value, String> {
    let doc = AnimationDocument::load(path)?;
    let [root, joint, mesh] = check_model(&doc, 2, compact)?;
    let glb = gltf::Gltf::from_slice(doc.disk_bytes()).map_err(|e| e.to_string())?;
    let scene = glb.default_scene().ok_or("缺少默认场景")?;
    let node = scene.nodes().find(|n| n.index() == mesh).ok_or("所选角色不是可见根节点")?;
    let skin = node.skin().ok_or("角色丢失蒙皮")?;
    let bind = skin.reader(|_| glb.blob.as_deref()).read_inverse_bind_matrices().ok_or("缺少逆绑定矩阵")?;
    let primitive = node.mesh().and_then(|m| m.primitives().next()).ok_or("没有网格图元")?;
    let reader = primitive.reader(|_| glb.blob.as_deref());
    let joints = reader.read_joints(0).ok_or("缺少关节号")?.into_u16();
    let weights = reader.read_weights(0).ok_or("缺少权重")?.into_f32();
    let texture = primitive.material().pbr_metallic_roughness().base_color_texture().ok_or("缺少基础色贴图")?.texture();
    let gltf::image::Source::View { view, .. } = texture.source().source() else {
        return Err("贴图未嵌入".into());
    };
    let image = glb.blob.as_deref().and_then(|bytes| bytes.get(view.offset()..view.offset() + view.length()));
    let names = glb.animations().map(|clip| clip.name().unwrap_or_default()).collect::<Vec<_>>();
    if scene.index() != 0
        || glb.scenes().count() != 1
        || !scene.nodes().any(|n| n.index() == root)
        || !skin.joints().map(|n| n.index()).eq([root, joint])
        || !bind.eq([
            Mat4::IDENTITY.to_cols_array_2d(),
            Mat4::from_translation(Vec3::new(0., -0.65, 0.)).to_cols_array_2d(),
        ])
        || !joints.eq([[0, 0, 0, 0], [0, 0, 0, 0], [1, 0, 0, 0], [1, 0, 0, 0]])
        || !weights.eq([[1., 0., 0., 0.]; 4])
        || !reader.read_indices().ok_or("缺少三角形索引")?.into_u32().eq([0, 1, 2, 0, 2, 3])
        || !reader.read_positions().ok_or("缺少顶点")?.eq([
            [-0.22, 0., 0.],
            [0.22, 0., 0.],
            [0.22, 1.3, 0.],
            [-0.22, 1.3, 0.],
        ])
        || primitive.material().name() != Some("Silk")
        || glb.materials().count() != if compact { 1 } else { 2 }
        || glb.meshes().count() != 1
        || glb.textures().count() != 1
        || glb.images().count() != 1
        || glb.samplers().count() != 1
        || texture.sampler().wrap_s().as_gl_enum() != 33071
        || texture.sampler().wrap_t().as_gl_enum() != 33648
        || image != Some(include_bytes!("../../tests/fixtures/scene/albedo.png").as_slice())
        || names != CLIPS
        || glb.animations().any(|clip| {
            let targets =
                clip.channels().map(|c| (c.target().node().index(), c.target().property())).collect::<Vec<_>>();
            use gltf::animation::Property;
            targets.len() != 2
                || !targets.contains(&(root, Property::Rotation))
                || !targets.contains(&(joint, Property::Translation))
        })
    {
        return Err("标准 GLB 的场景、蒙皮、共享资源、动画目标或几何回读不符".into());
    }
    let report = doc.source_structure().resource_dependencies(&std::sync::atomic::AtomicBool::new(false))?;
    if compact && !report.issues.is_empty() {
        return Err("副本含未选坏材质或遗漏资源引用".into());
    }
    if !compact && doc.source_structure().json()["materials"][1]["extensions"][PROBE]["texture"] != 0 {
        return Err("保存原件丢失了未选材质的扩展".into());
    }
    let resources = report.resources.len();
    Ok(json!({"resources":resources,"mesh":mesh,"skin":skin.index(),"joints":[root,joint],"names":names}))
}

#[cfg(test)]
#[test]
fn multi_source_fixture_distinguishes_the_two_rigs_and_directions() {
    let document = AnimationDocument::from_glb_bytes(Path::new(TARGET), actor()).unwrap();
    assert_eq!(check_model(&document, 0, false).unwrap(), [3, 4, 5]);
    let source = document.source_structure().json();
    assert_eq!(source["materials"][1]["extensions"][PROBE]["texture"], 0);
    for (index, path) in SOURCES.into_iter().enumerate() {
        let action = AnimationDocument::from_glb_bytes(Path::new(path), motion(index)).unwrap();
        let clip = &action.clips[0];
        assert_eq!(clip.name, CLIPS[0]);
        check_tracks(clip, index, 0, 1).unwrap();
        assert!(check_tracks(clip, 1 - index, 0, 1).is_err());
        assert!(check_tracks(clip, index, 1, 0).is_err());
    }
}
