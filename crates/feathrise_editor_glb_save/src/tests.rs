//! 用自建临时原件走实际 SDK 发布过程，分别检查发布前拒绝和发布后回读冲突。

use super::*;
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct Fixture {
    dir: PathBuf,
    path: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "feathrise-glb-save-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("动作.glb");
        fs::write(&path, b"old").unwrap();
        Self { dir, path: path.canonicalize().unwrap() }
    }

    fn version(&self) -> DiskVersion<'_> {
        DiskVersion { path: &self.path, bytes: b"old", external: &[], external_complete: true, read_only: false }
    }

    fn external(&self) -> FrozenExternal {
        fs::write(self.dir.join("mesh.bin"), b"mesh").unwrap();
        ExternalInput::read(&self.path, "mesh.bin").unwrap().freeze()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn wrong_target_read_only_and_early_cancel_skip_encoding() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    let disk = fixture.version();
    let encode = || -> Result<Vec<u8>, String> { panic!("目标或许可无效时不得开始编码") };
    let cancelled = disk.write_checked(disk.path, &encode, &|| Err("取消".into()));
    assert_eq!(cancelled, (Err("取消".into()), false));
    let (wrong, published) = disk.write_checked(&other.path, &encode, &|| Ok(()));
    assert!(!published && wrong.unwrap_err().contains("保存目标"));
    let read_only = DiskVersion { read_only: true, ..disk };
    assert!(read_only.unchanged(disk.path).unwrap());
    let (denied, published) = read_only.write_checked(disk.path, &encode, &|| Ok(()));
    assert!(!published && denied.unwrap_err().contains("仅可查看"));
    let incomplete = DiskVersion { external_complete: false, ..read_only };
    assert!(!incomplete.unchanged(disk.path).unwrap());
}

#[test]
fn no_op_still_checks_disk_and_same_size_replacement_does_not_get_overwritten() {
    let fixture = Fixture::new();
    let disk = fixture.version();
    let same = || Ok(disk.bytes.to_vec());
    assert_eq!(disk.write_checked(disk.path, &same, &|| Ok(())), (same(), false));
    assert_eq!(disk.write_report(disk.path, &same, &|| Ok(())), (same(), GlbWrite::Unchanged));
    fs::write(disk.path, b"OLD").unwrap();
    assert!(!disk.unchanged(disk.path).unwrap());
    let (result, published) = disk.write_checked(disk.path, &same, &|| Ok(()));
    assert!(!published && result.unwrap_err().contains("外部修改"));
    assert_eq!(fs::read(disk.path).unwrap(), b"OLD");
}

// 只在当前测试线程的真实外链字节比对与路径复核之间模拟另一个工具改写主件。
thread_local! {
    pub(super) static DURING_EXTERNAL_CHECK: Cell<Option<fn(&Path)>> = const { Cell::new(None) };
}

#[test]
fn unchanged_rejects_main_change_during_external_check() {
    let fixture = Fixture::new();
    let disk = DiskVersion { external: &[fixture.external()], ..fixture.version() };
    DURING_EXTERNAL_CHECK.set(Some(|source| fs::write(source, b"OLD").unwrap()));
    assert!(!disk.unchanged(disk.path).unwrap());
    assert_eq!(fs::read(disk.path).unwrap(), b"OLD");
}

#[test]
fn write_checked_rejects_main_change_during_external_check() {
    fn change_after_staging(source: &Path) {
        let stage = fs::read_dir(source.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "stage"));
        // 首轮预检不改文件，直到 SDK 真正写出待发布字节才制造冲突。
        let Some(stage) = stage else {
            DURING_EXTERNAL_CHECK.set(Some(change_after_staging));
            return;
        };
        assert_eq!(fs::read(stage).unwrap(), b"new");
        fs::write(source, b"OLD").unwrap();
    }

    let fixture = Fixture::new();
    let disk = DiskVersion { external: &[fixture.external()], ..fixture.version() };
    DURING_EXTERNAL_CHECK.set(Some(change_after_staging));
    let (result, outcome) = disk.write_report(disk.path, &|| Ok(b"new".to_vec()), &|| Ok(()));
    assert_eq!(outcome, GlbWrite::Conflict, "主件在外链核验期间已改变，不能发布暂存版本");
    assert!(result.unwrap_err().contains("外部修改"));
    assert_eq!(fs::read(disk.path).unwrap(), b"OLD");
    assert_eq!(fs::read(&disk.external[0].path).unwrap(), b"mesh");
    assert_eq!(fs::read_dir(&fixture.dir).unwrap().count(), 2); // 暂存与备份均须清理。
}

#[test]
fn revoking_permission_at_replace_leaves_original_and_cleans_staging() {
    let fixture = Fixture::new();
    let disk = fixture.version();
    let attempts = Cell::new(0);
    let (result, outcome) = disk.write_report(disk.path, &|| Ok(b"new".to_vec()), &|| {
        attempts.set(attempts.get() + 1);
        // 编码前、编码后均放行。等 SDK 暂存并备份原件，再撤回第一个替换尝试。
        if attempts.get() >= 3 {
            return Err("撤销许可".into());
        }
        Ok(())
    });
    assert_eq!(attempts.get(), 3);
    assert_eq!(outcome, GlbWrite::Skipped);
    assert!(result.unwrap_err().contains("撤销许可"));
    assert_eq!(fs::read(disk.path).unwrap(), disk.bytes);
    assert_eq!(fs::read_dir(&fixture.dir).unwrap().count(), 1);
}

#[test]
fn final_check_reopens_main_file_and_detects_a_same_size_tail_change() {
    let fixture = Fixture::new();
    let original = vec![1u8; 1024 * 1024 + 1];
    let disk = DiskVersion { bytes: &original, ..fixture.version() };
    fs::write(disk.path, &original).unwrap();
    let mut changed = original.clone();
    *changed.last_mut().unwrap() = 2;
    let attempts = Cell::new(0);
    let (result, published) = disk.write_checked(disk.path, &|| Ok(b"new".to_vec()), &|| {
        attempts.set(attempts.get() + 1);
        // 模拟第一次核验结束后其他工具导出同长度 GLB，正式发布前必须再次打开原件。
        if attempts.get() == 2 {
            fs::write(disk.path, &changed).unwrap();
        }
        Ok(())
    });
    assert!(!published && result.unwrap_err().contains("外部修改"));
    assert_eq!(fs::read(disk.path).unwrap(), changed);
}

#[test]
fn final_check_rejects_changed_external_tail_and_draft_keeps_frozen_bytes() {
    let fixture = Fixture::new();
    let image = fixture.dir.join("图 one.png");
    let uri = "图%20one.png";
    let mut bytes = vec![1; 1024 * 1024 + 1];
    fs::write(&image, &bytes).unwrap();
    let mut capture = ExternalCapture::new(&fixture.path, None);
    let frozen = capture.capture(uri).unwrap();
    assert!(Arc::ptr_eq(&frozen, &capture.capture(uri).unwrap()));
    let entries = capture.finish();
    let disk = DiskVersion { external: &entries, ..fixture.version() };
    assert!(disk.unchanged(disk.path).unwrap());
    *bytes.last_mut().unwrap() = 2;
    let attempts = Cell::new(0);
    let (result, outcome) = disk.write_report(disk.path, &|| Ok(b"new".to_vec()), &|| {
        attempts.set(attempts.get() + 1);
        if attempts.get() == 2 {
            fs::write(&image, &bytes).unwrap();
        }
        Ok(())
    });
    assert_eq!(outcome, GlbWrite::Conflict);
    assert!(result.unwrap_err().contains("外部资源"));
    assert!(!disk.unchanged(disk.path).unwrap());
    assert_eq!(fs::read(disk.path).unwrap(), disk.bytes);
    assert_eq!(fs::read(&image).unwrap(), bytes);
    let mut inherited = ExternalCapture::new(disk.path, Some(&entries));
    assert!(Arc::ptr_eq(&frozen, &inherited.capture(uri).unwrap()));
    assert!(inherited.capture("missing").is_err());
    let updated = ExternalInput::read(disk.path, uri).unwrap().freeze();
    assert!(entries[0].check_capture(disk.path).is_err());
    let reloaded = DiskVersion { external: std::slice::from_ref(&updated), ..disk };
    assert_ne!(snapshot_digest(&entries), snapshot_digest(reloaded.external));
    assert!(disk.verify_reloaded(disk.bytes, &reloaded).unwrap_err().contains("外部资源"));
}

#[test]
fn published_bytes_must_reopen_at_the_same_path_with_the_same_dependencies() {
    let fixture = Fixture::new();
    let disk = fixture.version();
    let (result, published) = disk.write_checked(disk.path, &|| Ok(b"new".to_vec()), &|| Ok(()));
    let expected = result.unwrap();
    assert!(published);
    let bytes = fs::read(disk.path).unwrap();
    let saved = DiskVersion { bytes: &bytes, ..disk };
    disk.verify_reloaded(&expected, &saved).unwrap();
    let other = Fixture::new();
    fs::write(&other.path, &bytes).unwrap();
    let redirected = DiskVersion { path: &other.path, ..saved };
    assert!(disk.verify_reloaded(&expected, &redirected).is_err());
    assert!(disk.verify_reloaded(&expected, &disk).is_err());
    let incomplete = DiskVersion { external_complete: false, ..saved };
    assert!(disk.verify_reloaded(&expected, &incomplete).unwrap_err().contains("外部资源"));
}
