//! 图层结构测试共用一组有效的正式层与作者画布描述。
use super::{SceneVegetationLayer, SceneVegetationAuthoring};
use feathrise_scene_content::{
    SceneVegetationAuthorGroup, SceneVegetationAuthorGroupMode, SceneVegetationAuthorLayer,
    SceneVegetationKind, SceneVegetationOutputMergeMode,
}; // 构造一个最小正式层和一对一作者结构。

pub fn output() -> SceneVegetationLayer {
    SceneVegetationLayer {
        id: "grass".to_owned(),
        label: "普通草".to_owned(),
        kind: SceneVegetationKind::Blade,
        runtime_profile: Some("hn01_ordinary_grass".to_owned()),
        runtime_layer_id: Some(1),
        prototype_id: None,
        asset_path: "grass.glb".to_owned(),
        density_source_path: "scenes/test/vegetation/grass.r8".to_owned(),
        density_texture_path: "scenes/test/vegetation/grass.ktx2".to_owned(),
        resolution: [2, 2],
        spacing_meters: 1.0,
        scale_range: [1.0, 1.0],
        max_instances: 4,
        seed: 1,
    }
}

pub fn authoring() -> SceneVegetationAuthoring {
    SceneVegetationAuthoring {
        groups: vec![SceneVegetationAuthorGroup {
            id: "base".to_owned(),
            label: "基础".to_owned(),
            mode: SceneVegetationAuthorGroupMode::Additive,
            output_merge: SceneVegetationOutputMergeMode::Maximum,
            capacity: 1.0,
            claim_threshold: 0.0,
            selection_seed: 1,
            selection_cell_meters: 8.0,
            enabled: true,
        }],
        layers: vec![SceneVegetationAuthorLayer {
            id: "base-grass".to_owned(),
            label: "普通草 · 基础".to_owned(),
            group_id: "base".to_owned(),
            output_layer_id: "grass".to_owned(),
            density_source_path: "scenes/test/vegetation/author/base-grass.r8".to_owned(),
            resolution: [2, 2],
            enabled: true,
            locked: false,
            opacity: 1.0,
            priority: 0,
            weight: 1.0,
        }],
    }
}
