//! 业务夹具在原状态下拍摄宽窄中英文。语言走正式偏好绑定，截图落盘并还原几何后才交回驱动。

use super::{Capture, EditorLocale, EditorLocalePreference, EditorSettings, EditorSystemLocale,
    Path, PathBuf, PrimaryWindow, capture_window};
use bevy::prelude::*;

const CASES: [(EditorLocalePreference, u32); 4] = [
    (EditorLocalePreference::Chinese, 1280),
    (EditorLocalePreference::Chinese, 900),
    (EditorLocalePreference::English, 900),
    (EditorLocalePreference::English, 1280),
];

fn name(stage: &str, locale: EditorLocalePreference, width: u32) -> String {
    format!("{stage}-{}-{}", locale.as_str(), if width == 900 { "narrow" } else { "wide" })
}

pub(crate) fn matrix_files(stage: &str) -> [String; 4] {
    CASES.map(|(locale, width)| format!("{}.png", name(stage, locale, width)))
}

#[derive(Resource)]
struct Matrix {
    root: PathBuf,
    stage: String,
    window: Entity,
    original: (EditorLocalePreference, Vec2),
    index: usize,
    stable: u8,
    capture: Capture,
}

/// 仅由已核验归属的业务驱动在 Last 每帧调用。ready 读取业务文案与布局，不替换实际状态。
pub(crate) fn capture_matrix(
    world: &mut World, directory: &Path, stage: &str, ready: impl FnOnce(&mut World, EditorLocale) -> bool,
) -> Result<bool, String> {
    if !world.contains_resource::<Matrix>() {
        let (window, view) = world.query_filtered::<(Entity, &Window), With<PrimaryWindow>>()
            .single(world).map_err(|_| "双语布局取证缺少唯一作者窗口")?;
        let original = (world.resource::<EditorSettings>().ui_locale, view.resolution.size());
        world.insert_resource(Matrix {
            root: directory.to_owned(), stage: stage.to_owned(), window, original,
            index: 0, stable: 0, capture: Capture::new(),
        });
    }
    let done = world.resource_scope(|world, mut state: Mut<Matrix>| -> Result<bool, String> {
        if state.root != directory || state.stage != stage {
            return Err(format!("双语截图 {} 尚未收口，不能切换至 {stage}", state.stage));
        }
        let case = CASES.get(state.index).copied();
        let (preference, size) = case.map(|(locale, width)| (locale, Vec2::new(width as f32, 720.)))
            .unwrap_or(state.original);
        if state.stable == 0 {
            world.resource_mut::<EditorSettings>().ui_locale = preference;
            let mut window = world.get_mut::<Window>(state.window).ok_or("双语截图主窗口已关闭")?;
            // 独立预览仍须持有真实前台焦点，不能调用 Win32 还原或激活作者窗口。
            window.resolution.set(size.x, size.y);
            state.stable = 1;
            return Ok(false);
        }
        let window = world.get::<Window>(state.window).ok_or("双语截图主窗口已关闭")?;
        let physical = UVec2::new(window.physical_width(), window.physical_height());
        let locale = EditorLocale::resolve(preference, world.resource::<EditorSystemLocale>().0);
        if (window.resolution.size() - size).abs().max_element() > 1.
            || *world.resource::<EditorLocale>() != locale || !ready(world, locale)
        {
            state.stable = 1;
            return Ok(false);
        }
        // 等排版与交换链均跟上。还原阶段同样等业务 UI，避免下一步在旧语言或旧几何上执行。
        if state.stable < 3 {
            state.stable += 1;
            return Ok(false);
        }
        let Some((locale, width)) = case else { return Ok(true) };
        let file = name(stage, locale, width);
        if capture_window(world, &mut state.capture, directory, &file, Some(physical))? {
            state.index += 1;
            state.stable = 0;
        }
        Ok(false)
    })?;
    if done { world.remove_resource::<Matrix>(); }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_version_matrix_waits_for_locale_and_never_switches_pending_stage() {
        let mut world = World::new();
        world.insert_resource(EditorSettings::default());
        world.insert_resource(EditorSystemLocale(EditorLocale::English));
        world.insert_resource(EditorLocale::English);
        world.spawn((Window::default(), PrimaryWindow));
        let root = Path::new("unused");
        let pending = |_: &mut World, _: EditorLocale| -> bool { panic!("语言尚未采用，不能取证") };
        assert!(!capture_matrix(&mut world, root, "current", pending).unwrap());
        assert_eq!(world.resource::<EditorSettings>().ui_locale, EditorLocalePreference::Chinese);
        assert!(!capture_matrix(&mut world, root, "current", pending).unwrap());
        assert!(capture_matrix(&mut world, root, "changed", pending).is_err());
        assert_eq!(world.resource::<Matrix>().index, 0);
        assert!(world.resource::<Matrix>().capture.pending.is_none());
    }
}
