//! 二维草窗快刷须等待真实有界索引完成；洞穴继承和画布切换继续使用完整来源。
use super::*;
use std::sync::Arc;

fn scan_records(state: &mut VolumeAuthoringState, session: &EditorAuthoringSession) {
    feathrise_editor_volume_sculpt::test_support::scan_records(state, &document(session).unwrap());
}

fn available(state: &VolumeAuthoringState, session: &EditorAuthoringSession) -> bool {
    state.planar_density_refresh_available(
        session.draft.as_ref().map(|draft| &draft.scene_id),
        session.placement_structure_revision,
    )
}

#[test]
fn density_refresh_waits_for_complete_index_and_rejects_volume_inheritance_or_retarget() {
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    let ordinary: feathrise_scene_content::ScenePlacementRecord =
        serde_json::from_value(serde_json::json!({
            "id":"ordinary", "asset_path":"models/ordinary.glb", "translation":[0,0,0],
            "yaw_degrees":0, "scale":[1,1,1]
        }))
        .unwrap();
    draft.placements.placements = (0..=RECORD_SCAN)
        .map(|index| {
            let mut record = ordinary.clone();
            record.id = format!("ordinary-{index}");
            record
        })
        .collect();
    let mut session = EditorAuthoringSession {
        draft: Some(draft),
        ..default()
    };
    let mut state = VolumeAuthoringState::default();
    assert!(!available(&state, &session));
    scan_records(&mut state, &session);
    assert!(
        !available(&state, &session),
        "首批没有洞穴不能代表完整场景没有洞穴"
    );
    scan_records(&mut state, &session);
    assert!(available(&state, &session));

    let volume = serde_json::from_value(serde_json::json!({
        "id":"cave", "asset_path":"scenes/test/cave.glb", "translation":[0,0,0],
        "yaw_degrees":0, "scale":[1,1,1],
        "terrain_patch":{"sculpted_volume":true,"cutout":{"min":[2,2],"max":[4,4]}}
    }))
    .unwrap();
    session
        .draft
        .as_mut()
        .unwrap()
        .placements
        .placements
        .push(volume);
    session.placement_structure_revision += 1;
    assert!(
        !available(&state, &session),
        "摆放换代立即撤销旧空索引的快刷资格"
    );
    scan_records(&mut state, &session);
    scan_records(&mut state, &session);
    assert!(state.index.ready && !state.index.records.is_empty());
    assert!(
        !available(&state, &session),
        "三维表面必须重新采用最新继承密度"
    );

    session.draft.as_mut().unwrap().placements.placements.pop();
    session.placement_structure_revision += 1;
    scan_records(&mut state, &session);
    scan_records(&mut state, &session);
    assert!(available(&state, &session));
    state.retarget_terrain_canvas();
    assert!(
        !available(&state, &session),
        "同场景切画布不能沿用上一网格索引"
    );
}
