//! 在独占示例地形构造两个同预设地表作者层，并独立核对由树菜单新建的植被层。

use feathrise_editor_assets::ktx2::{self, Rgba8ArrayKind};
use feathrise_scene_content::*;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    serde_json::from_slice(&fs::read(path).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|error| format!("{}：{error}", path.display()))
}

pub(super) struct Fixture {
    pub resolution: [u32; 2],
    pixels: Vec<u8>,
    source_files: [(PathBuf, Vec<u8>); 2],
}

pub(super) fn seed(assets: &Path, work: &Path) -> Result<Fixture, String> {
    // 本专项的摆放探针只作为普通 GLB，公共保存仍走实际作者预检及正式交接。
    let mut placements = super::super::fixture::read_sample_placements(assets)?;
    let sample = placements.placements.iter_mut().find(|record| record.id == "sample-model")
        .ok_or("夹具缺少样例 GLB")?;
    sample.building_preset_id = None;
    let placement_file = assets.join("scenes").join(placements.scene_id.as_str()).join(SCENE_PLACEMENTS_FILE_NAME);
    write(&placement_file, &serde_json::to_vec_pretty(&placements).map_err(|error| error.to_string())?)?;

    let folder = feathrise_project::seed::SAMPLE_TERRAIN_FOLDER;
    let surface_path = assets.join(folder).join(SCENE_SURFACE_FILE_NAME);
    let mut surface: SceneSurfaceAsset = read(&surface_path)?;
    let catalog_path = assets.join(SURFACE_PRESET_CATALOG_ASSET_PATH);
    let mut catalog: SurfacePresetCatalogAsset = read(&catalog_path)?;
    let template = catalog
        .presets
        .first()
        .ok_or("夹具缺少回退地表材质")?
        .clone();
    for (id, label) in [("fill-soil", "泥土"), ("fill-stone", "石路")] {
        catalog.presets.push(SurfacePresetDescriptor {
            id: id.into(),
            label: label.into(),
            ..template.clone()
        });
    }
    surface.layers = [
        ("fill-bank", "fill-soil", "河岸泥土"),
        ("fill-stone", "fill-stone", "石路"),
        ("fill-other-bank", "fill-soil", "另一侧泥土"),
    ].into_iter().map(|(id, preset_id, label)| SceneSurfaceLayer {
        id: id.into(), preset_id: preset_id.into(), label: label.into(),
    }).collect();
    for (path, colors, kind) in [
        (
            &catalog.base_color_array_path,
            [
                [255, 255, 255, 255],
                [120, 70, 36, 255],
                [160, 166, 174, 255],
            ],
            Rgba8ArrayKind::SrgbColor,
        ),
        (
            &catalog.normal_array_path,
            [[128, 128, 255, 255]; 3],
            Rgba8ArrayKind::TangentNormal,
        ),
        (
            &catalog.arm_height_array_path,
            [[255, 204, 0, 128]; 3],
            Rgba8ArrayKind::LinearData,
        ),
    ] {
        let colors = colors.into_iter().map(Vec::from).collect::<Vec<_>>();
        write(
            &assets.join(path),
            &ktx2::encode_rgba8_array(&colors, [1, 1], kind)?,
        )?;
    }
    write(
        &catalog_path,
        &serde_json::to_vec_pretty(&catalog).map_err(|error| error.to_string())?,
    )?;
    let [width, height] = surface.resolution.map(|size| size as usize);
    let mut indices = vec![0; width * height * 16];
    let mut weights = vec![0; width * height * 4];
    let mut pixels = vec![0; width * height];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (i % width, i / width);
        // 弯曲河岸与一块独立泥地。弱边缘让石路占优，同预设的另一层也有独立范围。
        let center = width / 3 + y.abs_diff(height / 2) / 2;
        let distance = x.abs_diff(center);
        *pixel = if (height / 5..height * 3 / 4).contains(&y) && distance < width / 10 {
            if distance < width / 12 { 255 } else { 48 }
        } else if x.abs_diff(3 * width / 4) + y.abs_diff(height / 3) < width / 12 {
            160
        } else { 0 };
        let other = if x < width / 8 && y > height / 2 { 255 } else { 0 };
        indices[i * 16..i * 16 + 12].copy_from_slice(&[0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
        weights[i * 4..i * 4 + 3].copy_from_slice(&[*pixel, 255 - *pixel - other, other]);
    }
    let (index_texture, weight_texture) =
        ktx2::encode_surface_maps(&indices, &weights, surface.resolution, 3)?;
    let source_files = [
        (assets.join(&surface.index_source_path), indices),
        (assets.join(&surface.weight_source_path), weights),
    ];
    for (path, bytes) in &source_files { write(path, bytes)?; }
    write(&assets.join(&surface.index_texture_path), &index_texture)?;
    write(&assets.join(&surface.weight_texture_path), &weight_texture)?;
    write(
        &surface_path,
        &serde_json::to_vec_pretty(&surface).map_err(|error| error.to_string())?,
    )?;

    write(&work.join("expected-surface-fill.r8"), &pixels)?;
    Ok(Fixture { resolution: surface.resolution, pixels, source_files })
}

pub(super) fn check_disk(assets: &Path, fixture: &Fixture, preset_id: &str, steps: &mut Vec<Value>) -> Result<(), String> {
    let id = steps.last().and_then(|step| step["receipt"]["author_id"].as_str())
        .ok_or("首窗缺少实际新建的作者层 ID")?;
    let folder = feathrise_project::seed::SAMPLE_TERRAIN_FOLDER;
    let vegetation: SceneVegetationAsset = read(&assets.join(folder).join(SCENE_VEGETATION_FILE_NAME))?;
    let [output] = vegetation.layers.as_slice() else { return Err("应保存一张正式输出".into()); };
    let authoring = vegetation.authoring.as_ref().ok_or("落盘文件缺少作者图层表")?;
    let [author] = authoring.layers.as_slice() else { return Err("应只新建一张植被作者层".into()); };
    authoring.validate(&vegetation.layers)?;
    if author.id != id || author.output_layer_id != output.id || author.resolution != fixture.resolution
        || !author.label.starts_with("河岸泥土 · ") || output.runtime_profile.as_deref() != Some(preset_id)
    {
        return Err("植被作者层的来源、身份、分辨率或正式输出与预期不符".into());
    }
    let texture = ktx2::encode_r8(&fixture.pixels, fixture.resolution)?;
    for (path, bytes) in [
        (assets.join(&author.density_source_path), fixture.pixels.as_slice()),
        (assets.join(&output.density_source_path), fixture.pixels.as_slice()),
        (assets.join(&output.density_texture_path), texture.as_slice()),
    ].into_iter().chain(fixture.source_files.iter().map(|(path, bytes)| (path.clone(), bytes.as_slice()))) {
        if fs::read(&path).map_err(|error| error.to_string())? != bytes {
            return Err(format!("填充后的落盘文件不同于预期：{}", path.display()));
        }
    }
    steps.push(json!({"stage":"surface_layer_fill_disk","passed":true,"resolution":fixture.resolution,
        "filled_pixels":fixture.pixels.iter().filter(|&&value| value != 0).count(),"files_checked":6}));
    Ok(())
}
