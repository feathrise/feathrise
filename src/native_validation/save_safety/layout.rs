//! 保存核验分配中英宽窄实窗，首窗和重开均检查生效语言及实际尺寸。
use bevy::{prelude::*, window::{PrimaryWindow, WindowResized}};
use feathrise_editor_core::{EditorLocalePreference as Preference, EditorSettings};
use feathrise_editor_scene_model::workbench::SceneEditorUiCamera;
use feathrise_editor_ui::localization::EditorLocale;
use serde_json::{Value, json};

pub(super) fn case(mode: &str, batch_lod: bool) -> &str {
    match (mode, batch_lod) {
        ("game-exit", true) => "lod-game-exit",
        ("editor-exit", true) => "lod-editor-exit",
        _ => mode,
    }
}

fn preference(mode: &str) -> Preference {
    match mode {
        "stage-error" | "interrupt" | "lod-game-exit" | "lod-editor-exit" => Preference::English,
        _ => Preference::Chinese,
    }
}

pub(super) fn preferences(mode: &str) -> Value {
    json!({"format":1, "editor":{"ui_locale":preference(mode).as_str()}})
}

fn size(mode: &str, window: &Window) -> UVec2 {
    // 沿用作者初始宽窗与语言专项的窄窗。按系统 DPI 取整，避免半个物理像素导致反复调整。
    let width = if matches!(mode, "replace-error" | "interrupt" | "editor-exit" | "lod-editor-exit") { 900. } else { 1270. };
    (Vec2::new(width, 720.) * window.scale_factor()).round().as_uvec2()
}

fn ui_size(world: &World) -> Option<UVec2> {
    let camera = world.try_query_filtered::<&Camera, With<SceneEditorUiCamera>>()?.single(world).ok()?;
    camera.physical_target_size().filter(|_| camera.is_active)
}

pub(super) fn prepare(world: &mut World, mode: &str) -> Result<bool, String> {
    let (entity, mut window) = world.query_filtered::<(Entity, &mut Window), With<PrimaryWindow>>()
        .single_mut(world).map_err(|e| e.to_string())?;
    let target = size(mode, &window);
    if window.physical_size() == target { return Ok(ui_size(world) == Some(target)); }
    window.set_maximized(false);
    window.resolution.set_physical_resolution(target.x, target.y);
    // 直接改 Window 时，已创建的 UI 相机可能仍按旧宽度排版。与作者子窗同样通知
    // CameraUpdateSystems，等待真实相机更新后才截取提示框，避免宽画面被压成窄图。
    let resized = WindowResized { window: entity, width: window.width(), height: window.height() };
    world.write_message(resized);
    Ok(false)
}

pub(super) fn observe(world: &World, window: &Window, mode: &str) -> Result<Value, String> {
    let actual = world.resource::<EditorSettings>().ui_locale;
    let ui = ui_size(world);
    if actual != preference(mode)
        || *world.resource::<EditorLocale>() != EditorLocale::resolve(actual, EditorLocale::default())
        || window.physical_size() != size(mode, window)
        || ui != Some(window.physical_size())
    {
        return Err("作者语言或窗口尺寸与本轮保存核验不符".into());
    }
    Ok(json!({"locale":actual.as_str(), "logical":window.resolution.size().to_array(),
        "physical":window.physical_size().to_array(), "ui_physical":ui.map(|v| v.to_array())}))
}

#[test]
fn save_windows_use_explicit_locales_and_reject_stale_layouts() {
    for (mode, locale, width) in [
        ("control", "zh-CN", 2223), ("stage-error", "en-US", 2223),
        ("replace-error", "zh-CN", 1575), ("interrupt", "en-US", 1575),
        ("game-exit", "zh-CN", 2223), ("editor-exit", "zh-CN", 1575),
        ("steady-editor-exit", "zh-CN", 2223),
        ("lod-game-exit", "en-US", 2223), ("lod-editor-exit", "en-US", 1575),
    ] {
        let saved: feathrise_editor_core::EditorSettingsData =
            serde_json::from_value(preferences(mode)["editor"].clone()).unwrap();
        let mut world = World::new();
        world.init_resource::<Messages<WindowResized>>();
        let mut view = Window::default();
        view.resolution.set_scale_factor_override(Some(1.75));
        let window = world.spawn((view, PrimaryWindow)).id();
        let camera = world.spawn((Camera::default(), SceneEditorUiCamera)).id();
        let info = |width| bevy::camera::RenderTargetInfo { physical_size: UVec2::new(width, 1260), scale_factor: 1.75 };
        world.get_mut::<Camera>(camera).unwrap().computed.target_info = Some(info(2223));
        world.insert_resource(saved.into_runtime());
        world.insert_resource(if locale == "zh-CN" { EditorLocale::Chinese } else { EditorLocale::English });
        assert!(observe(&world, world.get::<Window>(window).unwrap(), mode).is_err());
        assert!(!prepare(&mut world, mode).unwrap());
        let event = world.resource_mut::<Messages<WindowResized>>().drain().next().unwrap();
        assert_eq!(event.window, window);
        assert_eq!(event.width, world.get::<Window>(window).unwrap().width());
        if width == 1575 {
            assert!(!prepare(&mut world, mode).unwrap());
            assert!(observe(&world, world.get::<Window>(window).unwrap(), mode).is_err());
            world.get_mut::<Camera>(camera).unwrap().computed.target_info = Some(info(width));
        }
        assert!(prepare(&mut world, mode).unwrap());
        assert!(world.resource::<Messages<WindowResized>>().is_empty());
        let proof = observe(&world, world.get::<Window>(window).unwrap(), mode).unwrap();
        assert_eq!(proof["locale"], locale);
        assert_eq!(proof["physical"], json!([width, 1260]));
        assert_eq!(proof["ui_physical"], proof["physical"]);
        world.resource_mut::<EditorSettings>().ui_locale = Preference::System;
        assert!(observe(&world, world.get::<Window>(window).unwrap(), mode).is_err());
    }
}
