//! 缺失检查与问题面板只交换已采用的不可变明细。复查和文本定位均复用原搜索插件。

use super::{control::SearchGate, resources::AssetSearchState};
use bevy::{prelude::*, text::EditableText};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_documents_model::{
    project_search::{CheckMissingAssets, LocateMissingAsset, MissingAssetReport, MissingAssetStatus as Status,
        SceneGlbWritten, SearchIntent},
    session::{DocumentContext, DocumentState},
    ui_layout::input_pending,
};
use feathrise_editor_file_manager_model::catalog::EditorAssetCatalog;

pub(super) fn requests(
    mut checks: MessageReader<CheckMissingAssets>, mut locations: MessageReader<LocateMissingAsset>,
    editor: Res<DocumentContext>, documents: Res<DocumentState>, catalog: Res<EditorAssetCatalog>,
    report: Res<MissingAssetReport>, gate: SearchGate, mut state: ResMut<AssetSearchState>,
    mut intent: ResMut<SearchIntent>, inputs: Query<&EditableText>,
) {
    let context = catalog.hosted_source.as_ref().map(|source| source.0);
    // 先排除另一工程的迟到请求，不能用同帧最后一条旧消息吞掉当前点击。
    let check = checks.read().filter(|r| r.root == documents.root && r.context == context).last();
    let location = report.latest_location(locations.read());
    if !editor.open || editor.close_requested { return; }
    if let Some(request) = check {
        // 不打开文件窗口、不切换布局。原输入系统等粘贴和输入法确认后再冻结草稿。
        state.request_missing_assets(request.root.clone());
        state.diagnostic_context = request.context;
        state.diagnostic = true;
        return;
    }
    let Some(location) = location else { return; };
    if gate.followup_blocked(&editor, true) || inputs.iter().any(input_pending)
        || state.ticket != report.ticket
        || report.root != documents.root || report.context != catalog.hosted_source.as_ref().map(|source| source.0)
    {
        return;
    }
    // 原文档可能还在异步打开。改点场景时，不让上一处文本在稍后抢回焦点或选区。
    if state.diagnostic {
        if let Some(jump) = state.jump.take()
            && intent.open.as_ref().is_some_and(|(path, center)| !*center && *path == jump.path)
        {
            intent.open = None;
        }
        state.reveal = None;
    }
    let issue = &report.rows[location.row];
    if issue.scene.is_some() { return; }
    // 问题已按共因重新排列。用真实文件及原文行列找回原搜索的字节区间，不能把问题行号当作搜索行号。
    let Some(result) = state.current().filter(|r| r.missing_assets) else { return; };
    let Ok(file) = result.files.binary_search_by(|file| file.path.cmp(&issue.source)) else { return; };
    let Ok(hit) = result.files[file].hits.binary_search_by_key(&(issue.line, issue.column), |hit| (hit.line, hit.column))
        else { return; };
    state.diagnostic = true;
    state.open_hit(&mut intent, false, file, hit);
}

pub(super) fn publish(
    mut state: ResMut<AssetSearchState>, documents: Res<DocumentState>, catalog: Res<EditorAssetCatalog>,
    mut writes: MessageReader<SceneGlbWritten>,
    mut report: ResMut<MissingAssetReport>, mut retirement: Option<ResMut<AuthoringRetirement>>,
) {
    let context = catalog.hosted_source.as_ref().map(|source| source.0);
    if report.root != documents.root || report.context != context {
        // 即使根目录相同，重开工程后的新会话也不能继承上轮错误。
        writes.clear();
        let old = std::mem::replace(&mut *report, MissingAssetReport { root: documents.root.clone(), context, ..default() });
        if let Some(retirement) = retirement.as_deref_mut() { retirement.push(old); }
    }
    // 与场景保存同帧消费。旧工作可能刚刚完成但尚未发布，零命中也不能证明新文件无错。
    // 已发布结果只按原文件二分查找，切换院落和另一个文件的保存不撤销定位。
    for write in writes.read() {
        if !state.missing_assets || write.root != documents.root { continue; }
        let running = state.running.as_ref().is_some_and(|request| request.ticket == state.ticket);
        if running || state.current().is_some_and(|result| result.error.is_empty()
            && (result.ticket != report.ticket || result.files.binary_search_by(|file| file.path.cmp(&write.source)).is_ok()))
        {
            state.mark_stale("场景主文件已保存，请重新检查资产路径");
            report.status = Status::Stale;
        }
    }
    let current = state.current().filter(|result| result.missing_assets
        && result.root == report.root && result.context == context);
    if let Some(result) = current {
        if !result.error.is_empty() {
            if report.status != Status::Failed || report.error != result.error {
                report.status = Status::Failed;
                report.error.clone_from(&result.error);
            }
        } else if report.ticket != result.ticket {
            report.ticket = result.ticket;
            report.checked_paths = result.checked_paths;
            report.skipped = result.skipped;
            report.limited = result.limited;
            report.error.clear();
            report.status = if result.limited || result.skipped > 0 { Status::Incomplete } else { Status::Complete };
            let rows = std::mem::replace(&mut report.rows, result.issues.clone());
            let groups = std::mem::replace(&mut report.groups, result.groups.clone());
            if let Some(retirement) = retirement.as_deref_mut() { retirement.push((rows, groups)); }
        }
    } else if state.missing_assets && (state.reference_requested || state.pending.is_some()
        || state.running.as_ref().is_some_and(|request| request.ticket == state.ticket))
    {
        if report.status != Status::Checking {
            report.status = Status::Checking;
            report.error.clear();
        }
    } else if report.status == Status::Checking && !state.stale {
        report.status = Status::Cancelled;
    } else if matches!(report.status, Status::Checking | Status::Complete | Status::Incomplete) {
        // 文档变化、查询被替换或收起都使原定位票据失效。保留旧明细直到复查真正完成。
        report.status = Status::Stale;
    }
}
