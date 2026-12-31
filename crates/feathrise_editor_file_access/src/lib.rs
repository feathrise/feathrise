//! 工程文件写入权按路径和任务身份维护，场景、文本、GLB 与 Blender 共用同一份占用记录。
use bevy::{asset::UntypedHandle, prelude::*};
use feathrise_editor_project_browser_model::file_operations::{ConflictPolicy, FileOperation, FileOperationReceipt, FileSources, path_key};
use feathrise_scene_content::SceneId;
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::{Arc, Mutex, Weak}};

pub mod blender;
mod blender_executable;
pub use blender_executable::find_blender_executable;

#[cfg(test)]
mod tests;

/// 受本次引用修复影响的场景读者，持有到文件事务与资源交接完成。
#[derive(Clone)]
pub struct Reader {
    pub id: SceneId,
    pub folder: PathBuf,
    pub assets: Vec<(PathBuf, UntypedHandle)>,
}

#[derive(Clone)]
struct Reservation {
    context: u64,
    id: u64,
    sources: Vec<FileSources>,
    operation: Option<FileOperation>,
    readers: Vec<Reader>,
    receipt: Option<Arc<FileOperationReceipt>>,
    animation_after: Option<PathBuf>,
    animation_generation: u64,
}

#[derive(Clone, Default, Resource)]
pub struct FileWriteReservations {
    jobs: Vec<Reservation>,
    scene_deletions: Option<FileSources>,
    blender: BTreeMap<PathBuf, Weak<()>>,
    scene_save: Weak<Mutex<SceneSaveFiles>>,
}

pub const BLENDER_FILE_BLOCKER: &str = "此 GLB 正在创建副本或交给 Blender 编辑，请等待任务完成或关闭对应 Blender 窗口";
const FILE_JOB_WRITE_BLOCKER: &str = "文件正在整理，请在文件任务完成后重试";
pub const SCENE_SAVE_BLOCKER: &str = "场景正在写入此 GLB，请等待保存完成";

#[derive(Default)]
struct SceneSaveFiles {
    blender: BTreeMap<PathBuf, Weak<()>>,
    outputs: BTreeSet<PathBuf>,
}

/// 后台预检才能确定哪些 GLB 真的需要落盘。保存先取得实际输出，或由先到的 Blender 继续持有来源。
pub struct SceneSaveReservation(Arc<Mutex<SceneSaveFiles>>);

impl SceneSaveReservation {
    pub fn reserve_outputs<'a>(&self, paths: impl Iterator<Item = &'a Path>) -> Result<(), String> {
        let outputs: BTreeSet<_> = paths.filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb")))
            .map(path_key).collect();
        // 路径收集和所有磁盘操作均在短临界区以外；前台登记 Blender 时只尝试取得锁。
        let mut files = self.0.lock().map_err(|_| SCENE_SAVE_BLOCKER)?;
        if files.blender.iter().any(|(path, lease)| lease.strong_count() != 0 && outputs.contains(path)) {
            return Err(BLENDER_FILE_BLOCKER.into());
        }
        files.outputs = outputs;
        Ok(())
    }
}

impl FileWriteReservations {
    pub fn is_empty(&self) -> bool { self.jobs.is_empty() && self.scene_deletions.is_none() }

    pub fn blocks(&self, path: &Path) -> bool {
        self.jobs.iter().flat_map(|job| &job.sources).chain(&self.scene_deletions)
            .any(|source| source.overlaps(path))
    }

    pub fn blocks_write(&self, path: &Path) -> bool {
        self.write_blocker(path).is_some()
    }

    pub fn write_blocker(&self, path: &Path) -> Option<&'static str> {
        if self.blocks_blender(path) { return Some(BLENDER_FILE_BLOCKER); }
        if self.blocks(path) || self.blocks_destination(path) { return Some(FILE_JOB_WRITE_BLOCKER); }
        // 后台已明确的 GLB 输出也约束独立文档。前台查询不能等待保存线程。
        let save = self.scene_save.upgrade()?;
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb")) { return None; }
        let key = path_key(path);
        let Ok(files) = save.try_lock() else { return Some(SCENE_SAVE_BLOCKER); };
        files.outputs.contains(&key).then_some(SCENE_SAVE_BLOCKER)
    }

    /// 预览和场景加载沿用原文件任务门；Blender 仅占用 GLB 写入权。
    pub fn blocks_blender(&self, path: &Path) -> bool {
        !self.blender.is_empty() && self.blender.get(&path_key(path)).is_some_and(|lease| lease.strong_count() != 0)
    }

    pub fn owned_by_blender(&self, path: &Path, lease: &Arc<()>) -> bool {
        self.blender.get(&path_key(path)).is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(lease)))
            && !self.blocks(path) && !self.blocks_destination(path)
    }

    pub fn blender_paths(&self) -> impl Iterator<Item = &Path> {
        self.blender.iter().filter(|(_, lease)| lease.strong_count() != 0).map(|(path, _)| path.as_path())
    }

    pub fn begin_scene_save(&mut self) -> SceneSaveReservation {
        let save = SceneSaveReservation(Arc::new(Mutex::new(SceneSaveFiles { blender: self.blender.clone(), ..default() })));
        self.observe_scene_save(&save);
        save
    }

    /// 文档视图只借用本轮保存，不能延长后台任务的写入占用。
    pub fn observe_scene_save(&mut self, save: &SceneSaveReservation) {
        self.scene_save = Arc::downgrade(&save.0);
    }

    pub fn extend_blender(&mut self, path: &Path, lease: &Arc<()>) -> Result<(), String> {
        if self.blocks(path) || self.blocks_destination(path) {
            return Err(FILE_JOB_WRITE_BLOCKER.into());
        }
        let key = path_key(path);
        if let Some(owner) = self.blender.get(&key).and_then(Weak::upgrade) {
            return if Arc::ptr_eq(&owner, lease) { Ok(()) } else { Err(BLENDER_FILE_BLOCKER.into()) };
        }
        if let Some(save) = self.scene_save.upgrade() {
            let mut files = save.try_lock().map_err(|_| SCENE_SAVE_BLOCKER)?;
            if files.outputs.contains(&key) { return Err(SCENE_SAVE_BLOCKER.into()); }
            files.blender.insert(key.clone(), Arc::downgrade(lease));
        }
        // 两个状态共享同一弱租约；进程和最后一次回填收口后立即归还，未依赖窗口轮询或项目切换。
        self.blender.retain(|_, lease| lease.strong_count() != 0);
        self.blender.insert(key, Arc::downgrade(lease));
        Ok(())
    }

    fn blocks_destination(&self, path: &Path) -> bool {
        self.jobs.iter().any(|job| job.operation.as_ref().is_some_and(|operation|
            writes_destination(operation, path)))
    }

    pub fn reserve_scene_deletions(&mut self, sources: Option<FileSources>) -> Option<FileSources> {
        std::mem::replace(&mut self.scene_deletions, sources)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn add(&mut self, context: u64, id: u64, sources: impl IntoIterator<Item = FileSources>, animation_generation: u64) {
        self.add_operation(context, id, sources, None, animation_generation);
    }

    pub fn add_operation(&mut self, context: u64, id: u64, sources: impl IntoIterator<Item = FileSources>,
        operation: Option<FileOperation>, animation_generation: u64,
    ) {
        let sources: Vec<_> = sources.into_iter().collect();
        if !sources.is_empty() || operation.is_some() {
            self.jobs.push(Reservation { context, id, sources, operation, readers: Vec::new(), receipt: None, animation_after: None, animation_generation });
        }
    }

    pub fn job_sources(&self) -> impl Iterator<Item = &FileSources> {
        self.jobs.iter().flat_map(|job| &job.sources)
    }

    pub fn pending_readers(&mut self) -> Option<&mut Vec<Reader>> {
        self.jobs.last_mut().map(|job| &mut job.readers)
    }

    /// 先保留本批回执。后续即使后台淘汰历史，分帧退役仍持有该批文件的写入权。
    pub fn acknowledge(&mut self, completed: &[Arc<FileOperationReceipt>]) {
        for receipt in completed {
            for job in self.jobs.iter_mut().filter(|job| (job.context, job.id) == (receipt.context, receipt.id)) {
                job.receipt.get_or_insert_with(|| receipt.clone());
            }
        }
    }

    /// 按登记顺序交接已经完成的操作。回调返回 false 时保留原票据与动画扫描位置。
    pub fn release_ready(&mut self, ready: impl FnOnce(&FileOperationReceipt, u64, &mut Option<PathBuf>) -> bool)
        -> Option<(Arc<FileOperationReceipt>, Vec<Reader>)>
    {
        let index = self.jobs.iter().position(|job| job.receipt.is_some())?;
        let job = &mut self.jobs[index];
        let receipt = job.receipt.as_ref()?;
        if !ready(receipt, job.animation_generation, &mut job.animation_after) {
            return None;
        }
        let receipt = receipt.clone();
        Some((receipt, self.jobs.remove(index).readers))
    }
}

/// 文件操作不能发布到 Blender 已占用但还未落盘的路径，包含所选目录及其后代。
pub fn writes_destination(operation: &FileOperation, path: &Path) -> bool {
    let path = path_key(path);
    match operation {
        FileOperation::Copy { sources, destination, conflict } | FileOperation::Move { sources, destination, conflict } => {
            let destination = path_key(destination);
            let Some(name) = path.strip_prefix(&destination).ok().and_then(|relative| relative.iter().next()) else { return false; };
            if sources.contains_name(name) {
                // 同目录复制时源条目必须存在，后台只会另取副本名、跳过或报告冲突。
                return !matches!(operation, FileOperation::Copy { .. }) || !sources.overlaps(&destination.join(name));
            }
            if *conflict != ConflictPolicy::KeepBoth { return false; }
            let name = Path::new(name);
            let Some((stem, suffix)) = name.file_stem().and_then(|stem| stem.to_str()).and_then(|stem|
                stem.strip_suffix(')')?.rsplit_once(" (")) else { return false; };
            if !suffix.parse::<u32>().is_ok_and(|number| number >= 2 && suffix == number.to_string()) { return false; }
            let mut original = std::ffi::OsString::from(stem);
            if let Some(extension) = name.extension() {
                original.push(".");
                original.push(extension);
            }
            sources.contains_name(&original)
        }
        FileOperation::CreateFolder { parent, name } | FileOperation::CreateFile { parent, name, .. } => path.starts_with(path_key(&parent.join(name))),
        FileOperation::CreateSceneGlb { parent, name } => path.starts_with(path_key(&parent.join("models").join(name))),
        FileOperation::Rename { source, name, .. } => source.parent().is_some_and(|parent| path.starts_with(path_key(&parent.join(name)))),
        FileOperation::Delete { .. } | FileOperation::Relink { .. } => false,
    }
}

/// 回执和文档比较词法根，输出实际目标路径的原始字母大小写和文件名。
pub fn receipt_relative_path(root: &Path, path: &Path) -> Option<String> {
    let count = path_key(path).strip_prefix(path_key(root)).ok()?.components().count();
    let suffix: PathBuf = path.components().skip(path.components().count() - count).collect();
    suffix.to_str().map(|value| value.replace('\\', "/"))
}
