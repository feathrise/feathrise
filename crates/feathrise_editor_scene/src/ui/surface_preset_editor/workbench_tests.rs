//! 地表工作台的真实字体布局、分区会话与输入/资源事务回归；不写正式目录或启动GPU。

use feathrise_editor_ui::{
    NumericInputCommitOutcome, NumericInputCommitSource, NumericInputCommitted,
    NumericInputScrubConfig, NumericInputValue, NumericValue, UiInteraction,
};
use super::{components::*, interaction, presentation, types::*, workspace};
use crate::resources::SceneEditorState;
use crate::ui::text_input::EditorTextInputGuard;
use crate::ui::vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState};
use bevy::app::{HierarchyPropagatePlugin, PropagateSet};
use bevy::camera::{ComputedCameraValues, RenderTargetInfo, Viewport};
use bevy::ecs::system::SystemState;
use bevy::input_focus::{FocusCause, InputFocus};
use bevy::prelude::*;
use bevy::text::EditableText;
use bevy::ui::{
    ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ui_layout_system, ui_surface::UiSurface,
    update::propagate_ui_target_cameras,
};
use feathrise_editor_surface::SurfaceTexturePreview;
use feathrise_editor_surface_model::types::{
    OpenSurfaceTexturePicker, PickedSurfaceTexture, SaveSurfacePreset, SurfaceTextureTarget,
};
use feathrise_scene_content::{SurfacePresetDescriptor, SurfaceProjection};

const SECTIONS: [SurfaceSection; 3] = [
    SurfaceSection::Textures,
    SurfaceSection::Material,
    SurfaceSection::Mapping,
];

#[path = "../../../../feathrise_editor_ui/tests/support/render.rs"]
mod gpu;

#[test]
#[ignore = "显式渲染三个真实地表预设分区，不加载派生贴图或写作者文件"]
fn surface_workbench_gpu_snapshot() {
    let (mut app, root, font) = gpu::app(960, 800);
    let extension = feathrise_editor_surface::extension();
    for section in SECTIONS {
        gpu::clear(&mut app, root);
        let mut state = state(section, true);
        state.tabs[0].draft.descriptor.label = "城镇石板路".into();
        let mut system = SystemState::<Commands>::new(app.world_mut());
        let mut commands = system.get_mut(app.world_mut()).unwrap();
        assert!(workspace::spawn_active_surface_editor(&mut commands, root, &font, &state,
            PresetWorkspaceTab::Surface(1), Some(&extension)));
        system.apply(app.world_mut());
        gpu::snapshot(&mut app, &format!("surface-{section:?}").to_lowercase());
    }
}

fn state(section: SurfaceSection, saved: bool) -> SurfacePresetEditorState {
    let descriptor = SurfacePresetDescriptor {
        id: "surface-fixture".into(),
        aliases: vec![],
        label: "用于窄窗口检查的地表长名称".repeat(4),
        base_color_srgba: [0.55, 0.48, 0.36, 1.0],
        base_color_texture_path: Some("textures/很长的中文目录/base.png".repeat(5)),
        normal_texture_path: Some("textures/很长的中文目录/normal.png".repeat(5)),
        arm_height_texture_path: Some("textures/很长的中文目录/arm.png".repeat(5)),
        tile_meters: 4.0,
        normal_strength: 1.0,
        normal_y_flip: false,
        height_blend_strength: 0.0,
        perceptual_roughness: 0.9,
        metallic: 0.0,
        crater_response: 1.0,
        projection: SurfaceProjection::WorldXz,
    };
    let mode = if saved {
        SurfaceDraftMode::Edit {
            original_id: descriptor.id.clone(),
        }
    } else {
        SurfaceDraftMode::Create
    };
    let mut state = SurfacePresetEditorState::default();
    state.open_draft(SurfaceDraft::new(mode, descriptor));
    state.tabs[0].section = section;
    state
}

fn page(width: f32, scale: f32, dpi: f32, state: SurfacePresetEditorState) -> (App, Entity) {
    let mut app = App::new();
    // 这里验证真实文档的布局与反馈。贴图加载由原生窗口验收。
    app.insert_resource(feathrise_editor_surface::extension());
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::text::TextPlugin,
        bevy::transform::TransformPlugin,
    ));
    app.add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(
        PostUpdate,
    ));
    app.add_plugins(HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(
        PostUpdate,
    ));
    app.init_resource::<UiSurface>()
        .insert_resource(UiScale(scale));
    app.configure_sets(
        PostUpdate,
        PropagateSet::<ComputedUiTargetCamera>::default()
            .after(propagate_ui_target_cameras)
            .before(bevy::ui::widget::measure_text_system),
    );
    app.configure_sets(
        PostUpdate,
        PropagateSet::<ComputedUiRenderTargetInfo>::default()
            .after(propagate_ui_target_cameras)
            .before(bevy::ui::widget::measure_text_system),
    );
    app.add_systems(
        PostUpdate,
        (
            propagate_ui_target_cameras,
            bevy::ui::widget::measure_text_system.after(bevy::text::detect_text_needs_rerender),
            ui_layout_system,
        )
            .chain(),
    );
    let face = app
        .world_mut()
        .resource_mut::<Assets<Font>>()
        .add(Font::from_bytes(
            feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec(),
        ));
    app.world_mut().spawn((
        Camera2d,
        Camera {
            computed: ComputedCameraValues {
                target_info: Some(RenderTargetInfo {
                    physical_size: UVec2::new(4096, 2160),
                    scale_factor: dpi,
                }),
                ..default()
            },
            viewport: Some(Viewport {
                physical_size: UVec2::new(4096, 2160),
                ..default()
            }),
            ..default()
        },
    ));
    let host = app
        .world_mut()
        .spawn(Node {
            width: Val::Px(width / (scale * dpi)),
            min_width: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .id();
    let mut command_state = SystemState::<Commands>::new(app.world_mut());
    {
        let mut commands = command_state.get_mut(app.world_mut()).unwrap();
        assert!(workspace::spawn_active_surface_editor(
            &mut commands,
            host,
            &face,
            &state,
            PresetWorkspaceTab::Surface(1),
            Some(&feathrise_editor_surface::extension())
        ));
    }
    command_state.apply(app.world_mut());
    let mut shared = VegetationPresetEditorState::default();
    shared.active_tab = PresetWorkspaceTab::Surface(1);
    app.insert_resource(state)
        .insert_resource(shared)
        .insert_resource(SceneEditorState {
            open: true,
            ..default()
        });
    for _ in 0..4 {
        app.update();
    }
    (app, host)
}

pub(super) fn interaction_app(state: SurfacePresetEditorState) -> App {
    let mut app = App::new();
    app.add_plugins(feathrise_editor_surface::SurfaceEditorPlugin);
    let mut shared = VegetationPresetEditorState::default();
    shared.active_tab = PresetWorkspaceTab::Surface(1);
    app.insert_resource(state)
        .insert_resource(shared)
        .insert_resource(SceneEditorState {
            open: true,
            ..default()
        });
    app.add_message::<NumericInputCommitted>()
        .add_message::<SaveSurfacePreset>()
        .add_message::<OpenSurfaceTexturePicker>()
        .add_message::<PickedSurfaceTexture>()
        .init_resource::<InputFocus>()
        .init_resource::<EditorTextInputGuard>()
        .init_resource::<crate::authoring::EditorAuthoringSession>()
        .init_resource::<crate::authoring::SurfaceBrushStroke>()
        .init_resource::<crate::authoring::SurfaceLayerEditTask>()
        .add_systems(Update, interaction::handle_buttons);
    app
}

pub(super) fn press(app: &mut App, action: SurfacePresetAction) {
    let button = app
        .world_mut()
        .spawn((SurfacePresetButton(action), feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed))
        .id();
    app.update();
    app.world_mut().despawn(button);
}

#[test]
fn three_sections_fit_real_font_width_scale_and_dpi_without_mutating_authors() {
    for saved in [false, true] {
        for section in SECTIONS {
            for (width, scale, dpi) in [360.0, 760.0, 1200.0]
                .into_iter()
                .flat_map(|width| [0.6, 1.0, 1.5].map(|scale| (width, scale, 1.0)))
                .chain([(1100.0, 1.25, 2.0)])
            {
                let state = state(section, saved);
                let author = serde_json::to_string(&state.tabs[0].draft.descriptor).unwrap();
                let (mut app, host) = page(width, scale, dpi, state);
                let world = app.world_mut();
                let (form, parent, computed) = world
                    .query_filtered::<(Entity, &ChildOf, &ComputedNode), With<SurfaceEditorForm>>()
                    .single(world)
                    .unwrap();
                let form_width = computed.size().x;
                let body = parent.parent();
                assert_eq!(world.get::<Node>(body).unwrap().max_width, Val::Px(1040.0));
                let body_width = world.get::<ComputedNode>(body).unwrap().size().x;
                assert!(body_width <= width + 1.01 && body_width <= 1040.0 * scale * dpi + 1.01);
                let (preview_parent, preview_node, preview_transform) = world
                    .query_filtered::<(&ChildOf, &ComputedNode, &UiGlobalTransform), With<SurfaceTexturePreview>>()
                    .single(world)
                    .unwrap();
                assert_eq!(preview_parent.parent(), body);
                let form_bounds = Rect::from_center_size(
                    world.get::<UiGlobalTransform>(form).unwrap().translation,
                    world.get::<ComputedNode>(form).unwrap().size(),
                );
                let preview_bounds = Rect::from_center_size(preview_transform.translation, preview_node.size());
                assert!(form_width > 0.0 && preview_bounds.width() > 0.0 && preview_bounds.height() > 0.0);
                // 直接比较排版后的边界，覆盖宽窗的同顶边分栏与窄窗的同左沿堆叠。
                if body_width >= (360.0 + 270.0 + 16.0) * scale * dpi - 1.0 {
                    assert!(preview_bounds.min.x >= form_bounds.max.x - 1.01);
                    assert!((preview_bounds.min.y - form_bounds.min.y).abs() <= 1.01);
                } else {
                    assert!(preview_bounds.min.y >= form_bounds.max.y - 1.01);
                    assert!((preview_bounds.min.x - form_bounds.min.x).abs() <= 1.01);
                }
                let body_at = world.get::<UiGlobalTransform>(body).unwrap().translation.x;
                for bounds in [form_bounds, preview_bounds] {
                    assert!(bounds.min.x >= body_at - body_width * 0.5 - 1.01);
                    assert!(bounds.max.x <= body_at + body_width * 0.5 + 1.01);
                }
                let header = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SurfaceDocumentHeader>>().single(world).unwrap();
                let header_bottom = header.1.translation.y + header.0.size().y * 0.5;
                let navigation = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SurfaceEditorNavigation>>().single(world).unwrap();
                assert!(
                    navigation.1.translation.y - navigation.0.size().y * 0.5
                        >= header_bottom - 1.01
                );
                assert!(
                    world.get::<UiGlobalTransform>(form).unwrap().translation.y
                        - world.get::<ComputedNode>(form).unwrap().size().y * 0.5
                        >= navigation.1.translation.y + navigation.0.size().y * 0.5 - 1.01
                );
                let host_at = world.get::<UiGlobalTransform>(host).unwrap().translation.x;
                let host_width = world.get::<ComputedNode>(host).unwrap().size().x;
                let help_left = world
                    .query::<(&feathrise_editor_ui::context_help::ContextHelpButton, &ComputedNode, &UiGlobalTransform)>()
                    .iter(world)
                    .find(|(button, _, _)| button.0 == "地表预设保存")
                    .map(|(_, computed, transform)| transform.translation.x - computed.size().x * 0.5)
                    .unwrap();
                let (badge_size, badge_pos) = world
                    .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SurfaceDocumentBadge>>()
                    .single(world).unwrap();
                assert!(badge_pos.translation.x + badge_size.size().x * 0.5 <= help_left + 1.01);
                let mut actions = Vec::new();
                let mut navigation_count = 0;
                for (button, kind, computed, transform) in world
                    .query::<(
                        &SurfacePresetButton,
                        Option<&SurfaceButtonKind>,
                        &ComputedNode,
                        &UiGlobalTransform,
                    )>()
                    .iter(world)
                {
                    assert!(computed.size().x > 0.0 && computed.size().x <= width + 1.01);
                    assert!(
                        transform.translation.x - computed.size().x * 0.5
                            >= host_at - host_width * 0.5 - 1.01
                    );
                    assert!(
                        transform.translation.x + computed.size().x * 0.5
                            <= host_at + host_width * 0.5 + 1.01
                    );
                    actions.push(button.0);
                    match button.0 {
                        SurfacePresetAction::Focus(field) => {
                            assert_eq!(field, SurfacePresetField::Label);
                            assert!(computed.size().x <= form_width + 1.01);
                            assert!(computed.size().y >= feathrise_editor_ui::metrics::CONTROL_HEIGHT * scale * dpi - 1.01);
                        }
                        SurfacePresetAction::Section(_) => {
                            navigation_count += 1;
                            assert_eq!(kind, Some(&SurfaceButtonKind::Navigation));
                        }
                        _ => {}
                    }
                }
                assert_eq!(navigation_count, 3);
                assert_eq!(actions.contains(&SurfacePresetAction::Focus(SurfacePresetField::Label)), section == SurfaceSection::Textures);
                assert_eq!(actions.contains(&SurfacePresetAction::ToggleNormalY), section == SurfaceSection::Material);
                for projection in [SurfaceProjection::WorldXz, SurfaceProjection::Triplanar] {
                    assert_eq!(actions.contains(&SurfacePresetAction::SetProjection(projection)), section == SurfaceSection::Mapping);
                }
                for channel in [SurfaceTextureField::BaseColor, SurfaceTextureField::Normal, SurfaceTextureField::ArmHeight] {
                    for action in [SurfacePresetAction::ChooseTexture(channel), SurfacePresetAction::ClearTexture(channel)] {
                        assert_eq!(actions.contains(&action), section == SurfaceSection::Textures);
                    }
                }
                let expected = match section {
                    SurfaceSection::Textures => vec![],
                    SurfaceSection::Material => vec![
                        SurfacePresetField::BaseColor(0),
                        SurfacePresetField::BaseColor(1),
                        SurfacePresetField::BaseColor(2),
                        SurfacePresetField::BaseColor(3),
                        SurfacePresetField::Roughness,
                        SurfacePresetField::Metallic,
                        SurfacePresetField::NormalStrength,
                    ],
                    SurfaceSection::Mapping => vec![
                        SurfacePresetField::TileMeters,
                        SurfacePresetField::HeightBlendStrength,
                        SurfacePresetField::CraterResponse,
                    ],
                };
                let mut numeric_inputs = world.query::<(
                    &SurfaceNumericInput, &NumericInputScrubConfig, &NumericInputValue,
                    &ComputedNode, &UiGlobalTransform,
                )>();
                let mut actual_fields = Vec::new();
                for (owner, _, value, computed, transform) in numeric_inputs.iter(world) {
                    assert_eq!(owner.0, 1);
                    if owner.1 == SurfacePresetField::TileMeters {
                        assert_eq!(value.0, NumericValue::F32(4.0));
                    }
                    actual_fields.push(owner.1);
                    let half_width = computed.size().x * 0.5;
                    assert!(half_width > 0.0);
                    assert!(transform.translation.x - half_width >= form_bounds.min.x - 1.01);
                    assert!(transform.translation.x + half_width <= form_bounds.max.x + 1.01);
                }
                assert_eq!(actual_fields.len(), expected.len());
                assert!(expected.iter().all(|field| actual_fields.contains(field)));
                let before: Vec<_> = world
                    .query_filtered::<Entity, With<SurfacePresetButton>>()
                    .iter(world)
                    .collect();
                for _ in 0..3 {
                    app.update();
                }
                let world = app.world_mut();
                assert_eq!(
                    before,
                    world
                        .query_filtered::<Entity, With<SurfacePresetButton>>()
                        .iter(world)
                        .collect::<Vec<_>>()
                );
                let state = world.resource::<SurfacePresetEditorState>();
                assert_eq!(
                    author,
                    serde_json::to_string(&state.tabs[0].draft.descriptor).unwrap()
                );
                assert!(!state.tabs[0].draft.dirty() && !state.busy());
            }
        }
    }
}

#[test]
fn sections_are_per_document_and_do_not_change_author_data_or_start_work() {
    assert_eq!(SurfaceSection::default(), SurfaceSection::Mapping);
    let mut state = state(SurfaceSection::Textures, true);
    let mut descriptor = state.tabs[0].draft.descriptor.clone();
    descriptor.id = "second-surface".into();
    state.open_draft(SurfaceDraft::new(
        SurfaceDraftMode::Edit {
            original_id: descriptor.id.clone(),
        },
        descriptor,
    ));
    let before: Vec<_> = state
        .tabs
        .iter()
        .map(|tab| serde_json::to_string(&tab.draft.descriptor).unwrap())
        .collect();
    let mut app = interaction_app(state);
    press(
        &mut app,
        SurfacePresetAction::Section(SurfaceSection::Material),
    );
    let revision = app
        .world()
        .resource::<SurfacePresetEditorState>()
        .ui_revision;
    press(
        &mut app,
        SurfacePresetAction::Section(SurfaceSection::Material),
    );
    assert_eq!(
        app.world()
            .resource::<SurfacePresetEditorState>()
            .ui_revision,
        revision
    );
    press(&mut app, SurfacePresetAction::ActivateTab(2));
    press(
        &mut app,
        SurfacePresetAction::Section(SurfaceSection::Mapping),
    );
    press(&mut app, SurfacePresetAction::ActivateTab(1));
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert_eq!(
        (state.tabs[0].section, state.tabs[1].section),
        (SurfaceSection::Material, SurfaceSection::Mapping)
    );
    assert_eq!(
        before,
        state
            .tabs
            .iter()
            .map(|tab| serde_json::to_string(&tab.draft.descriptor).unwrap())
            .collect::<Vec<_>>()
    );
    assert!(state.tabs.iter().all(|tab| !tab.draft.dirty()));
    assert!(!state.busy());
    assert!(
        app.world()
            .resource::<crate::authoring::EditorAuthoringSession>()
            .undo
            .is_empty()
    );
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn texture_scale_commits_only_valid_meters_for_the_owning_preset() {
    let mut state = state(SurfaceSection::Mapping, true);
    let mut other = state.tabs[0].draft.descriptor.clone();
    other.id = "other-surface".into();
    let other_tab = state.open_draft(SurfaceDraft::new(SurfaceDraftMode::Create, other));
    state.tabs[1].section = SurfaceSection::Mapping;
    let mut app = interaction_app(state);
    let active = app.world_mut().spawn(SurfaceNumericInput(1, SurfacePresetField::TileMeters)).id();
    let inactive = app.world_mut().spawn(SurfaceNumericInput(other_tab, SurfacePresetField::TileMeters)).id();
    for (entity, meters, outcome, source, expected) in [
        (active, 8.0, NumericInputCommitOutcome::Accepted, NumericInputCommitSource::Scrub, 8.0),
        (inactive, 3.0, NumericInputCommitOutcome::Accepted, NumericInputCommitSource::Text, 8.0),
        (active, 0.0, NumericInputCommitOutcome::Accepted, NumericInputCommitSource::Text, 8.0),
        (active, 3.0, NumericInputCommitOutcome::Canceled, NumericInputCommitSource::Text, 8.0),
        (active, 4.0, NumericInputCommitOutcome::Accepted, NumericInputCommitSource::Scrub, 4.0),
        (active, 3.125, NumericInputCommitOutcome::Accepted, NumericInputCommitSource::Text, 3.125),
        (active, 1e-7, NumericInputCommitOutcome::Accepted, NumericInputCommitSource::Text, 1e-7),
    ] {
        app.world_mut().write_message(NumericInputCommitted {
            entity,
            value: NumericValue::F32(meters),
            outcome,
            source,
            changed: true,
            edited: true,
        });
        app.update();
        let state = app.world().resource::<SurfacePresetEditorState>();
        assert_eq!(state.tabs[0].draft.descriptor.tile_meters, expected);
        assert_eq!(state.tabs[0].draft.baseline.tile_meters, 4.0);
        assert_eq!(state.tabs[1].draft.descriptor.tile_meters, 4.0);
        assert_eq!(state.tabs[0].draft.dirty(), expected != 4.0);
        assert!(!state.busy());
    }
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn numeric_blur_keeps_the_pressed_section_alive_until_release() {
    let mut app = interaction_app(state(SurfaceSection::Mapping, true));
    app.init_resource::<ButtonInput<MouseButton>>();
    let world = app.world_mut();
    let field = world.spawn(SurfaceNumericInput(1, SurfacePresetField::TileMeters)).id();
    let section = world.spawn((
        SurfacePresetButton(SurfacePresetAction::Section(SurfaceSection::Material)),
        feathrise_editor_ui::EditorButtonClick::default(),
    )).id();
    let revision = world.resource::<VegetationPresetEditorState>().ui_revision;
    world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    world.write_message(NumericInputCommitted {
        entity: field,
        value: NumericValue::F32(6.25),
        outcome: NumericInputCommitOutcome::Accepted,
        source: NumericInputCommitSource::Text,
        changed: true,
        edited: true,
    });
    app.update();
    let world = app.world_mut();
    assert_eq!(world.resource::<SurfacePresetEditorState>().tabs[0].draft.descriptor.tile_meters, 6.25);
    // 公共点击绑定相同实体的按下和松开，正文换代必须等到松开再发生。
    assert_eq!(world.resource::<VegetationPresetEditorState>().ui_revision, revision);
    world.resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    world.entity_mut(section).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    app.update();
    assert_eq!(app.world().resource::<SurfacePresetEditorState>().tabs[0].section, SurfaceSection::Material);
    assert!(app.world().resource::<VegetationPresetEditorState>().ui_revision > revision);
}

#[test]
fn shared_save_targets_the_active_surface_and_waits_for_its_current_numeric_commit() {
    use crate::{
        components::SceneEditorActionButton,
        types::EditorAction,
        ui::actions::handle_editor_shortcuts,
        workbench::WorkbenchHeaderItem,
    };
    use feathrise_editor_ui::EditorButtonClick;

    let mut state = state(SurfaceSection::Mapping, true);
    let mut other = state.tabs[0].draft.descriptor.clone();
    other.id = "other-draft".into();
    let other_tab = state.open_draft(SurfaceDraft::new(SurfaceDraftMode::Create, other));
    let mut app = crate::ui::action_availability::test_editor_app(false);
    app.add_plugins(feathrise_editor_surface::SurfaceEditorPlugin)
        .insert_resource(state)
        .add_message::<NumericInputCommitted>()
        .add_message::<SaveSurfacePreset>()
        .add_message::<OpenSurfaceTexturePicker>()
        .add_message::<PickedSurfaceTexture>()
        .init_resource::<crate::authoring::SurfaceBrushStroke>()
        .init_resource::<crate::authoring::SurfaceLayerEditTask>()
        .add_systems(Update, (
            interaction::handle_buttons.after(handle_editor_shortcuts),
            crate::ui::world_session::sync_editor_world_controls,
        ));
    let world = app.world_mut();
    world.resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::Surface(1);
    world.resource_mut::<SceneEditorState>().dirty = true;
    let slot = world.spawn(WorkbenchHeaderItem::Save).id();
    let save = world.spawn((SceneEditorActionButton(EditorAction::Save), EditorButtonClick::default(),
        Node { display: Display::None, ..default() }, BackgroundColor::default(),
        UiInteraction::None, ChildOf(slot))).id();
    let field = world.spawn(SurfaceNumericInput(1, SurfacePresetField::TileMeters)).id();
    app.update();
    assert_eq!(app.world().get::<Node>(save).unwrap().display, Display::Flex);
    assert!(!app.world().entity(save).contains::<bevy::ui::InteractionDisabled>());
    assert_eq!(app.world().get::<BackgroundColor>(save).unwrap().0, Color::NONE);

    // 测试缺少目录时原保存报错，证明确实到达原事务，也避免写入任何工程数据。
    for (meters, feedback) in [
        (6.25, "PBR 地表预设目录尚未加载"),
        (0.0, "平铺尺寸须为大于 0 的有限米数"),
    ] {
        let world = app.world_mut();
        world.write_message(NumericInputCommitted {
            entity: field,
            value: NumericValue::F32(meters),
            outcome: NumericInputCommitOutcome::Accepted,
            source: NumericInputCommitSource::Text,
            changed: true,
            edited: true,
        });
        world.entity_mut(save).insert(EditorButtonClick::triggered());
        app.update();
        let presets = app.world().resource::<SurfacePresetEditorState>();
        assert_eq!(presets.tabs[0].draft.descriptor.tile_meters, 6.25);
        assert_eq!(presets.tabs[0].draft.baseline.tile_meters, 4.0);
        assert_eq!(presets.tabs[1].draft.descriptor.tile_meters, 4.0);
        assert_eq!(presets.status, feedback);
        assert!(!app.world().resource::<SceneEditorState>().save_requested);
    }
    let world = app.world_mut();
    world.resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::Surface(other_tab);
    world.write_message(SaveSurfacePreset(1));
    app.update();
    assert_eq!(app.world().resource::<SurfacePresetEditorState>().status, "平铺尺寸须为大于 0 的有限米数");

    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::ControlLeft);
    keys.press(KeyCode::KeyS);
    drop(keys);
    app.update();
    assert_eq!(app.world().resource::<SurfacePresetEditorState>().status, "PBR 地表预设目录尚未加载");
    assert!(!app.world().resource::<SceneEditorState>().save_requested);
}

#[test]
fn section_click_respects_ime_then_commits_latest_official_name() {
    let mut state = state(SurfaceSection::Textures, true);
    state.active_field = Some(SurfacePresetField::Label);
    state.input_buffer = "旧缓冲".into();
    let mut app = interaction_app(state);
    let name = app
        .world_mut()
        .spawn((
            SurfacePresetButton(SurfacePresetAction::Focus(SurfacePresetField::Label)),
            EditableText::new("最新确认中文"),
        ))
        .id();
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(name, FocusCause::Navigated);
    app.world_mut()
        .resource_mut::<EditorTextInputGuard>()
        .block_shortcuts = true;
    press(
        &mut app,
        SurfacePresetAction::Section(SurfaceSection::Material),
    );
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert_eq!(state.tabs[0].section, SurfaceSection::Textures);
    assert!(!state.tabs[0].draft.dirty());
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(name));
    app.world_mut()
        .resource_mut::<EditorTextInputGuard>()
        .block_shortcuts = false;
    press(
        &mut app,
        SurfacePresetAction::Section(SurfaceSection::Material),
    );
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert_eq!(state.tabs[0].draft.descriptor.label, "最新确认中文");
    assert_eq!(state.tabs[0].section, SurfaceSection::Material);
    assert!(state.active_field.is_none() && state.tabs[0].draft.dirty() && !state.busy());
    assert!(app.world().resource::<InputFocus>().get().is_none());
}

#[test]
fn invalid_pending_number_cannot_hide_its_page_and_valid_input_keeps_ranges() {
    let mut app = interaction_app(state(SurfaceSection::Mapping, true));
    let field = app.world_mut().spawn(SurfaceNumericInput(1, SurfacePresetField::CraterResponse)).id();
    for (value, outcome) in [
        (2.0, NumericInputCommitOutcome::Accepted),
        (-1.0, NumericInputCommitOutcome::Accepted),
        (1.0, NumericInputCommitOutcome::Rejected),
        (0.5, NumericInputCommitOutcome::Accepted),
    ] {
        // 精确输入失焦与点击分区在同一帧收口，非法值必须留下原分区与原稿。
        app.world_mut().write_message(NumericInputCommitted {
            entity: field,
            value: NumericValue::F32(value),
            outcome,
            source: NumericInputCommitSource::Text,
            changed: outcome == NumericInputCommitOutcome::Accepted,
            edited: true,
        });
        press(
            &mut app,
            SurfacePresetAction::Section(SurfaceSection::Material),
        );
        let state = app.world().resource::<SurfacePresetEditorState>();
        let tab = &state.tabs[0];
        if value == 0.5 {
            assert_eq!(tab.section, SurfaceSection::Material);
            assert_eq!(tab.draft.descriptor.crater_response, value);
            assert!(tab.draft.dirty());
        } else {
            assert_eq!(tab.section, SurfaceSection::Mapping);
            assert_eq!(tab.draft.descriptor.crater_response, 1.0);
            assert!(!tab.draft.dirty());
            assert!(state.status.contains(if outcome == NumericInputCommitOutcome::Rejected {
                "数值格式无效"
            } else {
                "数值超出允许范围"
            }));
        }
    }
}

#[test]
fn texture_picker_confirm_only_changes_its_original_tab_and_channel() {
    fn paths(descriptor: &SurfacePresetDescriptor) -> [Option<&str>; 3] {
        [
            descriptor.base_color_texture_path.as_deref(),
            descriptor.normal_texture_path.as_deref(),
            descriptor.arm_height_texture_path.as_deref(),
        ]
    }

    let state = state(SurfaceSection::Textures, true);
    let before = state.tabs[0].draft.descriptor.clone();
    let mut app = interaction_app(state);
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("textures/new.PNG".into());
    app.update();
    assert_eq!(
        app.world().resource::<SurfacePresetEditorState>().tabs[0]
            .draft
            .descriptor,
        before
    );
    let mut expected = paths(&before);
    for (index, channel) in [SurfaceTextureField::BaseColor, SurfaceTextureField::Normal, SurfaceTextureField::ArmHeight].into_iter().enumerate() {
        press(&mut app, SurfacePresetAction::ChooseTexture(channel));
        let request = app.world_mut().resource_mut::<Messages<OpenSurfaceTexturePicker>>().drain().last().unwrap();
        assert_eq!(request.target, SurfaceTextureTarget { tab: 1, field: channel });
        assert_eq!(request.current_path.as_deref(), expected[index]);
        assert_eq!(paths(&app.world().resource::<SurfacePresetEditorState>().tabs[0].draft.descriptor), expected);
        app.world_mut().write_message(PickedSurfaceTexture { target: request.target, path: "textures/new.PNG".into() });
        app.update();
        expected[index] = Some("textures/new.PNG");
        let state = app.world().resource::<SurfacePresetEditorState>();
        assert_eq!(paths(&state.tabs[0].draft.descriptor), expected);
        assert_eq!(state.tabs[0].draft.descriptor.id, before.id);
        press(&mut app, SurfacePresetAction::ClearTexture(channel));
        expected[index] = None;
        let state = app.world().resource::<SurfacePresetEditorState>();
        assert_eq!(paths(&state.tabs[0].draft.descriptor), expected);
    }
    for (tab, path) in [(2, "textures/new.PNG"), (1, "gltf/not-an-image.glb")] {
        app.world_mut().write_message(PickedSurfaceTexture {
            target: SurfaceTextureTarget { tab, field: SurfaceTextureField::BaseColor },
            path: path.into(),
        });
    }
    app.update();
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert!(
        state.tabs[0]
            .draft
            .descriptor
            .base_color_texture_path
            .is_none()
    );
    assert!(!state.busy());
}

#[test]
fn both_status_locations_survive_adoption_edges() {
    let (mut app, _) = page(760.0, 1.0, 1.0, state(SurfaceSection::Textures, true));
    app.add_systems(
        Update,
        (
            presentation::sync_panel,
            presentation::sync_button_styles,
            presentation::sync_document_badge,
        )
            .chain(),
    );
    app.world_mut()
        .spawn((SurfacePresetStatusText, Text::new("旧侧栏诊断")));
    app.world_mut()
        .resource_mut::<SurfacePresetEditorState>()
        .status = "当前保存诊断".into();
    app.update();
    assert!(
        app.world_mut()
            .query_filtered::<&Text, With<SurfacePresetStatusText>>()
            .iter(app.world())
            .all(|text| text.as_str() == "当前保存诊断")
    );
    app.world_mut()
        .resource_mut::<SurfacePresetEditorState>()
        .adoption = Some(SurfaceCatalogAdoption {
        baseline_revision: 1,
        preset_id: "surface-fixture".into(),
        deleted: false,
        tab_id: Some(1),
        message: "等待采用".into(),
    });
    app.update();
    assert_eq!(
        app.world_mut()
            .query_filtered::<&Text, With<SurfaceDocumentBadge>>()
            .single(app.world())
            .unwrap()
            .as_str(),
        "保存 / 热采用中"
    );
    app.world_mut()
        .resource_mut::<SurfacePresetEditorState>()
        .adoption = None;
    app.update();
    assert_eq!(
        app.world_mut()
            .query_filtered::<&Text, With<SurfaceDocumentBadge>>()
            .single(app.world())
            .unwrap()
            .as_str(),
        "已保存"
    );
}

#[test]
fn tab_close_and_projection_choices_respect_the_save_gate() {
    let mut state = state(SurfaceSection::Mapping, true);
    state.tabs[0].draft.descriptor.metallic = 0.2;
    let mut app = interaction_app(state);
    app.world_mut()
        .resource_mut::<SurfacePresetEditorState>()
        .adoption = Some(SurfaceCatalogAdoption {
        baseline_revision: 1,
        preset_id: "surface-fixture".into(),
        deleted: false,
        tab_id: Some(1),
        message: "等待采用".into(),
    });
    press(&mut app, SurfacePresetAction::CloseTab(1));
    press(&mut app, SurfacePresetAction::SetProjection(SurfaceProjection::Triplanar));
    assert_eq!(
        app.world().resource::<SurfacePresetEditorState>().tabs[0].draft.descriptor.projection,
        SurfaceProjection::WorldXz
    );
    assert_eq!(
        app.world()
            .resource::<SurfacePresetEditorState>()
            .tabs
            .len(),
        1
    );
    app.world_mut()
        .resource_mut::<SurfacePresetEditorState>()
        .adoption = None;
    for mode in [SurfaceProjection::Triplanar, SurfaceProjection::Triplanar, SurfaceProjection::WorldXz] {
        press(&mut app, SurfacePresetAction::SetProjection(mode));
        assert_eq!(app.world().resource::<SurfacePresetEditorState>().tabs[0].draft.descriptor.projection, mode);
    }
    press(&mut app, SurfacePresetAction::CloseTab(1));
    let state = app.world().resource::<SurfacePresetEditorState>();
    assert_eq!(state.tabs.len(), 1);
    assert!(state.tabs[0].close_confirmation);
    press(&mut app, SurfacePresetAction::CloseTab(1));
    assert!(
        app.world()
            .resource::<SurfacePresetEditorState>()
            .tabs
            .is_empty()
    );
}
