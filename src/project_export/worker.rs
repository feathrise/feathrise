//! 导出后台串联真实工程构建和完整包发布；不创建预览实例，不修改作者文档。

use super::types::{ExportReceipt, ExportOptions, AssetMode};
use crate::{build_process::BuildControl, project::Project};
use std::{path::Path, sync::mpsc::SyncSender};

pub(super) fn run(
    project: &Project, target: &Path, destination: &Path,
    options: &ExportOptions, control: &BuildControl, progress: &SyncSender<String>,
) -> Result<ExportReceipt, String> {
    control.check()?;
    // 活动会话可保存工程资料。此处冻结当前名称和清单，后续仍通过完整来源摘要复核。
    let current = project.refresh_for_session()?;
    let project = &current;
    // 目录中的版本也属于本次冻结输入，先记录身份再读取版本与占号。
    let before = crate::code_iteration::export_source_identity(project, target, control)?;
    let output = super::package::OutputDirectory::prepare(project, destination, target, control)?;
    let _ = progress.try_send(format!("本次输出目录：{}", crate::project::display_path(&output.directory)));
    let _ = progress.try_send(format!("正在构建 {} · {} 工程…", options.profile.label(), options.backend.label()));
    // 共享原构建单飞门、Cargo 配置与缓存；交付版本由导出专用链接策略构建。
    let embedding = (options.assets == AssetMode::Embedded).then(|| super::package::prepare_embedded(project, target, control)).transpose()?;
    let mut prepared = crate::native_play::prepare_export(project, target, options, embedding.as_ref().map(|embedding| embedding.source.as_path()), control)?;
    if crate::code_iteration::export_source_identity(project, target, control)? != before {
        return Err("构建期间工程源码已变化，请重新导出；原输出保留".into());
    }
    prepared.bind_build_metadata(serde_json::json!({
        "project_id": project.id, "project_root": project.root,
        "profile": options.backend.cargo_profile(options.profile), "export_source_identity": before,
    }), control)?;
    let _ = progress.try_send("构建完成，正在收集运行文件和已保存资产…".into());
    super::package::export(project, &prepared, output, control, progress, options.assets, embedding.as_ref())
}
