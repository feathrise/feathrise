//! 实际覆盖列表优先于包围盒，跨空白位置落笔沿用分块层。
use super::*;
#[test]
fn volume_layer_routing_uses_actual_coverage_and_extends_the_same_author_layer() {
    let bounds = Rect::from_corners(Vec2::splat(-256.), Vec2::splat(256.));
    let sparse: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
        "id":"sparse-layer","asset_path":"scenes/volume/v.glb","translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1],
        "terrain_patch":{"sculpted_volume":true,"cutouts":[{"min":[-8,-8],"max":[8,8]},{"min":[72,-8],"max":[88,8]}]}
    })).unwrap();
    let external: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
        "id":"external","asset_path":"scenes/other.glb","translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1],
        "terrain_patch":{"cutout":{"min":[32,-8],"max":[48,8]}}
    })).unwrap();
    let index = RecordIndex {
        ready: true,
        records: vec![
            (0, sparse.clone(), sparse.terrain_cutout(bounds).unwrap()),
            (
                1,
                external.clone(),
                external.terrain_cutout(bounds).unwrap(),
            ),
        ],
        ..default()
    };
    assert_eq!(
        choose_layer(&index, Vec2::new(40., 0.), bounds)
            .unwrap()
            .1
            .id,
        "external",
        "断开列的包围盒不能抢走中间外部GLB的作者身份"
    );
    assert_eq!(
        choose_layer(&index, Vec2::new(120., 0.), bounds)
            .unwrap()
            .1
            .id,
        "sparse-layer",
        "无覆盖的新落点继续扩展原层"
    );
    assert_eq!(
        choose_layer(&index, Vec2::new(80., 0.), bounds)
            .unwrap()
            .1
            .id,
        "sparse-layer"
    );
}
