//! 固定行池投影为列表或缩略卡片；只处理每窗可见项，烘焙和缓存均借用原资产缩略图服务。

use super::super::{
    components::{FileRow, FileRowIcon, RowLabel},
    resources::FileManagerState,
    types::{FILE_LIST_PADDING, FILE_RESIZE_EDGE, FILE_ROW_HEIGHT},
};
use super::{components::*, resources::BrowserSessions, types::*};
use crate::ui::{
    asset_icons,
    asset_thumbnails::{self, SharedThumbnailDemand, SharedThumbnails},
    continuous_list::content_height,
    theme as colors,
};
use bevy::prelude::*;
use feathrise_editor_core::AssetBrowserViewMode;
use feathrise_editor_project_browser_model::AssetTypeFilter;
use feathrise_editor_surface_model::components::SurfaceTextureThumbnail;
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, localization::EditorLocale};
use feathrise_scene_content::SceneAssetKind;
use std::collections::HashMap;

struct RowVisual {
    image: Handle<Image>,
    image_size: Vec2,
    hint: Option<&'static str>,
    clips: bool,
    rebound: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_popup_scroll_reaches_last_choice_and_reopening_returns_to_start() {
        let mut app = App::new();
        app.init_resource::<FileManagerState>().init_resource::<BrowserSessions>().add_systems(Update, sync_popup);
        let world = app.world_mut();
        let id = {
            let mut files = world.resource_mut::<FileManagerState>();
            files.open("C:/fixture".into());
            files.windows[0].rect = Rect::from_corners(Vec2::ZERO, Vec2::new(360., 240.));
            files.windows[0].id
        };
        let anchor = world.spawn((ComputedNode { size: Vec2::splat(20.), inverse_scale_factor: 1., ..default() },
            UiGlobalTransform::from(bevy::math::Affine2::from_translation(Vec2::new(180., 96.))))).id();
        let overlay = world.spawn((BrowserOverlay { window: id, service: false }, Node::default())).id();
        let viewport = world.spawn((BrowserPopupViewport(id), ScrollPosition::default())).id();
        let contents = world.spawn((BrowserPopupContent(id), Node::default())).id();
        let choice = world.spawn((BrowserChoice { window: id, slot: 2, filter: None, clip: None },
            Node::default(), EditorButtonClick::default(), UiInteraction::default(), BackgroundColor::default()))
            .with_child((ChoiceLabel, Text::new(""))).id();
        let open = || Some(BrowserPopup { window: id, anchor, kind: PopupKind::Filters, first: None });
        world.resource_mut::<BrowserSessions>().popup = open();
        app.update();
        assert_eq!(app.world().get::<Node>(overlay).unwrap().height, px(86));
        assert_eq!(app.world().get::<Node>(contents).unwrap().height, px(232));
        assert_eq!(app.world().get::<BrowserChoice>(choice).unwrap().filter, Some(BrowserFilter::Asset(AssetTypeFilter::Glb)));

        app.world_mut().get_mut::<ScrollPosition>(viewport).unwrap().y = 100_000.;
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(viewport).unwrap().y, 156.);
        assert_eq!(app.world().get::<BrowserChoice>(choice).unwrap().filter, Some(BrowserFilter::Asset(AssetTypeFilter::Video)));
        assert_eq!(app.world().get::<Node>(choice).unwrap().top, px(208));

        app.world_mut().resource_mut::<BrowserSessions>().popup = open();
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(viewport).unwrap().y, 0.);
        assert_eq!(app.world().get::<BrowserChoice>(choice).unwrap().filter, Some(BrowserFilter::Asset(AssetTypeFilter::Glb)));
    }
}

pub(super) fn sync_rows(
    files: Res<FileManagerState>,
    browsers: Res<BrowserSessions>,
    thumbnails: SharedThumbnails,
    assets: Res<AssetServer>,
    locale: Option<Res<EditorLocale>>,
    mut nodes: ParamSet<(
        Query<(Entity, Ref<FileRow>, &mut Node)>,
        Query<(&ChildOf, &mut ImageNode, &mut Node), With<FileRowIcon>>,
        Query<
            (&ChildOf, &mut Text, &mut Node, Option<&RowLabel>),
            Or<(With<RowLabel>, With<RowHint>)>,
        >,
        Query<(&ClipExpander, &mut Node, &mut EditorButtonClick)>,
    )>,
) {
    let english = locale.as_deref().copied() == Some(EditorLocale::English);
    let folder = assets.load("icons/editor/tree_folder.png");
    let file = assets.load("icons/editor/tree_file.png");
    let glb = assets.load(asset_icons::GLB);
    let mut visuals = HashMap::new();
    for (entity, row, mut node) in &mut nodes.p0() {
        let Some(window) = files.active(row.window) else {
            continue;
        };
        let Some(session) = browsers.sessions.get(&row.window) else {
            continue;
        };
        let Some(entry) = row.index.and_then(|index| window.entries.get(index)) else {
            continue;
        };
        let grid = browsers.thumbnail_grid(window);
        let thumbnail = grid.is_some();
        let offset = grid.map_or_else(
            || Vec2::new(FILE_LIST_PADDING, row.slot as f32 * FILE_ROW_HEIGHT),
            |grid| grid.offset(row.slot),
        );
        let layout = Node {
            position_type: PositionType::Absolute,
            width: grid.map_or(auto(), |grid| px(grid.width)),
            height: px(if thumbnail { asset_thumbnails::TILE_HEIGHT } else { FILE_ROW_HEIGHT }),
            left: px(offset.x),
            right: if thumbnail { auto() } else { px(FILE_LIST_PADDING - FILE_RESIZE_EDGE) },
            top: px(offset.y),
            flex_direction: if thumbnail { FlexDirection::Column } else { FlexDirection::Row },
            align_items: AlignItems::Center,
            justify_content: if thumbnail { JustifyContent::Center } else { JustifyContent::FlexStart },
            padding: UiRect::all(px(if thumbnail { 4. } else { 6. })),
            row_gap: px(if thumbnail { 3. } else { 0. }),
            ..node.clone()
        };
        node.set_if_neq(layout);
        let asset = row.index.and_then(|index| session.entries.get(index));
        let path = asset.map(|entry| entry.asset_path.as_str());
        let cached = session
            .assets
            .then(|| path.and_then(|path| thumbnails.image(path)))
            .flatten();
        let ready = cached.is_some();
        let image = cached.filter(|_| thumbnail).unwrap_or_else(|| {
            if entry.directory {
                folder.clone()
            } else if asset_icons::is_glb(&entry.path) {
                glb.clone()
            } else {
                file.clone()
            }
        });
        let kind = asset
            .map(|entry| entry.kind)
            .unwrap_or(SceneAssetKind::Unsupported);
        let hint = (thumbnail && !entry.directory).then(|| {
            if !ready && matches!(kind, SceneAssetKind::Scene | SceneAssetKind::Texture) && session.assets {
                if window.surface_texture_target().is_some() && path.is_some_and(|path| thumbnails.failed(path)) {
                    return if english { "Preview unavailable" } else { "预览不可用" };
                }
                return if english { "Preparing preview…" } else { "正在生成预览…" };
            }
            match kind {
                SceneAssetKind::Scene => "GLB",
                SceneAssetKind::Texture => {
                    if english {
                        "Image"
                    } else {
                        "图片"
                    }
                }
                SceneAssetKind::Data => {
                    if english {
                        "Document"
                    } else {
                        "文档"
                    }
                }
                _ => {
                    if english {
                        "File"
                    } else {
                        "文件"
                    }
                }
            }
        });
        let image_size = if !thumbnail {
            Vec2::splat(16.)
        } else if ready {
            Vec2::splat(78.)
        } else if entry.directory {
            Vec2::splat(34.)
        } else {
            Vec2::new(34., 52.)
        };
        visuals.insert(
            entity,
            RowVisual {
                image,
                image_size,
                hint,
                rebound: row.is_changed(),
                clips: session.filter == BrowserFilter::Asset(AssetTypeFilter::Animation)
                    && path.is_some_and(|path| {
                        session
                            .animations
                            .get(path)
                            .is_some_and(|clips| !clips.is_empty())
                    }),
            },
        );
    }
    for (parent, mut image, mut node) in &mut nodes.p1() {
        let Some(visual) = visuals.get(&parent.parent()) else {
            continue;
        };
        if image.image != visual.image {
            image.image = visual.image.clone();
        }
        let layout = Node {
            width: px(visual.image_size.x),
            height: px(visual.image_size.y),
            align_self: AlignSelf::Center,
            ..node.clone()
        };
        node.set_if_neq(layout);
    }
    for (parent, mut text, mut node, label) in &mut nodes.p2() {
        let Some(visual) = visuals.get(&parent.parent()) else {
            continue;
        };
        if label.is_some() {
            if node.max_width != percent(100) {
                node.max_width = percent(100);
            }
            if node.flex_shrink != 1. {
                node.flex_shrink = 1.;
            }
        } else {
            let display = if visual.hint.is_some() {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
            let hint = visual.hint.unwrap_or_default();
            if text.0 != hint {
                text.0 = hint.into();
            }
        }
    }
    for (expander, mut node, mut click) in &mut nodes.p3() {
        let visual = visuals.get(&expander.row);
        let display = if visual.is_some_and(|visual| visual.clips) { Display::Flex } else { Display::None };
        if visual.is_some_and(|visual| visual.rebound) || node.display != display { click.invalidate(); }
        if node.display != display {
            node.display = display;
        }
    }
}

pub(super) fn demand(
    files: Res<FileManagerState>,
    browsers: Res<BrowserSessions>,
    surface_textures: Query<&SurfaceTextureThumbnail>,
    mut demand: ResMut<SharedThumbnailDemand>,
) {
    let mut items = Vec::new();
    let mut explicit_textures = Vec::new();
    if !files.suspended {
        // 先请求当前预设的三个槽位，与选图窗口复用同一路径缓存和后台预算。
        for thumbnail in &surface_textures {
            if !explicit_textures.contains(&thumbnail.path) {
                explicit_textures.push(thumbnail.path.clone());
            }
        }
        // 用户单选候选后，允许原预算内的大文件与已写入槽位的纹理走同一检查和烘焙队列。
        if let Some(path) = files.focused.and_then(|id| files.active(id))
            .filter(|window| !window.minimized && !window.loading && window.surface_texture_target().is_some())
            .and_then(|window| browsers.picker_texture(window))
            && !explicit_textures.iter().any(|key| key == path)
        {
            explicit_textures.push(path.to_owned());
        }
        items.extend(explicit_textures.iter().cloned().map(|path| (path, SceneAssetKind::Texture)));
        'windows: for window in files
            .windows
            .iter()
            .rev()
            .filter(|window| !window.minimized)
        {
            let Some(session) = browsers.sessions.get(&window.id).filter(|session| {
                session.assets
                    && session.applied == window.revision
                    && session.view == AssetBrowserViewMode::Thumbnails
                    && !window.loading
                    && !browsers.service_open(window.id)
            }) else {
                continue;
            };
            let Some(grid) = browsers.thumbnail_grid(window) else { continue; };
            let first = grid.clamp_first(session.entries.len(), window.first);
            for entry in session
                .entries
                .iter()
                .skip(first)
                .take(grid.capacity())
            {
                if !entry.is_directory
                    && matches!(entry.kind, SceneAssetKind::Scene | SceneAssetKind::Texture)
                    && !items.iter().any(|(path, _)| path == &entry.asset_path)
                {
                    items.push((entry.asset_path.clone(), entry.kind));
                    if items.len() == SharedThumbnailDemand::CAPACITY {
                        break 'windows;
                    }
                }
            }
        }
    }
    demand.replace(items, explicit_textures);
}

pub(super) fn sync_surface_textures(
    thumbnails: SharedThumbnails,
    images: Res<Assets<Image>>,
    mut slots: Query<(&SurfaceTextureThumbnail, &mut ImageNode, &mut Node)>,
    mut placeholders: Query<(&mut Text, &mut Node), Without<SurfaceTextureThumbnail>>,
) {
    for (slot, mut image, mut node) in &mut slots {
        let ready = thumbnails.image(&slot.path).and_then(|handle| {
            let size = feathrise_editor_ui::image_preview::flat_size(images.get(&handle)?).ok()?;
            Some((handle, size))
        });
        if let Ok((mut label, mut placeholder)) = placeholders.get_mut(slot.placeholder) {
            let display = if ready.is_some() { Display::None } else { Display::Flex };
            if placeholder.display != display { placeholder.display = display; }
            if ready.is_none() {
                let message = if thumbnails.failed(&slot.path) { "无预览" } else { "载入中" };
                if label.as_str() != message { label.0 = message.to_owned(); }
            }
        }
        if let Some((handle, size)) = ready {
            let size = size * (SurfaceTextureThumbnail::SIZE / size.max_element());
            if image.image != handle { image.image = handle; }
            let (width, height) = (Val::Px(size.x), Val::Px(size.y));
            if node.width != width || node.height != height {
                node.width = width;
                node.height = height;
            }
            if node.display != Display::Flex { node.display = Display::Flex; }
        } else {
            if image.image != Handle::default() { image.image = Handle::default(); }
            if node.display != Display::None { node.display = Display::None; }
        }
    }
}

pub(super) fn sync_toolbar(
    files: Res<FileManagerState>,
    browsers: Res<BrowserSessions>,
    assets: Res<AssetServer>,
    locale: Option<Res<EditorLocale>>,
    search: Option<Res<crate::ui::asset_preview::AssetSearchState>>,
    buttons: Query<&BrowserButton>,
    mut labels: Query<(&ChildOf, &BrowserButtonLabel, &mut Text)>,
    mut icons: Query<(&BrowserToolIcon, &mut ImageNode)>,
    mut appearance: Query<(
        &BrowserButton,
        &UiInteraction,
        &mut BackgroundColor,
        &mut BorderColor,
        &mut Node,
    )>,
) {
    let english = locale.as_deref().copied() == Some(EditorLocale::English);
    for (parent, marker, mut text) in &mut labels {
        if marker.0 != BrowserAction::Filter {
            continue;
        }
        if let Ok(button) = buttons.get(parent.parent()) {
            let filter = browsers.filter(button.window);
            let label = if matches!(filter, BrowserFilter::Project(_)) {
                if english { "Filter" } else { "筛选" }
            } else {
                filter.label(english)
            };
            text.set_if_neq(Text::new(format!("{label} ▼")));
        }
    }
    for (icon, mut image) in &mut icons {
        image.image = assets.load(icon.0);
    }
    for (button, interaction, mut background, mut border, mut node) in &mut appearance {
        let visible = files.active(button.window).is_some_and(|window| button.action.available_in(window));
        node.display = if visible { Display::Flex } else { Display::None };
        let selected = match button.action {
            BrowserAction::Filter => browsers.filter(button.window).narrows_results(),
            BrowserAction::View => browsers
                .sessions
                .get(&button.window)
                .is_some_and(|session| session.view == AssetBrowserViewMode::Thumbnails),
            BrowserAction::Search | BrowserAction::Missing => browsers.search_window() == Some(button.window)
                && search.as_ref().is_some_and(|state| state.is_open()
                    && state.is_missing_assets() == (button.action == BrowserAction::Missing)),
            BrowserAction::Favorites | BrowserAction::Recent => browsers
                .service
                .as_ref()
                .is_some_and(|host| host.shows_shortcuts(button.window, button.action == BrowserAction::Recent)),
            _ => false,
        };
        background.0 = if *interaction == UiInteraction::Pressed {
            colors::SELECT_BG_PRESSED
        } else if *interaction == UiInteraction::Hovered {
            colors::SELECT_BG_HOVER
        } else if selected {
            colors::SELECT_BG
        } else {
            colors::BUTTON_DEV_SMALL_NORMAL
        };
        border.set_if_neq(BorderColor::all(if selected {
            colors::COPPER_BORDER
        } else {
            colors::COPPER_BORDER_WEAK
        }));
    }
}

pub(super) fn sync_popup(
    files: Res<FileManagerState>,
    mut browsers: ResMut<BrowserSessions>,
    locale: Option<Res<EditorLocale>>,
    mut overlays: Query<(&BrowserOverlay, &mut Node), (Without<BrowserChoice>, Without<BrowserPopupContent>)>,
    mut viewports: Query<(&BrowserPopupViewport, &mut ScrollPosition)>,
    mut contents: Query<(&BrowserPopupContent, &mut Node), (Without<BrowserOverlay>, Without<BrowserChoice>)>,
    mut choices: Query<
        (
            &mut BrowserChoice,
            &mut Node,
            &Children,
            &mut EditorButtonClick,
            &UiInteraction,
            &mut BackgroundColor,
        ),
        (Without<BrowserOverlay>, Without<BrowserPopupContent>),
    >,
    mut labels: Query<&mut Text, With<ChoiceLabel>>,
    anchors: Query<(&UiGlobalTransform, &ComputedNode)>,
) {
    let english = locale.as_deref().copied() == Some(EditorLocale::English);
    let active_filter = browsers.popup.as_ref().map(|popup| browsers.filter(popup.window));
    let filter_options = active_filter.map_or(&[][..], BrowserFilter::options);
    let clip_options = browsers.popup.as_ref().and_then(|popup| match &popup.kind {
        PopupKind::Filters => None,
        PopupKind::Clips { path, .. } => browsers.sessions.get(&popup.window)?.animations.get(path),
    });
    let layout = browsers.popup.as_ref().and_then(|popup| {
        let window = files.active(popup.window).filter(|window| !window.minimized)?;
        let (transform, computed) = anchors.get(popup.anchor).ok()?;
        if computed.is_empty() { return None; }
        let total = match &popup.kind {
            PopupKind::Filters => filter_options.len(),
            PopupKind::Clips { .. } => clip_options?.len(),
        };
        let capacity = (((window.rect.height() - 150.).max(POPUP_ROW_HEIGHT) / POPUP_PITCH).floor() as usize)
            .clamp(1, POPUP_ROWS);
        let viewport_height = content_height(total.min(capacity), 1, POPUP_ROW_HEIGHT, POPUP_ROW_GAP);
        let content_height = content_height(total, 1, POPUP_ROW_HEIGHT, POPUP_ROW_GAP);
        let size = Vec2::new(236_f32.min((window.rect.width() - 16.).max(1.)), viewport_height + 2. * POPUP_INSET);
        let anchor = transform.translation * computed.inverse_scale_factor - window.rect.min;
        let position = Vec2::new(
            (anchor.x - size.x * 0.5).clamp(8., (window.rect.width() - size.x - 8.).max(8.)),
            (anchor.y + computed.size().y * computed.inverse_scale_factor * 0.5)
                .clamp(108., (window.rect.height() - size.y - 30.).max(108.)),
        );
        Some((popup, total, viewport_height, content_height, Rect::from_corners(position, position + size)))
    });
    let mut projected_first = None;
    let mut visible = 0..0;
    if let Some((popup, total, height, content_height, _)) = &layout
        && let Some((_, mut scroll)) = viewports.iter_mut().find(|(viewport, _)| viewport.0 == popup.window)
    {
        let offset = if popup.first.is_some() { scroll.y.clamp(0., (content_height - height).max(0.)) } else { 0. };
        if scroll.y != offset { scroll.y = offset; }
        let first = first_popup_option(offset);
        visible = first..(((offset + height) / POPUP_PITCH).ceil() as usize).min(*total);
        projected_first = Some(first);
    }
    for (overlay, mut node) in &mut overlays {
        let open = if overlay.service {
            browsers.service.as_ref().is_some_and(|host| host.window == overlay.window)
        } else if let Some((_, _, _, _, rect)) = layout.as_ref().filter(|(popup, ..)| popup.window == overlay.window) {
            let wanted = Node { left: px(rect.min.x), right: auto(), top: px(rect.min.y), width: px(rect.width()),
                height: px(rect.height()), ..node.clone() };
            node.set_if_neq(wanted);
            true
        } else {
            false
        };
        let display = if open { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for (content, mut node) in &mut contents {
        if let Some((_, _, _, height, _)) = layout.as_ref().filter(|(popup, ..)| popup.window == content.0)
            && node.height != px(*height)
        {
            node.height = px(*height);
        }
    }
    for (mut choice, mut node, children, mut click, interaction, mut background) in &mut choices {
        let index = visible.start + choice.slot;
        let open = layout.as_ref()
            .map(|(popup, ..)| *popup)
            .filter(|popup| popup.window == choice.window && visible.contains(&index));
        let value = open.and_then(|open| match &open.kind {
                PopupKind::Filters => filter_options
                    .get(index)
                    .map(|filter| (filter.label(english), Some(*filter), None)),
                PopupKind::Clips { .. } => clip_options
                    .and_then(|clips| clips.get(index))
                    .map(|clip| (clip.label.as_str(), None, Some(clip.index))),
            });
        let display = if value.is_some() { Display::Flex } else { Display::None };
        let (label, filter, clip) = value.unwrap_or_default();
        if choice.filter != filter || choice.clip != clip || node.display != display
            || open.is_some_and(|popup| popup.first != projected_first) {
            click.invalidate();
        }
        if choice.filter != filter { choice.filter = filter; }
        if choice.clip != clip { choice.clip = clip; }
        if node.display != display { node.display = display; }
        if value.is_some() {
            let color = match *interaction {
                UiInteraction::Pressed => colors::SELECT_BG_PRESSED,
                UiInteraction::Hovered => colors::SELECT_BG_HOVER,
                _ if filter.is_some() && filter == active_filter => colors::SELECT_BG,
                _ => colors::BUTTON_DEV_SMALL_NORMAL,
            };
            background.set_if_neq(BackgroundColor(color));
        }
        let top = px(index as f32 * POPUP_PITCH);
        if display == Display::Flex && node.top != top { node.top = top; }
        for child in children {
            if let Ok(mut text) = labels.get_mut(*child) && text.0 != label {
                text.0 = label.into();
            }
        }
    }
    if browsers.popup.as_ref().is_some_and(|popup| popup.first != projected_first)
        && let Some(popup) = browsers.popup.as_mut()
    {
        popup.first = projected_first;
    }
}
