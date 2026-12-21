//! 文件栏与两种对象树共用网格和目录的图标。
pub const MESH: &str = "icons/editor/tree_mesh.png";

pub fn folder(expanded: bool) -> &'static str {
    if expanded { "icons/editor/tree_root.png" } else { "icons/editor/tree_folder.png" }
}
