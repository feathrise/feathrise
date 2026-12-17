//! 场景撤销与重做共用的命令栈。后台可冻结命令身份，编辑器仍可追加或撤销。

use std::{collections::BTreeMap, ops::Index, sync::Arc};

use super::EditorCommand;

#[derive(Default)]
pub struct HistoryStack {
    entries: Vec<Arc<EditorCommand>>,
    revision: Arc<()>,
    coupled: CoupledHistory,
}

#[derive(Default)]
pub(crate) struct RetiredHistory {
    pub(super) redo: HistoryStack,
    pub(super) pruned: Vec<Arc<EditorCommand>>,
}

impl RetiredHistory {
    pub(crate) fn is_empty(&self) -> bool {
        self.redo.is_empty() && self.pruned.is_empty()
    }
}

#[derive(Default)]
struct CoupledHistory {
    main: usize,
    sources: BTreeMap<String, usize>,
}

impl CoupledHistory {
    fn add(&mut self, command: &EditorCommand) {
        self.main += usize::from(command.couples_main_glb());
        if let Some(paths) = command.coupled_sources() {
            for path in paths {
                *self.sources.entry(path.clone()).or_default() += 1;
            }
        }
    }

    fn remove(&mut self, command: &EditorCommand) {
        self.main -= usize::from(command.couples_main_glb());
        if let Some(paths) = command.coupled_sources() {
            for path in paths {
                let count = self.sources.get_mut(path).expect("历史记录已登记来源");
                *count -= 1;
                if *count == 0 {
                    self.sources.remove(path);
                }
            }
        }
    }
}

impl HistoryStack {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &EditorCommand> + ExactSizeIterator {
        self.entries.iter().map(Arc::as_ref)
    }
    pub fn get(&self, index: usize) -> Option<&EditorCommand> {
        self.entries.get(index).map(Arc::as_ref)
    }
    pub fn last(&self) -> Option<&EditorCommand> {
        self.entries.last().map(Arc::as_ref)
    }

    pub fn push(&mut self, command: impl Into<Arc<EditorCommand>>) {
        let command = command.into();
        self.changed();
        self.coupled.add(&command);
        self.entries.push(command);
    }

    pub fn pop(&mut self) -> Option<Arc<EditorCommand>> {
        let command = self.entries.pop()?;
        self.changed();
        self.coupled.remove(&command);
        Some(command)
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.changed();
            self.entries.clear();
            self.coupled = CoupledHistory::default();
        }
    }

    /// 只包装原命令的画布归属，文件关联和撤销位置保持原值。
    pub(crate) fn scope(
        &mut self,
        index: usize,
        wrap: impl FnOnce(Arc<EditorCommand>) -> EditorCommand,
    ) {
        self.changed();
        self.entries[index] = Arc::new(wrap(self.entries[index].clone()));
    }

    /// 同一笔手势更新末值时保留位置，并重新登记这条命令的文件关联。
    pub(crate) fn update(&mut self, index: usize, edit: impl FnOnce(&mut EditorCommand)) {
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
    pub fn retain(&mut self, keep: impl FnMut(&EditorCommand) -> bool) {
        self.changed();
        let mut keep = keep;
        self.entries.retain(|command| {
            let kept = keep(command);
            if !kept {
                self.coupled.remove(command);
            }
            kept
        });
    }

    /// 合并后台筛选期间新增的操作，同时接管来源文件关联。
    pub fn append(&mut self, other: &mut Self) {
        self.changed();
        other.changed();
        self.entries.append(&mut other.entries);
        let other = std::mem::take(&mut other.coupled);
        self.coupled.main += other.main;
        for (path, count) in other.sources {
            *self.coupled.sources.entry(path).or_default() += count;
        }
    }

    pub(super) fn drain_prefix(&mut self, end: usize) -> std::vec::Drain<'_, Arc<EditorCommand>> {
        self.changed();
        for command in &self.entries[..end] {
            self.coupled.remove(command);
        }
        self.entries.drain(..end)
    }

    pub(super) fn revision(&self) -> &Arc<()> {
        &self.revision
    }
    pub(super) fn entries(&self) -> &[Arc<EditorCommand>] {
        &self.entries
    }
    pub(super) fn couples_glb(&self, path: &str, main: bool) -> bool {
        main && self.coupled.main != 0 || self.coupled.sources.contains_key(path)
    }

    fn changed(&mut self) {
        // 只有仍有后台读者时才分配新身份，原记录继续共享，普通入栈不会复制整栈。
        Arc::make_mut(&mut self.revision);
    }
}

impl Index<usize> for HistoryStack {
    type Output = EditorCommand;

    fn index(&self, index: usize) -> &Self::Output {
        &self.entries[index]
    }
}

impl IntoIterator for HistoryStack {
    type Item = Arc<EditorCommand>;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl FromIterator<Arc<EditorCommand>> for HistoryStack {
    fn from_iter<T: IntoIterator<Item = Arc<EditorCommand>>>(commands: T) -> Self {
        Self::from(commands.into_iter().collect::<Vec<_>>())
    }
}

impl From<Vec<Arc<EditorCommand>>> for HistoryStack {
    fn from(entries: Vec<Arc<EditorCommand>>) -> Self {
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

#[cfg(test)]
impl From<Vec<EditorCommand>> for HistoryStack {
    fn from(commands: Vec<EditorCommand>) -> Self {
        commands.into_iter().map(Arc::new).collect()
    }
}

#[cfg(test)]
impl HistoryStack {
    pub(crate) fn first(&self) -> Option<&EditorCommand> {
        self.get(0)
    }

    pub(crate) fn commands_for_test<const N: usize>(&self) -> [&EditorCommand; N] {
        assert_eq!(self.len(), N);
        std::array::from_fn(|index| &self[index])
    }
}
