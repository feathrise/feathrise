//! 固定扫描范围与路径字段约定；路径必须与assets目录下的物理文件精确一致。

use super::super::constants::MAX_PATH_BYTES;
use feathrise_editor_assets::json_fields::{AuthoredJsonDocument, asset_path_label};
use std::path::{Component, Path};

pub(in super::super) fn valid_target(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && !path.contains(['\\', ':'])
        && asset_path_label(path).1.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

pub(in super::super) fn in_scope(path: &str) -> bool {
    path == "config" || path.starts_with("config/") || path == "scenes" || path.starts_with("scenes/")
}

pub(in super::super) fn accepts(path: &str, controllers_anywhere: bool) -> bool {
    (in_scope(path)
        && Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json")))
        || controllers_anywhere && matches!(AuthoredJsonDocument::from_path(Path::new(path)), AuthoredJsonDocument::AnimationController)
}
