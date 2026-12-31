//! 动作表固定预算、跨页完整可达及数字输入身份的真实ECS回归。

use feathrise_editor_animation::test_support::{
    AnimationAction, AnimationButton,
    AnimationNumericField, AnimationNumericInput, AnimationPanel, RigAction,
    install_ui, panel,
};
use feathrise_editor_animation_model::{
    constants::CHANNEL_SLOTS,
    host::AnimationHost, media::{AssetPreviewContent, AssetPreviewPhase, AssetPreviewState, AssetPreviewWorkspace},
    data::AnimationDocument,
    resources::{AnimationEditorState, Session},
};
use bevy::{asset::AssetPlugin, ecs::system::RunSystemOnce, prelude::*};
use feathrise_editor_core::animation_timeline::ROW_HEIGHT;
use feathrise_editor_ui::{
    animation_timeline::{Channels, KEY_SLOTS, panel::{self as common, Action, Host, Lane, Marker, PanelState, RowId}},
    ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick, NumericInputDisabled,
    NumericInputSetValue, NumericInputValue, NumericValue,
};
use std::path::PathBuf;

struct Source(PathBuf);

impl Source {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "rpg-animation-ui-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("动作.glb");
        // 九条骨骼通道各有35个键，按实际视区翻页和平移后应能到达每个键。
        let mut binary = Vec::new();
        for index in 0..35 {
            binary.extend_from_slice(&(index as f32 / 30.0).to_le_bytes());
        }
        for _ in 0..35 {
            for value in [0.0_f32, 0.0, 0.0, 1.0] {
                binary.extend_from_slice(&value.to_le_bytes());
            }
        }
        let nodes: Vec<_> = (0..9)
            .map(|index| serde_json::json!({"name":format!("骨骼{index}")}))
            .collect();
        let channels: Vec<_> = (0..9)
            .map(|index| serde_json::json!({"sampler":0,"target":{"node":index,"path":"rotation"}}))
            .collect();
        let mut json = serde_json::to_vec(&serde_json::json!({
            "asset":{"version":"2.0"}, "nodes":nodes,
            "buffers":[{"byteLength":binary.len()}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":140},{"buffer":0,"byteOffset":140,"byteLength":560}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":35,"type":"SCALAR"},
                {"bufferView":1,"componentType":5126,"count":35,"type":"VEC4"}],
            "animations":[{"name":"双手剑 测试动作","samplers":[{"input":0,"output":1,"interpolation":"LINEAR"}],"channels":channels}]
        })).unwrap();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"glTF");
        bytes.extend_from_slice(&2_u32.to_le_bytes());
        bytes.extend_from_slice(&((12 + 8 + json.len() + 8 + binary.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x4e4f534a_u32.to_le_bytes());
        bytes.extend_from_slice(&json);
        bytes.extend_from_slice(&(binary.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0x004e4942_u32.to_le_bytes());
        bytes.extend_from_slice(&binary);
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }

    fn state(&self) -> AnimationEditorState {
        let mut state = AnimationEditorState::default();
        state.active = Some(self.0.clone());
        let mut session = Session::new(AnimationDocument::load(&self.0).unwrap());
        session.key = Some(0);
        state.sessions.insert(self.0.clone(), session);
        state.visible = true;
        // 原数值和布局回归从真实编辑门进入，默认预览另有专门的只读用例。
        assert!(state.select_current_clip());
        assert!(state.enter_animation_edit());
        state
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn select_source(app: &mut App, source: &Source) {
    let asset = source.0.file_name().unwrap().to_string_lossy().into_owned();
    app.insert_resource(AnimationHost { open: true, sidebar_assets_visible: true, asset_root: source.0.parent().unwrap().into(),
        selected_asset: Some(asset.clone()), ..default() }).init_resource::<AssetPreviewWorkspace>()
        .insert_resource(AssetPreviewState { selected_path: Some(asset), content: AssetPreviewContent::Model {
            handle: Handle::default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Ready }, ..default() });
}

fn fixture(source: &Source) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::scene::ScenePlugin,
        feathrise_editor_ui::EditorButtonInputPlugin,
    ))
    .init_asset::<Font>()
    .init_asset::<Image>() // 原工具栏复用的移动、旋转图标在精简夹具也需要资源类型。
    .init_resource::<AnimationEditorState>()
    .init_resource::<ActiveNumericInput>()
    .init_resource::<ActiveNumericInputScrub>()
    .add_message::<NumericInputSetValue>();
    select_source(&mut app, source);
    install_ui(&mut app);
    // 轻量 ECS 夹具为真实公共行池提供可复现的逻辑尺寸。
    app.add_systems(PreUpdate, |mut nodes: Query<(&mut ComputedNode, Has<Channels>), Or<(With<Channels>, With<Lane>)>>| {
        for (mut node, list) in &mut nodes {
            node.size = Vec2::new(560.0, if list { CHANNEL_SLOTS as f32 * ROW_HEIGHT } else { ROW_HEIGHT });
            node.inverse_scale_factor = 1.0;
        }
    });
    app.world_mut()
        .run_system_once::<_, (), _>(panel.spawn())
        .unwrap();
    app
}

fn count<M: Component>(app: &mut App) -> usize {
    let world = app.world_mut();
    world
        .query_filtered::<Entity, With<M>>()
        .iter(world)
        .count()
}

fn panel_scroll_areas(world: &World, panel: Entity) -> [Entity; 2] {
    world.get::<Children>(panel).unwrap().iter()
        .filter(|&id| world.get::<feathrise_editor_core::SceneEditorPresetWorkspaceScroll>(id).is_some())
        .collect::<Vec<_>>().try_into().expect("时间轴工具区和底栏各自保留一处滚动位置")
}

fn values(app: &mut App) -> Vec<NumericInputSetValue> {
    app.world_mut()
        .resource_mut::<Messages<NumericInputSetValue>>()
        .drain()
        .collect()
}

fn apply_values(app: &mut App) {
    for event in values(app) {
        app.world_mut()
            .get_mut::<NumericInputValue>(event.entity)
            .unwrap()
            .0 = event.value;
    }
}

#[test]
fn animation_ui_fixed_pool_setup_and_all_pages_reuse_entities() {
    let source = Source::new();
    let mut app = fixture(&source);
    app.update();
    assert_eq!(count::<common::Row>(&mut app), 0);
    let panel = app
        .world_mut()
        .query_filtered::<Entity, With<AnimationPanel>>()
        .single(app.world())
        .unwrap();
    assert_eq!(
        app.world().get::<Node>(panel).unwrap().display,
        Display::None
    );
    for area in panel_scroll_areas(app.world(), panel) {
        let entity = app.world().entity(area);
        assert!(entity.contains::<feathrise_editor_ui::EditorScrollArea>());
        assert!(entity.contains::<ScrollPosition>() && entity.contains::<bevy::ui::RelativeCursorPosition>());
        assert_eq!(entity.get::<Node>().unwrap().overflow, Overflow::scroll_y());
    }
    app.update();
    // 原数值栏、组合层、洋葱皮间隔和步幅共用同一面板，切换通道、页面和片段时均复用。
    assert_eq!(count::<AnimationNumericInput>(&mut app), 15 + 8 + 1 + 1);
    let world = app.world_mut();
    for expected in [AnimationNumericField::OnionStep, AnimationNumericField::FootStride] {
        assert_eq!(world.query::<&AnimationNumericInput>().iter(world)
            .filter(|field| field.field == expected).count(), 1);
    }
    let fields: Vec<_> = app
        .world_mut()
        .query_filtered::<Entity, With<AnimationNumericInput>>()
        .iter(app.world())
        .collect();
    assert!(
        fields
            .iter()
            .all(|entity| app.world().get::<NumericInputDisabled>(*entity).is_some())
    );
    app.insert_resource(source.state());
    app.update();
    app.update();
    assert_eq!(count::<common::Row>(&mut app), CHANNEL_SLOTS);
    assert_eq!(count::<Marker>(&mut app), CHANNEL_SLOTS * KEY_SLOTS);
    apply_values(&mut app);
    assert_eq!(
        app.world().get::<Node>(panel).unwrap().display,
        Display::Flex
    );
    assert!(
        fields
            .iter()
            .all(|entity| app.world().get::<NumericInputDisabled>(*entity).is_some() ==
                !matches!(app.world().get::<AnimationNumericInput>(*entity).unwrap().field,
                    AnimationNumericField::Range(_) | AnimationNumericField::Frame))
    );
    let entity_count = app.world().entities().len();
    let mut reached = std::collections::HashSet::new();
    for channel_page in 0..3 {
        for key_page in 0..2 {
            {
                let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
                let session = state.current_mut().unwrap();
                session.page = channel_page * 8;
                session.window_start = key_page as f32 * 0.6;
                session.window_span = 0.6;
                state.changed();
            }
            app.update();
            app.update(); // 尾页经公共视口贴到末尾后，再核对该页实际采用的标记。
            let world = app.world_mut();
            let rows: Vec<_> = world.get::<PanelState>(panel).unwrap().rows.iter().map(|row| row.id).collect();
            for (marker, node) in world.query::<(&Marker, &Node)>().iter(world) {
                if node.display == Display::Flex && let RowId::Track(channel) = rows[marker.row] {
                    reached.insert((channel, marker.index.unwrap()));
                }
            }
            assert_eq!(app.world().entities().len(), entity_count);
            assert_eq!(count::<AnimationNumericInput>(&mut app), fields.len());
        }
    }
    assert_eq!(
        reached.len(),
        9 * 35,
        "平移连续时间视区必须可访问全部通道和关键帧，固定池不截断作者内容"
    );
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current_mut().unwrap();
        session.channel = Some(8);
        session.key = Some(34);
        state.changed();
    }
    app.update();
    apply_values(&mut app);
    for (entity, marker, value) in app
        .world_mut()
        .query::<(Entity, &AnimationNumericInput, &NumericInputValue)>()
        .iter(app.world())
    {
        match marker.field {
            AnimationNumericField::Range(range) => {
                let view = app.world().resource::<AnimationEditorState>().view();
                let time = match range {
                    feathrise_editor_animation_model::assembly::ClipFrameField::Frame => view.position,
                    feathrise_editor_animation_model::assembly::ClipFrameField::EndFrame => view.duration,
                };
                assert_eq!(value.0, NumericValue::F32((time * view.fps as f32).round()));
            }
            AnimationNumericField::Frame => {
                assert!((value.0.as_f32().unwrap() - 34.0).abs() < 0.001)
            }
            AnimationNumericField::Color(_) | AnimationNumericField::Roughness | AnimationNumericField::MorphWeight
            | AnimationNumericField::OnionStep | AnimationNumericField::FootStride
            | AnimationNumericField::MinAngle | AnimationNumericField::MaxAngle
            | AnimationNumericField::Rig(_) | AnimationNumericField::Mix(_) =>
                assert!(app.world().get::<NumericInputDisabled>(entity).is_some()),
        }
    }
}

#[test]
fn animation_ui_localizes_rig_diagnostics_and_preserves_source_name() {
    let source = Source::new();
    let mut app = fixture(&source);
    let mut state = source.state();
    state.status = "约束求解失败，显示原动作：第 2 条约束：朝向轴缩放为零".into();
    app.insert_resource(feathrise_editor_ui::localization::EditorLocale::English).insert_resource(state);
    app.update();
    let world = app.world_mut();
    assert!(world.query::<&Text>().iter(world).any(|text| text.contains("动作.glb")
        && text.ends_with("Showing the original clip because the solver failed. Constraint 2. The aim axis has zero scale.")));
}

#[test]
fn animation_ui_read_only_disables_authoring_but_keeps_playback_and_key_navigation() {
    let source = Source::new();
    let mut app = fixture(&source);
    let mut state = source.state();
    std::sync::Arc::make_mut(&mut state.current_mut().unwrap().document).read_only = true;
    app.insert_resource(state);
    app.update();
    let world = app.world_mut();
    assert!(
        world
            .query::<(&AnimationNumericInput, Has<NumericInputDisabled>)>()
            .iter(world)
            .all(|(input, disabled)| disabled == (input.field != AnimationNumericField::Range(
                feathrise_editor_animation_model::assembly::ClipFrameField::Frame)))
    );
    for (marker, disabled) in world
        .query::<(&AnimationButton, Has<bevy::ui::InteractionDisabled>)>()
        .iter(world)
    {
        if marker.action == AnimationAction::CycleInterpolation {
            assert!(disabled);
        }
    }
    let mut found = 0;
    for (owner, button, disabled) in world.query::<(&Host, &common::Button, Has<bevy::ui::InteractionDisabled>)>().iter(world) {
        if *owner == Host::Animation && matches!(button.0, Action::Play | Action::NextKey | Action::InsertKey | Action::DeleteKeys) {
            assert_eq!(disabled, matches!(button.0, Action::InsertKey | Action::DeleteKeys),
                "只读来源应保留浏览并禁用写按钮 {:?}", button.0);
            found += 1;
        }
    }
    assert_eq!(found, 4);
}

#[test]
fn animation_ui_rebinding_cancels_old_click_and_only_replaces_numeric_buffer_on_identity_change() {
    let source = Source::new();
    let mut app = fixture(&source);
    app.insert_resource(source.state());
    app.update();
    apply_values(&mut app);
    let input = app
        .world_mut()
        .query::<(Entity, &AnimationNumericInput)>()
        .iter(app.world())
        .find(|(_, marker)| marker.field == AnimationNumericField::Frame)
        .unwrap()
        .0;
    app.world_mut().resource_mut::<ActiveNumericInput>().entity = Some(input);
    app.world_mut()
        .get_mut::<NumericInputValue>(input)
        .unwrap()
        .0 = NumericValue::F32(999.0);
    app.update();
    assert!(
        !values(&mut app).iter().any(|event| event.entity == input),
        "同身份刷新不能覆盖用户字符缓冲"
    );
    let button = app
        .world_mut()
        .query_filtered::<Entity, With<common::Button>>()
        .iter(app.world())
        .next()
        .unwrap();
    app.world_mut()
        .entity_mut(button)
        .insert(EditorButtonClick::triggered());
    app.world_mut()
        .resource_mut::<ActiveNumericInputScrub>()
        .entity = Some(input);
    {
        // 文档替换应清除已绑定的按钮，数值输入同帧按会话修订结束。
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current_mut().unwrap();
        session.document = std::sync::Arc::new((*session.document).clone());
        state.changed();
    }
    app.update();
    assert_eq!(
        app.world().resource::<ActiveNumericInputScrub>().entity,
        None,
        "旧数字拖动必须在换代时终止，松键不能改写新目标"
    );
    assert!(
        !app.world()
            .get::<EditorButtonClick>(button)
            .unwrap()
            .is_clicked()
    );
    assert!(
        values(&mut app).iter().any(|event| event.entity == input
            && event.cancel_edit
            && event.value == NumericValue::F32(0.0)),
        "冻结身份换代必须清除旧输入，不能把旧数字改派到新选择"
    );
}

#[test]
#[ignore = "需要真实GPU；用--ignored --test-threads=1运行"]
fn gpu_animation_editor_wide_and_narrow_formal_bsn_layout() {
    use bevy::{
        render::{
            gpu_readback::{Readback, ReadbackComplete},
            render_resource::{TextureFormat, TextureUsages},
        },
        window::{ExitCondition, WindowPlugin},
        winit::WinitPlugin,
    };
    let source = Source::new();
    use feathrise_editor_ui::localization::EditorLocale::{Chinese, English};
    for ((width, height, name, formal_parent), locale) in [
        (960_u32, 640_u32, "wide", false),
        (336, 900, "narrow", false),
        (960, 640, "combined", true),
        (760, 640, "docked", false),
    ].into_iter().flat_map(|layout| [Chinese, English].map(|locale| (layout, locale))) {
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..default()
                })
                .set(AssetPlugin {
                    file_path: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../assets")
                        .to_string_lossy()
                        .into_owned(),
                    watch_for_changes_override: Some(false),
                    ..default()
                })
                .disable::<WinitPlugin>()
                .disable::<bevy::log::LogPlugin>(),
        )
        .add_plugins(feathrise_editor_ui::EditorUiPlugin)
        .insert_resource(feathrise_editor_ui::EditorPalette::neutral_gray())
        .insert_resource(locale)
        .insert_resource(source.state());
        select_source(&mut app, &source);
        if name == "docked" {
            use feathrise_editor_animation_model::media::{AssetPreviewModelTarget, ExpandedAssetPreview};
            use feathrise_editor_core::PresetWorkspaceTab;
            app.world_mut().resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
            app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
                id: 1, path: "动作.glb".into(), return_tab: PresetWorkspaceTab::Scene, target: AssetPreviewModelTarget::Scene0,
                view: default(), image: default(), framed: false, audio_position: 0.,
            });
        }
        install_ui(&mut app);
        app.finish();
        app.cleanup();
        let target = app.world_mut().resource_mut::<Assets<Image>>().add({
            let mut image =
                Image::new_target_texture(width, height, TextureFormat::Bgra8UnormSrgb, None);
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            image
        });
        let camera = app
            .world_mut()
            .spawn((
                Camera2d,
                Camera {
                    clear_color: ClearColorConfig::Custom(Color::srgb(0.02, 0.02, 0.02)),
                    ..default()
                },
                bevy::camera::RenderTarget::from(target.clone()),
            ))
            .id();
        if formal_parent {
            app.world_mut()
                .run_system_once::<_, (), _>(
                    (|| {
                        super::super::scene::asset_preview_panel(
                            &feathrise_editor_documents::scenes(),
                            &feathrise_editor_animation::scenes(),
                            &feathrise_editor_audio::scenes(),
                        )
                    })
                    .spawn(),
                )
                .unwrap();
        } else {
            app.world_mut()
                .run_system_once::<_, (), _>(panel.spawn())
                .unwrap();
        }
        let panel = app
            .world_mut()
            .query_filtered::<Entity, With<AnimationPanel>>()
            .single(app.world())
            .unwrap();
        let root = if formal_parent {
            app.world_mut()
                .query_filtered::<Entity, With<super::super::components::AssetPreviewSidebarFrame>>()
                .single(app.world())
                .unwrap()
        } else {
            panel
        };
        app.world_mut().entity_mut(root).insert((
            feathrise_editor_ui::EditorThemeRoot,
            bevy::ui::UiTargetCamera(camera),
        ));
        {
            let mut node = app.world_mut().get_mut::<Node>(root).unwrap();
            node.display = Display::Flex;
            node.position_type = PositionType::Absolute;
            node.left = px(12);
            node.top = px(12);
            node.width = px((width - 24) as f32);
            if name == "docked" {
                use feathrise_editor_core::animation_timeline::{DEFAULT_DOCK_HEIGHT, SPLITTER_HEIGHT};
                node.height = px(DEFAULT_DOCK_HEIGHT - SPLITTER_HEIGHT);
            } else if formal_parent {
                // 使用正式侧栏预览父布局，保留标题、导航及画布。
                node.height = px((height - 24) as f32);
                node.min_height = px(0);
                node.flex_shrink = 1.0;
            }
        }
        if formal_parent {
            let world = app.world_mut();
            for mut node in world.query_filtered::<&mut Node, With<super::super::types::AssetPreviewControls>>().iter_mut(world) {
                node.display = Display::Flex;
            }
            for mut node in world.query_filtered::<&mut Node, With<super::super::types::AssetPreviewSubAssetPanel>>().iter_mut(world) {
                node.display = Display::Flex; // 模拟原目录已Ready，正式动画表现必须主动收起它。
            }
        }
        // 布局夹具直接装载 SDK 唯一字体源；不要求编辑器额外分发同一份 30 MiB 字体文件。
        let font = app.world_mut().resource_mut::<Assets<Font>>().add(Font::from_bytes(
            feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec(),
        ));
        for _ in 0..24 {
            let world = app.world_mut();
            for mut text in world.query::<&mut TextFont>().iter_mut(world) {
                text.font = font.clone().into();
            }
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        let size = app.world().get::<ComputedNode>(panel).unwrap().size();
        let world = app.world_mut();
        let [tools, footer] = panel_scroll_areas(world, panel);
        let layout = world.get::<ComputedNode>(footer).unwrap();
        let footer_height = layout.size().y;
        assert!(layout.content_size().y <= layout.size().y + 0.5,
            "{name}底栏出现空白滚动范围，内容 {:?}，可见 {:?}", layout.content_size(), layout.size());
        assert_eq!(world.get::<Node>(footer).unwrap().scrollbar_width, 0., "{name}底栏未归还滚动条宽度");
        let rows = world.query_filtered::<&ComputedNode, With<Channels>>().single(world).unwrap().size().y;
        assert!(rows >= feathrise_editor_core::animation_timeline::ROW_HEIGHT * 2.,
            "{name}动画面板需要保留骨骼及其轨道两行，当前 {rows} 像素");
        let summary = if locale == English { "1/1 · 1.13s" } else { "1/1 · 1.13秒" };
        let mut summaries = 0;
        for (text, node, layout) in world.query::<(&Text, &ComputedNode, &bevy::text::TextLayoutInfo)>().iter(world) {
            if text.as_str() == "双手剑 测试动作" || text.as_str() == summary {
                let lines = layout.glyphs.iter().map(|glyph| glyph.line_index + 1).max().unwrap_or_default();
                assert!(node.size().x >= 72. && lines == 1,
                    "{name}片段名称和时长应各占一行：{text:?}，宽 {}，共 {lines} 行", node.size().x);
                summaries += 1;
            }
        }
        assert_eq!(summaries, 2, "{locale:?} {name} 片段名或时长缺失");
        assert!(size.y < height as f32 - 24.0, "{name}正式动画表高度溢出：{size:?}");
        // 内容定高的面板收紧后会低于原来的 250 像素。逐个检查控件范围和裁剪区，确保宽窄布局都可操作。
        let bounds = Rect::from_center_size(world.get::<UiGlobalTransform>(panel).unwrap().translation, size);
        let visible = |node: &ComputedNode, transform: &UiGlobalTransform, clip: Option<&bevy::ui::CalculatedClip>| {
            let rect = Rect::from_center_size(transform.translation, node.size());
            !node.is_empty() && bounds.intersect(rect).size().distance(rect.size()) < 1.0
                && clip.is_none_or(|clip| clip.contains_point(rect.center()))
        };
        if name == "narrow" {
            // 轨道名和当前标记同处窄标题列。即使两个 Text 都还可见，也不能贴成一个词。
            let mut labels = world.query::<(&Text, &ComputedNode, &UiGlobalTransform, Option<&bevy::ui::CalculatedClip>)>();
            let mut rect = |key| {
                let (_, node, transform, _) = labels.iter(world).find(|(text, node, transform, clip)| {
                    text.as_str() == locale.text(key) && visible(node, transform, *clip)
                }).unwrap_or_else(|| panic!("{locale:?} 缺少可见的 {key}"));
                Rect::from_center_size(transform.translation, node.size())
            };
            let track = rect("animation.channel.rotation");
            let active = rect("animation.channel.current");
            assert!(active.min.x - track.max.x >= 4., "{locale:?} 轨道名与当前标记挤在一起");
        }
        let mut controls = world.query::<(&AnimationButton, &ComputedNode, &UiGlobalTransform, Option<&bevy::ui::CalculatedClip>)>();
        for action in [AnimationAction::ToggleAutoKey, AnimationAction::InsertPose, AnimationAction::ToggleSkeletonTools,
            AnimationAction::ResetPose, AnimationAction::CycleInterpolation] {
            let (_, node, transform, clip) = controls.iter(world).find(|(button, ..)| button.action == action).unwrap();
            assert!(visible(node, transform, clip), "{name}未完整显示 {action:?}");
        }
        let mut timeline = world.query::<(&common::Button, &ComputedNode, &UiGlobalTransform, Option<&bevy::ui::CalculatedClip>)>();
        for action in [Action::Play, Action::InsertKey, Action::DeleteKeys, Action::Copy, Action::Paste, Action::ZoomIn] {
            let (_, node, transform, clip) = timeline.iter(world).find(|(button, ..)| button.0 == action).unwrap();
            assert!(visible(node, transform, clip), "{name}未完整显示 {action:?}");
        }
        if formal_parent {
            let world = app.world_mut();
            let canvas = world
                .query_filtered::<Entity, With<super::super::types::AssetPreviewCanvas>>()
                .single(world)
                .unwrap();
            assert!(
                world.get::<ComputedNode>(canvas).unwrap().size().y >= 169.0,
                "动画表挤掉了实际预览画布"
            );
            assert_eq!(world.query::<&feathrise_editor_ui::viewport_tools::ToolRail>().iter(world).count(), 0,
                "侧栏文件预览禁止生成第二套姿势工具");
            let bottom = |entity| {
                world
                    .get::<UiGlobalTransform>(entity)
                    .unwrap()
                    .affine()
                    .translation
                    .y
                    + world.get::<ComputedNode>(entity).unwrap().size().y * 0.5
            };
            assert!(
                bottom(panel) <= bottom(root) + 1.0,
                "正式父布局裁掉了动画表下部"
            );
            assert!(world.query_filtered::<&Node, With<super::super::types::AssetPreviewSubAssetPanel>>().iter(world)
                .all(|node| node.display == Display::None));
        }
        {
            let world = app.world_mut();
            for (marker, node) in world
                .query_filtered::<(&AnimationNumericInput, &ComputedNode), Without<NumericInputDisabled>>()
                .iter(world)
            {
                assert!(
                    node.size().x >= 88.0 && node.size().y >= 24.0,
                    "{name}数值字段{:?}命中区被压扁：{:?}",
                    marker.field,
                    node.size()
                );
            }
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let readback = app
            .world_mut()
            .spawn(Readback::texture(target))
            .observe(move |event: On<ReadbackComplete>| {
                let _ = sender.try_send(event.data.clone());
            })
            .id();
        let started = std::time::Instant::now();
        let bytes = loop {
            app.update();
            if let Ok(bytes) = receiver.try_recv() {
                break bytes;
            }
            assert!(started.elapsed().as_secs() < 20, "{name}动画表GPU回读超时");
            std::thread::sleep(std::time::Duration::from_millis(16));
        };
        app.world_mut().entity_mut(readback).despawn();
        let row_bytes = width as usize * 4;
        let stride = row_bytes.div_ceil(256) * 256;
        assert_eq!(bytes.len(), stride * height as usize);
        let mut pixels: Vec<_> = bytes
            .chunks_exact(stride)
            .flat_map(|row| row[..row_bytes].iter().copied())
            .collect();
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let light_pixels = pixels
            .chunks_exact(4)
            .filter(|pixel| pixel[0] > 120 && pixel[1] > 120 && pixel[2] > 120)
            .count();
        assert!(
            light_pixels > 800,
            "{locale:?} {name}正式BSN没有渲染出足够的文字/关键帧：{light_pixels}"
        );
        let suffix = if locale == English { "-en" } else { "" };
        let path = crate::gpu::gpu_snapshot_dir("target").join(format!("animation-editor-{name}{suffix}.png"));
        image::RgbaImage::from_raw(width, height, pixels)
            .unwrap()
            .save(path)
            .unwrap();
        if name == "docked" {
            // 保留失败画面，五行完整可见的要求不变，不能靠挤压行高或裁掉操作栏达成。
            assert!(rows >= ROW_HEIGHT * 5., "{locale:?} 停靠区通道高度仅 {rows}，需要完整显示五行");
            // 压到只剩两条通道和一行按钮时，状态栏确实需要滚动。恢复高度后必须还回滚动槽。
            let compact = size.y - rows + ROW_HEIGHT * 2. - footer_height
                + feathrise_editor_ui::animation_timeline::CONTROL_HEIGHT;
            for (height, overflow) in [(compact, true), (size.y, false)] {
                app.world_mut().get_mut::<Node>(panel).unwrap().height = px(height);
                for _ in 0..4 { app.update(); }
                let layout = app.world().get::<ComputedNode>(footer).unwrap();
                assert_eq!(layout.content_size().y > layout.size().y + 0.5, overflow);
                assert_eq!(app.world().get::<Node>(footer).unwrap().scrollbar_width > 0., overflow);
            }
            check_narrow_rig_controls(&mut app, panel, tools);
        }
    }
}

/// 使用原停靠区高度和字体。展开约束前后只改变面板宽度与工具选项，不给子控件伪造尺寸。
fn check_narrow_rig_controls(app: &mut App, panel: Entity, tools: Entity) {
    use feathrise_editor_animation_model::{data::RigKind, resources::RigDraft};
    use feathrise_editor_ui::animation_timeline::CONTROL_HEIGHT;
    app.world_mut().get_mut::<Node>(panel).unwrap().width = px(480);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current_mut().unwrap();
        session.show_skeleton_tools = true;
        session.rig_controls.open = true;
        session.rig_controls.draft = Some(RigDraft {
            index: None, node: Some(0), target: Some(1), enabled: true, weight: 1.,
            kind: RigKind::Copy { translation: true, rotation: true, scale: true },
        });
        state.changed();
    }
    for _ in 0..6 { app.update(); }
    let world = app.world_mut();
    let layout = world.get::<ComputedNode>(tools).unwrap();
    let extent = (layout.content_size().y - layout.size().y) * layout.inverse_scale_factor();
    assert!(extent > 0. && world.get::<Node>(tools).unwrap().scrollbar_width > 0.);
    let rect = |id| Rect::from_center_size(world.get::<UiGlobalTransform>(id).unwrap().translation,
        world.get::<ComputedNode>(id).unwrap().size());
    let viewport = rect(panel).intersect(rect(tools));
    assert!(viewport.height() >= CONTROL_HEIGHT);
    let mut controls = world.query::<(&AnimationButton, &ComputedNode, &UiGlobalTransform,
        &bevy::ui::CalculatedClip, Has<bevy::ui::InteractionDisabled>)>();
    let mut visible = |world: &World, action| {
        let (_, node, transform, clip, disabled) = controls.iter(world)
            .find(|(button, ..)| button.action == action).expect("工具按钮必须挂在原滚动区");
        let button = Rect::from_center_size(transform.translation, node.size());
        assert!(button.height() >= CONTROL_HEIGHT, "{action:?} 被压扁");
        if action == AnimationAction::Rig(RigAction::Add) { assert!(!disabled); }
        clip.contains_point(button.center()) && viewport.intersect(button).size().distance(button.size()) < 1.
    };
    assert!(visible(world, AnimationAction::ToggleAutoKey));
    assert!(!visible(world, AnimationAction::Rig(RigAction::Bake)));
    world.get_mut::<ScrollPosition>(tools).unwrap().y = extent;
    for _ in 0..3 { app.update(); }
    assert!(visible(app.world(), AnimationAction::Rig(RigAction::Add)));
    assert!(visible(app.world(), AnimationAction::Rig(RigAction::Bake)));
}
