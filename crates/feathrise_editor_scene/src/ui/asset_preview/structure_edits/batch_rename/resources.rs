//! 独立 GLB 的重命名预览。名称仅存于本次面板，确认前不改动文档。
use super::{ContentRename, Scope};
use bevy::prelude::Resource;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RenameStage {
    #[default]
    Closed,
    Preparing,
    Editing,
    Checking,
    Ready,
    Applying,
}

#[derive(Resource, Default)]
pub(crate) struct BatchRename {
    pub(super) scope: Option<Scope>,
    pub(super) stage: RenameStage,
    pub(super) rows: Vec<ContentRename>,
    pub(super) ticket: u64,
    pub(super) revision: u64,
    pub(super) checked: bool,
    pub(super) first_conflict: Option<usize>,
    pub(super) retiring: Option<Vec<ContentRename>>,
    pub(super) error: Option<String>,
}

impl BatchRename {
    pub(crate) fn stage(&self) -> RenameStage { self.stage }
    pub(crate) fn ticket(&self) -> u64 { self.ticket }
    pub(crate) fn revision(&self) -> u64 { self.revision }
    pub(crate) fn checked(&self) -> bool { self.checked }
    pub(crate) fn first_conflict(&self) -> Option<usize> { self.first_conflict.filter(|_| self.checked) }
    pub(crate) fn error(&self) -> Option<&str> { self.error.as_deref() }
    pub(crate) fn len(&self) -> usize { self.rows.len() }
    pub(crate) fn row(&self, index: usize) -> Option<&ContentRename> { self.rows.get(index) }

    pub(super) fn set_stage(&mut self, stage: RenameStage, error: Option<String>) {
        self.stage = stage;
        self.error = error;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn editable(&self) -> bool {
        matches!(self.stage, RenameStage::Editing | RenameStage::Ready)
    }

    pub(super) fn edit(&mut self, row: usize, name: String) {
        if !self.editable() { return; }
        let Some(target) = self.rows.get_mut(row) else { return; };
        if name == target.new_name { return; }
        target.new_name = name;
        // 一项改名可能消除另一项的冲突。整组撤销旧结论，无需在主帧清空每行。
        self.checked = false;
        self.set_stage(RenameStage::Editing, None);
    }

    pub(super) fn adopt_preview(&mut self, rows: Vec<ContentRename>, changed: bool, first_conflict: Option<usize>) {
        self.rows = rows;
        self.checked = true;
        self.first_conflict = first_conflict;
        let stage = if changed && first_conflict.is_none() { RenameStage::Ready } else { RenameStage::Editing };
        let error = if first_conflict.is_some() { Some("请先解决冲突".into()) }
            else if !changed && self.stage != RenameStage::Preparing { Some("所选名称没有变化".into()) }
            else { None };
        self.set_stage(stage, error);
    }
}
