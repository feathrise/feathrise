//! 唯一受检写入路径；单文件、批量和演出的原子替换共用相同校验。
use super::{constants::MAX_FILE_BYTES, types::{DiskIdentity, SaveFailure}};
use feathrise_editor_core::save_report::SaveState;
use feathrise_editor_documents_model::session::io::{checked_path, read_bytes};
use feathrise_scene_content::authoring_io::ContentAuthorLock;
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};

pub fn save_source(roots: &super::source::SourceRoots, key: &str, disk: &DiskIdentity, pages: &[Arc<str>])
    -> Result<DiskIdentity, SaveFailure> {
    // 已绑定的工程或资产根失效时，即使尚未读取文件也不能继续确认旧位置。
    let (root, relative) = roots.resolve(key).map_err(|message| SaveFailure {
        state: SaveState::Failed, reached_disk_check: true, message,
    })?;
    let mut disk_failure = None;
    save_checked(root, relative, disk, pages, &mut disk_failure).map_err(|message| SaveFailure {
        state: disk_failure.unwrap_or(SaveState::Failed),
        reached_disk_check: disk_failure.is_some(),
        message,
    })
}

#[cfg(feature = "test-support")]
pub fn save(
    root: &Path,
    relative: &str,
    disk: &DiskIdentity,
    pages: &[Arc<str>],
) -> Result<DiskIdentity, String> {
    save_checked(root, relative, disk, pages, &mut None)
}

fn save_checked(
    root: &Path, relative: &str, disk: &DiskIdentity, pages: &[Arc<str>], disk_failure: &mut Option<SaveState>,
) -> Result<DiskIdentity, String> {
    // 两个作者进程可能同时读到同一旧摘要。在界面、规则与演出校验和替换期间持有工程作者锁。
    let cinematic=feathrise_cinematic::is_cinematic_path(&disk.path);
    let layout = super::ui_layout::is_document(&disk.path, pages.first().map_or("", |page| page.as_ref()));
    let controller = disk.path.to_str().is_some_and(super::animation_controller::is_path);
    let _author_lock = (disk.project_rules || cinematic || layout || controller).then(|| ContentAuthorLock::acquire(root)).transpose()
        .map_err(|error| format!("无法取得工程保存锁，当前草稿保留：{error}"))?;
    let mut bytes = Vec::new();
    if disk.bom {
        bytes.extend_from_slice(b"\xef\xbb\xbf");
    }
    for page in pages {
        if !cinematic && bytes.len() + page.len() > MAX_FILE_BYTES {
            return Err("保存内容超过256 KiB；草稿已保留，请减少内容后再保存".into());
        }
        bytes.extend_from_slice(page.as_bytes());
    }
    // 所有保存来源（四轨、原生源码及全部保存）在同一个后台发布边界执行运行时格式校验。
    if cinematic {feathrise_cinematic::Cinematic::from_slice(&bytes).map_err(|e|format!("剧情演出校验失败，草稿已保留：{e}"))?;}
    if controller {
        let source = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let validation = || -> Result<(), String> {
            let definition: feathrise_character::character_animation::ControllerDefinition =
                serde_json::from_slice(source).map_err(|error| error.to_string())?;
            definition.validate()
        };
        validation().map_err(|error| format!("动画控制器校验失败，草稿已保留：{error}"))?;
    }
    // 检查在stage创建之前和每次原子替换重试之前执行；外部文件变更时拒绝覆盖。
    // 输入预检失败仍可确认旧保存点。从核对原件开始，另记本次失败的磁盘状态。
    *disk_failure = Some(SaveState::Failed);
    let mut verify = || -> Result<(), String> {
        let path = checked_path(root, relative)?;
        if path != disk.path || Sha256::digest(read_bytes(&path)?).as_slice() != disk.digest {
            *disk_failure = Some(SaveState::Conflict);
            return Err(
                "磁盘文档已被外部修改，保存已停止。草稿已保留，重新载入前请从编辑区复制需要的内容。".into(),
            );
        }
        if path
            .metadata()
            .map_err(|error| error.to_string())?
            .permissions()
            .readonly()
        {
            return Err("文档为只读，无法保存；草稿已保留".into());
        }
        Ok(())
    };
    verify()?;
    let next = DiskIdentity {
        digest: Sha256::digest(&bytes).into(),
        ..disk.clone()
    };
    commit_prepared_writes_checked(
        vec![PreparedWrite::new(disk.path.clone(), bytes)],
        |_, _| verify(),
    )
    .map_err(|error| {
        if !error.rollback_targets().is_empty() {
            *disk_failure = Some(if error.rollback_complete() { SaveState::RolledBack } else { SaveState::Uncertain });
        }
        format!("保存失败：{}", error.message())
    })?;
    Ok(next)
}
