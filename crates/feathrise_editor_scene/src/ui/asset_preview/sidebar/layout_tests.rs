//! 原生中文字体下资产侧栏的宽度、缩放和固定实体布局回归。

use super::*;
use crate::components::{
    SceneEditorActionButton, SceneEditorAssetFolderText, SceneEditorAssetList, SceneEditorAssetListTitle, SceneEditorAssetRow,
    SceneEditorAssetRowText, SceneEditorLeftPanelScroll, SceneEditorRightPanelScroll,
};
use crate::types::{EditorAction, EditorAssetEntry};
use crate::ui::asset_preview::{
    documents::DocumentSource, presentation::*, resources::AssetPreviewNavigation,
    subasset_presentation::sync_asset_preview_subassets, types::*,
};
use crate::ui::rows::{spawn_dynamic_rows, sync_asset_rows, sync_dynamic_list_layouts};
use bevy::app::{HierarchyPropagatePlugin, PropagateSet};
use bevy::camera::{ComputedCameraValues, RenderTargetInfo, Viewport};
use bevy::gltf::{Gltf, GltfMesh};
use bevy::text::EditableText;
use bevy::ui::{
    ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ui_layout_system, ui_surface::UiSurface,
    update::propagate_ui_target_cameras,
};
use feathrise_editor_ui::EditorUiPlugin;
use feathrise_scene_content::SceneAssetKind;
use feathrise_editor_core::EditorSettings;
use feathrise_editor_core::AssetBrowserViewMode;

#[derive(Resource)]
struct TestFont(Handle<Font>);

fn entries(count: usize) -> Vec<EditorAssetEntry> {
    (0..count)
        .map(|index| EditorAssetEntry {
            asset_path: format!("gltf/{}模型{index}.glb", "完整中文目录/".repeat(8)),
            display_name: format!("{}模型{index}.glb", "很长的中文模型名称".repeat(12)),
            is_directory: false,
            kind: SceneAssetKind::Scene,
            metadata: Default::default(),
        })
        .collect()
}

/// 仅运行原Scene、行池及表现桥；字体真实测量，不启动磁盘扫描、模型加载或RTT。
fn page() -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::scene::ScenePlugin,
        bevy::text::TextPlugin,
        bevy::transform::TransformPlugin,
        EditorUiPlugin,
    ));
    app.init_resource::<UiSurface>()
        .insert_resource(UiScale(1.0))
        .init_resource::<EditorSettings>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<crate::resources::SceneBrowserIndexState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<SceneEditorSidebarState>()
        .init_resource::<AssetPreviewNavigation>()
        .init_asset::<Gltf>()
        .init_asset::<GltfMesh>()
        .init_asset::<Image>();
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Assets;
    app.world_mut().resource_mut::<SceneEditorSidebarState>().navigator = crate::ui::sidebars::EditorNavigatorTab::Assets;
    let files = entries(13);
    let selected = files[0].asset_path.clone();
    let mut catalog = EditorAssetCatalog::default();
    catalog.current_folder = "gltf".into();
    catalog.entries = files;
    catalog.requested_revision = 1;
    catalog.applied_revision = 1;
    catalog.feedback = Some(AssetCatalogFeedback {
        revision: 1,
        result: Ok(()),
    });
    app.insert_resource(catalog)
        .insert_resource(SceneEditorState {
            open: true,
            selected_asset: Some(selected.clone()),
            ..default()
        });
    let mut model = AssetPreviewModelSession::new(17, Handle::default());
    model.catalog.phase = AssetPreviewCatalogPhase::Ready;
    model.catalog.choices = (0..9)
        .map(|index| AssetPreviewPrimitiveChoice {
            id: AssetPreviewPrimitiveId {
                mesh: index,
                primitive: 0,
            },
            material: Some(index + 1),
            requires_skinning: false,
        })
        .collect();
    model.catalog.status = "完整子资产目录 · 九个静态网格".into();
    let choice = model.catalog.choices[2];
    model.target = AssetPreviewModelTarget::Primitive(choice.id);
    model.selected_primitive = Some(choice);
    app.insert_resource(AssetPreviewState {
        selected_path: Some(selected),
        content: AssetPreviewContent::Model {
            handle: Handle::default(),
            root: Entity::PLACEHOLDER,
            phase: AssetPreviewPhase::Failed,
        },
        status: "加载失败：请检查这个完整的中文资源路径与原材质。".repeat(12),
        model: Some(model),
        ..default()
    });
    app.add_systems(Startup, (
        (|| super::super::scene::assets_page(&feathrise_editor_documents::scenes())).spawn(),
        bevy::scene::SpawnSystem::spawn(|| {
            let details = super::super::scene::asset_properties_page(
                &feathrise_editor_documents::scenes(),
                &feathrise_editor_weights::scenes(),
                &feathrise_editor_rigging::scenes(),
                &feathrise_editor_animation::scenes(),
                &feathrise_editor_audio::scenes(),
            );
            bsn! { @crate::ui::sidebars::inspector_scroll() Children [@details] }
        }),
    )); // 真实左右两棵子树各建立一次，共同验证相同可用列宽下的字段排版。
    app.add_systems(
        Update,
        (
            spawn_dynamic_rows,
            sync_dynamic_list_layouts,
            sync_asset_rows,
            sync_sidebar,
            sync_local_transform,
            sync_asset_preview_presentation,
            sync_asset_preview_controls,
            sync_asset_preview_subassets,
        )
            .chain(),
    );
    crate::ui::asset_thumbnails::install_presentation_test(&mut app);
    app.add_plugins((
        HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate),
        HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate),
    ));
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
    let font = app
        .world_mut()
        .resource_mut::<Assets<Font>>()
        .add(Font::from_bytes(
            feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec(),
        ));
    app.insert_resource(TestFont(font));
    app.world_mut().spawn((
        Camera2d,
        Camera {
            computed: ComputedCameraValues {
                target_info: Some(RenderTargetInfo {
                    physical_size: UVec2::splat(4096),
                    scale_factor: 1.0,
                }),
                ..default()
            },
            viewport: Some(Viewport {
                physical_size: UVec2::splat(4096),
                ..default()
            }),
            ..default()
        },
    ));
    app.update();
    let world = app.world_mut();
    let root = world
        .query_filtered::<Entity, With<SceneEditorRightPanelScroll>>()
        .single(world)
        .unwrap();
    let host = world
        .spawn(Node {
            width: px(340),
            height: px(400),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .id();
    world.entity_mut(root).insert(ChildOf(host));
    world.get_mut::<Node>(root).unwrap().display = Display::Flex;
    let details = world.get::<Children>(root).unwrap()[0];
    world.get_mut::<Node>(details).unwrap().display = Display::Flex;
    let browser = world.query_filtered::<(Entity, &crate::ui::project_browser::ProjectBrowserContent), With<SceneEditorLeftPanelScroll>>()
        .iter(world).find_map(|(entity, view)| (view.0 == crate::ui::project_browser::ProjectBrowserView::Assets).then_some(entity)).unwrap();
    world.entity_mut(browser).insert(ChildOf(host));
    world.get_mut::<Node>(browser).unwrap().display = Display::Flex;
    for mut text in world
        .query_filtered::<&mut Text, With<SceneEditorAssetFolderText>>()
        .iter_mut(world)
    {
        **text = format!("assets/{}/", "需要完整显示的中文目录".repeat(16));
    }
    settle(&mut app);
    (app, host)
}

fn settle(app: &mut App) {
    for _ in 0..6 {
        app.update();
        let font = app.world().resource::<TestFont>().0.clone();
        let world = app.world_mut();
        for mut text in world.query::<&mut TextFont>().iter_mut(world) {
            if text.font != font.clone().into() {
                text.font = font.clone().into();
            }
        }
    }
    app.update();
}

#[test]
fn only_current_visible_placement_controls_replace_read_only_transform() {
    use crate::ui::{asset_preview::DocumentState, gltf_browser::content::decode,
        placement_transform::SceneEditorPlacementTransformPanel, scene_inspector::InspectorSection};
    use feathrise_editor_animation_model::request::GlbTreeSelection;
    use std::sync::{Arc, atomic::AtomicBool};

    let (mut app, _) = page();
    app.init_resource::<DocumentState>()
        .init_resource::<crate::ui::gltf_browser::EditorGltfBrowserState>()
        .init_resource::<GlbTreeSelection>();
    let world = app.world_mut();
    let path = world.resource::<DocumentState>().asset_root()
        .join(world.resource::<SceneEditorState>().selected_asset.as_ref().unwrap());
    let index = Arc::new(decode(br#"{"scenes":[{"nodes":[0,1]}],"nodes":[
        {"name":"Cube","mesh":0,"translation":[1,2,3],"extras":{"feathrise_placement_id":"placement"}},
        {"name":"Bone","translation":[4,5,6]}],"meshes":[{"primitives":[{}]}],"skins":[{"joints":[1]}]}"#,
        &AtomicBool::new(false)).unwrap());
    world.resource_scope(|world, mut tree: Mut<GlbTreeSelection>| {
        world.resource_mut::<crate::ui::gltf_browser::EditorGltfBrowserState>()
            .select_test_main_node(path.clone(), index.clone(), &mut tree);
    });
    world.resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Scene;
    let section = world.spawn((InspectorSection::PlacementControls, Node::default())).id();
    world.spawn((SceneEditorPlacementTransformPanel, Node::default(), ChildOf(section)));
    app.update();
    assert_eq!(field_text(&mut app, SidebarField::Section), "");
    let world = app.world_mut();
    assert!(world.query::<(&ItemValue, &ChildOf)>().iter(world).filter(|(value, _)| value.0.is_some())
        .all(|(_, parent)| world.get::<Node>(parent.parent()).unwrap().display == Display::None));
    assert!(world.query::<&Text>().iter(world).any(|text| text.as_str() == "网格"));

    app.world_mut().get_mut::<Node>(section).unwrap().display = Display::None;
    app.update();
    assert_eq!(field_text(&mut app, SidebarField::Section), "局部变换 · 静置");

    // 同一个文件里另一个节点的属性仍需显示，即使场景旧编辑面板本帧仍可见。
    let world = app.world_mut();
    world.get_mut::<Node>(section).unwrap().display = Display::Flex;
    let raw = index.node_row(1).unwrap();
    let mut tree = world.resource_mut::<GlbTreeSelection>();
    tree.select(path, index.get(raw).unwrap().content_item(), false, false, false);
    tree.properties = index.properties(raw);
    app.update();
    assert_eq!(field_text(&mut app, SidebarField::Section), "局部变换 · 静置");
    let world = app.world_mut();
    assert!(world.query::<&Text>().iter(world).any(|text| text.as_str() == "4.000   5.000   6.000"));
}

#[test]
fn selected_glb_item_replaces_file_properties_and_restores_root() {
    use crate::ui::{asset_preview::DocumentState, gltf_browser::content::{decode, Kind}};
    use crate::ui::sidebars::{EditorSidebarHelp, SceneEditorSidebarHelpButton};
    use feathrise_editor_animation_model::request::{GlbTreeSelection, OpenTreeClip};
    let (mut app, host) = page();
    app.add_systems(PostUpdate, bevy::ui::widget::text_system.after(ui_layout_system));
    app.world_mut().get_mut::<Node>(host).unwrap().width = px(265);
    app.world_mut().resource_mut::<UiScale>().0 = 1.5;
    app.init_resource::<DocumentState>().init_resource::<GlbTreeSelection>();
    let world = app.world_mut();
    let selected = world.resource::<SceneEditorState>().selected_asset.clone().unwrap();
    let path = world.resource::<DocumentState>().asset_root().join(&selected);
    let fields = world.query_filtered::<Entity, With<AssetItemFields>>().single(world).unwrap();
    let file = world.query_filtered::<Entity, With<AssetFileProperties>>().single(world).unwrap();
    let index = decode(br#"{
        "animations":[{"name":"Walk","channels":[{"target":{"node":1}}],"samplers":[{"input":0}]}],
        "accessors":[{"max":[2]}],"scenes":[{"nodes":[0]}],
        "nodes":[{"name":"Root","children":[1],"mesh":0},{"name":"Hand","translation":[1,2,3]}],
        "skins":[{"joints":[1]}],"meshes":[{"name":"ShenZhaoxue_Mixamo_Rigged_Body_Mesh","primitives":[{"material":0}]}],
        "materials":[{"name":"Bronze","doubleSided":true}],"textures":[{"name":"Albedo","source":0}],
        "images":[{"name":"Pixels","mimeType":"image/png"}]
    }"#, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    // 相邻选择使用不同的独有字段，核对真正挂到右栏的文字和按钮，能发现旧对象行没有被移除。
    let mut last_value = None;
    for (kind, name, section, unique) in [
        (Kind::Animation, "Walk", "片段属性", "2.000 秒"),
        (Kind::Joint, "Hand", "局部变换 · 静置", "1.000   2.000   3.000"),
        (Kind::Mesh(1), "ShenZhaoxue_Mixamo_Rigged_Body_Mesh", "网格属性", "Mesh0"),
        (Kind::Primitive { mesh: 0 }, "图元 0", "图元属性", "Mesh0/Primitive0"),
        (Kind::Material, "Bronze", "材质属性", "OPAQUE"),
        (Kind::Texture, "Albedo", "纹理属性", "Texture0"),
        (Kind::Image, "Pixels", "图像属性", "image/png"),
    ] {
        let raw = (0..index.len()).find(|&raw| index.get(raw).is_some_and(|row| row.kind == kind)).unwrap();
        let mut tree = app.world_mut().resource_mut::<GlbTreeSelection>();
        tree.select(path.clone(), index.get(raw).unwrap().content_item(), false, false, false);
        tree.properties = index.properties(raw);
        app.update();
        assert_eq!(field_text(&mut app, SidebarField::Name), name);
        assert_eq!(field_text(&mut app, SidebarField::Section), section);
        let world = app.world_mut();
        if kind == Kind::Mesh(1) {
            let (help, _, help_position) = world.query::<(&ComputedNode, &SceneEditorSidebarHelpButton, &UiGlobalTransform)>()
                .iter(world).find(|(_, button, _)| button.0 == EditorSidebarHelp::Assets).unwrap();
            let help_bounds = Rect::from_center_size(help_position.translation, help.size());
            let (node, _, position, layout) = world.query::<(&ComputedNode, &AssetSidebarText, &UiGlobalTransform, &bevy::text::TextLayoutInfo)>()
                .iter(world).find(|(_, field, _, _)| field.0 == SidebarField::Name).unwrap();
            assert!(help_bounds.width() > 0.0 && help_bounds.height() > 0.0);
            assert_eq!(layout.glyphs.len(), name.chars().count());
            assert!(layout.glyphs.last().unwrap().line_index > 0, "真实网格名在常用栏宽必须换行");
            let title_bounds = Rect::from_center_size(position.translation, node.size());
            assert!(title_bounds.max.y <= help_bounds.min.y + 1.0);
            // 帮助在类型行。逐字核对长标题在自己的整行内完整换行。
            for glyph in &layout.glyphs {
                let extent = node.content_box().min + glyph.position + glyph.atlas_info.rect.size() * 0.5;
                let bottom_right = position.affine().transform_point2(extent);
                assert!(bottom_right.x <= title_bounds.max.x + 1.0);
                assert!(bottom_right.y <= title_bounds.max.y + 1.0);
            }
        }
        assert_eq!(world.get::<Node>(file).unwrap().display, Display::None);
        let texts = world.query::<&Children>().query(world).iter_descendants(fields)
            .filter_map(|e| world.get::<Text>(e).map(|text| text.as_str())).collect::<Vec<_>>();
        assert!(texts.contains(&unique), "{name} 缺少字段值 {unique}：{texts:?}");
        assert!(last_value.is_none_or(|value| !texts.contains(&value)), "{name} 留下了上一项字段");
        assert_eq!(world.query::<&OpenTreeClip>().iter(world).count(), usize::from(kind == Kind::Animation));
        last_value = Some(unique);
    }
    app.world_mut().resource_mut::<GlbTreeSelection>().clear();
    app.update();
    assert_eq!(field_text(&mut app, SidebarField::Name), selected.rsplit('/').next().unwrap());
    assert_eq!(field_text(&mut app, SidebarField::Kind), "模型 · GLB");
    assert_eq!(field_text(&mut app, SidebarField::Path), format!("assets/{selected}"));
    assert!(field_text(&mut app, SidebarField::Section).is_empty());
    assert_eq!(app.world().get::<Node>(file).unwrap().display, Display::Flex);
    assert!(app.world().get::<Children>(fields).is_none_or(|c| c.is_empty()));
}

fn selected_bone_page() -> App {
    use feathrise_editor_core::PresetWorkspaceState;
    use crate::ui::{asset_preview::DocumentState, gltf_browser::content::decode};
    use feathrise_editor_animation_model::{
        data::tests::test_document, media::{AssetPreviewWorkspace, ExpandedAssetPreview},
        preview::{Pose, PreviewRuntime, SourceIdentity}, request::GlbTreeSelection,
        resources::{AnimationEditorState, Session},
    };
    use feathrise_editor_core::PresetWorkspaceTab;
    use std::sync::{Arc, atomic::AtomicBool};
    let (mut app, _) = page();
    app.init_resource::<DocumentState>().init_resource::<GlbTreeSelection>().init_resource::<PresetWorkspaceState>();
    let world = app.world_mut();
    let file = world.resource::<SceneEditorState>().selected_asset.clone().unwrap();
    let path = world.resource::<DocumentState>().asset_root().join(&file);
    let index = decode(br#"{"scenes":[{"nodes":[0]}],"nodes":[{"name":"Hip","translation":[1,2,3]}],"skins":[{"joints":[0]}]}"#, &AtomicBool::new(false)).unwrap();
    let row = index.node_row(0).unwrap();
    let mut tree = world.resource_mut::<GlbTreeSelection>();
    tree.select(path.clone(), index.get(row).unwrap().content_item(), false, false, false);
    tree.properties = index.properties(row);
    world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
    world.insert_resource(AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
        id: 1, path: file, return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
        framed: true, target: default(), audio_position: 0.,
    }), ..default() });
    let mut preview = world.resource_mut::<AssetPreviewState>();
    preview.selected_tab = Some(1);
    preview.render_visible = true;
    preview.content = AssetPreviewContent::Model { handle: default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Ready };
    preview.model = Some(AssetPreviewModelSession::new(17, default()));
    let session = Session::new(test_document());
    let document = Arc::downgrade(&session.document);
    let mut animation = AnimationEditorState::default();
    animation.active = Some(path.clone());
    animation.visible = true;
    let source = SourceIdentity { path: path.clone(), revision: animation.source_revision(), scene: Entity::PLACEHOLDER };
    animation.sessions.insert(path, session);
    world.insert_resource(animation);
    world.insert_resource(PreviewRuntime { published_pose: Some(Arc::new(Pose {
        document, clip: 0, draft: None, time: 0.5, local: vec![Transform::from_xyz(0.25, 0., 0.)],
        materials: Default::default(), morph_weights: Default::default(), model_local: None, world: vec![], rig: Default::default(), model_world: None, skeleton: Arc::from([]),
        bounds: AssetPreviewModelBounds { minimum: Vec3::ZERO, maximum: Vec3::ONE },
    })), identity: Some(source), complete: true, ..default() });
    app
}

fn position(app: &mut App) -> (Entity, String) {
    let world = app.world_mut();
    world.query::<(Entity, &ItemValue, &Text)>().iter(world).find_map(|(id, field, text)|
        matches!(field.0, Some(LocalField::Position)).then(|| (id, text.0.clone()))).unwrap()
}

#[test]
fn selected_clip_button_tracks_open_switch_and_close_without_tree_input() {
    use feathrise_editor_animation_model::{media::AssetPreviewWorkspace, request::{GlbTreeSelection, OpenTreeClip},
        resources::AnimationEditorState};
    let mut app = selected_bone_page();
    let world = app.world_mut();
    world.resource_mut::<AssetPreviewWorkspace>().central_active = true;
    let index = crate::ui::gltf_browser::content::decode(br#"{"animations":[{"name":"Walk"}]}"#,
        &std::sync::atomic::AtomicBool::new(false)).unwrap();
    let mut tree = world.resource_mut::<GlbTreeSelection>();
    let path = tree.path.clone().unwrap();
    tree.select(path, index.get(0).unwrap().content_item(), false, false, false);
    tree.properties = index.properties(0);
    // 树行始终选中第一个片段。换片时入口应能打开它，切回来或关闭后也要立即同步。
    for (open, clip, buttons) in [(false, 0, 1), (true, 0, 0), (true, 1, 1), (true, 0, 0), (false, 0, 1)] {
        let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = animation.current_mut().unwrap();
        session.select_clip(clip);
        session.timeline_open = open;
        app.update();
        assert_eq!(field_text(&mut app, SidebarField::Section), "片段属性");
        let world = app.world_mut();
        assert_eq!(world.query::<&OpenTreeClip>().iter(world).count(), buttons, "open={open} clip={clip}");
    }
}

#[test]
fn selected_glb_bone_tracks_published_frames_and_uncommitted_pose_in_place() {
    use feathrise_editor_animation_model::{resources::AnimationEditorState, types::PoseProperty};
    let mut app = selected_bone_page();
    app.update();
    let (entity, value) = position(&mut app);
    assert_eq!(value, "0.250   0.000   0.000");
    assert_eq!(field_text(&mut app, SidebarField::Section), "局部变换 · 当前姿势");
    app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap()
        .set_pose(0, Transform::from_xyz(0.75, 2., 0.), PoseProperty::Translation);
    app.update();
    assert_eq!(position(&mut app), (entity, "0.750   2.000   0.000".into()), "拖动尚未插帧，复用原字段立即显示草稿");
    let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
    let session = animation.current_mut().unwrap();
    session.pose = None;
    session.select_clip(1);
    app.update();
    assert_eq!(position(&mut app), (entity, "1.000   2.000   3.000".into()), "前一片段的旧姿势不能占用新片段属性");
    assert_eq!(field_text(&mut app, SidebarField::Section), "局部变换 · 静置");
}

#[test]
fn selected_glb_bone_uses_only_the_published_target_bank_for_embedded_and_project_motion() {
    use crate::ui::asset_preview::DocumentState;
    use feathrise_editor_animation_model::{
        data::tests::test_document, media::DisplayedModelDocument, preview::PreviewRuntime,
        request::{PreviewRigAnimation, RigPreviewRequest}, resources::{AnimationEditorState, BindingState, Session},
        types::{BindingIdentity, BindingTarget, ModelBank, SkeletonMapping},
    };
    use std::sync::Arc;

    for external in [false, true] {
        let mut app = selected_bone_page();
        let world = app.world_mut();
        let file = world.resource::<SceneEditorState>().selected_asset.clone().unwrap();
        let asset_root = world.resource::<DocumentState>().asset_root().to_owned();
        let mut animation = world.resource_mut::<AnimationEditorState>();
        let model = animation.document_snapshot().unwrap();
        animation.embedded_motion = !external;
        if external {
            let source = asset_root.join("motion.glb");
            animation.sessions.insert(source.clone(), Session::new(test_document()));
            animation.rig_preview = Some(RigPreviewRequest {
                source, ticket: 1, ready: true, failed: false,
                request: PreviewRigAnimation { model_path: file.clone(), animation_path: "motion.glb".into(),
                    clip_index: 0, host_path: file.clone(), host_generation: 17, host_tab: 1, asset_root, recheck_source: false },
            });
        }
        let identity = BindingIdentity {
            source: animation.source().unwrap().to_owned(), revision: animation.source_revision(),
            model: file, request: animation.model_binding_revision, retarget: external,
            embedded_generation: (!external).then_some(17),
            target: Some(BindingTarget { root: Entity::PLACEHOLDER, generation: 17,
                document: Arc::downgrade(&model), scene: default() }),
        };
        let motion = animation.document_snapshot().unwrap();
        let mut preview = world.resource_mut::<AssetPreviewState>();
        preview.model.as_mut().unwrap().scene_ready = true;
        preview.displayed_document = Some(DisplayedModelDocument { document: model, root: Entity::PLACEHOLDER,
            generation: 17, gltf: default(), scene: default(), valid: true, complete_root: true });
        let mut runtime = world.resource_mut::<PreviewRuntime>();
        runtime.in_place_hidden_scene = Some(Entity::PLACEHOLDER);
        runtime.identity.as_mut().unwrap().path = identity.source.clone();
        Arc::get_mut(runtime.published_pose.as_mut().unwrap()).unwrap().document = Arc::downgrade(&motion);
        runtime.front = 1;
        // 目标骨骼在模型中是 0，在工程动作中是 7。旧容器、源通道和显示实体故意给不同的值。
        let banks = std::array::from_fn(|bank| {
            let joint = world.spawn(Transform::from_xyz(4.0 + bank as f32, 0., 0.)).id();
            let mut result = ModelBank { scanned: true, root: Some(world.spawn(Visibility::Inherited).id()), ..default() };
            result.nodes.insert(if external { 7 } else { 0 }, joint);
            if external { result.model_nodes.insert(0, joint); }
            result
        });
        world.insert_resource(BindingState { identity: Some(identity), active: true, handle: Some(default()), banks,
            mapping: Some(SkeletonMapping { names: default(), retarget: None, embedded_nodes: default() }), ..default() });
        app.update();
        let (entity, value) = position(&mut app);
        assert_eq!(value, "5.000   0.000   0.000");
        assert_eq!(field_text(&mut app, SidebarField::Section), "局部变换 · 当前姿势");
        let stale = |app: &mut App| {
            app.update();
            assert_eq!(position(app), (entity, "1.000   2.000   3.000".into()));
            assert_eq!(field_text(app, SidebarField::Section), "局部变换 · 静置");
        };
        app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(2);
        stale(&mut app);
        app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(1);
        app.world_mut().resource_mut::<BindingState>().revision += 1;
        stale(&mut app);
        app.world_mut().resource_mut::<BindingState>().revision -= 1;
        app.world_mut().resource_mut::<PreviewRuntime>().complete = false;
        stale(&mut app);
        app.world_mut().resource_mut::<PreviewRuntime>().complete = true;
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().select_clip(1);
        stale(&mut app);
    }
}

#[test]
fn selected_item_fields_preview_and_native_document_entities_remain_unique() {
    let (mut app, _) = page();
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, With<SceneEditorRightPanelScroll>>()
            .iter(world)
            .count(),
        1
    );
    assert!(
        world
            .query_filtered::<Entity, With<SceneEditorAssetRow>>()
            .iter(world)
            .count() >= crate::ui::rows::ASSET_ROW_COUNT,
        "资产保留最小可见池；大视口可以增容，不能再把十二槽当作目录页数"
    );
    assert_eq!(
        world
            .query_filtered::<Entity, With<AssetItemFields>>()
            .iter(world)
            .count(),
        1
    );
    assert_eq!(
        world
            .query::<&AssetPreviewAction>()
            .iter(world)
            .filter(|action| matches!(action, AssetPreviewAction::PreviewSelected))
            .count(),
        1
    );
    assert_eq!(
        world
            .query_filtered::<Entity, (With<DocumentSource>, With<EditableText>)>()
            .iter(world)
            .count(),
        1
    );
    assert_eq!(
        world
            .query_filtered::<Entity, With<AssetPreviewPanel>>()
            .iter(world)
            .count(),
        1
    );
    assert_eq!(
        world
            .query_filtered::<Entity, With<AssetPreviewCanvas>>()
            .iter(world)
            .count(),
        1
    );
    // 文件栏只保留两个文件动作。视图工具栏由公共工作台唯一挂载，不能再在文件栏创建一份。
    let mut actions: Vec<_> = world
        .query_filtered::<&SceneEditorActionButton, Without<crate::viewport::components::ViewportHost>>()
        .iter(world)
        .map(|button| button.0)
        .collect();
    actions.sort_by_key(|action| format!("{action:?}"));
    assert_eq!(actions.len(), 2);
    for expected in [
        EditorAction::AssetFolderUp,
        EditorAction::RefreshAssets,
    ] {
        assert!(actions.contains(&expected));
    }
    assert_eq!(world.query_filtered::<Entity, (With<SceneEditorActionButton>, With<crate::viewport::components::ViewportHost>)>()
        .iter(world).count(), 0);
    assert!(
        world
            .query_filtered::<Entity, With<AssetPreviewCamera>>()
            .iter(world)
            .next()
            .is_none()
    );
}

#[test]
fn stable_rows_keep_text_generation_when_unrelated_editor_status_changes() {
    let (mut app, _) = page();
    for mode in [AssetBrowserViewMode::List, AssetBrowserViewMode::Thumbnails] {
        app.world_mut()
            .resource_mut::<EditorSettings>()
            .asset_browser_view_mode = mode;
        settle(&mut app);
        let mut labels = app
            .world_mut()
            .query_filtered::<(Entity, Ref<Text>), With<SceneEditorAssetRowText>>();
        let before: Vec<_> = labels
            .iter(app.world())
            .map(|(entity, text)| (entity, text.last_changed()))
            .collect();
        for index in 0..4 {
            app.world_mut().resource_mut::<SceneEditorState>().status =
                format!("其他工具反馈 {index}");
            app.update();
        }
        let after: Vec<_> = labels
            .iter(app.world())
            .map(|(entity, text)| (entity, text.last_changed()))
            .collect();
        assert_eq!(before, after, "列表和卡片名称不能逐帧来回改写 {mode:?}");
    }
}

#[test]
fn both_modes_fit_real_cjk_font_at_four_widths_scales_and_dpi_without_rebuilding() {
    let (mut app, host) = page();
    let world = app.world_mut();
    let refresh = world.query::<(Entity, &SceneEditorActionButton)>().iter(world)
        .find_map(|(entity, action)| (action.0 == EditorAction::RefreshAssets).then_some(entity)).unwrap();
    let thumbnails = world.query_filtered::<Entity, With<crate::ui::asset_thumbnails::ViewModeButton>>()
        .single(world).unwrap();
    let folder = world.query_filtered::<Entity, With<SceneEditorAssetFolderText>>().single(world).unwrap();
    let toolbar = world.get::<ChildOf>(refresh).unwrap().parent();
    assert_eq!(world.get::<ChildOf>(thumbnails).unwrap().parent(), toolbar);
    // 文件路径现在位于「上级 / 路径 / 激活方式」行内。将完整工具区接回测试列，
    // 和下方的资产列表一起按真实列宽排版，路径不能依赖旧的直属父节点关系。
    let files = world.get::<ChildOf>(toolbar).unwrap().parent();
    assert!(world.query::<&ChildOf>().query(world).iter_ancestors(folder).any(|entity| entity == files));
    world.entity_mut(files).insert(ChildOf(host));
    world.get_mut::<Node>(files).unwrap().display = Display::Flex;
    world.get_mut::<Node>(folder).unwrap().display = Display::Flex;
    let rows: Vec<_> = world
        .query_filtered::<Entity, With<SceneEditorAssetRow>>()
        .iter(world)
        .collect();
    let item_hosts: Vec<_> = world
        .query_filtered::<Entity, With<AssetItemFields>>()
        .iter(world)
        .collect();
    let source = world
        .query_filtered::<Entity, (With<DocumentSource>, With<EditableText>)>()
        .single(world)
        .unwrap();
    let source_parent = world.get::<ChildOf>(source).unwrap().parent();
    let panel = world
        .query_filtered::<Entity, With<AssetPreviewPanel>>()
        .single(world)
        .unwrap();
    let selected = world.resource::<SceneEditorState>().selected_asset.clone();
    let target = world
        .resource::<AssetPreviewState>()
        .model
        .as_ref()
        .unwrap()
        .target;
    for mode in [AssetBrowserViewMode::List, AssetBrowserViewMode::Thumbnails] {
        app.world_mut()
            .resource_mut::<EditorSettings>()
            .asset_browser_view_mode = mode;
        for width in [260.0, 320.0, 420.0, 560.0] {
            app.world_mut().get_mut::<Node>(host).unwrap().width = px(width);
            for scale in [0.6, 1.0, 1.5] {
                app.world_mut().resource_mut::<UiScale>().0 = scale;
                for dpi in [1.0, 2.0] {
                    let world = app.world_mut();
                    for mut camera in world.query::<&mut Camera>().iter_mut(world) {
                        camera.computed.target_info.as_mut().unwrap().scale_factor = dpi;
                    }
                    settle(&mut app);
                    let world = app.world_mut();
                    let size = world.get::<ComputedNode>(host).unwrap().size().x;
                    assert!((size - width * scale * dpi).abs() < 1.1);
                    let center = world.get::<UiGlobalTransform>(host).unwrap().translation.x;
                    let refresh_position = world.get::<UiGlobalTransform>(refresh).unwrap().translation;
                    let thumbnail_position = world.get::<UiGlobalTransform>(thumbnails).unwrap().translation;
                    let thumbnail_size = world.get::<ComputedNode>(thumbnails).unwrap().size();
                    assert!((refresh_position.y - thumbnail_position.y).abs() <= 1.0);
                    assert!((thumbnail_size.x - 22.0 * scale * dpi).abs() <= 1.1);
                    assert!(thumbnail_position.x + thumbnail_size.x / 2.0 <= center + size / 2.0 + 1.1);
                    assert!(rows.iter().all(|entity| world.get::<SceneEditorAssetRow>(*entity).is_some()),
                        "窗口与模式变化可以扩池，不能重建原行实体");
                    let current_rows = world.query_filtered::<Entity, With<SceneEditorAssetRow>>().iter(world).collect::<Vec<_>>();
                    for entity in current_rows.iter().chain(item_hosts.iter()) {
                        let node = world.get::<Node>(*entity).unwrap();
                        if node.display == Display::None {
                            continue;
                        }
                        let computed = world.get::<ComputedNode>(*entity).unwrap();
                        let position = world
                            .get::<UiGlobalTransform>(*entity)
                            .unwrap()
                            .translation
                            .x;
                        assert!(
                            position - computed.size().x / 2.0 >= center - size / 2.0 - 1.1,
                            "左侧溢出 {width}/{scale}/{dpi}/{mode:?}"
                        );
                        assert!(
                            position + computed.size().x / 2.0 <= center + size / 2.0 + 1.1,
                            "右侧溢出 {width}/{scale}/{dpi}/{mode:?}"
                        );
                    }
                    for (marker, computed, position) in world
                        .query::<(&AssetSidebarText, &ComputedNode, &UiGlobalTransform)>()
                        .iter(world)
                    {
                        if computed.is_empty() {
                            continue;
                        }
                        assert!(
                            position.translation.x + computed.size().x / 2.0
                                <= center + size / 2.0 + 1.1,
                            "完整文件信息溢出 {:?}",
                            marker.0
                        );
                    }
                    for (computed, position) in world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SceneEditorAssetFolderText>>().iter(world) {
                        assert!(position.translation.x + computed.size().x / 2.0 <= center + size / 2.0 + 1.1);
                        assert!(position.translation.y - computed.size().y / 2.0 > thumbnail_position.y);
                        assert!(computed.size().y > 20.0 * scale * dpi, "长中文路径应换行");
                    }
                    let copy = world.query_filtered::<(Entity, &ComputedNode, &UiGlobalTransform), With<AssetSidebarCopyPath>>().single(world).unwrap();
                    assert!((copy.1.size().y - 26.0 * scale * dpi).abs() <= 1.1);
                    let copy_text = world.get::<Children>(copy.0).unwrap()[0];
                    assert!(
                        (world
                            .get::<UiGlobalTransform>(copy_text)
                            .unwrap()
                            .translation
                            .y
                            - copy.2.translation.y)
                            .abs()
                            <= 1.1,
                        "按钮文字必须垂直居中"
                    );
                    assert_eq!(
                        world.get::<ChildOf>(source).unwrap().parent(),
                        source_parent
                    );
                    for (layout, computed) in world.query_filtered::<(&TextLayout, &ComputedNode), With<SceneEditorAssetRowText>>().iter(world) {
                        if computed.is_empty() { continue; } // 缩略图需要的槽更少；未绑定隐藏行保留旧样式，不能当成当前可见内容。
                        assert_eq!(layout.linebreak, if mode == AssetBrowserViewMode::List {
                            bevy::text::LineBreak::NoWrap
                        } else { bevy::text::LineBreak::AnyCharacter });
                        assert!(computed.size().x <= size + 1.1);
                    }
                    assert!(world.get::<AssetPreviewPanel>(panel).is_some());
                    assert_eq!(world.resource::<SceneEditorState>().selected_asset, selected);
                    assert_eq!(
                        world
                            .resource::<AssetPreviewState>()
                            .model
                            .as_ref()
                            .unwrap()
                            .target,
                        target
                    );
                }
            }
        }
    }
}

#[test]
fn empty_and_deep_directory_use_full_height_and_low_window_keeps_original_scroll() {
    let (mut app, host) = page();
    let world = app.world_mut();
    let root = world
        .query_filtered::<Entity, With<SceneEditorRightPanelScroll>>()
        .single(world)
        .unwrap();
    let source = world
        .query_filtered::<Entity, (With<DocumentSource>, With<EditableText>)>()
        .single(world)
        .unwrap();
    let browser = world.query::<(Entity, &crate::ui::project_browser::ProjectBrowserContent)>().iter(world)
        .find_map(|(entity, content)| (content.0 == crate::ui::project_browser::ProjectBrowserView::Assets).then_some(entity)).unwrap();
    app.world_mut().get_mut::<Node>(host).unwrap().height = px(160);
    app.world_mut().get_mut::<ScrollPosition>(root).unwrap().y = 49.0;
    for mode in [AssetBrowserViewMode::List, AssetBrowserViewMode::Thumbnails] {
        app.world_mut()
            .resource_mut::<EditorSettings>()
            .asset_browser_view_mode = mode;
        for count in [0_usize, 1, 12, 13, 192] {
            {
                let mut catalog = app.world_mut().resource_mut::<EditorAssetCatalog>();
                catalog.entries = entries(count);
                catalog.requested_revision = catalog.requested_revision.wrapping_add(1);
                catalog.applied_revision = catalog.requested_revision;
            }
            app.world_mut().get_mut::<ScrollPosition>(browser).unwrap().y = 0.;
            settle(&mut app);
            let world = app.world_mut();
            let pool = world
                .query_filtered::<(&Node, &ComputedNode), With<SceneEditorAssetList>>()
                .single(world)
                .unwrap();
            assert_eq!(
                pool.0.display,
                if count == 0 {
                    Display::None
                } else {
                    Display::Flex
                }
            );
            if mode == AssetBrowserViewMode::List {
                let height = count as f32 * feathrise_editor_ui::metrics::ROW_HEIGHT + count.saturating_sub(1) as f32 * 2.0;
                assert_eq!(pool.0.height, px(height));
            } else {
                let grid = crate::ui::asset_thumbnails::grid_layout(pool.1.size().x * pool.1.inverse_scale_factor(), count);
                let rows = count.div_ceil(grid.columns);
                let height = rows as f32 * crate::ui::asset_thumbnails::TILE_HEIGHT
                    + rows.saturating_sub(1) as f32 * crate::ui::asset_thumbnails::TILE_GAP;
                assert_eq!(pool.0.height, px(height), "缩略图滚动高度覆盖完整目录，而非可见池容量");
                if count == 1 { assert!(pool.1.size().y < 160.0, "单文件只保留一行卡片"); }
            }
            let catalog = world.resource::<EditorAssetCatalog>();
            let visible = catalog.visible_count;
            assert!(visible <= count);
            if count == 0 { assert_eq!(visible, 0); } else { assert!(visible > 0); }
            assert_eq!(
                world
                    .query::<(&SceneEditorAssetRow, &Node)>()
                    .iter(world)
                    .filter(|(_, node)| node.display != Display::None)
                    .count(),
                visible
            );
            assert!(world.get::<EditableText>(source).is_some());
            assert_eq!(world.get::<ScrollPosition>(root).unwrap().y, 49.0);
            for text in world.query_filtered::<&Text, With<SceneEditorAssetListTitle>>().iter(world) {
                assert!(!text.contains('页'), "连续目录摘要不能再显示页码：{}", text.0);
            }
            if count > 13 {
                let pool_size = world.query_filtered::<Entity, With<SceneEditorAssetRow>>().iter(world).count();
                assert!(pool_size < count, "目录数据不能各自创建一个UI行实体");
                let viewport = world.get::<ComputedNode>(browser).unwrap();
                let maximum = (viewport.content_size().y - viewport.size().y).max(0.) * viewport.inverse_scale_factor();
                world.get_mut::<ScrollPosition>(browser).unwrap().y = maximum;
                settle(&mut app);
                let world = app.world_mut();
                let item = world.query::<(&SceneEditorAssetRow, &Node, &ComputedNode, &UiGlobalTransform)>().iter(world)
                    .find_map(|(row, node, computed, transform)| (row.entry_index == Some(count - 1) && node.display != Display::None)
                        .then(|| Rect::from_center_size(transform.translation, computed.size())))
                    .expect("滚动到末尾必须绑定原十二槽以外的最后一个文件");
                let viewport = world.get::<ComputedNode>(browser).unwrap();
                let clip = Rect::from_center_size(world.get::<UiGlobalTransform>(browser).unwrap().translation, viewport.size());
                assert!(item.max.y > clip.min.y && item.min.y < clip.max.y,
                    "低窗口最后一项也须实际可见；超高缩略图可部分显示：{item:?}/{clip:?}");
                assert_eq!(world.query_filtered::<Entity, With<SceneEditorAssetRow>>().iter(world).count(), pool_size,
                    "同一视口滚动不能继续增加UI行实体");
                assert_eq!(world.get::<ScrollPosition>(root).unwrap().y, 49.0,
                    "工程目录滚动不得改动独立右侧属性滚动");
            }
        }
    }
}
