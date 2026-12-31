//! 单个屋顶同时供预览、启动和导出核对。只在本轮中性工程开窗前追加，验盘走正式场景读法。

use super::{GRAY, ID, POSITION};
use crate::embedded_viewport::validation::orchestration;
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_PLACEMENTS_FILE_NAME, SceneCatalogAsset, ScenePlacementAssetTarget,
    ScenePlacementsAsset, read_scene_placements,
};
use std::{fs, path::Path};

const FOLDER: &str = "scenes/M1-SAMPLE";

fn placements(assets: &Path) -> Result<ScenePlacementsAsset, String> {
    let catalog: SceneCatalogAsset = serde_json::from_slice(
        &fs::read(assets.join(SCENE_CATALOG_ASSET_PATH)).map_err(|error| error.to_string())?,
    ).map_err(|error| error.to_string())?;
    let scene = catalog.scenes.iter().find(|row| row.id.as_str() == "M1-SAMPLE" && row.folder == FOLDER)
        .ok_or("预览版本验盘缺少 M1-SAMPLE 场景目录项")?;
    // 导出若改用主 GLB，不能把目录里残留的摆放 JSON 当成交付版本。
    let path = scene.placements_path();
    let scene = read_scene_placements(&fs::read(assets.join(&path)).map_err(|error| error.to_string())?, &path)?;
    if scene.scene_id.as_str() != "M1-SAMPLE" { return Err("屋顶摆放不属于验收场景".into()); }
    Ok(scene)
}

pub(crate) fn saved_color(assets: &Path) -> Result<[u8; 3], String> {
    let scene = placements(assets)?;
    let mut roofs = scene.placements.iter().filter(|row| row.id == ID);
    match (roofs.next().map(|row| &row.asset_target), roofs.next()) {
        (Some(ScenePlacementAssetTarget::Cuboid { color_srgb, .. }), None) => Ok(*color_srgb),
        _ => Err("保存或导出内容中缺少唯一的方体屋顶".into()),
    }
}

fn roof(color: [u8; 3]) -> Result<feathrise_scene_content::ScenePlacementRecord, String> {
    serde_json::from_value(serde_json::json!({
        "id":ID, "editor":{"name":"F3 屋顶"}, "translation":POSITION,
        "yaw_degrees":0., "scale":[1.,1.,1.], "height_mode":"fixed_height",
        "asset_target":{"kind":"cuboid","size_mm":[3400,350,2400],"color_srgb":color,
            "roughness_milli":600,"collision":false}
    })).map_err(|error| error.to_string())
}

pub(crate) fn prepare(root: &Path) -> Result<(), String> {
    let project = orchestration::owner(root)?;
    let assets = project.root.join("assets");
    let folder = assets.join(FOLDER);
    orchestration::asset_hashes(&project.root)?;
    let mut scene = placements(&assets)?;
    if folder.join("scene.glb").try_exists().map_err(|error| error.to_string())?
        || scene.placements.len() != 1 || scene.placements[0].id != "sample-model"
    {
        return Err("灰屋顶只能添加到本轮尚未扩展的中性模板工程".into());
    }
    scene.placements.push(roof(GRAY)?);
    let bytes = serde_json::to_vec_pretty(&scene).map_err(|error| error.to_string())?;
    fs::write(folder.join(SCENE_PLACEMENTS_FILE_NAME), bytes).map_err(|error| error.to_string())?;
    if saved_color(&assets)? != GRAY { return Err("初始灰屋顶回读不符".into()); }
    Ok(())
}

#[cfg(test)]
#[test]
fn preview_version_reads_bound_material_and_ignores_hidden_original() {
    use crate::embedded_viewport::validation::roof::{CYAN, RED, visible_roof_rgb};
    use bevy::prelude::*;
    use feathrise_scene::{ScenePlacementInstance, spawn_builtin_placement_visual};
    let mut world = World::new();
    world.init_resource::<Assets<Mesh>>();
    world.init_resource::<Assets<StandardMaterial>>();
    let scene = feathrise_scene_content::SceneId::parse("M1-SAMPLE").unwrap();
    let [original, edited] = [GRAY, RED].map(|color| {
        let record = roof(color).unwrap();
        let root = world.spawn((ScenePlacementInstance::new(&scene, &record), Transform::IDENTITY, Visibility::Inherited)).id();
        assert!(spawn_builtin_placement_visual(&mut world.commands(), root, record.asset_target));
        world.flush();
        world.get::<Children>(root).unwrap()[0]
    });
    world.entity_mut(edited).insert(InheritedVisibility::VISIBLE);
    assert_eq!(visible_roof_rgb(&mut world).unwrap(), RED);
    let handle = world.get::<MeshMaterial3d<StandardMaterial>>(edited).unwrap().0.clone();
    let [r, g, b] = CYAN;
    world.resource_mut::<Assets<StandardMaterial>>().get_mut(&handle).unwrap().base_color = Color::srgb_u8(r, g, b);
    assert_eq!(visible_roof_rgb(&mut world).unwrap(), CYAN, "读取实际网格材质，不能借用红色记录");
    world.entity_mut(original).insert(InheritedVisibility::VISIBLE);
    assert!(visible_roof_rgb(&mut world).is_err(), "同一场景两份屋顶都可见");
}
