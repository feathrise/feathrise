//! 保存详情只观察原任务。未执行的动画继续借用分帧清单，不在取消或失败帧展开所有标签。
use super::{SaveFile, SaveKind, SaveState, types::AnimationCloseDrafts};
use bevy::prelude::*;
use std::{borrow::Cow, path::PathBuf, sync::Arc};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveScope {
    #[default]
    Current,
    Documents,
    Project,
}

/// 一条原作者单飞通道只保留其上一张回执。下标跨请求复用，必须再校验原 Arc。
#[derive(Default)]
pub struct SaveWatch {
    previous: Option<Arc<[SaveFile]>>,
    index: usize,
    request: u64,
    generation: Option<u64>,
}

impl SaveWatch {
    /// 有原作者代次时按代次划分请求。未进 IO 的拒绝可先发固定行，再补齐联动目标。
    pub fn bind_generation(&mut self, generation: u64) {
        if self.generation != Some(generation) {
            *self = Self { generation: Some(generation), ..default() };
        }
    }
}

/// 每个原作者新发出的文件快照只投递一次。局部票据不能跨来源比较。
/// 同一 World 内按 (request, observation) 对照同一文档和目标的进展，迟到采用沿用原 request。
#[derive(Message, Clone, Debug)]
pub struct SaveFilesObserved {
    pub request: u64,
    pub observation: u64,
    pub files: Arc<[SaveFile]>,
}

/// 只在展开详情和关闭确认时准备，由作者适配器按业务顺序构造。
#[derive(Resource, Default)]
pub struct SavePlanRequest {
    pub closing: bool,
    pub details: bool,
    pub current: Option<(SaveKind, PathBuf)>,
    pub revision: u64,
}

/// 后台准备的单个作者快照。多张场景只会写一次全局环境，重复的首行直接跳过。
/// 冻结、取消和翻页只移动 Arc，不能在主帧复制一整张场景的外链路径。
#[derive(Default)]
pub struct SaveTargets {
    files: Arc<[SaveFile]>,
    offset: usize,
}

impl SaveTargets {
    pub fn new(files: Arc<[SaveFile]>, global_seen: &mut bool) -> Self {
        let shared = files.first().is_some_and(|file| file.document.kind == SaveKind::Global)
            && std::mem::replace(global_seen, true);
        Self { files, offset: usize::from(shared) }
    }

    pub fn rows(&self) -> &[SaveFile] { &self.files[self.offset..] }

    /// 首次冻结的全局去重位置与文档身份一起保留。新版只能补充相同请求的联动目标。
    pub fn complete_scene(&mut self, files: Arc<[SaveFile]>) -> bool {
        fn identity(rows: &[SaveFile]) -> (Option<&super::SaveDocument>, Option<&super::SaveDocument>) {
            let mut iter = rows.iter();
            let first = iter.next().map(|file| &file.document);
            if first.is_some_and(|doc| doc.kind == SaveKind::Global) {
                (first, iter.next().map(|file| &file.document))
            } else { (None, first) }
        }
        if identity(&self.files) != identity(&files) { return false; }
        self.files = files;
        true
    }
}

#[derive(Default)]
pub struct PlannedFiles {
    groups: Vec<(usize, SaveTargets)>,
}

impl PlannedFiles {
    pub fn push(&mut self, targets: SaveTargets) {
        if !targets.rows().is_empty() {
            self.groups.push((self.len() + targets.rows().len(), targets));
        }
    }

    fn len(&self) -> usize { self.groups.last().map_or(0, |(end, _)| *end) }

    fn get(&self, index: usize) -> Option<&SaveFile> {
        let group = self.groups.partition_point(|(end, _)| *end <= index);
        let start = if group == 0 { 0 } else { self.groups[group - 1].0 };
        self.groups.get(group)?.1.rows().get(index - start)
    }
}

#[derive(Resource, Default)]
pub struct SavePlan {
    pub revision: u64,
    pub before: Vec<SaveFile>,
    pub animation: Option<Arc<AnimationCloseDrafts>>,
    pub after: PlannedFiles,
    pub current: Option<(SaveKind, PathBuf)>,
    pub pending: bool,
    pub blocked: Option<String>,
    /// 未提交表单、未公开真实文件目标的领域仍需提示，不能靠文档名称生成磁盘路径。
    pub other_drafts: Vec<String>,
}

impl SavePlan {
    pub fn len(&self) -> usize {
        self.before.len() + self.animation.as_ref().map_or(0, |rows| rows.files.len()) + self.after.len()
    }

    pub fn is_empty(&self) -> bool { self.len() == 0 }

    pub fn get(&self, index: usize) -> Option<&SaveFile> {
        if index < self.before.len() { return self.before.get(index); }
        let index = index - self.before.len();
        let animation = self.animation.as_ref().map_or(&[][..], |rows| rows.files.as_slice());
        if index < animation.len() { animation.get(index) } else { self.after.get(index - animation.len()) }
    }

    pub fn files(&self) -> impl Iterator<Item = &SaveFile> {
        self.before.iter()
            .chain(self.animation.iter().flat_map(|rows| &rows.files))
            .chain(self.after.groups.iter().flat_map(|(_, group)| group.rows()))
    }

    pub fn is_current(&self, file: &SaveFile) -> bool {
        self.current.as_ref().is_some_and(|(kind, key)| {
            (*kind == file.document.kind && key == &file.document.key)
                || (*kind == SaveKind::Scene && file.document.kind == SaveKind::Global)
        })
    }
}

/// 当前工程最近一次请求。revision 用于按变化刷新界面，不能代替行内的文档修订或保存点。
#[derive(Resource, Default)]
pub struct ProjectSaveReport {
    scope: SaveScope,
    revision: u64,
    observation: u64,
    in_queue: bool,
    preparing: bool,
    batches: Vec<Arc<[SaveFile]>>,
    ends: Vec<usize>,
    skipped: PlannedFiles,
    unstarted: Option<(Arc<AnimationCloseDrafts>, usize)>,
}

impl ProjectSaveReport {
    pub fn scope(&self) -> SaveScope { self.scope }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn in_queue(&self) -> bool { self.in_queue }

    pub fn preparing(&self) -> bool { self.in_queue && self.preparing }
    pub fn stopped_before_dispatch(&self) -> bool { !self.in_queue && self.preparing }

    pub fn set_preparing(&mut self, pending: bool) {
        if self.preparing != pending {
            self.preparing = pending;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn len(&self) -> usize {
        self.ends.last().copied().unwrap_or(0) + self.skipped.len()
            + self.unstarted.as_ref().map_or(0, |(rows, start)| rows.files.len().saturating_sub(*start))
    }

    pub fn is_empty(&self) -> bool { self.len() == 0 }

    /// 详情面板直接定位当前页，不能为了翻到末页重新物化整批路径。
    pub fn get(&self, index: usize) -> Option<Cow<'_, SaveFile>> {
        let batch = self.ends.partition_point(|&end| end <= index);
        let start = if batch == 0 { 0 } else { self.ends[batch - 1] };
        let index = index - start;
        if let Some(rows) = self.batches.get(batch) {
            return rows.get(index).map(Cow::Borrowed);
        }
        if let Some(file) = self.skipped.get(index) {
            return Some(Cow::Owned(SaveFile { state: SaveState::Skipped, ..file.clone() }));
        }
        let (rows, offset) = self.unstarted.as_ref()?;
        let file = rows.files.get(offset + (index - self.skipped.len()))?;
        Some(Cow::Owned(SaveFile { state: SaveState::Skipped, ..file.clone() }))
    }

    /// 调用方只在查看、诊断或验收时遍历；常驻系统仅比较 revision。
    pub fn files(&self) -> impl Iterator<Item = Cow<'_, SaveFile>> {
        (0..self.len()).filter_map(|index| self.get(index))
    }

    pub fn begin_project(&mut self) {
        self.reset(SaveScope::Project);
        self.in_queue = true;
    }

    /// 重试仅重验上一笔采用结果，不新发写入或通知。旧请求行放在新队列首组。
    pub fn resume_request(&mut self, event: &SaveFilesObserved) {
        if self.in_queue && self.batches.is_empty() {
            self.batches.push(event.files.clone());
            self.ends.push(event.files.len());
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn finish_project(&mut self) {
        if self.in_queue {
            self.in_queue = false;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn reset(&mut self, scope: SaveScope) {
        let old = std::mem::replace(self, Self {
            scope,
            revision: self.revision.wrapping_add(1),
            observation: self.observation,
            ..default()
        });
        if old.scope == SaveScope::Project
            && let Some(pool) = bevy::tasks::AsyncComputeTaskPool::try_get()
        {
            pool.spawn(async move { drop(old) }).detach();
        }
    }

    /// 在原所有者发布一份新的快照时调用。排队与单独保存共用它，队列轮询不再造成功行。
    pub fn observe(&mut self, watch: &mut SaveWatch, scope: SaveScope, rows: &Arc<[SaveFile]>) -> Option<SaveFilesObserved> {
        let first = rows.first()?;
        if watch.previous.as_ref().is_some_and(|previous| Arc::ptr_eq(previous, rows)) {
            return None;
        }
        self.observation = self.observation.wrapping_add(1);
        let observed = SaveFilesObserved {
            request: watch.request, observation: self.observation, files: rows.clone(),
        };
        if let Some(previous) = &watch.previous {
            if watch.generation.is_some() || (previous[0].document == first.document
                && (first.document.ticket != 0 || matches!(previous[0].state,
                    SaveState::Running | SaveState::PendingAdoption)))
            {
                // A 待采用时 B 可以先报告。只替换原位置，新一轮清单绝不接收旧 A。
                if self.batches.first().is_some_and(|first| Arc::ptr_eq(first, previous)) {
                    watch.index = 0; // 仅原 Arc 可以续上重验的第一组。
                }
                if let Some(entry) = self.batches.get_mut(watch.index)
                    && Arc::ptr_eq(entry, previous)
                {
                    if entry.len() != rows.len() {
                        for end in &mut self.ends[watch.index..] { *end = *end - entry.len() + rows.len(); }
                    }
                    *entry = rows.clone();
                    self.revision = self.revision.wrapping_add(1);
                }
                watch.previous = Some(rows.clone());
                // 当前详情可能已被另一次保存替换。诊断仍需原快照，不能误用另一个请求的顺序。
                return Some(observed);
            }
        }
        if !self.in_queue {
            self.reset(scope);
        } else {
            self.revision = self.revision.wrapping_add(1);
        }
        watch.index = self.batches.len();
        watch.request = self.observation;
        watch.previous = Some(rows.clone());
        self.ends.push(self.ends.last().copied().unwrap_or(0) + rows.len());
        self.batches.push(rows.clone());
        Some(SaveFilesObserved { request: watch.request, ..observed })
    }

    /// 原队列在移除尚未发出的请求前调用，仍在执行的任务继续由原作者报告。
    pub fn skip_remaining(
        &mut self,
        files: impl IntoIterator<Item = SaveTargets>,
        animation: Option<(Arc<AnimationCloseDrafts>, usize)>,
    ) {
        for group in files { self.skipped.push(group); }
        if animation.is_some() { self.unstarted = animation; }
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests;
