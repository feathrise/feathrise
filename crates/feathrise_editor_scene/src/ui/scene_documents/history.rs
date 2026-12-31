//! 在后台交接共享全局命令，并保持各场景原来的局部/全局撤销顺序。

use crate::authoring::HistoryStack;
use feathrise_editor_scene_model::history::SceneHistory;

#[derive(Clone, Default)]
pub(crate) struct SceneHistoryOrder {
    pub(super) undo: Vec<(u64, usize)>,
    pub(super) redo: Vec<(u64, usize)>,
}

impl SceneHistoryOrder {
    /// 文件交接在后台移除命令后，全局记录仍插回原有局部记录之间。
    pub(crate) fn rebase(&mut self, undo_removed: &[usize], redo_removed: &[usize]) {
        for (stack, removed) in [(&mut self.undo, undo_removed), (&mut self.redo, redo_removed)] {
            if removed.is_empty() { continue; }
            for (_, position) in stack {
                *position -= removed.partition_point(|&index| index < *position);
            }
        }
    }
}

/// 全局命令只保留一份；后台场景记住稳定命令号及其前方局部命令数。
pub(super) fn split_history(
    history: HistoryStack,
) -> (HistoryStack, HistoryStack, Vec<(u64, usize)>) {
    let saved_start = history.saved_start();
    let (mut local, mut global, mut order) = (Vec::new(), Vec::new(), Vec::new());
    for command in history {
        if let Some(sequence) = command.global_history_id() {
            order.push((sequence, local.len()));
            global.push(command);
        } else {
            local.push(command);
        }
    }
    let mut local = HistoryStack::from(local);
    // 仅纯本图历史保有可证明的起点。共享全局操作被拆走或重排后不猜测保存位置。
    local.set_saved_start(saved_start && order.is_empty());
    (local, global.into(), order)
}

/// 【功能设计】返回旧图时，仍存在的共享命令回到原局部位置；别图新增的命令排在末尾。
/// 不能简单extend，否则“场景操作→全局操作→场景操作”会在切标签后倒置撤销顺序。
pub(super) fn merge_history(
    history: SceneHistory,
    local: HistoryStack,
    global: HistoryStack,
    order: &[(u64, usize)],
) -> HistoryStack {
    if global.is_empty() {
        return local;
    }
    let mut slots = (history.merge)(local.len(), &mut global.iter().map(|entry| entry.global_history_id()), order).into_iter().peekable();
    let mut merged = Vec::with_capacity(local.len() + global.len());
    for (index, command) in local.into_iter().enumerate() {
        while let Some((_, offset)) = slots.next_if(|(position, _)| *position == index) {
            merged.push(global.entries()[offset].clone());
        }
        merged.push(command);
    }
    merged.extend(slots.map(|(_, offset)| global.entries()[offset].clone()));
    merged.into()
}
