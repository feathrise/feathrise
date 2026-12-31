//! 当前工程资料的后台读取和保存。工程身份、原始字节及图标文件归属都在发布前复核。

mod descriptor;
mod icon;

use super::{Project, ProjectManifest};
use crate::{project_identity::{self, ProjectIdentity}, startup_store::replace_project_file};
use feathrise_editor_core::save_report::SaveState;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{path::{Path, PathBuf}, sync::Arc};

pub(crate) use icon::{preview_icon, preview_import, saved_icon_path};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct Metadata {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub(crate) struct MetadataSnapshot {
    pub metadata: Metadata,
    identity: ProjectIdentity,
    file_name: &'static str,
    raw: Arc<[u8]>,
}

impl MetadataSnapshot {
    pub(crate) fn target(&self, project: &Project) -> PathBuf {
        project.root.join(self.file_name)
    }
}

/// 图标先于清单独立发布。后续回读失败不能抹掉已替换文件，也不能把复用算作写入。
pub(crate) struct Publication {
    pub descriptor: SaveState,
    pub icon: Option<(PathBuf, SaveState)>,
}

pub(crate) struct Edit {
    pub name: String,
    pub description: String,
    pub icon: IconEdit,
}

#[derive(Clone)]
pub(crate) enum IconEdit {
    Keep,
    Remove,
    Import(PathBuf),
}

pub(crate) fn read(project: &Project) -> Result<MetadataSnapshot, String> {
    let identity = project_identity::identity(project)?;
    let file_name = super::descriptor_name(&project.root)?;
    let path = project_identity::checked_path(&project.root, Path::new(file_name), false)?;
    let raw = super::read_descriptor_bytes(&path)?;
    if digest(&raw) != identity.descriptor_sha256 || project_identity::identity(project)? != identity {
        return Err("读取期间工程清单已变化，请重新载入工程设置".into());
    }
    let metadata = feathrise_project::parse_descriptor(file_name, &raw)?;
    Ok(MetadataSnapshot { metadata, identity, file_name, raw: raw.into() })
}

#[cfg(any(test, all(feature = "validation", windows)))]
pub(crate) fn save(
    project: &Project,
    before: &MetadataSnapshot,
    edit: Edit,
) -> Result<(Project, MetadataSnapshot), String> {
    save_report(project, before, edit).0
}

pub(crate) fn save_report(
    project: &Project, before: &MetadataSnapshot, edit: Edit,
) -> (Result<(Project, MetadataSnapshot), String>, Publication) {
    let mut publication = Publication { descriptor: SaveState::Failed, icon: None };
    let result = write(project, before, edit, &mut publication);
    (result, publication)
}

fn write(
    project: &Project, before: &MetadataSnapshot, edit: Edit, publication: &mut Publication,
) -> Result<(Project, MetadataSnapshot), String> {
    super::valid_text("工程名称", &edit.name, 256)?;
    if edit.description.chars().any(|value| value.is_control() && !matches!(value, '\n' | '\r' | '\t')) {
        return Err("工程简介包含无效的控制字符".into());
    }
    let mut verify = || ensure_current(project, before, &mut publication.descriptor);
    verify()?;
    let mut metadata = Metadata { name: edit.name, description: edit.description, icon: before.metadata.icon.clone() };
    let imported = match edit.icon {
        IconEdit::Keep => None,
        IconEdit::Remove => { metadata.icon = None; None }
        IconEdit::Import(path) => {
            let imported = icon::Import::prepare(project, &path)?;
            publication.icon = Some((project.root.join(&imported.relative), SaveState::Skipped));
            metadata.icon = Some(imported.relative.clone());
            Some(imported)
        }
    };
    let raw = if metadata == before.metadata {
        before.raw.clone()
    } else {
        let bytes = descriptor::update(before, &metadata)?;
        if bytes.len() > super::MANIFEST_LIMIT {
            return Err("保存后的工程清单超过 64 KiB 上限".into());
        }
        let _: ProjectManifest = feathrise_project::parse_descriptor(before.file_name, &bytes)?;
        if feathrise_project::parse_descriptor::<Metadata>(before.file_name, &bytes)? != metadata {
            return Err("工程资料写入后的清单校验不一致".into());
        }
        Arc::from(bytes)
    };
    if let Some(imported) = imported {
        // 先发布按内容摘要命名的新图，再发布引用；原清单仍可继续使用原图标。
        let (_, state) = publication.icon.as_mut().expect("图标与目标一起冻结");
        *state = SaveState::Failed;
        let mut verified = true;
        if let Err(error) = imported.publish(project, || verify().inspect_err(|_| verified = false), state) {
            if verified {
                publication.descriptor = SaveState::Skipped;
            } else {
                *state = SaveState::Skipped;
            }
            return Err(error);
        }
    }
    if raw != before.raw {
        replace_project_file(&before.target(project), &raw, true, verify)?;
        publication.descriptor = SaveState::PendingAdoption;
    }
    let current = project.refresh_for_session()?;
    let after = read(&current)?;
    if after.raw != raw || after.identity.cargo_sha256 != before.identity.cargo_sha256 {
        if raw == before.raw { publication.descriptor = SaveState::Conflict; }
        return Err("保存后工程清单或 Cargo 入口再次变化，请重新载入工程设置".into());
    }
    publication.descriptor = if raw == before.raw { SaveState::Unchanged } else { SaveState::Written };
    Ok((current, after))
}

fn ensure_current(project: &Project, before: &MetadataSnapshot, status: &mut SaveState) -> Result<(), String> {
    if super::descriptor_name(&project.root)? != before.file_name || project_identity::identity(project)? != before.identity {
        *status = SaveState::Conflict;
        return Err("工程清单或 Cargo 入口已变化，拒绝覆盖，请重新载入工程设置".into());
    }
    Ok(())
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::Fixture;
