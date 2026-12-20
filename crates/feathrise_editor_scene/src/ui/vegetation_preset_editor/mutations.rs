//! 场景只确认活动标签和任务互斥。预设结构变化与局部导航由同一字段表负责。
use super::types::{PresetChange, VegetationPresetEditorState};
use feathrise_editor_core::PresetWorkspaceState;

pub(super) fn apply(
    state: &mut VegetationPresetEditorState,
    workspace: &mut PresetWorkspaceState,
    change: PresetChange,
) -> Result<(), String> {
    if state.busy() {
        return Err("预设任务进行期间不能修改草稿".to_owned());
    }
    let draft = state.active_draft_mut(workspace.active_tab).ok_or("请先打开一个预设标签")?;
    state.status = draft.change(change)?;
    workspace.touch_ui();
    Ok(())
}

#[cfg(test)]
mod tests;
