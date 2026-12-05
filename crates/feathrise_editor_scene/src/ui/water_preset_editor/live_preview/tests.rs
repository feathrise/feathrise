//! 水体预设独立样品的无窗口回归测试。

use bevy::mesh::VertexAttributeValues; // 核对样品真实米制范围与正式水Shader顶点色。
use feathrise_scene_content::{WaterMacroWave, WaterMicroNormalLayer}; // 构造合法完整水体描述。

use super::scene::build_preview_water_mesh; // 测试正式创建入口而非复制夹具。
use crate::resources::SceneEditorLayoutState;
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use crate::ui::water_preset_editor::types::WaterDraftMode;
use super::*; // 访问父模块草稿投影、资源和显隐系统。
use crate::ui::water_preset_editor::types::{WaterDraft, WaterPresetField}; // 构造编辑标签与合法数值输入。

/// 构造不依赖外部纹理的合法静水预设。
fn descriptor() -> WaterPresetDescriptor {
    WaterPresetDescriptor {
        id: "calm_lake".to_owned(),                 // 稳定预设身份。
        aliases: Vec::new(),                        // 测试不需要历史别名。
        label: "平静湖面".to_owned(),               // 显示名应被视觉比较去除。
        base_color_srgba: [0.05, 0.18, 0.24, 0.72], // 合法半透明水色。
        perceptual_roughness: 0.12,                 // 合法PBR粗糙度。
        reflectance: 0.5,                           // 合法反射率。
        trough_darkening: 0.08,                     // 合法波谷压暗。
        shore_wave_attenuation: 1.0,                // 样品无岸带时保持完整波幅。
        macro_waves: [WaterMacroWave {
            direction: [1.0, 0.0],        // 沿X方向的测试波。
            amplitude_meters: 0.1,        // 草稿上一完整合法振幅。
            wavelength_meters: 8.0,       // 五十米样品可观察多个周期。
            speed_meters_per_second: 0.6, // 合法温和传播速度。
            steepness: 0.1,               // 合法低陡峭度。
        }; 4],
        micro_normals: std::array::from_fn(|_| WaterMicroNormalLayer {
            texture_path: None,                     // 无窗口测试不触发资产加载。
            tile_meters: 1.0,                       // 合法米制平铺。
            velocity_meters_per_second: [0.0, 0.0], // 静止微法线便于固定断言。
            strength: 0.0,                          // 测试不依赖纹理细节。
        }),
    }
}

#[test]
fn central_sample_survives_inspector_changes_and_stops_when_folded_or_inactive() {
    let (state, id) = editing_state();
    let mut app = super::super::workbench_tests::interaction_app(state);
    app.init_resource::<SceneEditorLayoutState>()
        .init_resource::<WaterPresetLivePreviewRuntime>()
        .init_resource::<SceneEditorSidebarState>()
        .add_systems(Update, sync_live_preview_visibility.after(super::super::interaction::handle_buttons));
    app.world_mut().spawn((WaterPresetLivePreviewViewport(id), Node::default()));
    let mount = app.world_mut().query_filtered::<Entity, With<WaterPresetLivePreviewViewport>>().single(app.world()).unwrap();
    app.world_mut().resource_mut::<SceneEditorLayoutState>().toggle(crate::types::EditorLayoutAction::Focus);
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Assets;
    app.update();
    assert!(app.world().get::<Node>(mount).unwrap().display == Display::Flex);
    assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, EditorRightSidebarTab::Assets);
    for (action, visible) in [(WaterPresetAction::TogglePreview, false), (WaterPresetAction::TogglePreview, true)] {
        super::super::workbench_tests::press(&mut app, action);
        assert_eq!(app.world().get::<Node>(mount).unwrap().display == Display::Flex, visible);
    }
    app.world_mut().resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::Scene;
    app.update();
    assert_eq!(app.world().get::<Node>(mount).unwrap().display, Display::None);
}

/// 建立一个真实“编辑所选”标签并返回其稳定ID。
fn editing_state() -> (WaterPresetEditorState, u64) {
    let original = descriptor(); // 完整旧值用于后续不提交断言。
    let mut state = WaterPresetEditorState::default(); // 空编辑器会话。
    let tab_id = state.open_draft(WaterDraft::new(
        WaterDraftMode::Edit {
            original_id: original.id.clone(), // 编辑模式保留正式目标身份。
        },
        original, // 标签内部持有完整草稿副本。
    ));
    (state, tab_id) // 返回会话和中央工作区标签身份。
}

#[test]
fn valid_numeric_buffer_previews_without_committing_the_draft() {
    let (mut state, tab_id) = editing_state(); // 建立合法编辑标签。
    let original = state.tabs[0].draft.descriptor.clone(); // 冻结真实草稿旧值。
    state.active_field = Some(WaterPresetField::WaveAmplitude(0)); // 模拟第一组波浪数值框。
    state.input_buffer = "0.75".to_owned(); // 合法但尚未提交的字符缓冲。

    let (_, preview) = active_edit_candidate(&state, PresetWorkspaceTab::Water(tab_id), None)
        .expect("编辑标签应产生样品候选");

    assert_eq!(preview.macro_waves[0].amplitude_meters, 0.75); // 样品立即显示合法字符值。
    assert_eq!(state.tabs[0].draft.descriptor, original); // 草稿和撤销链保持未提交状态。
}

#[test]
fn invalid_numeric_buffer_keeps_the_last_complete_draft_value() {
    let (mut state, tab_id) = editing_state(); // 建立合法编辑标签。
    let original = state.tabs[0].draft.descriptor.clone(); // 冻结真实草稿旧值。
    state.active_field = Some(WaterPresetField::WaveAmplitude(0)); // 模拟第一组波浪数值框。
    state.input_buffer = "99".to_owned(); // 超出正式范围的中间字符。

    let (_, preview) = active_edit_candidate(&state, PresetWorkspaceTab::Water(tab_id), None)
        .expect("无效中间态应保留上一完整样品候选");

    assert_eq!(preview.macro_waves[0].amplitude_meters, 0.1); // 样品不采用半套非法值。
    assert_eq!(state.tabs[0].draft.descriptor, original); // 草稿仍完全不变。
}

#[test]
fn preview_revision_changes_only_on_real_snapshot_edges() {
    let snapshot = WaterPresetLivePreviewSnapshot {
        target_preset_id: "calm_lake".to_owned(), // 固定正式目标。
        descriptor: visual_descriptor(descriptor()), // 只保留GPU视觉参数。
        image_handles: [None, None],              // 无纹理仍是完整合法快照。
    };
    let mut preview = WaterPresetLivePreview::default(); // 初始没有样品候选。

    preview.replace(Some(snapshot.clone())); // 首次采用推进修订。
    let applied_revision = preview.revision; // 冻结已采用身份。
    preview.replace(Some(snapshot)); // 相同完整值不得制造GPU更新。
    assert_eq!(preview.revision, applied_revision); // 稳定帧修订不变。
    preview.replace(None); // 离开编辑标签形成真实边沿。
    assert!(preview.revision > applied_revision); // 清除也必须作废旧采用身份。
    assert!(preview.snapshot.is_none()); // 不保留隐藏草稿覆盖。
}

#[test]
fn workbench_section_switch_keeps_sample_identity_and_manual_sidebar_choice() {
    use crate::ui::water_preset_editor::types::{WaterPresetAction, WaterSection};
    use crate::ui::water_preset_editor::workbench_tests::{interaction_app, press};

    let (state, tab_id) = editing_state();
    let author = state.tabs[0].draft.descriptor.clone();
    let mut app = interaction_app(state);
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_resource::<WaterPresetLivePreview>()
        .init_resource::<WaterPresetLivePreviewRuntime>()
        .init_resource::<SceneEditorSidebarState>()
        .init_resource::<Assets<DynamicWaterMaterial>>()
        .add_systems(
            Update,
            (sync_live_preview_draft, sync_live_preview_visibility)
                .chain()
                .after(crate::ui::water_preset_editor::interaction::handle_buttons),
        );
    let material = app
        .world_mut()
        .resource_mut::<Assets<DynamicWaterMaterial>>()
        .add(DynamicWaterMaterial::default());
    app.world_mut()
        .resource_mut::<WaterPresetLivePreviewRuntime>()
        .material = Some(material.clone());
    app.add_systems(
        Update,
        sync_live_preview_material.after(sync_live_preview_draft),
    );
    app.update();
    let mount = app.world_mut().spawn((WaterPresetLivePreviewViewport(tab_id), Node::default())).id();
    app.update();
    let revision = app.world().resource::<WaterPresetLivePreview>().revision;
    let snapshot = app
        .world()
        .resource::<WaterPresetLivePreview>()
        .snapshot
        .clone();
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Assets;
    for section in [
        WaterSection::Waves,
        WaterSection::Normals,
        WaterSection::Material,
        WaterSection::Appearance,
    ] {
        press(&mut app, WaterPresetAction::Section(section));
        let preview = app.world().resource::<WaterPresetLivePreview>();
        assert_eq!(preview.revision, revision);
        assert_eq!(preview.snapshot, snapshot);
        assert_eq!(
            app.world().resource::<SceneEditorSidebarState>().right,
            EditorRightSidebarTab::Assets
        );
        assert!(app.world().get::<Node>(mount).unwrap().display == Display::Flex);
        assert_eq!(
            app.world()
                .resource::<WaterPresetLivePreviewRuntime>()
                .material
                .as_ref(),
            Some(&material)
        );
        assert_eq!(
            app.world().resource::<Assets<DynamicWaterMaterial>>().len(),
            1
        );
    }
    assert_eq!(
        app.world().resource::<WaterPresetEditorState>().tabs[0]
            .draft
            .descriptor,
        author
    );
    {
        let mut state = app.world_mut().resource_mut::<WaterPresetEditorState>();
        state.active_field = Some(WaterPresetField::WaveAmplitude(0));
        state.input_buffer = "0.75".into();
        state.touch_ui();
    }
    app.update();
    let numeric_revision = app.world().resource::<WaterPresetLivePreview>().revision;
    assert!(numeric_revision > revision);
    press(&mut app, WaterPresetAction::Section(WaterSection::Normals));
    assert_eq!(
        app.world().resource::<WaterPresetLivePreview>().revision,
        numeric_revision
    );
    assert_eq!(
        app.world().resource::<WaterPresetEditorState>().tabs[0]
            .draft
            .descriptor
            .macro_waves[0]
            .amplitude_meters,
        0.75
    );
    assert_eq!(
        app.world()
            .resource::<crate::authoring::EditorAuthoringSession>()
            .water_revision,
        0
    );
}

#[test]
fn sample_mesh_is_exactly_ten_by_fifty_meters_and_has_vertex_colors() {
    let mesh = build_preview_water_mesh(); // 使用运行时同一网格入口。
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        panic!("样品水面必须使用Float32x3位置"); // 正式水Shader依赖三维位置。
    };
    let min_x = positions
        .iter()
        .map(|position| position[0])
        .fold(f32::INFINITY, f32::min); // 求真实X下界。
    let max_x = positions
        .iter()
        .map(|position| position[0])
        .fold(f32::NEG_INFINITY, f32::max); // 求真实X上界。
    let min_z = positions
        .iter()
        .map(|position| position[2])
        .fold(f32::INFINITY, f32::min); // 求真实Z下界。
    let max_z = positions
        .iter()
        .map(|position| position[2])
        .fold(f32::NEG_INFINITY, f32::max); // 求真实Z上界。
    assert_eq!((min_x, max_x), (-5.0, 5.0)); // X轴严格覆盖十米真实河宽。
    assert_eq!((min_z, max_z), (-25.0, 25.0)); // Z轴严格覆盖五十米真实河长。

    let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
    else {
        panic!("样品水面必须提供Float32x4顶点色"); // 水Shader读取岸带与波谷权重。
    };
    assert_eq!(colors.len(), positions.len()); // 每个顶点都有完整颜色输入。
    assert!(colors.iter().any(|c| c[3] == 0.0)); // 岸边不再保留整幅波浪。
    assert!(colors.iter().any(|c| c[3] > 0.0 && c[3] < 1.0));
    assert!(colors.iter().zip(positions).all(|(c, p)|
        c[..3] == [1.0; 3] && (c[3] - (5.0 - p[0].abs()).clamp(0.0, 1.0)).abs() < 1e-5));
}

#[test]
fn paused_sample_keeps_its_phase_and_new_drafts_have_a_preview() {
    let mut state = WaterPresetEditorState::default();
    let id = state.open_draft(WaterDraft::new(WaterDraftMode::Create, descriptor()));
    let mut app = super::super::workbench_tests::interaction_app(state);
    let active = PresetWorkspaceTab::Water(id);
    assert!(active_edit_candidate(app.world().resource::<WaterPresetEditorState>(), active, None).is_some());
    app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(3));
    super::super::workbench_tests::press(&mut app, WaterPresetAction::TogglePlayback);
    let tab = &app.world().resource::<WaterPresetEditorState>().tabs[0];
    assert_eq!(tab.sample_time(8.0), 3.0);
    app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs(5));
    super::super::workbench_tests::press(&mut app, WaterPresetAction::TogglePlayback);
    assert_eq!(app.world().resource::<WaterPresetEditorState>().tabs[0].sample_time(9.0), 4.0);
}
