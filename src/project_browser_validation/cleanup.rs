//! 父进程从普通保存、已清理原件和所选副本独立解析 GLB，核对真实字节与两次编辑器回执。
use super::*;
use bevy::gltf::gltf::{Gltf, image::Source};
use std::collections::BTreeMap;

const COPY: &str = "roles/nested/z-author_所选.glb";

fn read(path: &Path) -> Result<(Gltf, String), String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let model = Gltf::from_slice(&bytes).map_err(|e| format!("{} {e}", path.display()))?;
    Ok((model, sha256(&bytes)))
}

/// 从实际对象沿图元到图像检查所有索引。副本会重新收集所需的单个采样器，整文件清理则保留原采样器表。
fn image(model: &Gltf, index: usize, sampler: usize) -> Result<&[u8], String> {
    let node = model.nodes().find(|n| n.name() == Some("StaticMesh")).ok_or("缺少原对象")?;
    let mesh = node.mesh().filter(|m| m.index() == index).ok_or("原网格序号异常")?;
    let material = mesh.primitives().next().ok_or("缺少原图元")?.material();
    let texture = material.pbr_metallic_roughness().base_color_texture().ok_or("丢失基础色纹理")?.texture();
    let image = texture.source();
    if material.index() != Some(index) || material.name() != Some("保留材质")
        || texture.index() != index || image.index() != index || texture.sampler().index() != Some(sampler)
        || image.name() != Some("共用图像")
    {
        return Err("基础色材质、图像或采样器身份错误".into());
    }
    let Source::View { view, mime_type:"image/png" } = image.source() else {
        return Err("贴图未以内嵌 PNG 保存".into());
    };
    model.blob.as_deref().and_then(|b| b.get(view.offset()..view.offset()+view.length()))
        .ok_or_else(|| "图像越界".into())
}

pub(super) fn verify(
    mut command: Command, work: &Path, assets: &Path, original: BTreeMap<String, String>, proof: &mut Value,
) -> Result<(), String> {
    for screen in ["cleanup-preview.png", "cleanup-remap.png", "cleanup-cancel.png", "cleanup-applied.png", "standalone-glb-cuboid.png"] {
        verify_capture(work, proof, screen)?;
    }
    let steps = &proof["window"]["steps"];
    let baseline = &steps["cleanup_before"];
    let applied = &steps["cleanup_applied"];
    let undo = &steps["cleanup_undo"];
    let stored = &steps["cleanup_saved"];
    let cursor = baseline["cursor"].as_u64().ok_or("缺少清理前的历史位置")?;
    if steps["cleanup_ordinary_save"] != json!({"Ok":null}) || steps["cleanup_cancel"] != *baseline
        || baseline["dirty"] != false || applied["cursor"] != cursor + 1 || applied["dirty"] != true
        || undo["cursor"] != cursor || undo["dirty"] != false || undo["counts"] != baseline["counts"]
        || steps["cleanup_redo"] != *applied || stored["save"] != json!({"Ok":null})
        || stored["counts"] != applied["counts"] || stored["dirty"] != false || stored["cursor"] != cursor + 1
        || steps["cleanup_copy"].as_str().is_none_or(|s| !s.contains("z-author_所选.glb"))
    {
        return Err("普通保存、所选副本、取消、整笔撤销重做或保存回执不完整".into());
    }
    let target = assets.join(fixture::AUTHOR);
    let copy = assets.join(COPY);
    let detached = work.join("selected.glb");
    if copy.canonicalize().ok().as_ref() != Some(&copy) || detached.exists()
        || target.canonicalize().ok().as_ref() != Some(&target)
    {
        return Err("清理验收文件不在本轮独占路径中".into());
    }
    let (before, ordinary) = read(&work.join("ordinary.glb"))?;
    let (after, saved) = read(&target)?;
    let (excerpt, selected) = read(&copy)?;
    let counts = |g: &Gltf| [g.meshes().count(), g.materials().count(), g.textures().count(), g.images().count()];
    let cube = |g: &Gltf| g.nodes().find(|n| n.name() == Some("立方体")).and_then(|n| n.mesh()).map(|m| m.index());
    let material = before.materials().next().ok_or("普通保存擅自清理材质库")?;
    if steps["cleanup_before_save_sha256"] != ordinary || ordinary == saved || ordinary == original[fixture::AUTHOR]
        || baseline["counts"] != json!(counts(&before)) || stored["counts"] != json!(counts(&after))
        || counts(&before) != counts(&after).map(|n| n + 1) || counts(&excerpt) != [1; 4]
        || material.name() != Some("旧材质") || material.emissive_texture().is_none_or(|v| v.texture().index() != 1)
        || cube(&before) != Some(2) || cube(&after) != Some(1) || before.blob != after.blob
        || before.samplers().count() != after.samplers().count()
        || image(&before, 1, 1)? != include_bytes!("../../tests/fixtures/scene/albedo.png")
        || image(&before, 1, 1)? != image(&after, 0, 1)? || image(&before, 1, 1)? != image(&excerpt, 0, 0)?
    {
        return Err("实际落盘与窗口回执不符，或清理、另存出现引用串号和图像变化".into());
    }
    // 仅移出本进程刚核对过的所选副本。普通保存样本已经在工程外，第二个进程只打开原件。
    fs::rename(&copy, &detached).map_err(|e| e.to_string())?;
    proof["before_sha256"] = json!(original);
    proof["cleanup_sha256"] = json!({"ordinary":ordinary,"cleaned":saved,"selected":selected});
    reopen(&mut command, work, proof, "cleanup-reopen")?;
    let second = &proof["reopen"]["window"]["steps"];
    if second["cleanup_reopen"]["counts"] != proof["window"]["steps"]["cleanup_saved"]["counts"]
        || second["cleanup_reopen"]["cursor"] != 0 || second["cleanup_reopen"]["dirty"] != false
        || second["cleanup_empty"].as_str().is_none_or(str::is_empty) || copy.exists()
        || read(&detached)?.1 != selected
    {
        return Err("独立进程的资源数量、空报告或所选文件隔离不符".into());
    }
    for (path, initial) in &original {
        let expected = if path == fixture::AUTHOR { &saved } else { initial };
        let bytes = fs::read(assets.join(path)).map_err(|e| e.to_string())?;
        if sha256(&bytes) != *expected { return Err(format!("独立重开后资产意外变化 {path}")); }
    }
    Ok(())
}
