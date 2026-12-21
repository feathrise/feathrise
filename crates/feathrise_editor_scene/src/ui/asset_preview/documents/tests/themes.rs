//! 复用真实文档GPU夹具，检查正式设置按钮、绘制色及切换期间的草稿/滚动/选区身份。
use crate::ui::editor_settings::click_settings_button as click;
use super::*;
use crate::{components::*, resources::SceneEditorSettingsState, types::EditorSettingsAction};
use bevy::{
    render::{Render, RenderApp, sync_world::MainEntity},
    ui_render::{ExtractedUiItem, ExtractedUiNodes},
};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_core::EditorColorTheme;

#[derive(Resource, Clone, Default)]
struct ThemeProbe(Arc<std::sync::Mutex<(Option<Entity>, Option<LinearRgba>)>>);

#[derive(Resource, Clone, Default)]
struct ThemeTextProbe(Arc<std::sync::Mutex<Vec<ThemeTextSample>>>);
struct ThemeTextSample {
    entity: Entity,
    label: String,
    source: Color,
    actual: Option<LinearRgba>,
    geometry: String,
}

pub(super) fn install(app: &mut App) {
    // 公共设置点击助手驱动正式拾取，并由帮助浮层优先核对本次释放。
    app.init_resource::<crate::ui::context_help::EditorContextHelpState>()
        .add_systems(Update, crate::ui::editor_settings::scroll_settings_body);
    let probe = ThemeProbe::default();
    app.insert_resource(probe.clone());
    app.sub_app_mut(RenderApp)
        .insert_resource(probe)
        .add_systems(Render, capture.before(bevy::ui_render::prepare_uinodes));
    let text = ThemeTextProbe::default();
    app.insert_resource(text.clone());
    app.sub_app_mut(RenderApp).insert_resource(text);
}

fn capture(nodes: Res<ExtractedUiNodes>, probe: Res<ThemeProbe>, text: Res<ThemeTextProbe>) {
    let mut probe = probe.0.lock().unwrap();
    let Some(source) = probe.0 else {
        return;
    };
    let draws = |entity| nodes.uinodes.get(&MainEntity::from(entity)).map(|(_, draws)| draws);
    probe.1 = draws(source).and_then(|draws| draws.values().find_map(|draw| {
        match draw.item {
            ExtractedUiItem::Node { color, .. } if color.alpha > 0.7 => Some(color),
            _ => None,
        }
    }));
    for sample in text.0.lock().unwrap().iter_mut() {
        let glyphs = draws(sample.entity).and_then(|draws| draws.values().find_map(|draw| {
            let ExtractedUiItem::Glyphs { glyphs } = &draw.item else {
                return None;
            };
            let glyph = glyphs.first()?;
            Some((
                glyph.color,
                format!(
                    "clip={:?}, y={}, glyphs={}, transform={:?}",
                    draw.clip, glyph.translation.y, glyphs.len(), draw.transform
                ),
            ))
        }));
        if let Some((color, geometry)) = glyphs {
            sample.actual = Some(color);
            sample.geometry = geometry;
        }
    }
}

pub(super) fn verify(
    app: &mut App,
    window: Entity,
    camera: Entity,
    source: Entity,
    target: Handle<Image>,
    width: u32,
    snapshot: impl Fn(&mut App, Handle<Image>, &str, u32),
) {
    app.world().resource::<ThemeProbe>().0.lock().unwrap().0 = Some(source);
    let world = app.world_mut();
    // 内容搜索已移到工程工具栏的图标。按稳定组件分别核验当前文件标题与资源预览标题，
    // 保证两种强调文字均有真实绘制，不依赖语言、快捷键文案或偶然同名的隐藏标签。
    let preview = world.query_filtered::<Entity, With<crate::ui::asset_preview::types::AssetPreviewTitleText>>()
        .single(world).expect("唯一资源预览标题");
    let path = world.query_filtered::<Entity, With<DocumentPathText>>()
        .single(world).expect("唯一文档标题");
    assert_ne!(preview, path);
    let current = world.resource::<DocumentState>().current().unwrap();
    assert_eq!(world.get::<Text>(path).unwrap().as_str(), super::super::source::display_path(&current.path));
    let samples = [preview, path].into_iter().map(|entity| {
        let label = world.get::<Text>(entity).unwrap().0.clone();
        assert!(!label.is_empty());
        let source = world.get::<TextColor>(entity).unwrap().0;
        assert_eq!(source, crate::ui::theme::TEXT_ACCENT, "标题应使用强调色：{label}");
        ThemeTextSample { entity, label, source, actual: None, geometry: String::new() }
    }).collect();
    *world.resource::<ThemeTextProbe>().0.lock().unwrap() = samples;
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(bevy::text::TextEdit::TextEnd(false));
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(bevy::text::TextEdit::Insert("\n// 未保存的中文草稿".into()));
    frames(app, 20);
    let before = app.world().resource::<DocumentState>().current().unwrap();
    assert!(before.dirty());
    let identity = (
        before.source.clone(),
        before.revision,
        before.saved_revision,
    );
    let selection = app
        .world()
        .get::<EditableText>(source)
        .unwrap()
        .editor
        .raw_selection()
        .text_range();
    let scroll = app
        .world()
        .get::<EditableText>(source)
        .unwrap()
        .viewport.offset;
    for _ in 0..200 {
        if app
            .world()
            .resource::<super::super::resources::DocumentMinimapState>()
            .picture
            .is_some()
        {
            break;
        }
        frames(app, 1);
    }
    let image = app
        .world()
        .resource::<super::super::resources::DocumentMinimapState>()
        .picture
        .as_ref()
        .expect("主题测试需要真实小场景轮廓")
        .image
        .clone();
    app.world_mut()
        .resource_mut::<SceneEditorSettingsState>()
        .open = true;
    frames(app, 4);
    for theme in [
        EditorColorTheme::GraphiteBlue,
        EditorColorTheme::WarmCopper,
        EditorColorTheme::NeutralGray,
    ] {
        click(
            app,
            window,
            camera,
            EditorSettingsAction::SetColorTheme(theme),
        );
        assert_eq!(
            app.world().resource::<EditorSettings>().editor_color_theme,
            theme
        );
        assert_eq!(
            app.world()
                .resource::<feathrise_editor_ui::EditorPalette>()
                .name(),
            theme.as_str()
        );
        let world = app.world_mut();
        let mut query =
            world.query::<(&SceneEditorSettingsButton, &ComputedNode, &UiGlobalTransform)>();
        for (button, node, transform) in query.iter(world) {
            if matches!(button.0, EditorSettingsAction::SetColorTheme(_) | EditorSettingsAction::ResetLayout) {
                assert!(node.size().x > 80.0 && node.size().y > 20.0);
                let position = transform.affine().translation;
                assert!(
                    position.x > 0.0
                        && position.x < width as f32
                        && position.y > 0.0
                        && position.y < 1080.0
                );
            }
        }
        snapshot(
            app,
            target.clone(),
            &format!("editor-theme-{}-settings.png", theme.as_str()),
            width,
        );
        // 每次换色都必须重新提取两份字形，禁止沿用上次已绘制的颜色。
        for sample in app.world().resource::<ThemeTextProbe>().0.lock().unwrap().iter_mut() {
            sample.actual = None;
        }
        click(app, window, camera, EditorSettingsAction::Close);
        let actual = app
            .world()
            .resource::<ThemeProbe>()
            .0
            .lock()
            .unwrap()
            .1
            .expect("原生源码画布没有绘制背景");
        let palette = app.world().resource::<feathrise_editor_ui::EditorPalette>();
        let expected = if theme == EditorColorTheme::WarmCopper {
            crate::ui::theme::INPUT_BG
        } else {
            palette.resolve(crate::ui::theme::OVERLAY_BG)
        }
        .to_linear();
        assert_eq!(actual, expected, "正式RenderApp必须应用画布主题");
        for sample in app
            .world()
            .resource::<ThemeTextProbe>()
            .0
            .lock()
            .unwrap()
            .iter()
        {
            assert_eq!(
                sample.actual.unwrap_or_else(|| panic!("主题切换后未绘制标题：{}", sample.label)),
                palette.resolve(sample.source).to_linear(),
                "标题未采用主题: {}，源色 {:?}，{}",
                sample.label,
                sample.source,
                sample.geometry
            );
        }
        let doc = app.world().resource::<DocumentState>().current().unwrap();
        assert_eq!(
            (&doc.source, doc.revision, doc.saved_revision),
            (&identity.0, identity.1, identity.2)
        );
        assert_eq!(
            app.world()
                .get::<EditableText>(source)
                .unwrap()
                .editor
                .raw_selection()
                .text_range(),
            selection
        );
        assert_eq!(
            app.world()
                .get::<EditableText>(source)
                .unwrap()
                .viewport.offset,
            scroll
        );
        assert_eq!(
            app.world()
                .resource::<super::super::resources::DocumentMinimapState>()
                .picture
                .as_ref()
                .unwrap()
                .image,
            image,
            "切换主题不能重生成或上传小场景"
        );
        snapshot(
            app,
            target.clone(),
            &format!("editor-theme-{}-document.png", theme.as_str()),
            width,
        );
        app.world_mut()
            .resource_mut::<SceneEditorSettingsState>()
            .open = true;
        frames(app, 3);
    }
    // 真实鼠标应命中新加入的紧凑按钮，默认恢复不能重建未保存文档。
    let preferred = feathrise_editor_core::EditorLayoutPreferences {
        content_width: 320.0, inspector_width: 480.0,
        content_visible: false, ..default()
    };
    app.world_mut().resource_mut::<EditorSettings>().editor_layout = preferred;
    {
        let mut layout = app.world_mut().resource_mut::<crate::resources::SceneEditorLayoutState>();
        layout.apply_preferences(preferred);
        layout.toggle(crate::types::EditorLayoutAction::Focus);
    }
    click(app, window, camera, EditorSettingsAction::ResetLayout);
    assert_eq!(app.world().resource::<EditorSettings>().editor_layout, default());
    assert!(app.world().resource::<crate::resources::SceneEditorLayoutState>().focus_restore.is_none());
    let doc = app.world().resource::<DocumentState>().current().unwrap();
    assert_eq!((&doc.source, doc.revision, doc.saved_revision), (&identity.0, identity.1, identity.2));
    assert_eq!(app.world().get::<EditableText>(source).unwrap().editor.raw_selection().text_range(), selection);
    assert_eq!(app.world().get::<EditableText>(source).unwrap().viewport.offset, scroll);
    snapshot(app, target, "editor-layout-default-settings.png", width);
}

fn frames(app: &mut App, count: usize) {
    for _ in 0..count {
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}
