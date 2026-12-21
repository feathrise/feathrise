//! 根据固定行已经采用的文件和选择，更新卡片、占位符和模式开关。

use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_ui::{UiInteraction, colors, localization::EditorLocale, metrics as ui_metrics};
use feathrise_editor_animation_model::media::{preview_file_kind, AssetPreviewFileKind};
use feathrise_editor_assets::{document_format, DocumentFormat};
use feathrise_editor_core::{AssetBrowserViewMode, EditorSettings};
use feathrise_scene_content::SceneAssetKind;
use feathrise_editor_thumbnails_model::*;
use super::resources::ThumbnailState;

#[allow(clippy::type_complexity)]
pub fn sync_presentation(
    mut commands: Commands,
    settings: Res<EditorSettings>,
    locale: Option<Res<EditorLocale>>,
    catalog: Res<ThumbnailWindow>,
    cache: Res<ThumbnailCache>,
    state: Res<ThumbnailState>,
    mut rows: Query<
        (
            &SceneEditorAssetRow,
            &mut Node,
            &mut BorderColor,
            &mut BackgroundColor,
            &Children,
            &UiInteraction,
        ),
        (Without<SceneEditorAssetList>, Without<SceneEditorAssetRowText>),
    >,
    mut texts: Query<
        (&mut Node, &mut TextLayout),
        (
            With<SceneEditorAssetRowText>,
            Without<SceneEditorAssetRow>,
            Without<SceneEditorAssetList>,
        ),
    >,
    mut images: Query<
        (&ThumbnailImage, &mut ImageNode, &mut Node),
        (
            Without<SceneEditorAssetList>,
            Without<SceneEditorAssetRow>,
            Without<SceneEditorAssetRowText>,
            Without<ThumbnailPlaceholder>,
            Without<ThumbnailIcon>,
            Without<ThumbnailStatus>,
        ),
    >,
    mut placeholders: Query<
        (&ThumbnailPlaceholder, &mut Node),
        (
            Without<SceneEditorAssetList>,
            Without<SceneEditorAssetRow>,
            Without<SceneEditorAssetRowText>,
            Without<ThumbnailImage>,
            Without<ThumbnailIcon>,
            Without<ThumbnailStatus>,
        ),
    >,
    mut icons: Query<
        (&ThumbnailIcon, &mut Node),
        (
            Without<SceneEditorAssetList>,
            Without<SceneEditorAssetRow>,
            Without<SceneEditorAssetRowText>,
            Without<ThumbnailImage>,
            Without<ThumbnailPlaceholder>,
            Without<ThumbnailStatus>,
        ),
    >,
    mut statuses: Query<(&ThumbnailStatus, &mut Text), Without<SceneEditorAssetRowText>>,
    mut buttons: Query<
        (
            Entity,
            Has<InteractionDisabled>,
            &UiInteraction,
            &mut feathrise_editor_ui::EditorButtonClick,
            &mut BorderColor,
            &mut BackgroundColor,
        ),
        (With<ViewModeButton>, Without<SceneEditorAssetRow>),
    >,
) {
    if !catalog.open { return; }
    let thumbnails = settings.asset_browser_view_mode == AssetBrowserViewMode::Thumbnails;
    let available = catalog.available;
    for (entity, disabled, interaction, mut click, mut border, mut background) in &mut buttons {
        if disabled == available {
            if available {
                commands.entity(entity).remove::<InteractionDisabled>();
            } else {
                commands.entity(entity).insert(InteractionDisabled);
            }
            click.invalidate();
        }
        let target_border = BorderColor::all(if available && (thumbnails || *interaction != UiInteraction::None) {
            colors::COPPER_BORDER
        } else {
            colors::COPPER_BORDER_WEAK
        });
        let target_background = BackgroundColor(match (available, *interaction, thumbnails) {
            (false, _, _) => colors::PANEL_BG,
            (_, UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
            (_, UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
            (_, UiInteraction::None, true) => colors::SELECT_BG,
            (_, UiInteraction::None, false) => colors::BUTTON_DEV_SMALL_NORMAL,
        });
        if *border != target_border {
            *border = target_border;
        }
        if *background != target_background {
            *background = target_background;
        }
    }
    for (row, mut node, mut border, mut background, children, interaction) in &mut rows {
        let Some(entry) = catalog.entries.get(row.slot) else { continue; };
        let mut target = node.clone();
        // 绝对位置和内容高度由现有行池统一维护，卡片只接管行内展示。
        target.width = if thumbnails { px(catalog.column_width) } else { percent(100) };
        target.height = px(if thumbnails { TILE_HEIGHT } else { ui_metrics::ROW_HEIGHT });
        target.border = if thumbnails { UiRect::all(px(1)) } else { UiRect::ZERO };
        target.flex_direction = if thumbnails {
            FlexDirection::Column
        } else {
            FlexDirection::Row
        };
        target.padding = if thumbnails {
            UiRect::all(px(4))
        } else {
            UiRect::horizontal(px(5))
        };
        if *node != target {
            *node = target;
        }
        let selected = entry.selected;
        let target_border = BorderColor::all(if selected || *interaction != UiInteraction::None {
            colors::COPPER_BORDER
        } else {
            colors::COPPER_BORDER_WEAK
        });
        let target_background = BackgroundColor(match (*interaction, selected) {
            (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
            (UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
            (UiInteraction::None, true) => colors::SELECT_BG,
            (UiInteraction::None, false) => colors::PANEL_BG,
        });
        if *border != target_border {
            *border = target_border;
        }
        if *background != target_background {
            *background = target_background;
        }
        for child in children.iter() {
            if let Ok((mut text_node, mut text_layout)) = texts.get_mut(child) {
                let height = if thumbnails { px(28) } else { Val::Auto };
                if text_node.height != height {
                    text_node.height = height;
                }
                let width = if thumbnails { percent(100) } else { px(0) };
                if text_node.width != width {
                    text_node.width = width;
                }
                let grow = if thumbnails { 0.0 } else { 1.0 };
                let basis = if thumbnails { Val::Auto } else { px(0) };
                if text_node.flex_grow != grow { text_node.flex_grow = grow; }
                if text_node.flex_basis != basis { text_node.flex_basis = basis; }
                if text_node.min_width != px(0) {
                    text_node.min_width = px(0);
                }
                if text_node.overflow != Overflow::clip() {
                    text_node.overflow = Overflow::clip();
                }
                let linebreak = if thumbnails {
                    bevy::text::LineBreak::AnyCharacter
                } else {
                    bevy::text::LineBreak::NoWrap
                };
                if text_layout.linebreak != linebreak {
                    text_layout.linebreak = linebreak;
                }
                // 列表单行裁切、卡片两行名称共享固定实体，不随长文件名撑开行池。
            }
        }
    }
    let source_for_slot = |slot: usize| catalog.entries.get(slot);
    for (marker, mut image, mut node) in &mut images {
        let ready = source_for_slot(marker.0)
            .and_then(|entry| cache.get(&entry.asset_path))
            .and_then(|entry| match &entry.result {
                ThumbnailResult::Ready(image) => Some(image.clone()),
                _ => None,
            });
        let display = if thumbnails && ready.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let handle = ready.filter(|_| thumbnails).unwrap_or_default();
        if image.image != handle {
            image.image = handle;
        } // 翻页和切回列表立即释放旧槽位图片引用。
    }
    for (marker, mut node) in &mut placeholders {
        let ready = source_for_slot(marker.0)
            .and_then(|entry| cache.get(&entry.asset_path))
            .is_some_and(|entry| matches!(entry.result, ThumbnailResult::Ready(_)));
        let display = if thumbnails && !ready {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (marker, mut text) in &mut statuses {
        let label = source_for_slot(marker.0)
            // 文件夹只显示图标与名称，类别提示保留给文件。
            .filter(|entry| !entry.is_directory)
            .map(|entry| {
                if let Some(cached) = cache.get(&entry.asset_path) {
                    return match &cached.result {
                        ThumbnailResult::Failed(error) => error.clone(),
                        ThumbnailResult::Queued
                            if state
                                .active
                                .as_ref()
                                .is_some_and(|job| job.path == entry.asset_path) =>
                        {
                            locale.text("asset.thumbnail.generating").into()
                        }
                        ThumbnailResult::Queued => locale.text("label.waiting-for-preview").into(),
                        ThumbnailResult::Ready(_) => String::new(),
                    };
                }
                if let Some(format) = document_format(&entry.asset_path) {
                    return if format == DocumentFormat::Markdown {
                        locale.text("asset.thumbnail.markdown").into()
                    } else {
                        locale.format("asset.thumbnail.document", &[("format", locale.editor_label(format.label()).into())])
                    };
                }
                if preview_file_kind(&entry.asset_path)
                    == AssetPreviewFileKind::Audio
                {
                    return locale.text("asset.thumbnail.audio").into(); // 不为音频启动图片/模型缩略图任务。
                }
                locale.text(match entry.kind {
                    SceneAssetKind::Scene | SceneAssetKind::Texture => "asset.thumbnail.inspecting",
                    SceneAssetKind::Data => "asset.thumbnail.data",
                    SceneAssetKind::Unsupported => "asset.thumbnail.read_only",
                }).into()
            })
            .unwrap_or_default();
        if text.0 != label {
            text.0 = label;
        }
    }
    for (marker, mut node) in &mut icons {
        let directory = source_for_slot(marker.slot).is_some_and(|entry| entry.is_directory);
        let mut target = node.clone();
        target.display = if marker.part == 1 && !directory || marker.part >= 2 && directory {
            Display::None
        } else {
            Display::Flex
        };
        let (left, top, width, height) = match marker.part {
            0 if directory => (1.0, 8.0, 32.0, 22.0),
            0 => (5.0, 0.0, 24.0, 30.0),
            1 => (2.0, 3.0, 14.0, 6.0),
            2 => (9.0, 9.0, 15.0, 1.0),
            _ => (9.0, 17.0, 12.0, 1.0),
        };
        target.left = px(left);
        target.top = px(top);
        target.width = px(width);
        target.height = px(height);
        if *node != target {
            *node = target;
        }
    }
}
