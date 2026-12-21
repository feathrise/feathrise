//! 查找结果只换绑可见行，滚动或查询变化时丢弃旧行按压。

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_domain_api::sidebars::sidebar_tab_background;
use feathrise_editor_scene_model::tree::{
    search::*,
    style::{SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT, SCENE_OBJECT_ROW_PITCH, fit_scene_object_list_in_height},
};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, localization::EditorLocale};

pub(super) fn install(app: &mut App) {
    app.init_resource::<SceneTreeSearchUi>()
        .add_systems(Update, present.in_set(SceneEditorSystemSet::Presentation));
}

fn present(
    mut state: ResMut<SceneTreeSearchUi>, locale: Option<Res<EditorLocale>>,
    mut popup: Query<(&mut Node, &ComputedNode), With<SearchPopup>>,
    mut list: Query<(&mut Node, &mut ScrollPosition), (With<ResultsView>, Without<SearchPopup>)>,
    mut content: Query<&mut Node, (With<ResultsContent>, Without<SearchPopup>, Without<ResultsView>)>,
    mut rows: Query<(&mut ResultSlot, &mut Node, &mut EditorButtonClick, &UiInteraction, &mut BackgroundColor, &Children), (Without<SearchPopup>, Without<ResultsView>, Without<ResultsContent>)>,
    (mut hints, mut captions): (Query<&mut Text, With<SearchHint>>, Query<&mut Text, Without<SearchHint>>),
    mut rendered: Local<u64>,
) {
    let Ok((mut popup, computed)) = popup.single_mut() else { return; };
    let display = if state.is_open() { Display::Flex } else { Display::None };
    if popup.display != display { popup.display = display; }
    if !state.is_open() { return; }
    let count = state.rows.as_deref().map_or(0, Vec::len);
    if let Ok(mut hint) = hints.single_mut() {
        let hint_label = if state.query.trim().is_empty() { "输入对象名称或 GLB 文件名" }
            else if state.rows.is_none() { "正在查找…" } else if count == 0 { "未找到匹配对象" } else { "" };
        let locale = locale.as_deref().copied().unwrap_or_default();
        let label = locale.editor_label(hint_label);
        if hint.0 != label { hint.0 = label.to_owned(); }
    }
    let (Ok((mut list, mut scroll)), Ok(mut content)) = (list.single_mut(), content.single_mut()) else { return; };
    let reveal = std::mem::take(&mut state.reveal_selected).then_some(state.selected);
    let height = (computed.size().y * computed.inverse_scale_factor() * 0.9 - 102.).clamp(24., SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT);
    let start = fit_scene_object_list_in_height(count, height, *rendered != state.rows_epoch, reveal, &mut list, &mut content, &mut scroll);
    *rendered = state.rows_epoch;
    for (mut row, mut node, mut click, interaction, mut fill, children) in &mut rows {
        let index = start + row.slot;
        let result = state.rows.as_ref().and_then(|rows| rows.get(index));
        let binding = result.map(|_| (state.rows_epoch, index));
        if row.bound != binding {
            click.invalidate(); // 行池滚动或查询换代时不能把旧按压交给新结果。
            row.bound = binding;
            if let Some(result) = result {
                for (child, value) in children.iter().zip([&result.label, &result.path]) {
                    if let Ok(mut text) = captions.get_mut(child) { text.0.clone_from(value); }
                }
            }
        }
        let shown = if binding.is_some() { Display::Flex } else { Display::None };
        if node.display != shown { node.display = shown; }
        if shown == Display::None { continue; }
        let top = px(index as f32 * SCENE_OBJECT_ROW_PITCH);
        if node.top != top { node.top = top; }
        fill.set_if_neq(BackgroundColor(sidebar_tab_background(*interaction, index == state.selected)));
    }
}
