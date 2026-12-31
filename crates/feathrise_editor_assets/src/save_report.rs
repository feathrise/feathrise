//! 场景和预设目录共用原事务的逐文件证据。只在失败时索引一次，避免逐行扫描整个回滚集合。
use feathrise_editor_core::save_report::SaveState;
use feathrise_scene_content::{
    authoring_io::asset_path_collision_key as key,
    authoring_transaction::{FailurePhase, TransactionFailure},
};
use std::{collections::BTreeSet, path::Path};

pub struct FailureReport {
    phase: Option<FailurePhase>,
    conflict: Option<String>,
    target: Option<String>,
    rollback: BTreeSet<String>,
    unrestored: BTreeSet<String>,
    recovery_known: bool,
    single: bool,
}

impl FailureReport {
    pub fn new(
        transaction: Option<&TransactionFailure>,
        conflict: Option<&Path>,
        read_failure: Option<&Path>,
        single: bool,
    ) -> Self {
        Self {
            phase: transaction.and_then(TransactionFailure::phase),
            conflict: conflict.map(key),
            target: read_failure.or_else(|| transaction.and_then(TransactionFailure::failed_target)).map(key),
            rollback: transaction.into_iter().flat_map(TransactionFailure::rollback_targets)
                .map(|path| key(path)).collect(),
            unrestored: transaction.into_iter().flat_map(TransactionFailure::unrestored_targets)
                .map(|path| key(path)).collect(),
            // 旧后端只在整批恢复成功时提供可靠结论。新后端还保留未恢复子集。
            recovery_known: transaction.is_none_or(|tx| tx.phase().is_some() || tx.rollback_complete()),
            single,
        }
    }

    pub fn has_target(&self) -> bool {
        self.target.is_some() || self.conflict.is_some()
    }

    pub fn state(&self, path: &Path) -> SaveState {
        let path = key(path);
        if self.unrestored.contains(&path) {
            SaveState::Uncertain
        } else if self.conflict.as_ref() == Some(&path) {
            SaveState::Conflict
        } else if self.rollback.contains(&path) {
            if self.recovery_known { SaveState::RolledBack } else { SaveState::Uncertain }
        } else if self.conflict.is_none() && self.target.as_ref().map_or(self.single, |target| target == &path) {
            SaveState::Failed
        } else {
            SaveState::Skipped
        }
    }

    pub fn describe(&self, message: &str) -> String {
        match self.phase {
            Some(FailurePhase::Preflight) => format!("预检失败：{message}"),
            Some(FailurePhase::Stage) => format!("暂存失败：{message}"),
            Some(FailurePhase::Replace) => format!("替换失败：{message}"),
            None => message.to_owned(),
        }
    }
}
