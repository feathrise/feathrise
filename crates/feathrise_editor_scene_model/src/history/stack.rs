//! 场景撤销与重做共用的命令栈。后台可冻结命令身份，编辑器仍可追加或撤销。

use feathrise_editor_project_browser_model::file_operations::path_key;
use std::{collections::BTreeMap, ops::Index, path::{Path, PathBuf}, sync::Arc};

/// 栈只需要知道一笔命令关联哪些文件，具体差异由作者域持有。
pub trait HistoryEntry: Clone {
    fn couples_main_glb(&self) -> bool;
    fn glb_sources(&self) -> &[String];
}

pub struct HistoryStack<C> {
    entries: Vec<Arc<C>>,
    revision: Arc<()>,
    coupled: CoupledHistory,
    saved_start: bool,
}

impl<C> Default for HistoryStack<C> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            revision: Arc::default(),
            coupled: CoupledHistory::default(),
            saved_start: false,
        }
    }
}

#[derive(Default)]
struct CoupledHistory {
    main: usize,
    sources: BTreeMap<PathBuf, SourceCount>,
}

/// 撤销到干净版本后，旧的源文件仍可能被重做引用。单文件回填只剔除该源，联合操作必须整体处理。
#[derive(Default)]
struct SourceCount {
    total: usize,
    coupled: usize,
}

impl CoupledHistory {
    fn add(&mut self, command: &Arc<impl HistoryEntry>) {
        self.main += usize::from(command.couples_main_glb());
        let paths = command.glb_sources();
        for path in paths {
            let count = self.sources.entry(path_key(Path::new(path))).or_default();
            count.total += 1;
            count.coupled += usize::from(paths.len() > 1);
        }
    }

    fn remove(&mut self, command: &Arc<impl HistoryEntry>) {
        self.main -= usize::from(command.couples_main_glb());
        let paths = command.glb_sources();
        for path in paths {
            let key = path_key(Path::new(path));
            let count = self.sources.get_mut(&key).expect("历史记录已登记来源");
            count.total -= 1;
            count.coupled -= usize::from(paths.len() > 1);
            if count.total == 0 {
                self.sources.remove(&key);
            }
        }
    }
}

impl<C: HistoryEntry> HistoryStack<C> {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &C> + ExactSizeIterator {
        self.entries.iter().map(Arc::as_ref)
    }
    pub fn get(&self, index: usize) -> Option<&C> {
        self.entries.get(index).map(Arc::as_ref)
    }
    pub fn last(&self) -> Option<&C> {
        self.entries.last().map(Arc::as_ref)
    }

    /// 场景完整落盘后清栈，只有撤销栈的起点可能对应这个保存点。撤销、重做和
    /// 从游标开新分支保留起点，裁掉历史则无法再证明它。该标记不参与事务资格。
    pub fn saved_start(&self) -> bool {
        self.saved_start
    }
    pub fn set_saved_start(&mut self, saved: bool) {
        self.saved_start = saved;
    }

    pub fn push(&mut self, command: impl Into<Arc<C>>) {
        let command = command.into();
        self.changed();
        self.coupled.add(&command);
        self.entries.push(command);
    }

    pub fn pop(&mut self) -> Option<Arc<C>> {
        let command = self.entries.pop()?;
        self.changed();
        self.coupled.remove(&command);
        Some(command)
    }

    pub fn clear(&mut self) {
        self.saved_start = false;
        if !self.entries.is_empty() {
            self.changed();
            self.entries.clear();
            self.coupled = CoupledHistory::default();
        }
    }

    /// 只包装原命令的画布归属，文件关联和撤销位置保持原值。
    pub fn scope(&mut self, index: usize, wrap: impl FnOnce(Arc<C>) -> C) {
        self.changed();
        self.entries[index] = Arc::new(wrap(self.entries[index].clone()));
    }

    /// 同一笔手势更新末值时保留位置，并重新登记这条命令的文件关联。
    pub fn update(&mut self, index: usize, edit: impl FnOnce(&mut C)) {
        if index >= self.len() {
            return;
        }
        self.changed();
        let entry = &mut self.entries[index];
        self.coupled.remove(entry);
        edit(Arc::make_mut(entry));
        self.coupled.add(entry);
    }

    /// 作者扩展在后台筛选历史时，同步更新文件关联。
    pub fn retain(&mut self, keep: impl FnMut(&C) -> bool) {
        self.changed();
        let mut keep = keep;
        self.entries.retain(|command| {
            let kept = keep(command);
            if !kept {
                self.saved_start = false;
                self.coupled.remove(command);
            }
            kept
        });
    }

    /// 合并后台筛选期间新增的操作，同时接管来源文件关联。
    pub fn append(&mut self, other: &mut Self) {
        self.changed();
        other.changed();
        self.saved_start &= other.is_empty();
        other.saved_start = false;
        self.entries.append(&mut other.entries);
        let other = std::mem::take(&mut other.coupled);
        self.coupled.main += other.main;
        for (path, count) in other.sources {
            let current = self.coupled.sources.entry(path).or_default();
            current.total += count.total;
            current.coupled += count.coupled;
        }
    }

    pub fn drain_prefix(&mut self, end: usize) -> std::vec::Drain<'_, Arc<C>> {
        self.changed();
        self.saved_start &= end == 0;
        for command in &self.entries[..end] {
            self.coupled.remove(command);
        }
        self.entries.drain(..end)
    }

    pub fn revision(&self) -> &Arc<()> {
        &self.revision
    }
    pub fn entries(&self) -> &[Arc<C>] {
        &self.entries
    }
    pub fn couples_glb(&self, path: &str, main: bool) -> bool {
        main && self.coupled.main != 0 || self.coupled.sources.get(&path_key(Path::new(path)))
            .is_some_and(|count| count.coupled > 0)
    }
    pub fn touches_glb_source(&self, path: &str) -> bool {
        self.coupled.sources.contains_key(&path_key(Path::new(path)))
    }

    fn changed(&mut self) {
        // 只有仍有后台读者时才分配新身份，原记录继续共享，普通入栈不会复制整栈。
        Arc::make_mut(&mut self.revision);
    }
}

impl<C: HistoryEntry> Index<usize> for HistoryStack<C> {
    type Output = C;

    fn index(&self, index: usize) -> &Self::Output {
        &self.entries[index]
    }
}

impl<C: HistoryEntry> IntoIterator for HistoryStack<C> {
    type Item = Arc<C>;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<C: HistoryEntry> FromIterator<Arc<C>> for HistoryStack<C> {
    fn from_iter<T: IntoIterator<Item = Arc<C>>>(commands: T) -> Self {
        Self::from(commands.into_iter().collect::<Vec<_>>())
    }
}

impl<C: HistoryEntry> From<Vec<Arc<C>>> for HistoryStack<C> {
    fn from(entries: Vec<Arc<C>>) -> Self {
        let mut coupled = CoupledHistory::default();
        for command in &entries {
            coupled.add(command);
        }
        Self {
            entries,
            coupled,
            ..Self::default()
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<C: HistoryEntry> From<Vec<C>> for HistoryStack<C> {
    fn from(commands: Vec<C>) -> Self {
        commands.into_iter().map(Arc::new).collect()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<C: HistoryEntry> HistoryStack<C> {
    pub fn first(&self) -> Option<&C> {
        self.get(0)
    }

    pub fn commands_for_test<const N: usize>(&self) -> [&C; N] {
        assert_eq!(self.len(), N);
        std::array::from_fn(|index| &self[index])
    }
}
