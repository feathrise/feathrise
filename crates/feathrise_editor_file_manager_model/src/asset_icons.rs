//! 场景树、固定文件栏和浮动文件窗口共用文件类型和工具图标。

use bevy::prelude::Color;
use std::path::Path;

pub const GLB: &str = "icons/editor/tree_glb.png";
pub use feathrise_editor_scene_model::tree::icons::{MESH, folder};
pub const REFRESH: &str = "icons/editor/tool_refresh.png";
pub const PARENT_DIRECTORY_GLYPH: &str = "↑";

pub fn tint(icon: &str, fallback: Color) -> Color {
    // GLB 底色和字样已画在文件角标里，保留两者的对比度。
    if icon == GLB { Color::WHITE } else { fallback }
}

pub fn is_glb(path: impl AsRef<Path>) -> bool {
    path.as_ref().extension().is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
}

pub fn file_row(path: impl AsRef<Path>, directory: bool) -> &'static str {
    if directory {
        folder(false)
    } else if is_glb(path) {
        GLB
    } else {
        "icons/editor/tree_file.png"
    }
}
