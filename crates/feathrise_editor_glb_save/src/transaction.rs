//! 原文件保存与回读核验。只有 SDK 事务能替换正式目标，取消许可在每次替换尝试前生效。

use crate::{DiskVersion, check_external, external::unchanged, file_matches_bytes, same_external};
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use std::path::{Path, PathBuf};

impl DiskVersion<'_> {
    /// 后台只读比对，无需写权限。外置 BIN 和图片也属于只读 glTF 的版本。
    pub fn unchanged(&self, path: &Path) -> Result<bool, String> {
        let same_path =
            || path.canonicalize().map(|p| p == self.path).map_err(|error| format!("无法校验动画文件路径：{error}"));
        if !same_path()? || !self.external_complete {
            return Ok(false);
        }
        // 无关路径直接返回。有外链时，扫描结束后再确认主件路径并打开主件比对。
        if !self.external.is_empty() && (!unchanged(self.path, self.external)? || !same_path()?) {
            return Ok(false);
        }
        self.main_file_matches()
    }

    fn main_file_matches(&self) -> Result<bool, String> {
        file_matches_bytes(self.path, self.bytes).map_err(|error| format!("无法校验动画文件：{error}"))
    }

    /// 路径和版本均可能在暂存或共享冲突重试期间变化，每轮都以打开时的版本为准。
    fn verify(&self, path: &Path, permit: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        // 外链可能很大。每次替换尝试都在扫描后复查主件，避免覆盖扫描期间的外部导出。
        check_external(self.path, self.external)?;
        let canonical = path.canonicalize().map_err(|error| error.to_string())?;
        if canonical != self.path {
            return Err("动画文件路径已变化，草稿已保留".into());
        }
        if !self.main_file_matches()? {
            return Err("动画文件已被外部修改，保存已停止；请先保留草稿再重新载入".into());
        }
        if canonical.metadata().map_err(|error| error.to_string())?.permissions().readonly() {
            return Err("动画文件为只读，草稿已保留".into());
        }
        permit()
    }

    /// 先检查权限和目标，再调用编辑层编码。返回实际编码字节供回读核验，另行保留发布事实。
    pub fn write_checked(
        &self,
        path: &Path,
        encode: &dyn Fn() -> Result<Vec<u8>, String>,
        permit: &dyn Fn() -> Result<(), String>,
    ) -> (Result<Vec<u8>, String>, bool) {
        let prepare = || -> Result<(PathBuf, Vec<u8>), String> {
            permit()?;
            if self.read_only || !self.external_complete {
                return Err("文件不是可写 GLB 或外部资源未完整冻结，仅可查看".into());
            }
            let canonical = path.canonicalize().map_err(|error| format!("动画文件已不存在：{error}"))?;
            if canonical != self.path {
                return Err("保存目标必须与当前加载的动画文件相同".into());
            }
            let bytes = encode()?;
            self.verify(path, permit)?;
            Ok((canonical, bytes))
        };
        let (canonical, bytes) = match prepare() {
            Ok(prepared) => prepared,
            Err(error) => return (Err(error), false),
        };
        if bytes.as_slice() == self.bytes {
            return (Ok(bytes), false);
        }
        match commit_prepared_writes_checked(vec![PreparedWrite::borrowed(canonical, &bytes)], |_, _| {
            self.verify(path, permit)
        }) {
            Ok(()) => (Ok(bytes), true),
            Err(error) => {
                // 曾发布后即使已回滚，文件监听器仍可能观察到中间版本。
                let published = !error.rollback_targets().is_empty();
                (Err(format!("动画保存失败：{}", error.message())), published)
            }
        }
    }

    /// 保存与重读之间也可能发生外部导出，不能把另一份文件当成本次草稿的版本基线。
    pub fn verify_reloaded(&self, expected: &[u8], saved: &DiskVersion<'_>) -> Result<(), String> {
        if saved.path != self.path || saved.bytes != expected {
            return Err("动画保存后文件再次被外部修改，原草稿已保留，请重新载入后处理冲突".into());
        }
        if !saved.external_complete || !same_external(self.external, saved.external) {
            return Err("外部资源在保存期间发生变化，草稿仍保留，请重新载入后处理冲突".into());
        }
        Ok(())
    }
}
