//! 工作区标签的增量呈现。稳定身份属于会话，路径、标题、星号和活动色均可原位变化。

use super::{TabEntities, colors, spawn_tab, tab_colors, tab_list_node};
use crate::localization::{EditorLocale, editor_label};
use bevy::prelude::*;
use feathrise_editor_core::PresetWorkspaceTab;
use std::collections::HashMap;

/// 文件序号在对应的文档或媒体会话内唯一，各标签组分别持有 TabList。
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum TabKey {
    Scene(String),
    Preset(PresetWorkspaceTab),
    File(u64),
}

struct Row {
    entities: TabEntities,
    name: String,
    locale: Option<EditorLocale>,
    dirty: bool,
    active: bool,
    confirm: bool,
    seen: bool,
}

/// 每个挂载系统用 Local 保存实例。只缓存呈现，编辑上下文和关闭权限始终由业务会话持有。
#[derive(Default)]
pub struct TabList {
    host: Option<Entity>,
    root: Option<Entity>,
    rows: HashMap<TabKey, Row>,
    order: Vec<Entity>,
    next: Vec<Entity>,
}

pub struct TabWriter<'a, 'b> {
    list: &'a mut TabList,
    parent: &'a mut ChildSpawnerCommands<'b>,
    font: &'a Handle<Font>,
}

impl TabList {
    /// 宿主重新挂载时旧实体随父节点释放。仅成员或顺序变化时才写 Children，滚动仍归外层宿主。
    pub fn sync(
        &mut self,
        parent: &mut ChildSpawnerCommands,
        marker: impl Bundle,
        font: &Handle<Font>,
        draw: impl FnOnce(&mut TabWriter),
    ) {
        let host = parent.target_entity();
        if self.host != Some(host) {
            *self = Self { host: Some(host), ..default() };
        }
        self.next.clear();
        draw(&mut TabWriter { list: self, parent, font });
        self.rows.retain(|_, row| {
            if std::mem::take(&mut row.seen) {
                return true;
            }
            parent.commands().entity(row.entities.frame).despawn();
            false
        });
        if self.order == self.next {
            return;
        }
        if self.next.is_empty() {
            if let Some(root) = self.root.take() {
                parent.commands().entity(root).despawn();
            }
        } else {
            let root = *self.root.get_or_insert_with(|| parent.spawn((marker, tab_list_node())).id());
            parent.commands().entity(root).replace_children(&self.next);
        }
        std::mem::swap(&mut self.order, &mut self.next);
    }
}

impl TabWriter<'_, '_> {
    pub fn tab<A: Bundle, B: Bundle>(
        &mut self,
        key: TabKey,
        name: &str,
        dirty: bool,
        active: bool,
        confirm: bool,
        actions: impl FnOnce() -> (A, B),
    ) {
        self.write(key, name, None, dirty, active, confirm, actions, || {
            if dirty { format!("{name}*") } else { name.to_owned() }
        });
    }

    /// 文件改名保留实体与交互状态，同时重新绑定标题拖放目标和两个命中区的右键路径。
    pub fn file<A: Bundle, B: Bundle>(
        &mut self,
        id: u64,
        path: &str,
        locale: EditorLocale,
        dirty: bool,
        active: bool,
        actions: impl FnOnce() -> (A, B),
        caption: fn(EditorLocale, &str, bool) -> String,
    ) {
        self.write(TabKey::File(id), path, Some(locale), dirty, active, false, actions, || caption(locale, path, dirty));
    }

    fn write<A: Bundle, B: Bundle>(
        &mut self,
        key: TabKey,
        name: &str,
        locale: Option<EditorLocale>,
        dirty: bool,
        active: bool,
        confirm: bool,
        actions: impl FnOnce() -> (A, B),
        caption: impl FnOnce() -> String,
    ) {
        use std::collections::hash_map::Entry;
        let row = match self.list.rows.entry(key) {
            Entry::Vacant(entry) => {
                let (activate, close) = actions();
                // 新外框先不挂父，sync 统一按顺序挂入标签组。若先挂到滚动宿主，已有子项的
                // replace_children 会跳过旧父移除钩子，导致宿主和标签组都参与这张标签的布局。
                let entities = spawn_tab(&mut self.parent.commands(), self.font, &caption(), activate, close, active, confirm);
                entry.insert(Row { entities, name: name.to_owned(), locale, dirty, active, confirm, seen: false })
            }
            Entry::Occupied(entry) => {
                let row = entry.into_mut();
                let TabEntities { frame, title, close } = row.entities;
                let mut commands = self.parent.commands();
                if row.name != name || row.locale != locale || row.dirty != dirty {
                    if row.name != name && locale.is_some() {
                        let (activate, remove) = actions();
                        commands.entity(title.0).insert(activate);
                        commands.entity(close.0).insert(remove);
                    }
                    commands.entity(title.1).insert(Text::new(caption()));
                    name.clone_into(&mut row.name);
                    row.locale = locale;
                    row.dirty = dirty;
                }
                let (bg, text) = tab_colors(active);
                if row.active != active {
                    commands.entity(frame).insert(BackgroundColor(bg));
                    commands.entity(title.0).insert(BackgroundColor(bg));
                    commands.entity(title.1).insert(TextColor(text));
                }
                if row.confirm != confirm || row.active != active {
                    commands.entity(close.0).insert(BackgroundColor(if confirm { colors::DANGER_BG } else { bg }));
                    commands.entity(close.1).insert(TextColor(if confirm { colors::DANGER_TEXT } else { text }));
                    if row.confirm != confirm {
                        commands.entity(close.1).insert(editor_label(if confirm { "确认×" } else { "×" }));
                    }
                    row.active = active;
                    row.confirm = confirm;
                }
                row
            }
        };
        debug_assert!(!row.seen, "同一标签组内的身份必须唯一");
        row.seen = true;
        self.list.next.push(row.entities.frame);
    }
}
