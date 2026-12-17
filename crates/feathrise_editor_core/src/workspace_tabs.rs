//! 文件标签的会话规则。文档正文、媒体视角等数据随同一条目停放，不按路径重建会话。

use crate::{PresetWorkspaceState, PresetWorkspaceTab};
use std::borrow::Cow;

pub trait FileTab {
    const KIND: PresetWorkspaceTab;
    fn id(&self) -> u64;
    fn path(&self) -> &str;
    fn return_tab(&mut self) -> &mut PresetWorkspaceTab;
    fn new(id: u64, path: String, return_tab: PresetWorkspaceTab) -> Self;
}

/// 只有新文件分配序号。组内往返继承原返回目标，跨组激活记住来源，停放栈按最近访问排序。
pub fn open<'a, T: FileTab>(
    expanded: &mut Option<T>,
    parked: &mut Vec<T>,
    next_id: &mut u64,
    path: impl Into<Cow<'a, str>>,
    workspace: &mut PresetWorkspaceState,
) {
    let path = path.into();
    let previous = if workspace.active_tab == T::KIND {
        expanded.as_mut().map_or(PresetWorkspaceTab::Scene, |tab| *tab.return_tab())
    } else {
        workspace.active_tab
    };
    if expanded.as_ref().is_none_or(|tab| tab.path() != path) {
        let entry = parked.iter().position(|tab| tab.path() == path)
            .map(|index| parked.remove(index))
            .unwrap_or_else(|| {
                *next_id = next_id.wrapping_add(1).max(1);
                T::new(*next_id, path.into_owned(), previous)
            });
        if let Some(old) = expanded.replace(entry) {
            parked.push(old);
        }
    }
    *expanded.as_mut().unwrap().return_tab() = previous;
    workspace.activate(T::KIND);
}

pub enum CloseTab {
    /// 停放项或已经失效的点击，不能抢占当前工作区。
    Background,
    /// 活动页关闭，继续显示同组最近访问的标签。
    Resumed,
    /// 交给同一条“返回侧栏”流程卸载当前项，只有前台组恢复原工作区。
    Restore,
}

pub fn close<T: FileTab>(
    expanded: &mut Option<T>,
    parked: &mut Vec<T>,
    id: u64,
    central: bool,
) -> CloseTab {
    if expanded.as_ref().is_none_or(|tab| tab.id() != id) {
        parked.retain(|tab| tab.id() != id);
        return CloseTab::Background;
    }
    if central && let Some(previous) = parked.pop() {
        *expanded = Some(previous);
        return CloseTab::Resumed;
    }
    CloseTab::Restore
}

/// 批量关闭复用同一保留规则，只有活动项实际被移除才返回它，供调用方恢复内容与侧栏。
pub fn retain<T>(
    expanded: &mut Option<T>,
    parked: &mut Vec<T>,
    mut keep: impl FnMut(&T) -> bool,
) -> Option<T> {
    parked.retain(&mut keep);
    if expanded.as_ref().is_none_or(keep) {
        return None;
    }
    std::mem::replace(expanded, parked.pop())
}

/// 内置预设共用标签身份和关闭规则。草稿、字段、忙碌检查及输入法仍由对应的编辑器管理。
pub trait PresetTab {
    const KIND: fn(u64) -> PresetWorkspaceTab;
    fn id(&self) -> u64;
    fn original_id(&self) -> Option<&str>;
    fn confirmation(&mut self) -> &mut bool;
    fn return_to_scene(&self) -> bool { false }
}

/// 编辑同一目录项时返回已有草稿；新建草稿没有原始身份，即使名称相同也分别持有。
pub fn open_preset<T: PresetTab>(tabs: &mut Vec<T>, next: &mut u64, tab: T) -> (u64, bool) {
    if let Some(original) = tab.original_id()
        && let Some(existing) = tabs.iter().find(|old| old.original_id() == Some(original))
    {
        return (existing.id(), false);
    }
    let id = *next;
    *next = next.wrapping_add(1).max(1);
    tabs.push(tab);
    (id, true)
}

pub fn activate_preset<T: PresetTab>(tabs: &mut [T], workspace: &mut PresetWorkspaceState, target: PresetWorkspaceTab) {
    for tab in tabs {
        *tab.confirmation() = false;
    }
    workspace.activate(target);
}

/// 首次关闭脏草稿只武装当前项。关闭活动页优先回到左邻，第一项则选右邻；后台关闭不切换前台。
pub fn close_preset<T: PresetTab>(
    tabs: &mut Vec<T>,
    index: usize,
    dirty: bool,
    workspace: &mut PresetWorkspaceState,
    fallback: PresetWorkspaceTab,
) -> Option<T> {
    if dirty && !*tabs[index].confirmation() {
        for (i, tab) in tabs.iter_mut().enumerate() {
            *tab.confirmation() = i == index;
        }
        return None;
    }
    let closed = tabs.remove(index);
    if workspace.active_tab == (T::KIND)(closed.id()) {
        workspace.active_tab = if closed.return_to_scene() {
            PresetWorkspaceTab::Scene
        } else {
            tabs.get(index.saturating_sub(1)).map_or(fallback, |tab| (T::KIND)(tab.id()))
        };
    }
    Some(closed)
}
