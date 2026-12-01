//! 导出目标的单槽监听租约：只排除已核对的精确目录，已发布标记失效后恢复正常源码事件。

use crate::build_process::OutputLease;
use std::{fs, io::Read, path::{Path, PathBuf}, sync::{Arc, Mutex}};

#[derive(Default)]
pub(super) struct OutputScope {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    ticket: u64,
    target: Option<Target>,
}

struct Target {
    path: PathBuf,
    comparison: PathBuf,
    project_id: String,
    ticket: u64,
    phase: Phase,
    parent_create: Option<PathBuf>,
    dirty: bool,
    checking: bool,
}

enum Phase { Preparing, Active, Published(String) }

impl OutputScope {
    /// 父位置通过路径检查后先占槽；缺席父目录只排除自身 Create，不能取得整个子树的发布权。
    pub(super) fn prepare(self: &Arc<Self>, path: &Path, create_parent: bool, project_id: &str,
        invalidate: impl Fn() + Send + Sync + 'static) -> Result<OutputLease, String> {
        if !path.is_absolute() { return Err("导出监听租约要求已验证的绝对目录".into()); }
        {
            let mut state = self.state.lock().map_err(|_| "导出目标监听槽异常")?;
            if let Some(target) = &mut state.target {
                if !matches!(target.phase, Phase::Published(_)) { return Err("已有导出目标正在发布，不能登记第二个目录".into()); }
                if target.checking { return Err("前次导出目标正在后台核验，请完成后重新导出".into()); }
                // 更换目标不能抹掉旧标记失效或尚未处理的通知；先在后台有界重核旧槽。
                target.dirty = true;
            }
        }
        if self.refresh() {
            invalidate();
            return Err("前次导出目标的标记已变化，请等待源码监听同步后重新导出".into());
        }
        let mut state = self.state.lock().map_err(|_| "导出目标监听槽异常")?;
        if state.target.as_ref().is_some_and(|target| !matches!(target.phase, Phase::Published(_)) || target.checking || target.dirty) {
            return Err("前次导出目标有待核验的通知，请完成后重新导出".into());
        }
        state.ticket = state.ticket.wrapping_add(1).max(1);
        let ticket = state.ticket;
        state.target = Some(Target { path: path.to_owned(), comparison: super::source::comparison_path(path),
            project_id: project_id.to_owned(), ticket, phase: Phase::Preparing,
            parent_create: create_parent.then(|| super::source::comparison_path(path)), dirty: false, checking: false });
        let activation_scope = self.clone();
        let scope = self.clone();
        Ok(OutputLease::new(move |path, create| {
            let comparison = super::source::comparison_path(path);
            let mut state = activation_scope.state.lock().map_err(|_| std::io::Error::other("导出目标监听槽异常"))?;
            let target = state.target.as_mut().filter(|target| target.ticket == ticket)
                .ok_or_else(|| std::io::Error::other("导出监听租约已失效"))?;
            if !path.is_absolute() || !matches!(target.phase, Phase::Preparing) || comparison.parent() != Some(target.comparison.as_path()) {
                return Err(std::io::Error::other("导出监听只能激活已校验父位置的直接子目录"));
            }
            // 只锁住一次原子占号，成功才接管子树。碰撞或失败仍为 Preparing，不吞已有目录事件。
            create()?;
            target.path = path.to_owned();
            target.comparison = comparison;
            target.phase = Phase::Active;
            Ok(())
        }, move |export_id| {
            let Ok(mut state) = scope.state.lock() else { return; };
            let Some(target) = state.target.as_mut().filter(|target| target.ticket == ticket) else { return; };
            if let Some(export_id) = export_id {
                target.phase = Phase::Published(export_id);
                target.dirty = true;
            } else {
                // 活动期若吞过事件，失败／取消也必须推进一次代次，不能随清槽永久丢掉外来Rust保存。
                let changed = target.dirty;
                state.target = None;
                drop(state);
                if changed { invalidate(); }
            }
        }))
    }

    /// 原生回调只比较内存路径；发布中的暂时缺标记由活动租约覆盖，其他源码事件始终照常推进。
    pub(super) fn ignores(&self, path: &Path, kind: &notify::EventKind, need_rescan: bool, relevant_change: bool) -> bool {
        if need_rescan { return false; }
        let Ok(mut state) = self.state.lock() else { return false; };
        let Some(target) = state.target.as_mut() else { return false; };
        let comparison = super::source::comparison_path(path);
        // 保留精确父 Create 许可以接住延迟通知；Remove/Rename 和父子树中的其他事件继续正常监听。
        if matches!(kind, notify::EventKind::Create(_)) && target.parent_create.as_ref() == Some(&comparison) { return true; }
        if matches!(target.phase, Phase::Preparing) || !comparison.starts_with(&target.comparison) { return false; }
        // 普通非源码通知不触发反复读取；标记自身的增删改另外属于租约生命周期事件。
        // Access 已由上游排除，后台只读标记不会再给自己制造 dirty。
        if relevant_change || path.file_name().is_some_and(|name| name == "feathrise-export.json") {
            target.dirty = true;
        }
        true
    }

    /// 后台监听或登记前读取最多64KiB标记；无效时撤销排除并要求推进代次，防止后来源码被吞掉。
    pub(super) fn refresh(&self) -> bool {
        let check = {
            let Ok(mut state) = self.state.lock() else { return true; };
            let Some(target) = state.target.as_mut().filter(|target| target.dirty && !target.checking) else { return false; };
            let Phase::Published(export_id) = &target.phase else { return false; };
            let export_id = export_id.clone();
            target.dirty = false;
            target.checking = true;
            (target.path.clone(), target.project_id.clone(), export_id, target.ticket)
        };
        let valid = valid_marker(&check.0, &check.1, &check.2);
        let Ok(mut state) = self.state.lock() else { return true; };
        if let Some(target) = state.target.as_mut().filter(|target| target.ticket == check.3) { target.checking = false; }
        if !valid && state.target.as_ref().is_some_and(|target| target.ticket == check.3 && matches!(&target.phase, Phase::Published(id) if id == &check.2)) {
            state.target = None;
            return true;
        }
        false
    }
}

fn ordinary(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 { return false; }
    }
    !metadata.file_type().is_symlink()
}

fn valid_marker(root: &Path, project_id: &str, export_id: &str) -> bool {
    let Ok(metadata) = fs::symlink_metadata(root) else { return false; };
    if !ordinary(&metadata) || !metadata.is_dir()
        || root.canonicalize().ok().is_none_or(|canonical|
            super::source::comparison_path(&canonical) != super::source::comparison_path(root)) { return false; }
    let marker = root.join("feathrise-export.json");
    let Ok(metadata) = fs::symlink_metadata(&marker) else { return false; };
    if !ordinary(&metadata) || !metadata.is_file() || metadata.len() > 64 * 1024 { return false; }
    let Ok(file) = fs::File::open(marker) else { return false; };
    let mut bytes = Vec::new();
    if file.take(64 * 1024 + 1).read_to_end(&mut bytes).is_err() || bytes.len() > 64 * 1024 { return false; }
    let Ok(marker) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return false; };
    marker["format"] == 1 && marker["kind"] == "feathrise-export" && marker["project_id"] == project_id
        && marker["export_id"] == export_id && marker["manifest"] == "export-manifest.json"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preparing_output_only_ignores_missing_parent_create_and_activates_after_atomic_reservation() {
        use notify::{EventKind, event::{CreateKind, ModifyKind, RemoveKind, RenameMode}};
        let parent = std::env::current_dir().unwrap().join("owned-output-scope");
        let scope = Arc::new(OutputScope::default());
        let lease = scope.prepare(&parent, true, "owned", || {}).unwrap();
        let create = EventKind::Create(CreateKind::Folder);
        assert!(scope.ignores(&parent, &create, false, true));
        assert!(!scope.ignores(&parent, &create, true, true), "need_rescan 不能被目录租约吞掉");
        for kind in [EventKind::Remove(RemoveKind::Folder), EventKind::Modify(ModifyKind::Name(RenameMode::Both))] {
            assert!(!scope.ignores(&parent, &kind, false, true));
        }
        let occupied = parent.join("build-1");
        assert!(!scope.ignores(&occupied, &create, false, true), "准备阶段不能排除整个父子树");
        let error = lease.activate(&occupied, || Err(std::io::ErrorKind::AlreadyExists.into())).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!scope.ignores(&occupied.join("source.rs"), &create, false, true), "碰撞目录不能获得排除权");
        let destination = parent.join("build-2");
        lease.activate(&destination, || Ok(())).unwrap();
        assert!(scope.ignores(&parent, &create, false, true), "父 Create 迟到仍归属本次准备");
        assert!(scope.ignores(&destination.join("asset.rs"), &create, false, true));
        assert!(!scope.ignores(&destination, &create, true, true));
        assert!(!scope.ignores(&parent.join("module/nested.rs"), &create, false, true));
        assert!(lease.activate(&parent.join("build-3"), || panic!("已激活租约不得再执行创建")).is_err());
        drop(lease);
        let _lease = scope.prepare(&parent, false, "owned", || {}).unwrap();
        assert!(!scope.ignores(&parent, &create, false, true), "已有父位置不具备 Create 例外");
    }

    #[test]
    fn replacing_a_published_target_cannot_discard_an_in_flight_marker_check() {
        let previous = PathBuf::from("D:/owned-output-scope/previous");
        // 精确构造锁外标记读取阶段：dirty已消费，但checking仍代表尚无最终身份回执。
        let scope = Arc::new(OutputScope { state: Mutex::new(State { ticket: 1, target: Some(Target {
            comparison: super::super::source::comparison_path(&previous), path: previous.clone(),
            project_id: "owned".into(), ticket: 1, phase: Phase::Published("previous-export".into()), parent_create: None, dirty: false, checking: true,
        }) }) });
        let result = scope.prepare(Path::new("D:/owned-output-scope/next"), false, "owned", || {});
        assert!(result.is_err());
        let state = scope.state.lock().unwrap();
        let target = state.target.as_ref().unwrap();
        assert_eq!(target.path, previous);
        assert_eq!(target.ticket, 1);
        assert!(target.checking, "新登记不能抹掉旧published的在途检查");
    }
}
