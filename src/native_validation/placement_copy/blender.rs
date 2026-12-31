//! 两次保存均须在原副本之外产生新模型，并且只有东门实际升高。T1 另核原件、外链和重开。

use super::super::{digest, scene_mesh::verify_blender_saves};
use feathrise_scene_content::authoring_io::safe_content_path;
use serde_json::{Value, json};
use std::{fs, path::Path};

type Gate = [[f32; 3]; 4];

fn vertices(value: &Value) -> Result<Gate, String> {
    let mut points: Gate = serde_json::from_value(value.clone()).map_err(|e| format!("门的四个顶点缺失：{e}"))?;
    // 夹具是四点矩形，坐标和每次抬高的 3/8 均能精确表示，重导时仅允许顶点重排。
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    Ok(points)
}

fn raised(mut points: Gate) -> Gate {
    for i in [1, 3] { points[i][1] += 0.375; }
    points
}

pub(super) fn verify(root: &Path, work: &Path, proof: &Value) -> Result<Value, String> {
    let last = &proof["blender"];
    let first = &last["preview"];
    let source_hash = proof["initial_sha256"].as_str().ok_or("缺少换源时东门副本的摘要")?;
    let (import, screenshots) = verify_blender_saves(&work.join("editor-1"), source_hash, first, last)?;
    let instances = &proof["instances"];
    let original = vertices(&import["positions"])?;
    let preview = raised(original);
    let final_mesh = raised(preview);
    if import["copy"] != proof["destination"] || original != vertices(&instances["vertices"])?
        || final_mesh != vertices(&instances["east"])? || first["history"] != json!([2, 0])
        || last["history"] != json!([3, 0])
    { return Err("东门换源、两次 Blender 回填或西南门原始几何不符".into()); }
    for (receipt, expected) in [(first, preview), (last, final_mesh)] {
        let path = receipt["asset_path"].as_str().ok_or("东门未绑定 Blender 的新模型")?;
        let bytes = fs::read(safe_content_path(&root.join("assets"), path)?).map_err(|e| e.to_string())?;
        if receipt["glb_sha256"] != digest(&bytes) || receipt["glb_sha256"] == source_hash
            || vertices(&receipt["positions"])? != expected || vertices(&receipt["rendered_positions"])? != expected
        { return Err(format!("东门的 Blender 保存与真实图元或落盘模型不符：{path}")); }
    }
    Ok(json!({"stage":"placement_copy_blender_roundtrip","passed":true,"import":import,
        "preview":first["asset_path"],"final":last["asset_path"],"screenshots":screenshots}))
}

#[test]
fn placement_copy_tracks_only_two_upper_vertices_across_reordered_exports() {
    let source = vertices(&json!([[2,3,0],[-2,3,0],[2,-1,0],[-2,-1,0]])).unwrap();
    let second = vertices(&json!([[2,-1,0],[-2,3.75,0],[-2,-1,0],[2,3.75,0]])).unwrap();
    assert_eq!(raised(raised(source)), second);
    assert_ne!(raised(source), second);
}
