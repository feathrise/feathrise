//! 复用场景树的三份同源实例。父进程独立验证原件、外链和主场景的实际层级，再启动新作者进程。

use super::{fixture, json, Path, Value};
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementsAsset};

#[cfg(windows)]
mod blender;

pub(super) const MODE: &str = "placement-copy";
const EAST: &str = "sample-model";
const SOURCE: &str = "scene/probe.glb";
const NAMED_GATE: &str = "scene/Tree #1.glb";
const CONTROLLER: &str = "scene/gate.animation_controller.json";
const GATES: [(&str, &str); 3] = [(EAST, "东门"), ("scene-tree-group-0", "西门"), ("scene-tree-group-1", "南门")];

pub(super) fn with_blender() -> bool {
    std::env::var("FEATHRISE_PLACEMENT_COPY_BLENDER").as_deref() == Ok("1")
}

fn with_direct() -> bool {
    std::env::var("FEATHRISE_PLACEMENT_COPY_DIRECT").as_deref() == Ok("1")
}

/// 普通副本专项验证文件名中的 #，直接编辑和 Blender 往返保留原探针路径。
pub(super) fn gate_source() -> &'static str {
    if with_direct() || with_blender() { SOURCE } else { NAMED_GATE }
}

pub(super) fn gate_model(assets: &Path, bytes: &[u8], blender: bool) -> Result<Vec<u8>, String> {
    let mut glb = bevy::gltf::gltf::Glb::from_slice(bytes).map_err(|e| e.to_string())?;
    let mut doc: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
    if blender {
        // 原件保护只允许在内嵌 BIN 上合并网格改动。回传件会换目录，贴图也必须随模型带走。
        fixture::embed_probe_image(&mut glb, &mut doc)?;
    } else {
        // T1 保留相邻图片并把几何也做成外链，漏报任一项均不能通过。
        fixture::write_new(&assets.join("scene/gate.bin"), &glb.bin.take().ok_or("探针缺少几何")?)?;
        doc["buffers"][0]["uri"] = json!("gate.bin");
    }
    doc["nodes"][0]["name"] = json!("NativeAnimation");
    glb.json = serde_json::to_vec(&doc).map_err(|e| e.to_string())?.into();
    glb.to_vec().map_err(|e| e.to_string())
}

pub(super) fn prepare_gates(assets: &Path, scene: &mut ScenePlacementsAsset) -> Result<(), String> {
    let controller = json!({"schema_version":1, "parameters":[], "layers":[{
        "kind":"base", "initial":"move", "transitions":[], "states":[{
            "id":"move", "name":"开门", "looping":true, "mask":"full_body", "position":[0,0],
            "clip":{"path":"scene/animation.glb", "name":"中性平移动画"}
        }]
    }]});
    fixture::write_new(&assets.join(CONTROLLER), controller.to_string().as_bytes())?;
    let source = gate_source();
    for (i, (id, name)) in GATES.into_iter().enumerate() {
        let gate = scene.placements.iter_mut().find(|r| r.id == id && r.asset_path == SOURCE)
            .ok_or_else(|| format!("三门夹具缺少 {id}"))?;
        gate.asset_path = source.into();
        let editor = std::sync::Arc::make_mut(&mut gate.editor);
        editor.name = name.into();
        editor.components.insert("validation.chest".into(), json!({"coins": 10 + i}));
        if id == EAST {
            gate.asset_target = ScenePlacementAssetTarget::Scene {
                collision: true, animation_controller: Some(CONTROLLER.into()),
            };
        }
    }
    Ok(())
}

fn gate_index(doc: &Value) -> Result<usize, String> {
    doc["nodes"].as_array().and_then(|nodes| nodes.iter().position(|v| v["extras"]["feathrise_id"] == EAST))
        .ok_or_else(|| "主场景缺少东门".into())
}

pub(super) fn attach_parent(doc: &mut Value) -> Result<(), String> {
    // 真实 GLB 父级带非零位移，不能只核对逻辑文件夹或拿相同的世界位置冒充层级保留。
    let child = gate_index(doc)?;
    let nodes = doc["nodes"].as_array_mut().ok_or("缺少节点")?;
    let parent = nodes.len();
    nodes.push(json!({"name":"门楼", "translation":[2,0,0], "children":[child]}));
    let roots = doc["scenes"][0]["nodes"].as_array_mut().ok_or("缺少场景根")?;
    *roots.iter_mut().find(|value| value.as_u64() == Some(child as u64)).ok_or("东门不是原根节点")? = json!(parent);
    Ok(())
}

fn parent_binding(bytes: &[u8]) -> Result<Value, String> {
    let glb = bevy::gltf::gltf::Glb::from_slice(bytes).map_err(|e| e.to_string())?;
    let doc: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
    let child = gate_index(&doc)?;
    let (parent, node) = doc["nodes"].as_array().ok_or("没有主场景节点")?.iter().enumerate()
        .find(|(_, n)| n["name"] == "门楼" && n["children"] == json!([child])).ok_or("东门丢失原父级")?;
    Ok(json!({"child":child, "parent":parent, "parent_translation":node["translation"]}))
}

fn compare_scene(before: &[u8], saved: &[u8], source: &str, copy: &str) -> Result<Value, String> {
    use feathrise_scene_content::read_scene_placements;
    let mut expected = read_scene_placements(before, fixture::SAMPLE_SCENE_GLB)?;
    let actual = read_scene_placements(saved, fixture::SAMPLE_SCENE_GLB)?;
    let east = expected.placements.iter_mut().find(|r| r.id == EAST).ok_or("原件缺少东门")?;
    if east.asset_path != source || copy == source || copy.is_empty() {
        return Err("东门没有独立的目标文件".into());
    }
    east.asset_path = copy.into();
    let binding = parent_binding(saved)?;
    if expected.placements != actual.placements || binding != parent_binding(before)? {
        return Err("换源改变了东门以外的摆放、层级、变换、组件、碰撞或动画绑定".into());
    }
    Ok(binding)
}

fn summary_matches(value: &Value, path: &str, applied: bool) -> bool {
    use feathrise_editor_ui::localization::EditorLocale::{Chinese, English};
    let Some(text) = value.as_str() else { return false; };
    let mut lines = text.lines();
    if lines.next() != Some(path) { return false; }
    let has = |key: &str| lines.clone().any(|line| [Chinese, English].iter().any(|locale| line == locale.text(key)));
    has("placement.copy.done") == applied && has("placement.copy.range") != applied
}

fn cancelled_absent(assets: &Path, cancelled: &str, copy: &str) -> Result<bool, String> {
    // 每轮预览各自分配新目标。取消路径须仍未占用，断开的链接也不能算不存在。
    let path = feathrise_scene_content::authoring_io::safe_content_path(assets, cancelled)?;
    Ok(cancelled != copy && matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
}

#[test]
fn placement_copy_checks_cancelled_target_and_localized_summary_after_undo_or_save() {
    use feathrise_editor_ui::localization::EditorLocale::{Chinese, English};
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scene");
    let cancelled = "probe_copy_cancelled.glb";
    assert!(cancelled_absent(&assets, cancelled, "probe_copy_retry.glb").unwrap());
    assert!(!cancelled_absent(&assets, cancelled, cancelled).unwrap());
    assert!(!cancelled_absent(&assets, "probe.glb", cancelled).unwrap());
    for locale in [Chinese, English] {
        let done = json!(format!("{SOURCE}\n{}", locale.text("placement.copy.done")));
        let idle = json!(format!("{SOURCE}\n{}", locale.text("placement.copy.range")));
        assert!(summary_matches(&done, SOURCE, true));
        assert!(!summary_matches(&done, SOURCE, false));
        assert!(summary_matches(&idle, SOURCE, false));
        assert!(!summary_matches(&idle, SOURCE, true));
        assert!(!summary_matches(&idle, cancelled, false));
    }
}

#[test]
fn placement_copy_preserves_parent_and_rejects_changes_to_another_gate() {
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, read_scene_placements, write_scene_placements_glb};
    let path = fixture::SAMPLE_SCENE_GLB;
    let mut scene: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"M1-SAMPLE",
        "placements":GATES.map(|(id, _)| json!({
            "id":id,"asset_path":NAMED_GATE,"translation":[5,0,0],"yaw_degrees":0,"scale":[1,1,1]
        }))
    })).unwrap();
    scene.placements[0].asset_target = ScenePlacementAssetTarget::Scene {
        collision: true, animation_controller: Some(CONTROLLER.into()),
    };
    let bytes = write_scene_placements_glb(&scene, path, None).unwrap();
    let mut glb = bevy::gltf::gltf::Glb::from_slice(&bytes).unwrap();
    let mut doc: Value = serde_json::from_slice(&glb.json).unwrap();
    attach_parent(&mut doc).unwrap();
    glb.json = serde_json::to_vec(&doc).unwrap().into();
    let before = glb.to_vec().unwrap();
    // 按正式加载后的世界变换编辑，以免把父级位移又加到局部坐标上。
    let mut draft = read_scene_placements(&before, path).unwrap();
    let copy = "scene/Tree #1_copy_12345678.glb";
    draft.placements.iter_mut().find(|r| r.id == EAST).unwrap().asset_path = copy.into();
    let saved = write_scene_placements_glb(&draft, path, Some(&before)).unwrap();
    compare_scene(&before, &saved, NAMED_GATE, copy).unwrap();
    assert!(compare_scene(&before, &saved, "scene/Tree ", copy).is_err());
    draft.placements.iter_mut().find(|r| r.id != EAST).unwrap().asset_path = copy.into();
    let wrong = write_scene_placements_glb(&draft, path, Some(&before)).unwrap();
    assert!(compare_scene(&before, &wrong, NAMED_GATE, copy).is_err());
}

/// 夹具的零号节点没有初始 TRS。只允许数字框写入的平移和原写入器补齐的单位旋转、缩放。
#[cfg(windows)]
fn check_direct_model(source: &[u8], edited: &[u8]) -> Result<(), String> {
    let document = |bytes: &[u8]| -> Result<Value, String> {
        let glb = bevy::gltf::gltf::Glb::from_slice(bytes).map_err(|e| e.to_string())?;
        if glb.bin.is_some() { return Err("东门外链缓冲被改成内嵌数据".into()); }
        serde_json::from_slice(&glb.json).map_err(|e| e.to_string())
    };
    let mut expected = document(source)?;
    let actual = document(edited)?;
    let node = &mut expected["nodes"][0];
    node["translation"] = json!([0.625, 0., 0.]);
    node["rotation"] = json!([0., 0., 0., 1.]);
    node["scale"] = json!([1., 1., 1.]);
    if expected != actual { return Err("东门副本的静置坐标、动画目标、几何、材质或外链不符合单字段编辑".into()); }
    Ok(())
}

/// 三种工况共用最终保存清单。仅直接编辑会随场景保存东门副本，创建与 Blender 发布的原件均不得重写。
#[cfg(windows)]
fn check_targets(save: &Value, assets: &Path, edited_copy: Option<&str>, protected: &[&str]) -> Result<(), String> {
    use feathrise_scene_content::authoring_io::asset_path_collision_key as key;
    let rows = save["save_files"].as_array().ok_or("缺少本次保存的逐项回执")?;
    let revision = save["author_revision_after"].as_u64().ok_or("缺少最终保存的草稿版本")?;
    let ticket = rows.first().and_then(|row| row["ticket"].as_u64()).filter(|&t| t != 0).ok_or("缺少场景保存票据")?;
    let mut expected = std::iter::once(fixture::SAMPLE_SCENE_GLB).chain(edited_copy)
        .map(|p| key(&assets.join(p))).collect::<std::collections::BTreeSet<_>>();
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        let path = Path::new(row["target"].as_str().ok_or("保存回执缺少目标文件")?);
        let target = key(path);
        if !path.is_absolute() || !seen.insert(target.clone()) || protected.iter().any(|p| target == key(&assets.join(p))) {
            return Err(format!("保存目标重复、路径无效或触及原件及共享外链：{row}"));
        }
        if row["kind"] != "Scene" || row["operation"] != "Write" || row["ticket"] != ticket
            || row["revision"] != revision || !matches!(row["state"].as_str(), Some("Written" | "Unchanged")) {
            return Err(format!("保存清单不属于同一场景事务或尚未采用：{row}"));
        }
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
            && (!expected.remove(&target) || row["state"] != "Written") {
            return Err(format!("GLB 目标越界或未写入：{row}"));
        }
    }
    if !expected.is_empty() { return Err(format!("清单未写入预期 GLB：{expected:?}")); }
    Ok(())
}

#[cfg(windows)]
#[test]
fn placement_copy_direct_rejects_old_duplicate_unadopted_and_shared_writes() {
    let root = Path::new(r"C:\T1\assets");
    let copy = "scene/east.glb";
    let row = |p: &str| json!({"target":root.join(p),"revision":4,"ticket":7,
        "kind":"Scene","operation":"Write","state":"Written"});
    let mut save = json!({"author_revision_after":4,"save_files":[row(fixture::SAMPLE_SCENE_GLB),
        row("scenes/M1-SAMPLE/scene.json")]});
    let protected = [SOURCE, "scene/gate.bin"];
    check_targets(&save, root, None, &protected).unwrap();
    let check = |s: &Value| check_targets(s, root, Some(copy), &protected);
    assert!(check(&save).is_err());
    save["save_files"].as_array_mut().unwrap().insert(0, row(copy));
    assert!(check_targets(&save, root, None, &protected).is_err());
    check(&save).unwrap();
    for (field, wrong) in [("revision", json!(3)), ("ticket", json!(6)), ("state", json!("PendingAdoption"))] {
        let mut bad = save.clone();
        bad["save_files"][0][field] = wrong;
        assert!(check(&bad).is_err());
    }
    for extra in [copy, "SCENE/East.GLB", SOURCE, "scene/gate.bin", "elsewhere/extra.glb", "scene/extra.GlB"] {
        let mut bad = save.clone();
        bad["save_files"].as_array_mut().unwrap().push(row(extra));
        assert!(check(&bad).is_err());
    }
}

#[cfg(windows)]
pub(super) fn run(root: &Path, work: &Path, target: &Path, control: &super::BuildControl, steps: &mut Vec<Value>) -> Result<(), String> {
    use super::{digest, read_author_screenshot, reopen_tree, save_scene_tree};
    use feathrise_scene_content::authoring_io::safe_content_path;
    let direct = with_direct();
    if direct && with_blender() { return Err("请分开运行东门副本的直接编辑与 Blender 往返验收".into()); }
    let assets = root.join("assets");
    let read = |path: &str| std::fs::read(safe_content_path(&assets, path)?).map_err(|e| format!("{path}：{e}"));
    let before = read(fixture::SAMPLE_SCENE_GLB)?;
    let source = gate_source();
    let mut protected = vec![SOURCE, "scene/albedo.png", CONTROLLER, "scene/animation.glb"];
    if source != SOURCE { protected.push(source); }
    if !with_blender() { protected.push("scene/gate.bin"); }
    let hashes = || protected.iter().map(|path| Ok((*path, digest(&read(path)?))))
        .collect::<Result<std::collections::BTreeMap<_, _>, String>>();
    let original = hashes()?;
    let output = work.join("editor-1");
    let (_, first) = save_scene_tree(root, target, &output, control, MODE)?;
    let proof = &first["author_save"]["scene_tree"]["startup"]["placement_copy"];
    let copy = proof["destination"].as_str().ok_or("缺少副本路径")?;
    let cancelled = proof["cancelled"].as_str().ok_or("缺少取消时的预览路径")?;
    let saved = read(fixture::SAMPLE_SCENE_GLB)?;
    let active = if with_blender() {
        proof["blender"]["asset_path"].as_str().ok_or("Blender 未返回最终东门来源")?
    } else { copy };
    if protected.contains(&copy) || protected.contains(&active) {
        return Err("东门目标仍指向样例原件或共享外链".into());
    }
    let binding = compare_scene(&before, &saved, source, active)?;
    let bytes = read(copy)?;
    let final_copy = digest(&bytes);
    if direct {
        let edit = &proof["direct"];
        if edit["source_x"] != 0.625 || edit["history"] != json!([2,0])
            || edit["before_save"] != original[source] || edit["revision"] != first["author_save"]["author_revision_after"]
            || final_copy == original[source] {
            return Err(format!("东门副本直接编辑、保存前原字节或历史回执不符：{edit}"));
        }
        check_direct_model(&read(source)?, &bytes)?;
    }
    check_targets(&first["author_save"], &assets, direct.then_some(copy), &protected)?;
    if !cancelled_absent(&assets, cancelled, copy)? || !proof["conflict"].as_str().is_some_and(|s| !s.is_empty())
        || proof["history"] != json!([[1,0],[0,1],[1,0]]) || proof["before_save"] != digest(&before)
        || hashes()? != original || proof["initial_sha256"] != original[source]
        || (!direct && final_copy != original[source]) || !summary_matches(&proof["saved_summary"], active, false)
        || !summary_matches(&proof["summaries"][0], copy, true)
        || !summary_matches(&proof["summaries"][1], source, false)
        || !summary_matches(&proof["summaries"][2], copy, true)
    { return Err(format!("东门取消、目标冲突、撤销重做、独立副本或原件字节不符：{proof}")); }
    let users = read_author_screenshot(&output.join("placement-users.png"))?;
    let shot = &proof["users"]["screenshot"];
    if users["sha256"] != shot["sha256"] || shot["field_foreground_pixels"].as_u64().is_none() {
        return Err("三门引用截图不符或缺少控制器绑定的可见文字证据".into());
    }
    let conflict = read_author_screenshot(&output.join("placement-conflict.png"))?;
    if conflict["sha256"] != proof["conflict_screenshot"]["sha256"] {
        return Err("冲突回执与实际截图不符".into());
    }
    let mut shots = Vec::new();
    for name in ["zh-wide", "en-wide", "en-narrow", "zh-narrow"] {
        shots.push(read_author_screenshot(&output.join(format!("placement-copy-{name}.png")))?);
    }
    if shots[0]["width"].as_u64() <= shots[3]["width"].as_u64() || shots[1]["width"].as_u64() <= shots[2]["width"].as_u64() {
        return Err("中英文没有各自的宽窄窗口截图".into());
    }
    let stage = if direct { "edit_east_gate_copy" } else { "copy_east_gate_only" };
    steps.push(json!({"stage":stage,"passed":true,"report":first,"copy_sha256":final_copy,
        "parent_binding":binding,"protected":original,"saved_sha256":digest(&saved),"screenshots":shots}));
    let output = work.join("editor-2");
    let second = reopen_tree(root, target, &output, control, Some(MODE))?;
    if direct && second["current_author_document"]["reopened_source_node"]["source_translations"]
        != json!([[0.625,0.,0.],[0.,0.,0.],[0.,0.,0.]]) {
        return Err("重开后的三门活动实例没有分别采用东门副本和另外两门的原始静置坐标".into());
    }
    if second["process_id"] == first["process_id"] || second["author_save_requested"] != false
        || second["current_author_document"]["reopened_source_node"]["instances"] != proof["instances"]
        || !summary_matches(&second["current_author_document"]["reopened_source_node"]["summary"], active, false)
        || !cancelled_absent(&assets, cancelled, copy)?
        || read(fixture::SAMPLE_SCENE_GLB)? != saved || hashes()? != original || digest(&read(copy)?) != final_copy
    { return Err("重开时三门的实际来源、绑定、显示结果或磁盘内容不符".into()); }
    if with_blender() { steps.push(blender::verify(root, work, proof)?); }
    steps.push(json!({"stage":"reopen_three_gates","passed":true,"report":second,
        "screenshot":read_author_screenshot(&output.join("native-editor.png"))?}));
    Ok(())
}
