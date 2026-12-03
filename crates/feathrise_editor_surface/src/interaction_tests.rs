//! 私有字段校验回归；继续使用生产预设工厂。
use super::*;
#[test]
fn crater_response_editor_accepts_rock_and_rejects_out_of_range() {
    let registry = SurfacePresetRegistry {
        catalog: default(),
        revision: 1,
        resolved: default(),
        last_error: None,
    };
    let mut state = SurfacePresetEditorState::default();
    let mut workspace = PresetWorkspaceState::default();
    create_preset(&mut state, &mut workspace, Some(&registry)).unwrap();
    let descriptor = &mut state.tabs[0].draft.descriptor;
    assert!(commit_number(descriptor, SurfacePresetField::CraterResponse, 0.1).unwrap());
    assert_eq!(descriptor.crater_response, 0.1);
    assert!(commit_number(descriptor, SurfacePresetField::CraterResponse, 1.1).is_err());
    assert!(commit_number(descriptor, SurfacePresetField::CraterResponse, -0.1).is_err());
    assert_eq!(descriptor.crater_response, 0.1);
}

#[test]
fn layer_alias_reuses_dirty_draft_and_closes_to_scene_with_another_tab_open() {
    use bevy::ecs::system::SystemState;
    use feathrise_scene_content::{
        ResolvedSurfacePresetCatalog, SURFACE_PRESET_SCHEMA_VERSION, SurfacePresetCatalogAsset,
    };

    let mut registry = SurfacePresetRegistry {
        catalog: default(),
        revision: 1,
        resolved: default(),
        last_error: None,
    };
    let mut state = SurfacePresetEditorState::default();
    let mut workspace = PresetWorkspaceState::default();
    create_preset(&mut state, &mut workspace, Some(&registry)).unwrap();
    let neighbor = state.tabs[0].id;
    let mut preset = state.tabs[0].draft.descriptor.clone();
    preset.id = "wet_soil".into();
    preset.aliases = vec!["old_soil".into()];
    registry.resolved = ResolvedSurfacePresetCatalog::build(&SurfacePresetCatalogAsset {
        schema_version: SURFACE_PRESET_SCHEMA_VERSION,
        texture_resolution: [1, 1],
        base_color_array_path: "base.ktx2".into(),
        normal_array_path: "normal.ktx2".into(),
        arm_height_array_path: "arm.ktx2".into(),
        presets: vec![preset],
    }).unwrap();

    edit_preset(&mut state, &mut workspace, Some(&registry), Some("wet_soil"), false).unwrap();
    let tab_id = state.tabs[1].id;
    state.tabs[1].draft.descriptor.tile_meters = 6.25;
    workspace.active_tab = PresetWorkspaceTab::Scene;
    edit_preset(&mut state, &mut workspace, Some(&registry), Some("old_soil"), true).unwrap();
    assert_eq!(workspace.active_tab, PresetWorkspaceTab::Surface(tab_id));
    assert_eq!(state.tabs.len(), 2);
    assert_eq!(state.tabs[1].draft.descriptor.tile_meters, 6.25);

    let mut world = World::new();
    let mut window_query = SystemState::<Query<&mut Window, With<PrimaryWindow>>>::new(&mut world);
    let mut windows = window_query.get_mut(&mut world).unwrap();
    close_tab(&mut state, &mut workspace, tab_id, &mut windows, PresetWorkspaceTab::Scene).unwrap();
    assert!(state.tabs[1].close_confirmation);
    assert_eq!(workspace.active_tab, PresetWorkspaceTab::Surface(tab_id));
    close_tab(&mut state, &mut workspace, tab_id, &mut windows, PresetWorkspaceTab::Scene).unwrap();
    assert_eq!(workspace.active_tab, PresetWorkspaceTab::Scene);
    assert_eq!(state.tabs.len(), 1);
    assert_eq!(state.tabs[0].id, neighbor);
}
