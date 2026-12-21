//! 所选地表、传送和边界使用同一个宿主。保留原实体和数字输入焦点，退出后按原父级归还。

use bevy::{ecs::system::SystemParam, prelude::*};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectedToolPropertiesKind {
    #[default]
    Surface,
    Portal,
    Boundary,
}

/// 原宿主在首次出现时冻结；切页仅改变父节点，输入焦点、缓冲和后台事务继续使用原实体。
#[derive(Component, Clone, Default)]
pub struct SelectedToolProperties {
    kind: SelectedToolPropertiesKind,
    home: Option<Entity>,
    in_inspector: bool,
}

impl SelectedToolProperties {
    pub fn new(kind: SelectedToolPropertiesKind) -> Self {
        Self { kind, home: None, in_inspector: false }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn kind(&self) -> SelectedToolPropertiesKind { self.kind }

    pub fn shown_in_inspector(&self, kind: SelectedToolPropertiesKind) -> bool {
        self.in_inspector && self.kind == kind
    }
}

#[derive(Component, Clone, Default)]
pub struct SelectedToolPropertiesHost;

#[derive(SystemParam)]
pub struct ToolPropertyForms<'w, 's> {
    commands: Commands<'w, 's>,
    hosts: Query<'w, 's, (Entity, &'static mut Node), (With<SelectedToolPropertiesHost>, Without<SelectedToolProperties>)>,
    forms: Query<'w, 's, (Entity, &'static mut SelectedToolProperties, &'static ChildOf, &'static mut Node), Without<SelectedToolPropertiesHost>>,
}

impl ToolPropertyForms<'_, '_> {
    /// 首次迁移冻结工具页宿主，表单从未挂载时不能把旧预设入口暴露到属性栏。
    pub fn mount(&mut self, kind: Option<SelectedToolPropertiesKind>) -> Option<bool> {
        let (host, mut host_node) = self.hosts.single_mut().ok()?;
        let mut mounted = false;
        for (entity, mut form, parent, mut node) in &mut self.forms {
            let home = if let Some(home) = form.home { home } else {
                let home = parent.parent(); form.home = Some(home); home
            };
            let show = kind == Some(form.kind);
            if form.in_inspector != show { form.in_inspector = show; }
            if home == host {
                // 其它作者表单也可使用这个宿主，固定的空气墙属性需要单独隐藏。
                let display = if show { Display::Flex } else { Display::None };
                if node.display != display { node.display = display; }
            }
            let target = if show { host } else { home };
            if parent.parent() != target {
                self.commands.entity(entity).insert(ChildOf(target));
            }
            if show {
                mounted = true;
                if node.display != Display::Flex { node.display = Display::Flex; }
                // 原工具页的折叠祖先不再决定所选对象属性的显隐。
            }
        }
        let display = if mounted { Display::Flex } else { Display::None };
        if host_node.display != display { host_node.display = display; }
        Some(mounted)
    }
}
