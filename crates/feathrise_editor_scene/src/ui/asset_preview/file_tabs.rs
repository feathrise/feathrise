//! 文档、媒体共用文件标签顺序、激活色、右键命中与拖放路径绑定。业务只提供动作和脏状态。

use crate::ui::{external_files::ExternalFileTab, scene::FONT_PATH};
use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_core::workspace_tabs::FileTab;
use feathrise_editor_ui::{localization::EditorLocale, workspace_tabs::TabList};

/// 停放顺序只决定关闭后的回退，屏幕展示始终按首次打开序号。切换时只排序借用，不复制路径。
pub(super) fn sync<'a, T: FileTab + 'a, A: Bundle, B: Bundle>(
    commands: &mut Commands,
    list: &mut TabList,
    host: Entity,
    marker: impl Bundle,
    server: &AssetServer,
    locale: EditorLocale,
    entries: impl Iterator<Item = &'a T>,
    active: Option<u64>,
    dirty: impl Fn(&str) -> bool,
    caption: fn(EditorLocale, &str, bool) -> String,
    actions: impl Fn(u64, &str) -> (A, B),
) {
    let mut ordered: Vec<_> = entries.collect();
    ordered.sort_unstable_by_key(|entry| entry.id());
    let font = feathrise_editor_core::editor_font(server, FONT_PATH);
    commands.entity(host).with_children(|parent| {
        list.sync(parent, (marker, RelativeCursorPosition::default()), &font, |tabs| {
            for entry in ordered {
                let (id, path) = (entry.id(), entry.path());
                tabs.file(id, path, locale, dirty(path), active == Some(id), || {
                    let (activate, close) = actions(id, path);
                    let target = || (ExternalFileTab(path.to_owned()), RelativeCursorPosition::default());
                    ((activate, target()), (close, target()))
                }, caption);
            }
        });
    });
}
