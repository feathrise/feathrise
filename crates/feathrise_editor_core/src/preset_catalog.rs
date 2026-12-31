//! 预设目录写入和热采用共用的输入与完成值。各域只替换自己的正式描述符类型。
use crate::save_report::{SaveDocument, SaveFile, SaveKind, SaveOwner, SaveState};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicU64, Ordering}}};

/// 编辑按稳定 ID 原位替换，新建追加到目录末尾。
#[derive(Clone, Debug)]
pub enum CatalogMutation<D> {
    Upsert { original_id: Option<String>, descriptor: D },
    Delete { id: String },
}

/// 磁盘已发布，场景仍须等新修订并按目标 ID 检查存在性后才回写标签。
#[derive(Debug)]
pub struct CatalogWriteResult {
    pub baseline_revision: u64,
    pub preset_id: String,
    pub deleted: bool,
    pub tab_id: Option<u64>,
    pub message: String,
}

/// 目录最后发布，前面的派生文件可能分别处于失败、未执行或已撤回状态。
/// 事务层在后台按正式路径归因，主线程只沿用原请求身份。
#[derive(Debug)]
pub struct CatalogFailure {
    pub state: SaveState,
    pub detail: String,
    pub derived: Vec<(PathBuf, SaveState)>,
}

impl From<String> for CatalogFailure {
    fn from(detail: String) -> Self {
        Self { state: SaveState::Failed, detail, derived: Vec::new() }
    }
}

impl From<&str> for CatalogFailure {
    fn from(detail: &str) -> Self { Self::from(detail.to_owned()) }
}

/// 各作者原单槽任务的只读投影。删除走引用预检，没有保存标签，不能改写上一次保存回执。
#[derive(Default)]
pub struct CatalogSave(Option<Arc<[SaveFile]>>);

impl CatalogSave {
    pub fn files(&self) -> Option<&Arc<[SaveFile]>> { self.0.as_ref() }

    pub fn begin(&mut self, kind: &'static str, tab: u64, revision: u64, path: PathBuf) {
        // 旧任务只有单槽身份，同标签可多次重试同一目录修订，给每次实际受理单独编号。
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let reason = match kind {
            "surface" => "地表预设目录",
            "water" => "水体预设目录",
            "vegetation" => "植被预设目录",
            "building" => "建筑预设目录",
            _ => "预设目录",
        };
        let mut file = SaveFile::planned(SaveDocument {
            kind: SaveKind::Preset(kind), key: tab.to_string().into(),
            owner: SaveOwner::Generation(tab), revision,
            ticket: NEXT.fetch_add(1, Ordering::Relaxed),
        }, path, reason);
        file.state = SaveState::Running;
        self.0 = Some(Arc::from([file]));
    }

    /// 仅接收本次事务列出的派生路径。参数保存复用贴图时没有这些行。
    pub fn published(&mut self, derived: Vec<PathBuf>) {
        self.finish(SaveState::PendingAdoption, None,
            derived.into_iter().map(|path| (path, SaveState::Written)));
    }

    pub fn failed(&mut self, failure: CatalogFailure) -> String {
        self.finish(failure.state, Some(&failure.detail), failure.derived.into_iter());
        failure.detail
    }

    fn finish(
        &mut self,
        state: SaveState,
        detail: Option<&str>,
        derived: impl ExactSizeIterator<Item = (PathBuf, SaveState)>,
    ) {
        let Some([catalog]) = self.0.as_deref() else { return; };
        if catalog.state != SaveState::Running { return; }
        let mut rows = Vec::with_capacity(1 + derived.len());
        let mut push = |mut row: SaveFile, state| {
            row.state = state;
            if matches!(state, SaveState::Failed | SaveState::Conflict | SaveState::Uncertain) {
                row.detail = detail.map(str::to_owned);
            }
            rows.push(row);
        };
        // 展示与热采用始终以目录为首行，不能用派生文件失败替代目录结果。
        push(catalog.clone(), state);
        for (path, state) in derived {
            let reason = if path.extension().is_some_and(|ext| ext == "ktx2") {
                "地表纹理数组"
            } else { "地表烘焙回执" };
            push(SaveFile::planned(catalog.document.clone(), path, reason), state);
        }
        self.0 = Some(rows.into());
    }

    pub fn adoption(&mut self, tab: Option<u64>, adopted: bool, error: Option<&str>) {
        let (Some(tab), Some(files)) = (tab, &mut self.0) else { return; };
        let catalog = &files[0];
        if catalog.document.owner != SaveOwner::Generation(tab)
            || catalog.state != SaveState::PendingAdoption
            || (!adopted && catalog.detail.as_deref() == error)
        {
            return;
        }
        let row = &mut Arc::make_mut(files)[0];
        if adopted { row.state = SaveState::Written; }
        row.detail = error.map(str::to_owned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_tab_retry_keeps_a_distinct_ticket_and_adopts_only_the_published_catalog() {
        let mut save = CatalogSave::default();
        let catalog = PathBuf::from("catalog.json");
        let texture = PathBuf::from("base.ktx2");
        save.begin("surface", 4, 9, catalog.clone());
        save.failed(CatalogFailure {
            state: SaveState::Failed, detail: "目录发布失败".into(),
            derived: vec![(texture.clone(), SaveState::RolledBack)],
        });
        let failed = save.files().unwrap().clone();
        assert_eq!(failed.len(), 2);
        assert_eq!(failed[0].state, SaveState::Failed);
        assert_eq!(failed[0].detail.as_deref(), Some("目录发布失败"));
        assert_eq!(failed[1].path, texture);
        assert_eq!(failed[1].state, SaveState::RolledBack);
        assert!(failed[1].detail.is_none());
        save.begin("surface", 4, 9, catalog);
        save.published(vec![texture, ".bake-receipt.json".into()]);
        let pending = save.files().unwrap().clone();
        assert_ne!(pending[0].document.ticket, failed[0].document.ticket);
        assert_eq!(pending[0].state, SaveState::PendingAdoption);
        assert_eq!(pending[1].reason, "地表纹理数组");
        assert_eq!(pending[2].reason, "地表烘焙回执");
        assert!(pending[1..].iter().all(|row| row.state == SaveState::Written));
        save.adoption(Some(5), true, None);
        assert!(Arc::ptr_eq(&pending, save.files().unwrap()));
        save.adoption(Some(4), true, None);
        assert_eq!(save.files().unwrap()[0].state, SaveState::Written);
        assert_eq!(pending[0].state, SaveState::PendingAdoption);
    }
}
