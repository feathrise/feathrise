//! 公共视口按钮由实际宿主视图回显；加载中的模型保留工具条但禁用操作。

use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_ui::UiInteraction;

use super::components::{ViewportAssetZoomControls, ViewportToolbarShell};
use crate::{
    components::SceneEditorActionButton,
    types::{EditorAction, EditorView},
    ui::{action_availability::EditorActionInputs, asset_preview::{AssetPreviewState, AssetPreviewWorkspace},
        asset_preview::types::{AssetPreviewContent, AssetPreviewPhase},
        theme as colors, vegetation_preset_editor::VegetationPresetEditorState},
    viewport::{components::ViewportHost, context::Views},
};

pub(super) fn sync(
    mut commands: Commands,
    views: Views,
    inputs: EditorActionInputs,
    media: Option<Res<AssetPreviewWorkspace>>,
    workspace: Option<Res<VegetationPresetEditorState>>,
    preview: Option<Res<AssetPreviewState>>,
    mut shells: Query<(&ViewportToolbarShell, &mut Node)>,
    mut zoom_controls: Query<&mut Node, (With<ViewportAssetZoomControls>, Without<ViewportToolbarShell>)>,
    mut buttons: Query<(Entity, &ViewportHost, &SceneEditorActionButton, &UiInteraction,
        Has<InteractionDisabled>, &Children, &mut BackgroundColor, &mut BorderColor)>,
    mut captions: Query<&mut TextColor>,
) {
    let central_path = media.as_ref().zip(workspace.as_ref()).and_then(|(media, workspace)|
        media.active(workspace.active_tab).then(|| media.expanded.as_ref().map(|entry| entry.path.as_str())).flatten());
    let path = central_path.or_else(|| preview.as_ref().and_then(|preview| preview.selected_path.as_deref()));
    let show_asset = path.and_then(|path| path.rsplit_once('.')).is_some_and(|(_, ext)|
        ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("gltf"))
        || central_path.is_none() && preview.as_ref().is_some_and(|preview| {
            // 领域组合根可以没有文件路径，仍然使用同一模型画布和工具栏。
            preview.external_preview.is_some()
                && matches!(preview.content, crate::ui::asset_preview::types::AssetPreviewContent::Model { .. })
        });
    for (shell, mut node) in &mut shells {
        let display = if shell.0 == ViewportHost::Scene || show_asset { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    let central_model_ready = central_path.is_some() && preview.as_ref().is_some_and(|preview|
        preview.selected_path.as_deref() == central_path && preview.render_visible
            && matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }))
        && media.as_ref().is_some_and(|media| !media.restore_view);
    for mut node in &mut zoom_controls {
        // 只有原画布已迁入当前模型标签才显示这组按钮，侧栏预览仍在原位置导航。
        let display = if central_model_ready { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    let availability = inputs.snapshot(views.editor(), views.scene_viewport());
    for (entity, host, button, interaction, disabled, children, mut background, mut border) in &mut buttons {
        let enabled = if *host == ViewportHost::Scene {
            availability.reason(button.0).is_none()
        } else {
            views.available(*host) && (button.0 != EditorAction::FocusSelected || views.has_asset_selection())
        };
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<InteractionDisabled>(); }
            else { commands.entity(entity).insert(InteractionDisabled); }
        }
        let view = views.view(*host);
        let direction = view.map(|view| view.direction(views.front_yaw(*host)));
        let selected = enabled && match button.0 {
            EditorAction::ViewPerspective => direction == Some(EditorView::Perspective),
            EditorAction::ViewTop => direction == Some(EditorView::Top),
            EditorAction::ViewFront => direction == Some(EditorView::Front),
            EditorAction::ViewSide => direction == Some(EditorView::Side),
            EditorAction::ToggleOrthographic => view.is_some_and(|view| view.orthographic),
            _ => false,
        };
        let color = if !enabled { colors::SLOT_BG_DISABLED } else {
            match (*interaction, selected) {
                (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
                (UiInteraction::Hovered, _) => colors::BUTTON_DEV_SMALL_HOVERED,
                (_, true) => colors::SELECT_BG,
                _ => colors::BUTTON_DEV_SMALL_NORMAL,
            }
        };
        background.set_if_neq(BackgroundColor(color));
        border.set_if_neq(BorderColor::all(if selected { colors::COPPER_BORDER } else { colors::COPPER_BORDER_WEAK }));
        for child in children.iter() {
            if let Ok(mut color) = captions.get_mut(child) {
                color.set_if_neq(TextColor(if enabled { colors::TEXT_PRIMARY } else { colors::TEXT_MUTED }));
            }
        }
    }
}
