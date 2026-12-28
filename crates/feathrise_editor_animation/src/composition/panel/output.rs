//! 一次「所选另存为」只发布一份完整 GLB。草稿、原件保存游标和历史始终留在当前文档。

use super::*;
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::resources::{SelectionReceipt, TransferWork};
use feathrise_editor_assets::files;
use std::sync::{Weak, atomic::{AtomicBool, Ordering}};

pub(super) fn destination(root: &Path, name: &str) -> Result<PathBuf, String> {
    let path = files::safe_asset_path(root, name.trim())?;
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb")) {
        return Err("副本名称需要 .glb 扩展名".into());
    }
    Ok(path)
}

/// 后台只读已经应用到目标的文档。不同来源的复制、适配和名称决定在各自编辑事务中完成。
pub(super) fn queue(
    panel: &mut State,
    state: &mut AnimationEditorState,
    selection: &GlbTreeSelection,
    destination: PathBuf,
    overwrite: bool,
) -> Result<(), String> {
    if state.busy() || state.mix.is_some() || state.retargeting() || panel.mapping.open() {
        return Err("请先完成当前 GLB 操作".into());
    }
    let project = panel.project.clone().ok_or("请先打开工程")?;
    let tab = panel.tab.ok_or("请在独立 GLB 标签另存所选内容")?;
    let path = panel.path.clone().ok_or("请打开目标 GLB")?;
    let session = state.sessions.get(&path).ok_or("目标 GLB 尚未就绪")?;
    if project.asset_root != panel.root || project.origin(&path).is_none() || project.origin(&destination).is_none()
        || state.author_path() != Some(path.as_path()) || panel.selection_revision != Some(selection.revision)
        || !panel.version.as_ref().is_some_and(|version| version.matches(session))
        || !panel.shown.as_ref().is_some_and(|doc| Arc::ptr_eq(doc, &session.document))
        || session.source_changed || session.mesh_visual_needs_proof() || session.document.read_only
    {
        return Err("文档或选区已变化，请重新选择另存内容".into());
    }
    if session.pose.is_some() || state.drag.is_some() || state.pose_mouse_owned {
        return Err("请先确认或取消当前编辑，再另存所选内容".into());
    }
    let doc = session.document.clone();
    let spans = selection.frozen_spans_in(&path, &doc);
    if spans.is_empty() { return Err("请先选择要另存的 GLB 内容".into()); }
    let confirmed = state.export_overwrite.take();
    let confirmed = if overwrite {
        let (_, target, baseline) = confirmed.filter(|(source, _, _)|
            source.ptr_eq(&Arc::downgrade(&doc)) && state.export_selection == Some(selection.revision)
        ).ok_or("覆盖确认已过期，请重新选择另存内容")?;
        Some((target, baseline))
    } else { None };
    // 目录别名不能绕过本机文件服务的保留路径或另一个打开文件的未保存草稿。
    let target = confirmed.as_ref().map_or(&destination, |(target, _)| target);
    if let Some(reason) = state.source_write_blocker(&path).or_else(|| output_blocker(state, &destination, target)) {
        return Err(reason.into());
    }
    let transfer = Arc::new(TransferWork {
        project, target: TransferFile::capture(tab, &path, session), model: panel.model,
        live_source: None, cancel: Arc::new(AtomicBool::new(false)),
    });
    state.selection_written = false;
    state.selection_receipt = None;
    state.status = "正在导出…".into();
    state.export_guard = None;
    state.export_selection = Some(selection.revision);
    // 宿主用工程根剥离相对路径。Windows 规范化后的长路径仅作后台覆盖基线。
    state.composition_output = Some(destination.clone());
    panel.output_request = Some(Arc::downgrade(&transfer));
    state.transfer_work = Some(transfer);
    state.composition_ticket = Some(Arc::new(()));
    // 先占槽并暴露输出路径。场景宿主只为在途路径发布文件预约、场景草稿和保存冲突。
    state.export_pending = Some((spans, destination, confirmed));
    panel.exporting = true;
    Ok(())
}

fn output_blocker(state: &AnimationEditorState, destination: &Path, target: &Path) -> Option<&'static str> {
    if state.transfer_blocked.iter().any(|p| p == destination || p == target) {
        return Some("另存位置正在使用或有未保存的场景修改");
    }
    for (source, other) in state.sessions.source_sessions(target) {
        if Some(source) == state.author_path() { return Some("副本需使用独立于原文件的常规文件路径"); }
        if other.dirty() { return Some("目标文件有未保存的修改，请改用其他副本名称"); }
    }
    state.source_write_blocker(destination).or_else(|| state.source_write_blocker(target))
}

/// drive 在宿主按本次输出路径发布预约、核对工程和标签身份后调用，未获许可不创建后台写入任务。
pub(crate) fn start_export(state: &mut AnimationEditorState, owner: bool) {
    let Some((spans, destination, confirmed)) = state.export_pending.take() else { return; };
    let target = confirmed.as_ref().map_or(&destination, |(target, _)| target);
    let blocked = output_blocker(state, &destination, target);
    let approved = state.transfer_work.as_ref().filter(|request| {
        owner && !state.busy() && !request.cancel.load(Ordering::Acquire)
            && state.composition_output.as_ref() == Some(&destination) && blocked.is_none()
    });
    let Some((transfer, ticket)) = approved.zip(state.composition_ticket.as_ref()) else {
        if let Some(request) = state.transfer_work.take() {
            request.cancel.store(true, Ordering::Release);
            // 仍在等宿主预约，没有后续任务回执；不能把取消提示写给重开的同名标签。
            if owner { state.status = blocked.unwrap_or("所选另存已取消，原草稿保留").into(); }
        }
        state.composition_ticket = None;
        state.composition_output = None;
        state.export_selection = None;
        state.changed();
        return;
    };
    let transfer = transfer.clone();
    let ticket = Arc::downgrade(ticket);
    let path = transfer.target.path.clone();
    let doc = state.document_snapshot().expect("已检查当前文档版本");
    let generation = state.model_generation.as_ref().filter(|(p, _)| p == &path).map(|(_, g)| *g);
    state.work = Some(Work {
        path, generation,
        task: IoTaskPool::get().spawn(async move {
            TaskResult::Exported(export(transfer, ticket, doc, spans, destination, confirmed).await)
        }),
    });
}

struct Encoded {
    bytes: Arc<[u8]>,
    resources: usize,
    clips: usize,
}

/// 只核对最终候选的引用。未选材质库里不支持的扩展不能连累本次合法选择。
fn encode(
    doc: &AnimationDocument, spans: &[ContentSpan], root: &Path, path: &Path, cancel: &AtomicBool,
) -> Result<Encoded, String> {
    if cancel.load(Ordering::Acquire) { return Err("已取消所选另存".into()); }
    let rows = doc.tree_rows_checked(spans, || cancel.load(Ordering::Acquire))?;
    let selected = doc.resolve_content_cancellable(&rows, cancel)?;
    let clips = selected.iter().filter(|item| item.kind == ContentKind::Animation).count();
    let bytes = doc.encode_selection_in_cancellable(&selected, Some(root), cancel)?;
    let output = AnimationDocument::from_glb_bytes(path, bytes)?;
    if output.has_external_files() { return Err("副本仍依赖外部资源，无法独立使用".into()); }
    let structure = output.source_structure();
    let resources = {
        let report = structure.resource_dependencies(cancel)?;
        if let Some(issue) = report.issues.first() { return Err(issue.reason.clone()); }
        report.resources.len()
    };
    if !output.nodes.is_empty() && (structure.scene_index() != Some(0)
        || output.scene_node_indices().len() != output.nodes.len())
    {
        return Err("副本的默认场景没有包含全部所选节点和动作依赖".into());
    }
    if output.clips.len() != clips { return Err("副本缺少所选动画，已停止另存".into()); }
    // 读取器允许在作者工作台只读打开残缺片段，独立副本必须能完整读取全部所选通道和事件。
    for clip in &output.clips {
        if cancel.load(Ordering::Acquire) { return Err("已取消所选另存".into()); }
        output.check_transfer_channels(clip)?;
    }
    if structure.json().get("meshes").is_some() || structure.json().get("skins").is_some() {
        structure.validate_export_geometry(cancel)?;
    }
    Ok(Encoded { bytes: output.disk_bytes().clone(), resources, clips })
}

fn output_path(asset_root: &Path, path: &Path, doc: &AnimationDocument) -> Result<(PathBuf, PathBuf), String> {
    let directory = path.parent().ok_or("输出目录无效")?;
    let relative = directory.strip_prefix(asset_root).map_err(|_| "输出位置不在当前工程资产根内")?;
    let root = asset_root.canonicalize().map_err(|e| e.to_string())?;
    let parent = directory.canonicalize().map_err(|e| e.to_string())?;
    // 目录别名可能仍留在工程内，却指向另一份宿主没有核对过的源 GLB 草稿。
    if parent != root.join(relative) || !doc.source_path().starts_with(&root) {
        return Err("输出位置或来源不属于当前工程，或输出目录使用了别名".into());
    }
    let output = parent.join(path.file_name().ok_or("输出文件名无效")?);
    if output == doc.source_path() { return Err("副本需使用独立于原文件的常规文件路径".into()); }
    // 外链图片和缓冲也可能以 .glb 命名。覆盖确认和最终发布都要保护原稿冻结的全部依赖。
    if doc.references_external(&output) { return Err("副本不能覆盖原 GLB 引用的外部资源".into()); }
    // 场景清单可能在作者确认覆盖后、暂存中或系统重试时出现。每次都按受检路径重新判断。
    files::check_standalone_glb(&output)?;
    match output.symlink_metadata() {
        Ok(metadata) => {
            if !metadata.is_file() || output.canonicalize().map_err(|e| e.to_string())? != output {
                return Err("副本需使用独立于原文件的常规文件路径".into());
            }
            if metadata.permissions().readonly() { return Err("副本目标为只读文件".into()); }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    Ok((root, output))
}

async fn export(
    transfer: Arc<TransferWork>, ticket: Weak<()>, doc: Arc<AnimationDocument>,
    spans: Arc<[ContentSpan]>, destination: PathBuf, overwrite: Option<(PathBuf, String)>,
) -> Result<SelectionOutput, String> {
    let current = || {
        if ticket.strong_count() == 0 || transfer.cancel.load(Ordering::Acquire) {
            return Err("已取消所选另存".to_owned());
        }
        Ok(())
    };
    current()?;
    let (root, path) = output_path(&transfer.project.asset_root, &destination, &doc)?;
    let verify = || {
        if output_path(&transfer.project.asset_root, &destination, &doc)?.1 != path {
            return Err("副本目标路径已变化，未写入".to_owned());
        }
        current()
    };
    if let Some((confirmed, _)) = &overwrite {
        if *confirmed != path { return Err("覆盖目标已变化，请重新确认另存路径".into()); }
    } else if path.try_exists().map_err(|e| e.to_string())? {
        let baseline = files::destination_hash(&path)?;
        if baseline == "missing" { return Err("目标文件已经改变，请重新确认覆盖".into()); }
        verify()?;
        return Ok(SelectionOutput::ConfirmOverwrite { path, baseline });
    }
    let snapshot = doc.clone();
    let cancel = transfer.cancel.clone();
    let output = path.clone();
    let Encoded { bytes, resources, clips } = AsyncComputeTaskPool::get().spawn(async move {
        encode(&snapshot, &spans, &root, &output, &cancel)
    }).await?;
    current()?;
    let digest = files::bytes_hash(&bytes);
    // 每次提交重试均复查主文件、外链和作者许可。发布成功后继续回读，不能因后来按 Esc 丢掉事实。
    let source_unchanged = || {
        current()?;
        if !doc.disk_unchanged(&transfer.target.path)? {
            return Err("来源文件或关联资源已在外部修改，未另存副本".to_owned());
        }
        current()
    };
    verify()?;
    if let Some((_, baseline)) = overwrite {
        files::replace_confirmed_with_source(&path, &bytes, &baseline, source_unchanged, verify)?;
    } else {
        files::atomic_create(&path, &bytes, || { source_unchanged()?; verify() })?;
    }
    Ok(readback(SelectionReceipt { path, digest, resources, clips, readback_error: None }))
}

/// 写出的整份字节已经由原解析器重开。流式回读摘要，无需再分配一个同样大的 GLB。
fn readback(mut receipt: SelectionReceipt) -> SelectionOutput {
    receipt.readback_error = match files::destination_hash(&receipt.path) {
        Ok(actual) if actual == receipt.digest => None,
        Ok(_) => Some("文件字节与本次副本不符".into()),
        Err(error) => Some(error),
    };
    SelectionOutput::Written(receipt)
}

/// 只有实际发布过的副本留下回执。迟到的确认请求不能授权另一标签覆盖文件。
pub(crate) fn finish_export(
    state: &mut AnimationEditorState, path: &Path, current: bool, result: Result<SelectionOutput, String>,
) {
    state.export_overwrite = None;
    state.selection_written = false;
    match result {
        Ok(SelectionOutput::Written(receipt)) => {
            if current {
                state.selection_written = receipt.readback_error.is_none();
                let clips = match receipt.clips {
                    0 => "无动画".to_owned(),
                    1 => "动画索引 0".to_owned(),
                    n => format!("动画索引 0–{}", n - 1),
                };
                let status = receipt.readback_error.as_ref().map_or_else(
                    || "所选内容已另存为".to_owned(),
                    |error| format!("已写入，重开验证失败（{error}）"),
                );
                state.status = format!("{status} {} · {} 项资源 · {clips} · SHA-256 {}",
                    receipt.path.display(), receipt.resources, receipt.digest);
            }
            state.selection_receipt = Some(receipt);
        }
        Ok(SelectionOutput::ConfirmOverwrite { path: target, baseline }) if current => {
            if let Some(session) = state.sessions.get(path) {
                state.status = format!("目标已存在，确认覆盖 {} 或更改文件名", target.display());
                state.export_overwrite = Some((Arc::downgrade(&session.document), target, baseline));
                return;
            }
        }
        Err(error) if current => state.status = error,
        _ => {}
    }
    state.export_selection = None;
}

#[cfg(test)]
mod tests;
