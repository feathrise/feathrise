//! 固定文件栏与预设草稿向共享烘焙服务提供可见窗口和组合部件，输入门沿用场景会话。

use bevy::{prelude::*, ui::FocusPolicy};
use feathrise_editor_core::{AssetBrowserViewMode, EditorSettings, PresetWorkspaceState, SceneEditorSystemSet};
use feathrise_editor_ui::{colors, metrics as ui_metrics};
use feathrise_editor_thumbnails_model::{
    LodPart, ThumbnailAssembly, ThumbnailIcon, ThumbnailImage, ThumbnailLodOwner,
    ThumbnailPlaceholder, ThumbnailPresentationSet, ThumbnailStatus, ThumbnailWindow, VisibleEntry,
};
use crate::resources::{
    EditorAssetCatalog, SceneBrowserState, SceneEditorLayoutState, SceneEditorNumericScrubMouseGuard,
    SceneEditorState,
};
use super::{
    asset_preview::mesh_assembly::{self, Assembly, Sources},
    project_browser::ProjectBrowserState,
    sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarPage, SceneEditorSidebarState},
    vegetation_preset_editor::VegetationPresetEditorState,
};

pub(crate) use feathrise_editor_thumbnails_model::{
    RenderReceipt, SharedDemandSet, SharedThumbnailDemand, SharedThumbnails, ThumbnailViewProbe,
    TILE_HEIGHT, TILE_GAP, ViewModeButton,
};
#[cfg(feature = "validation")]
pub(crate) use feathrise_editor_thumbnails_model::{
    validation_cached_thumbnail, validation_lod_progress, validation_visible_thumbnail,
};

pub(crate) fn install(app: &mut App) {
    order_presentation(app);
    app.add_systems(Update, control_view_mode
            .after(super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, (
            sync_window.after(crate::asset_catalog::poll_asset_scan),
            // 先完成中央预览的源文件热更和草稿换代，再接受旧相机回执或装配部件。
            (sync_lod_owner, assemble_lod).after(feathrise_editor_domain_api::AssetPreviewLoading),
        ).before(SharedDemandSet).in_set(SceneEditorSystemSet::Tasks));
}

fn order_presentation(app: &mut App) {
    app.configure_sets(Update, ThumbnailPresentationSet
        .after(super::rows::sync_asset_rows)
        .after(super::rows::sync_dynamic_list_layouts));
}

#[cfg(test)]
pub(crate) fn install_presentation_test(app: &mut App) {
    order_presentation(app);
    feathrise_editor_thumbnails::test_support::install_presentation(app);
}

fn control_view_mode(
    buttons: Query<&feathrise_editor_ui::EditorButtonClick, (With<ViewModeButton>, Changed<feathrise_editor_ui::EditorButtonClick>)>,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    layout: Option<Res<SceneEditorLayoutState>>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    browser: Option<Res<SceneBrowserState>>,
    project_browser: Option<Res<ProjectBrowserState>>,
    mut settings: ResMut<EditorSettings>,
) {
    // 每帧运行并消费Changed；模态、数值拖动和菜单关闭帧的点击不会在解锁后重放。
    if !editor.open
        || editor.new_scene_dialog_open
        || !sidebar.assets_browser_visible()
        || project_browser.as_ref().is_some_and(|browser| !browser.assets_visible())
        || layout.as_ref().is_some_and(|layout| !layout.content_shown())
        || guard.blocked()
        || browser
            .as_ref()
            .is_some_and(|browser| browser.dialog.is_some())
    {
        return;
    }
    if buttons.iter().any(|click| click.is_clicked()) {
        // 同一入口从当前偏好反转；沿用原保存字段以及列表、缩略图共用的目录和选择。
        settings.asset_browser_view_mode = match settings.asset_browser_view_mode {
            AssetBrowserViewMode::List => AssetBrowserViewMode::Thumbnails,
            AssetBrowserViewMode::Thumbnails => AssetBrowserViewMode::List,
        };
    }
}

/// 目录换代或滚动才重绑可见槽位。Tasks 与 Presentation 共用该窗口，不复制目录或资产元数据。
pub(super) fn bind_window(window: &mut ThumbnailWindow, catalog: &EditorAssetCatalog) {
    if window.current_folder == catalog.current_folder && window.applied_revision == catalog.applied_revision
        && window.visible_start == catalog.visible_start && window.entries.len() == catalog.visible_count {
        return;
    }
    window.current_folder.clone_from(&catalog.current_folder);
    window.applied_revision = catalog.applied_revision;
    window.visible_start = catalog.visible_start;
    window.entries.clear();
    window.entries.extend(catalog.entries.iter().skip(catalog.visible_start).take(catalog.visible_count)
        .map(|entry| VisibleEntry {
            asset_path: entry.asset_path.clone(), is_directory: entry.is_directory,
            kind: entry.kind, selected: false,
        }));
}

fn sync_window(
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    layout: Res<SceneEditorLayoutState>,
    settings: Res<EditorSettings>,
    catalog: Res<EditorAssetCatalog>,
    viewport: super::rows::AssetViewport,
    browser: Option<Res<ProjectBrowserState>>,
    pages: Query<(&SceneEditorSidebarPage, &ComputedNode, &UiGlobalTransform)>,
    mut window: ResMut<ThumbnailWindow>,
) {
    bind_window(&mut window, &catalog);
    window.enabled = editor.open
        && !editor.close_requested
        && layout.content_shown()
        && sidebar.assets_browser_visible()
        && browser.as_ref().is_none_or(|browser| browser.assets_visible())
        && settings.asset_browser_view_mode == AssetBrowserViewMode::Thumbnails
        && catalog.requested_revision == catalog.applied_revision && viewport.is_current(&catalog);
    window.page = pages.iter().find_map(|(page, computed, transform)| {
        (page.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
            && computed.size().min_element() > 0.0)
            .then(|| Rect::from_center_size(transform.translation, computed.size()))
    });
}

fn sync_lod_owner(
    editor: Res<SceneEditorState>,
    workspace: Res<PresetWorkspaceState>,
    presets: Res<VegetationPresetEditorState>,
    mut owner: ResMut<ThumbnailLodOwner>,
) {
    owner.0 = editor.open.then(|| presets.mesh_preview(workspace.active_tab)).flatten()
        .map(|preview| (preview.key.tab, preview.key.revision));
}

/// 中央预览与档位快照都由 Assembly::step 逐件安装。只有当前隐藏根与草稿身份匹配时才借用完整部件表。
fn assemble_lod(
    mut commands: Commands,
    mut roots: Query<(Entity, &mut ThumbnailAssembly)>,
    mut active: Local<Option<(Entity, Assembly)>>,
    workspace: Res<PresetWorkspaceState>,
    presets: Res<VegetationPresetEditorState>,
    server: Res<AssetServer>,
    meshes: Res<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut sources: ResMut<Sources>,
) {
    use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_THUMBNAIL_LAYER as LAYER;
    let Ok((root, mut assembly)) = roots.single_mut() else {
        *active = None;
        return;
    };
    if assembly.step.is_some() { return; }
    let Some(source) = presets.mesh_lod_preview(workspace.active_tab, assembly.key.lod, None)
        .filter(|source| source.key == assembly.key)
    else {
        assembly.step = Some(Err("档位内容已变化".into()));
        return;
    };
    if active.as_ref().is_none_or(|(entity, _)| root != *entity) {
        commands.entity(root).insert(mesh_assembly::root_bundle(&source, LAYER));
        *active = Some((root, Assembly::default()));
    }
    let (_, build) = active.as_mut().unwrap();
    assembly.step = build.step(&mut commands, &server, &meshes, &mut materials, &mut sources, &source, root, LAYER)
        .transpose().map(|part| part.map(|part| LodPart {
            entity: part.entity,
            mesh: part.mesh,
            material: part.material,
            bounds: build.bounds.filter(|_| build.count == source.parts.len()).map(|b| (b.minimum, b.maximum)),
        }));
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridLayout {
    pub columns: usize,
    pub width: f32,
    pub height: f32,
}

pub(crate) fn grid_layout(width: f32, count: usize) -> GridLayout {
    let width = if width.is_finite() {
        width.max(96.0)
    } else {
        260.0
    };
    // 左栏默认232px扣除内边距后仍可排两列；100px单格能容纳原78px快照及卡片边距。
    let columns = (((width + TILE_GAP) / (100.0 + TILE_GAP)).floor() as usize).clamp(1, 4);
    GridLayout {
        columns,
        width: (width - TILE_GAP * (columns - 1) as f32) / columns as f32,
        height: super::continuous_list::content_height(count, columns, TILE_HEIGHT, TILE_GAP),
    }
}

/// 每个原按钮增加固定图片与类别占位，不改变鼠标命中身份。
pub(crate) fn spawn_thumbnail_nodes(
    parent: &mut ChildSpawnerCommands,
    slot: usize,
    font: &Handle<Font>,
) {
    parent.spawn((
        ThumbnailImage(slot),
        ImageNode::default(),
        FocusPolicy::Pass,
        Node {
            display: Display::None,
            width: px(78),
            height: px(78),
            align_self: AlignSelf::Center,
            flex_shrink: 0.0,
            ..default()
        }, // RTT保持方形，不能被宽卡片拉伸模型/原图。
    ));
    parent
        .spawn((
            ThumbnailPlaceholder(slot),
            FocusPolicy::Pass,
            Node {
                display: Display::None,
                width: percent(100),
                height: px(78),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                row_gap: px(3),
                ..default()
            },
        ))
        .with_children(|placeholder| {
            placeholder
                .spawn((
                    FocusPolicy::Pass,
                    Node {
                        width: px(34),
                        height: px(30),
                        ..default()
                    },
                ))
                .with_children(|icon| {
                    // 铜线文件/文件夹图标用原生Node构造，不依赖字体符号或外部图标资产。
                    for part in 0..4 {
                        icon.spawn((
                            ThumbnailIcon { slot, part },
                            FocusPolicy::Pass,
                            Node {
                                position_type: PositionType::Absolute,
                                border: UiRect::all(px(1)),
                                ..default()
                            },
                            BorderColor::all(colors::COPPER_BORDER_WEAK),
                        ));
                    }
                });
            placeholder.spawn((
                ThumbnailStatus(slot),
                Text::new("等待预览"),
                FocusPolicy::Pass,
                TextFont {
                    font: font.clone().into(),
                    font_size: ui_metrics::FONT_CONTROL.into(),
                    ..default()
                },
                TextColor(colors::TEXT_HINT),
                Node {
                    max_width: percent(100),
                    height: px(15),
                    overflow: Overflow::clip(),
                    ..default()
                },
            ));
        });
}

#[cfg(test)]
mod tests;
