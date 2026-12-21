//! 动画控制器文件名和预览归属由工作台与保存前核验共用。
use super::types::ViewMode;

pub fn is_path(path: &str) -> bool {
    path.get(path.len().saturating_sub(".animation_controller.json".len())..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".animation_controller.json"))
}

pub fn owns_document(path: &str, mode: ViewMode) -> bool {
    is_path(path) && mode == ViewMode::Preview
}
