//! 搜索与宿主只交换小型意图和当前显示状态。后台句柄与快照始终由原查询持有。
use super::{resources::AssetSearchState, workspace::ReferenceWorkspace};
use bevy::{input_focus::InputFocus, prelude::*};
use feathrise_editor_documents_model::{
    project_search::{SearchIntent, SearchPanel},
    session::{DocumentState, cinematic},
};
use feathrise_editor_file_manager_model::browser::BrowserSessions;

/// 重新关联完成后仅刷新仍打开、仍属于该工程的缺失检查，不能覆盖后来输入的搜索。
pub(super) fn refresh(
    mut panel: ResMut<SearchPanel>, documents: Res<DocumentState>, mut state: ResMut<AssetSearchState>,
) {
    if panel.recheck.is_some() && let Some(root) = panel.recheck.take()
        && state.open && state.missing_assets && root == documents.asset_root()
    {
        state.request_missing_assets(root);
    }
}

pub(super) fn opened(
    mut intent: ResMut<SearchIntent>, mut state: ResMut<AssetSearchState>,
    mut references: ResMut<ReferenceWorkspace>, mut focus: ResMut<InputFocus>,
) {
    if intent.opened.is_none() { return; }
    let Some((center, outcome)) = intent.opened.take() else { return; };
    let state = if center { &mut references.search } else { &mut *state };
    if let Err(error) = outcome {
        state.jump = None;
        state.hint = error;
        return;
    }
    if state.jump.as_ref().is_some_and(|jump| cinematic::is_path(&jump.path)) {
        state.jump = None;
        state.hint = "已打开剧情演出时间轴".into();
    } else {
        state.hint = "正在中央打开匹配位置…".into();
    }
    focus.clear();
}

/// 文件窗口在输入后仍可能关闭或最小化。绘制前归还同一表单，防止固定栏闪出浮窗内容。
pub(super) fn restore_form(browser: Option<Res<BrowserSessions>>, mut state: ResMut<AssetSearchState>) {
    let hosted = browser.as_ref().is_some_and(|browser| browser.search_window().is_some());
    if state.floating_hosted() != hosted { state.set_floating_host(hosted); }
}

pub(super) fn publish(
    state: Res<AssetSearchState>, mut panel: ResMut<SearchPanel>,
) {
    if panel.open != state.open || panel.missing_assets != state.missing_assets
        || panel.wheel_owned != state.owns_wheel()
    {
        panel.open = state.open;
        panel.missing_assets = state.missing_assets;
        panel.wheel_owned = state.owns_wheel();
    }
}

#[cfg(feature = "validation")]
pub(super) fn report(
    state: Res<AssetSearchState>, references: Res<ReferenceWorkspace>, mut panel: ResMut<SearchPanel>,
    mut central: ResMut<feathrise_editor_documents_model::project_search::ReferenceReport>,
) {
    use feathrise_editor_documents_model::project_search::SearchReport;
    // 内置验收仅读取真正采用的结果，每张票据生成一次，普通构建完全不登记此系统。
    fn publish(state: &AssetSearchState, target: &mut Option<SearchReport>) {
        let result = state.current();
        if target.as_ref().map(|report| report.ticket) == result.map(|result| result.ticket) { return; }
        *target = result.map(|result| SearchReport {
            ticket: result.ticket,
            hits: result.hits,
            paths: result.files.iter().map(|file| file.path.clone()).collect(),
            missing: (0..result.rows.len()).filter_map(|i| {
                let (_, hit) = result.hit_at(i)?;
                Some((i, hit.missing_path.clone()?))
            }).collect(),
        });
    }
    if state.is_changed() { publish(&state, &mut panel.report); }
    if references.is_changed() {
        central.target.clone_from(&references.search.reference_target);
        publish(&references.search, &mut central.report);
    }
}
