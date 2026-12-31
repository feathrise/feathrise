//! 复用正式F12根、右键菜单及原生输入的离屏GPU验证；外部打开仅记录意图。

use feathrise_editor_ui::UiInteraction;
use super::super::super::resources::DocumentState;
use super::super::gpu_tests as gpu;
use feathrise_editor_documents_model::{
    project_search::{OpenAssetReferences, ReferenceTabAction},
    search::{components::*, constants::ROW_SLOTS},
};
use feathrise_editor_project_search::testing::{self, AssetSearchState, ContentIdentity, ReferenceWorkspace, ResultRow};
use crate::ui::{
    asset_context_menu,
    external_files::{self, ExternalEditor, ExternalEditors},
};
use bevy::{input::ButtonState, prelude::*, text::EditableText};
use feathrise_editor_core::PresetWorkspaceState;
use sha2::{Digest, Sha256};

fn references(app: &App) -> &AssetSearchState {
    let tab = app.world().resource::<ReferenceWorkspace>();
    assert!(tab.active(app.world().resource::<PresetWorkspaceState>().active_tab));
    &tab.search
}

/// 中央定位会切到正文，必须真实点击引用标签再检查保留的行池、刷新和外部打开按钮。
fn return_to_references(app: &mut App, window: Entity, camera: Entity) {
    let world = app.world_mut();
    let (entity, _, transform) = world.query::<(Entity, &ReferenceTabAction, &UiGlobalTransform)>()
        .iter(world).find(|(_, action, _)| **action == ReferenceTabAction::Activate).unwrap();
    let position = transform.affine().translation;
    super::super::super::tests::gpu_click(app, window, camera, position, MouseButton::Left, |app, state| {
        if state == ButtonState::Pressed {
            assert_eq!(*app.world().get::<UiInteraction>(entity).unwrap(), UiInteraction::Pressed);
        }
        testing::reference_input(app.world_mut());
    });
    gpu::settle(app);
}


fn menu_click(app: &mut App, window: Entity, camera: Entity, entity: Entity, button: MouseButton) {
    let position = app
        .world()
        .get::<UiGlobalTransform>(entity)
        .unwrap()
        .affine()
        .translation;
    super::super::super::tests::gpu_click(app, window, camera, position, button, |app, state| {
        if state == ButtonState::Pressed {
            assert_eq!(
                *app.world().get::<UiInteraction>(entity).unwrap(),
                if button == MouseButton::Right {
                    UiInteraction::Hovered
                } else {
                    UiInteraction::Pressed
                }
            );
        }
        asset_context_menu::control_menu_for_tests(app.world_mut());
    });
    gpu::frames(app, 4); // 正式鼠标门经历菜单关闭与完整静默帧，不能在按住/松键帧启动查询。
}

fn assert_reference_pixels(app: &mut App, filename: &str) {
    // CPU文字/裁剪正常仍可能漏绘；读取实际GPU快照，检查顶部、中间和底部引用行。
    let path = crate::gpu::gpu_snapshot_dir(".local/validation").join(filename);
    let image = image::open(path).unwrap().to_rgba8();
    let world = app.world_mut();
    let labels = gpu::panel_entities::<SearchLabel>(world);
    let mut checked = 0;
    for (_, label, node, transform) in world
        .query::<(Entity, &SearchLabel, &ComputedNode, &UiGlobalTransform)>()
        .iter(world)
        .filter(|(entity, ..)| labels.contains(entity))
    {
        let SearchLabel::Row(slot @ (1 | 5 | 10)) = label else {
            continue;
        };
        checked += 1;
        let bounds = Rect::from_center_size(transform.affine().translation, node.size());
        let mut bright = 0;
        for y in bounds.min.y.max(0.0) as u32..(bounds.max.y.ceil() as u32).min(image.height()) {
            for x in bounds.min.x.max(0.0) as u32..(bounds.max.x.ceil() as u32).min(image.width()) {
                let pixel = image.get_pixel(x, y).0;
                bright += usize::from(pixel[0] > 100 && pixel[1] > 100 && pixel[2] > 100);
            }
        }
        assert!(
            bright > 32,
            "{filename} 的引用行没有可见文字：第{slot}行 · {bounds:?}"
        );
    }
    assert_eq!(checked, 3);
}

fn assert_reference_text_visible(app: &mut App) {
    let world = app.world_mut();
    let labels = gpu::panel_entities::<SearchLabel>(world);
    let (entity, _, text, node) = world
        .query::<(Entity, &SearchLabel, &Text, &ComputedNode)>()
        .iter(world)
        .find(|(entity, label, _, _)| labels.contains(entity) && matches!(label, SearchLabel::Row(1)))
        .unwrap();
    assert!(text.0.contains("/presets/0/model_path"));
    assert!(node.size().x > 100.0, "引用文字宽度不足：{:?}", node.size());
    assert!(node.size().y > 0.0, "引用文字高度不足：{:?}", node.size());
    assert!(
        !world
            .get::<bevy::text::TextLayoutInfo>(entity)
            .unwrap()
            .glyphs
            .is_empty(),
        "引用文字没有可绘制字形"
    );
    assert!(
        world.get::<InheritedVisibility>(entity).unwrap().get(),
        "引用文字继承了隐藏状态"
    );
    let position = world
        .get::<UiGlobalTransform>(entity)
        .unwrap()
        .affine()
        .translation;
    if let Some(clip) = world.get::<bevy::ui::CalculatedClip>(entity) {
        assert!(
            clip.contains_point(position),
            "引用文字位于裁剪区外：{position:?} · {:?}",
            clip
        );
    }
    assert!(
        world.get::<TextColor>(entity).unwrap().0.to_linear().alpha > 0.5,
        "引用文字透明"
    );
}

pub(in super::super::super) fn gpu_assert_references(
    app: &mut App,
    window: Entity,
    camera: Entity,
    target: Handle<Image>,
    width: u32,
    project: &std::path::Path,
    snapshot: fn(&mut App, Handle<Image>, &str, u32),
) {
    external_files::install_probe(app);
    let source_entity = gpu::source(app);
    let original = app
        .world()
        .resource::<DocumentState>()
        .current()
        .unwrap()
        .source
        .clone();
    let previous = app
        .world()
        .resource::<crate::resources::SceneEditorState>()
        .selected_asset
        .clone();
    let row = {
        let world = app.world_mut();
        world
            .query::<(Entity, &crate::components::SceneEditorAssetRow)>()
            .iter(world)
            .find(|(_, row)| row.entry_index == Some(1))
            .unwrap()
            .0
    };
    menu_click(app, window, camera, row, MouseButton::Right);
    assert!(
        app.world()
            .resource::<asset_context_menu::AssetContextMenuState>()
            .owns_mouse()
    );
    snapshot(
        app,
        target.clone(),
        "asset-browser-references-menu.png",
        width,
    );
    let button = {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<asset_context_menu::AssetMenuReferencesButton>>()
            .single(world)
            .unwrap()
    };
    menu_click(app, window, camera, button, MouseButton::Left);
    gpu::settle(app);
    let (ticket, index, expected, line, column) = {
        let state = references(app);
        assert_eq!(
            state.reference_target.as_deref(),
            Some("gltf/中文 空格.glb")
        );
        let result = state.current().unwrap();
        assert!(result.references);
        assert_eq!((result.hits, result.files.len()), (25, 2));
        let index = result
            .rows
            .iter()
            .position(|row| matches!(row, ResultRow::Hit(..)))
            .unwrap();
        let ResultRow::Hit(file, hit) = result.rows[index] else {
            unreachable!()
        };
        let hit = &result.files[file].hits[hit];
        assert_eq!(hit.snippet, "/presets/0/model_path");
        (state.ticket, index, hit.range.clone(), hit.line, hit.column)
    };
    assert_eq!(
        app.world()
            .resource::<crate::resources::SceneEditorState>()
            .selected_asset,
        previous
    );
    assert_eq!(
        app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .source
            .as_ref(),
        original.as_ref()
    );
    {
        let world = app.world_mut();
        assert_eq!(gpu::panel_entities::<SearchRow>(world).len(), ROW_SLOTS);
        let text = gpu::panel_entities::<SearchTextControls>(world);
        let references = gpu::panel_entities::<SearchReferenceControls>(world);
        assert!(!text.is_empty() && text.iter().all(|&e| world.get::<Node>(e).unwrap().display == Display::None));
        assert!(!references.is_empty() && references.iter().all(|&e| world.get::<Node>(e).unwrap().display == Display::Flex));
    }
    gpu::assert_result_height(app, feathrise_editor_documents_model::search::constants::VIEW_HEIGHT);
    snapshot(
        app,
        target.clone(),
        "asset-browser-references-results.png",
        width,
    );
    assert_reference_pixels(app, "asset-browser-references-results.png");

    app.insert_resource(ExternalEditors::for_tests(&[ExternalEditor::Zed]));
    assert_reference_text_visible(app);
    gpu::frames(app, 3);
    gpu::assert_external_buttons(app);
    for in_project in [false, true] {
        let before = app.world().resource::<external_files::ExternalRequestProbe>().0.len();
        gpu::click(app, window, camera, SearchAction::External { ticket, index, editor: ExternalEditor::Zed, in_project });
        let probe = app.world().resource::<external_files::ExternalRequestProbe>();
        assert_eq!(probe.0.len(), before + 1);
        assert_eq!(probe.0.last().unwrap().path, "config/模型预设.json");
        assert_eq!(probe.0.last().unwrap().action, if in_project {
            external_files::ExternalFileAction::ZedProject(Some((line, column)))
        } else { external_files::ExternalFileAction::Zed(Some((line, column))) });
    }
    assert_eq!(
        app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .source
            .as_ref(),
        original.as_ref()
    );
    app.insert_resource(ExternalEditors::default());
    gpu::frames(app, 3);
    {
        let world = app.world_mut();
        let external = gpu::panel_entities::<SearchExternalRow>(world);
        assert_eq!(external.len(), ROW_SLOTS * 2);
        assert!(external.iter().all(|&entity| world.get::<Node>(entity).unwrap().display == Display::None));
    }

    assert_reference_text_visible(app);
    // 选择同一引用行必须落在精确JSON原文范围；只新增一个中央标签，原文件仍保持。
    snapshot(
        app,
        target.clone(),
        "asset-browser-references-without-ide.png",
        width,
    );
    assert_reference_pixels(app, "asset-browser-references-without-ide.png");
    gpu::click(app, window, camera, SearchAction::Row { ticket, index });
    gpu::settle(app);
    let documents = app.world().resource::<DocumentState>();
    assert_eq!(documents.current().unwrap().path, "config/模型预设.json");
    assert!(documents.in_center());
    assert_eq!(documents.tab_count(), 2);
    assert!(!documents.current().unwrap().dirty());
    let selection = app
        .world()
        .get::<EditableText>(source_entity)
        .unwrap()
        .editor
        .raw_selection()
        .text_range();
    assert_eq!(selection, expected);
    assert_eq!(
        &documents.current().unwrap().source[selection],
        "\"gltf/中文 空格.glb#Mesh0/Primitive0\""
    );
    assert_eq!(gpu::source(app), source_entity);
    assert!(app.world().get::<ComputedNode>(source_entity).unwrap().size().y > 0.0);
    snapshot(app, target.clone(), "asset-browser-references-center-location.png", width);
    return_to_references(app, window, camera);
    assert_eq!(references(app).ticket, ticket);
    assert_reference_text_visible(app);
    snapshot(app, target.clone(), "asset-browser-references-return.png", width);
    assert_reference_pixels(app, "asset-browser-references-return.png");
    gpu::click(app, window, camera, SearchAction::Submit);
    gpu::settle(app);
    assert_eq!(references(app).current().unwrap().hits, 25);
    assert_ne!(references(app).ticket, ticket);
    gpu::chord(app, window, KeyCode::KeyF, true);
    assert!(
        app.world()
            .resource::<AssetSearchState>()
            .reference_target
            .is_none()
    );
    assert_eq!(
        app.world()
            .resource::<DocumentState>()
            .documents
            .iter()
            .find(|doc| doc.path == "基础文件.rs")
            .unwrap()
            .source
            .as_ref(),
        original.as_ref()
    );
    assert!(app.world().resource::<AssetSearchState>().open);
    assert_eq!(references(app).current().unwrap().hits, 25, "侧栏文字搜索不替换中央引用结果");

    // 第二个路径仅在夹具的 Rust 第28行第34列出现；交给正式扫描槽生成行、票据和源码摘要。
    let path = "crates/game/src/player.rs";
    let target_path = "gltf/仅源码.glb";
    let source = format!("{}{:<33}\"{target_path}\";\n", "\n".repeat(27), "const PLAYER_MODEL_PATH: &str =");
    std::fs::create_dir_all(project.join("crates/game/src")).unwrap();
    std::fs::write(project.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
    std::fs::write(project.join(path), &source).unwrap();
    let digest: [u8; 32] = Sha256::digest(source.as_bytes()).into();
    let root = app.world().resource::<DocumentState>().root.clone();
    assert_eq!(root, project.join("assets"));
    app.world_mut().write_message(OpenAssetReferences { root, path: target_path.into() });
    gpu::settle(app);
    let state = references(app);
    let ticket = state.ticket;
    assert_eq!(state.reference_target.as_deref(), Some(target_path));
    let result = state.current().unwrap();
    assert_eq!((result.files.len(), result.hits), (1, 1));
    assert_eq!(result.files[0].path, path);
    assert!(matches!(&result.files[0].identity, ContentIdentity::ProjectSource(actual) if *actual == digest));
    assert_eq!((result.files[0].hits[0].line, result.files[0].hits[0].column), (28, 34));
    gpu::assert_result_height(app, feathrise_editor_documents_model::search::constants::ROW_HEIGHT * 2.0);
    snapshot(app, target.clone(), "asset-browser-references-source-without-ide.png", width);
    let tabs = app.world().resource::<DocumentState>().tab_count();
    let requests = app.world().resource::<external_files::ExternalRequestProbe>().0.len();
    gpu::click(app, window, camera, SearchAction::Row { ticket, index: 1 });
    assert!(references(app).hint.contains("未检测到"));
    assert_eq!(app.world().resource::<external_files::ExternalRequestProbe>().0.len(), requests);
    app.insert_resource(ExternalEditors::for_tests(&[ExternalEditor::Zed]));
    gpu::frames(app, 4);
    snapshot(app, target.clone(), "asset-browser-references-source-results.png", width);
    gpu::click(app, window, camera, SearchAction::Row { ticket, index: 1 });
    let probe = app.world().resource::<external_files::ExternalRequestProbe>();
    assert_eq!(probe.0.len(), requests + 1);
    assert_eq!(probe.0.last().unwrap().path, "crates/game/src/player.rs");
    assert_eq!(probe.0.last().unwrap().action, external_files::ExternalFileAction::ProjectSource {
        editor: ExternalEditor::Zed, line: 28, column: 34, digest, in_project: true,
    });
    assert_eq!(app.world().resource::<DocumentState>().tab_count(), tabs);
    assert_eq!(gpu::source(app), source_entity);
    // 同时安装三种IDE时，正文默认项目定位；两个显式按钮分别验证单文件与项目定位。
    app.insert_resource(ExternalEditors::for_tests(&ExternalEditor::ALL));
    gpu::frames(app, 4);
    gpu::assert_external_buttons(app);
    for ide in ExternalEditor::ALL {
        let before = app.world().resource::<external_files::ExternalRequestProbe>().0.len();
        gpu::click(app, window, camera, SearchAction::ChooseEditor(ide));
        assert_eq!(app.world().resource::<AssetSearchState>().preferred_editor, Some(ide));
        assert_eq!(references(app).ticket, ticket);
        assert_eq!(app.world().resource::<external_files::ExternalRequestProbe>().0.len(), before);
        for (action, in_project) in [
            (SearchAction::Row { ticket, index: 1 }, true),
            (SearchAction::External { ticket, index: 1, editor: ide, in_project: false }, false),
            (SearchAction::External { ticket, index: 1, editor: ide, in_project: true }, true),
        ] {
            gpu::click(app, window, camera, action);
            let probe = app.world().resource::<external_files::ExternalRequestProbe>();
            assert_eq!(probe.0.last().unwrap().action, external_files::ExternalFileAction::ProjectSource {
                editor: ide, line: 28, column: 34, digest, in_project,
            });
        }
        assert_eq!(app.world().resource::<external_files::ExternalRequestProbe>().0.len(), before + 3);
        assert_eq!(app.world().resource::<DocumentState>().tab_count(), tabs);
        assert_eq!(gpu::source(app), source_entity);
    }
    snapshot(app, target, "asset-browser-references-editor-choice.png", width);
    app.insert_resource(ExternalEditors::for_tests(&[ExternalEditor::Zed]));
    gpu::frames(app, 4);
    {
        let world = app.world_mut();
        let options = gpu::panel_entities::<SearchEditorOption>(world);
        let shown: Vec<_> = world.query::<(Entity, &SearchEditorOption, &Node)>().iter(world)
            .filter_map(|(entity, option, node)| (options.contains(&entity) && node.display == Display::Flex)
                .then_some(option.0)).collect();
        assert_eq!(shown, vec![ExternalEditor::Zed]);
        assert_eq!(world.resource::<AssetSearchState>().selected_editor(world.resource::<ExternalEditors>()), Some(ExternalEditor::Zed));
    }
}
