//! 工程导出包的后台文件事务：流式复制、逐文件摘要、来源复核和完整目录发布。

mod files;
#[cfg(windows)]
mod icon;
mod manifest;
mod model_dependencies;
mod paths;
mod player_data;
mod transaction;
mod delivery;
mod output;
pub(super) use delivery::prepare_embedded;
pub(super) use output::OutputDirectory;
#[cfg(test)]
mod tests;

use super::types::ExportReceipt;
use crate::{build_process::{BuildControl, OutputLease}, native_play::PreparedGame, project::Project};
use std::{path::Path, sync::mpsc::SyncSender};

/// 只在导出工作线程调用；完整复制和校验不能进入作者帧或阻塞编辑器输入。
pub(crate) fn export(
    project: &Project,
    prepared: &PreparedGame,
    mut output: OutputDirectory,
    control: &BuildControl,
    progress: &SyncSender<String>,
    mode: super::types::AssetMode,
    embedding: Option<&delivery::Embedding>,
) -> Result<ExportReceipt, String> {
    control.check()?;
    if crate::project::open(&project.root)? != *project {
        return Err("工程清单已变化，请重新打开工程后导出".into());
    }
    let bundle = prepared.distribution_bundle(control)?;
    let previous_pak = output.previous_pak(project, mode, control)?;
    let receipt = export_selected_bundle(project, bundle, &output.directory, &prepared.target, control, progress, mode, embedding,
        previous_pak.as_ref(), Some(&mut output.lease))?;
    output.published();
    Ok(receipt)
}

#[cfg(test)]
fn export_bundle(
    project: &Project,
    bundle: &crate::build_artifacts::PublishedBundle,
    destination: &Path,
    target: &Path,
    control: &BuildControl,
    progress: &SyncSender<String>,
) -> Result<ExportReceipt, String> {
    export_selected_bundle(project, bundle, destination, target, control, progress, super::types::AssetMode::External, None, None, None)
}

fn export_selected_bundle(
    project: &Project, bundle: &crate::build_artifacts::PublishedBundle, destination: &Path, target: &Path,
    control: &BuildControl, progress: &SyncSender<String>, mode: super::types::AssetMode, embedding: Option<&delivery::Embedding>,
    baseline: Option<&delivery::PakBaseline>, reserved_lease: Option<&mut Option<OutputLease>>,
) -> Result<ExportReceipt, String> {
    control.check()?;
    let destination = paths::destination(project, destination, target)?;
    let previous = transaction::existing(&destination, project, control)?;
    if reserved_lease.is_some() && previous != Some(transaction::Previous::Empty) {
        return Err("本次构建目录已被外部改动，请重新导出；目录内容已保留".into());
    }
    // 正式导出沿用占号前登记的租约，直到发布后才完成；旧包事务回归也接入同一激活流程。
    let mut existing_lease;
    let output_lease = if let Some(lease) = reserved_lease { lease } else {
        existing_lease = if paths::contains(&project.root.join("output"), &destination) { None }
            else { control.register_output_target(destination.parent().ok_or("导出目录缺少父目录")?, false)? };
        if let Some(lease) = &existing_lease { lease.activate(&destination, || Ok(())).map_err(|error| error.to_string())?; }
        &mut existing_lease
    };
    let _ = progress.try_send("正在收集已保存场景与运行文件".into());
    let plan = files::Plan::collect(project, bundle, control)?;
    let mut stage = transaction::Stage::create(&destination)?;
    let result = (|| {
        let _ = progress.try_send(format!("正在复制 {} 个文件（{:.1} MiB）", plan.files.len(), plan.bytes as f64 / 1048576.0));
        let previous_pak = previous.as_ref().and_then(|previous| match previous {
            transaction::Previous::Package(package) if package.marker.asset_mode == super::types::AssetMode::Pak =>
                package.marker.asset_manifest_sha256.clone().map(|manifest_sha256|
                    delivery::PakBaseline { directory: destination.clone(), manifest_sha256 }),
            _ => None,
        });
        let delivered = delivery::deliver(project, &plan, &stage.path, mode, baseline.or(previous_pak.as_ref()), embedding, control, progress)?;
        #[cfg(windows)]
        let delivered = icon::apply(delivered, &stage.path, control, progress)?;
        let marker = manifest::write(project, bundle, &delivered, &stage.path, control)?;
        let metadata_bytes = std::fs::metadata(stage.path.join(manifest::MARKER)).map_err(|error| error.to_string())?.len()
            + std::fs::metadata(stage.path.join(manifest::MANIFEST)).map_err(|error| error.to_string())?.len();
        let _ = progress.try_send("正在校验导出文件与已保存来源".into());
        manifest::verify(&stage.path, project, control, true)?;
        plan.verify_sources(project, bundle, target, control)?;
        project.check_scene_save()?;
        control.check()?;
        let _ = progress.try_send("正在发布完整导出目录".into());
        let warning = stage.publish(&destination, previous.as_ref(), project, control)?;
        if let Some(lease) = output_lease.take() { lease.published(marker.export_id.clone()); }
        Ok(ExportReceipt {
            executable: destination.join(marker.executable),
            directory: destination,
            files: delivered.files.len() + 2,
            bytes: delivered.bytes + metadata_bytes,
            warning,
        })
    })();
    // 守卫仅回收 create_dir 成功的本轮 UUID 暂存目录；失败时从不删除作者选择的目标。
    result
}
