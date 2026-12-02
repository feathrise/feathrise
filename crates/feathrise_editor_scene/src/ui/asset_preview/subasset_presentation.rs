//! 属性只呈现左侧场景树选中的场景或图元，包括原材质引用和显式预览操作。

use bevy::prelude::*;
use feathrise_editor_animation_model::request::GlbTreeSelection;
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
use crate::resources::SceneEditorState;
use crate::ui::theme as colors;
use super::components::AssetPreviewPrimaryReferenceRow;
use super::interaction::{inspected_target, primary_reference, selected_material_reference};
use super::types::*;

pub(super) fn sync_asset_preview_subassets(
    state: Res<AssetPreviewState>,
    editor: Option<Res<SceneEditorState>>,
    documents: Option<Res<super::DocumentState>>,
    tree: Option<Res<GlbTreeSelection>>,
    media: Option<Res<super::AssetPreviewWorkspace>>,
    mut nodes: Query<(&mut Node, Has<AssetPreviewMaterialReferenceRow>, Has<AssetPreviewPrimaryReferenceRow>),
        Or<(With<AssetPreviewSubAssetPanel>, With<AssetPreviewMaterialReferenceRow>, With<AssetPreviewPrimaryReferenceRow>)>>,
    mut texts: Query<(&mut Text, Has<AssetPreviewSubAssetStatusText>, Has<AssetPreviewMaterialReferenceText>),
        Or<(With<AssetPreviewPrimaryReferenceText>, With<AssetPreviewMaterialReferenceText>, With<AssetPreviewSubAssetStatusText>)>>,
    mut buttons: Query<(Ref<UiInteraction>, &mut BackgroundColor, &mut BorderColor, Option<&mut EditorButtonClick>),
        (With<AssetPreviewAction>, Without<AssetPreviewNavigationButton>)>,
    mut previous: Local<Option<(Option<u64>, u64, Option<(AssetPreviewModelTarget, Option<usize>)>, bool)>>,
) {
    let selected = editor.as_ref().map_or(state.selected_path.as_deref(), |editor| editor.selected_asset.as_deref());
    let path = selected.unwrap_or_default();
    let model = state.model.as_ref().filter(|_| state.external_preview.is_none() && selected == state.selected_path.as_deref());
    let target = inspected_target(tree.as_deref(), documents.as_deref(), path, &state);
    let compact_root = media.as_ref().is_some_and(|media| super::sidebar::standalone_model_tab(media, selected).is_some())
        && tree.as_ref().zip(documents.as_ref()).is_none_or(|(tree, doc)| tree.properties_for(doc.asset_root(), path).is_none());
    let identity = Some((model.map(|model| model.generation), tree.as_ref().map_or(0, |t| t.revision), target, compact_root));
    let rebound = *previous != identity;
    if rebound || state.is_changed() {
        *previous = identity;
        let primary = target.map(|(target, _)| primary_reference(path, target)).unwrap_or_default();
        let material = target.and_then(|(target, material)| selected_material_reference(path, target, material));
        let progress = model.filter(|model| model.catalog.phase != AssetPreviewCatalogPhase::Ready)
            .map_or("", |model| model.catalog.status.as_str());
        // 默认场景已经在中央显示。仅在预览了其他目标时留下恢复场景的按钮。
        let recovery = model.is_some_and(|model| model.target != AssetPreviewModelTarget::Scene0);
        for (mut node, for_material, for_primary) in &mut nodes {
            let visible = target.is_some() && (!for_material || material.is_some())
                && (!compact_root || recovery && !for_primary);
            let display = if visible { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
        }
        for (mut text, is_progress, is_material) in &mut texts {
            let wanted = if is_progress { progress } else if is_material { material.as_deref().unwrap_or("") } else { &primary };
            if text.as_str() != wanted { **text = wanted.to_owned(); }
        }
    }
    for (interaction, mut background, mut border, click) in &mut buttons {
        if rebound && let Some(mut click) = click { click.invalidate(); }
        if !interaction.is_changed() && !rebound { continue; }
        let color = match *interaction {
            UiInteraction::Pressed => colors::SELECT_BG_PRESSED,
            UiInteraction::Hovered => colors::SELECT_BG_HOVER,
            UiInteraction::None => colors::BUTTON_DEV_SMALL_NORMAL,
        };
        background.set_if_neq(BackgroundColor(color));
        border.set_if_neq(BorderColor::all(if *interaction == UiInteraction::None {
            colors::COPPER_BORDER_WEAK
        } else { colors::COPPER_BORDER }));
    }
}
