//! 资产选择、异步加载和离屏视图生命周期。

use bevy::prelude::*; // ECS、UI、相机、灯光与资产类型。

use super::resources::AssetPreviewNavigation; // 换资产时清除前一个预览的缩放与视角。
use super::types::*; // 预览状态、阶段和全部专用marker。
use crate::resources::SceneEditorState; // 当前F12显隐与所选资产路径。
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}; // 非资产页停止额外3D渲染。

/// 所选路径变化或F12关闭时，只切换当前一个强句柄并精确回收旧Scene0根。
pub(super) fn sync_asset_preview_selection(
    mut commands: Commands,
    (asset_server, start): (Res<AssetServer>, Res<feathrise_editor_scene_model::preview::StartPreview>),
    editor: Res<SceneEditorState>,
    sidebar_layout: (
        Res<SceneEditorSidebarState>,
        Option<Res<crate::resources::SceneEditorLayoutState>>,
        Option<Res<super::AssetPreviewWorkspace>>,
        Option<Res<super::DocumentState>>,
        Option<Res<feathrise_editor_animation_model::request::GlbTreeSelection>>,
        Option<Res<crate::ui::gltf_browser::EditorGltfBrowserState>>,
    ),
    mut state: ResMut<AssetPreviewState>,
    mut navigation: ResMut<AssetPreviewNavigation>, // 导航不随UI重排清零，只随当前文件身份重置。
    mut lights: Query<&mut Visibility, With<AssetPreviewLight>>,
    constructed: (
        Res<crate::game_authoring::ExternalAssetPreviewRequest>,
        Option<Res<feathrise_editor_core::WorkspacePreviewModel>>,
        Query<&super::EmbeddedPreviewView>,
        Option<ResMut<super::draft_projection::DraftProjection>>,
    ),
    tool_hosts: Query<&crate::game_authoring::DomainToolPreviewHost>,
    workspace: Res<feathrise_editor_core::PresetWorkspaceState>,
    presets: Option<Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>, // 活动角色标签与资源预览互斥。
    mut focus: Option<ResMut<super::AssetPreviewFocus>>, // 同时决定加载来源、画布位置和裁剪范围。
    preview_canvas: (
        Query<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>,
        Query<(&ComputedNode, &UiGlobalTransform), With<super::components::AssetPreviewCenterHost>>,
        Query<(&ComputedNode, &UiGlobalTransform), With<crate::viewport::components::ViewportWorkspace>>,
        Query<(&ComputedNode, &UiGlobalTransform), With<super::documents::animation_controller::ControllerPreviewHost>>,
        Query<(&ComputedNode, &UiGlobalTransform), With<crate::ui::vegetation_preset_editor::PresetWorkspaceEditorPage>>,
    ), // 右栏与中央都核对真实宿主的裁剪尺寸，继续只有一个离屏View。
    sidebar_pages: Query<(
        &crate::ui::sidebars::SceneEditorSidebarPage,
        &ComputedNode,
        &UiGlobalTransform,
    )>, // 三类作者预览按右侧场景页裁剪，不再借用中央矩形。
    controller: Option<Res<super::documents::animation_controller::ControllerPreviewRequest>>,
    mut controller_host: Local<Option<Entity>>,
) {
    let (sidebar, layout, media, documents, tree, browser) = sidebar_layout;
    let (external, workspace_model, initial_views, mut projection) = constructed;
    let (preview_canvas, center_hosts, workbench, controller_hosts, preset_scroll) = preview_canvas;
    let controller = controller.as_deref().filter(|request| editor.open && request.host.is_some());
    let next_controller_host = controller.and_then(|request| request.host);
    let controller_changed = *controller_host != next_controller_host;
    let central = media.as_ref().is_some_and(|media| media.active(workspace.active_tab));
    let in_scene = media.as_ref().and_then(|media| media.scene_animation.as_ref())
        .filter(|_| editor.open && workspace.active_tab == feathrise_editor_core::PresetWorkspaceTab::Scene);
    // 场景和标签使用相同的渲染文档。只把场景引用挂到作者加载链，场景相机仍负责显示。
    let wanted_tab = in_scene.map(|target| target.id).or_else(|| media.as_ref().filter(|_| central)
        .and_then(|media| media.expanded.as_ref())
        .filter(|tab| preview_file_kind(&tab.path) == AssetPreviewFileKind::Model)
        .map(|tab| tab.id));
    let browsing = focus.as_mut().is_some_and(|focus| {
        focus.sync_workspace(editor.open, workspace.active_tab); // 关闭或切标签即结束旧浏览覆盖，后台完成不修改此意图。
        focus.browsing(workspace.active_tab) // 主动选文件时沿用普通资产加载、导航和右栏可见规则。
    });
    let use_workspace = editor.open && controller.is_none() && !central && !browsing;
    let primitive = use_workspace.then(|| presets.as_ref()?.blade_preview_reference(workspace.active_tab).and_then(super::primitive_preview_reference)).flatten();
    let combination = use_workspace.then(|| presets.as_ref()?.mesh_preview(workspace.active_tab)).flatten();
    let embedded_model = combination.as_ref().map(|source| source.key);
    let embedded_primitive = primitive.map(|(_, id)| id);
    // 预设正文提供固定实体。普通选图仍可浏览目录，显式打开的资产标签使用原中央预览。
    let embedded_root = workspace_model.as_ref()
        .filter(|source| editor.open && !central && controller.is_none() && source.tab == workspace.active_tab)
        .map(|source| source.root);
    let embedded = embedded_primitive.is_some() || embedded_model.is_some() || embedded_root.is_some();
    let preview_active = editor.open && in_scene.is_none() && controller.is_none() && !central && !browsing && !embedded && external.active;
    let tool_page = external.host.and_then(|host| tool_hosts.get(host).ok())
        .map(|host| crate::ui::sidebars::EditorLeftSidebarTab::Domain(host.0));
    let preview_page_visible = tool_page.map_or(sidebar.right == EditorRightSidebarTab::Scene, |page| sidebar.tool_page_visible(page));
    let wanted_identity = preview_active.then_some(external.identity).flatten();
    let tree_file = tree.as_deref().zip(documents.as_deref())
        .filter(|(tree, doc)| editor.selected_asset.as_deref().is_some_and(|path| tree.matches_file(doc.asset_root(), path)))
        .map(|(tree, _)| tree);
    // 主场景已在中央视口中显示。文件列表选择会清除树文件身份，同一路径仍可独立小窗预览。
    let main_scene_file = editor.open && workspace.active_tab == feathrise_editor_core::PresetWorkspaceTab::Scene
        && tree_file.is_some_and(|tree| tree.item.is_none())
        && browser.as_deref().zip(editor.selected_scene_id.as_ref())
            .is_some_and(|(browser, scene)| browser.is_main_glb_selected(scene));
    let wanted_path = if let Some(request) = controller {
        request.model.clone()
    } else if let Some(target) = in_scene {
        Some(target.path.clone())
    } else if editor.open && central {
        media.as_ref().and_then(|media| media.expanded.as_ref()).map(|entry| entry.path.clone())
    } else if let Some((path, _)) = primitive {
        Some(path.to_owned())
    } else if embedded_model.is_some() || embedded_root.is_some() {
        None // 多文件组合使用草稿身份，不借用某个 GLB 文件的目录和摆放身份。
    } else if preview_active {
        external.model_path.clone()
    } else if editor.open && !main_scene_file {
        // 场景已显示这个实例，单击其树内资源只读共享目录；显式预览才激活中央文件画布。
        editor.selected_asset.as_ref().filter(|path| path.as_str() != crate::authoring::basic_shapes::CUBOID_SELECTION
            // 演出单击只显示资产属性，完整编辑由中央时间轴接管。
            && !super::documents::cinematic::is_path(path)
            // 显式归还侧栏的文件优先于该文件上次查看的图元属性。单击场景树仍只查属性。
            && (tree_file.is_none_or(|tree| tree.properties.is_none())
                || browsing && state.selected_path.as_ref() == Some(path))).cloned()
    } else {
        None
    };
    let compact_glb = browsing && !central && controller.is_none() && tree_file.is_none()
        && wanted_path.as_deref().and_then(|path| std::path::Path::new(path).extension())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"));
    // 切到场景且没有新的预览需求时，仅暂停已就绪的整模。关闭、换文件、切到其他作者
    // 或真正打开侧栏预览仍走原换代流程。临时手势和未完成的草稿不能跨宿主复用。
    let idle = editor.open && workspace.active_tab == feathrise_editor_core::PresetWorkspaceTab::Scene
        && controller.is_none() && !embedded && !preview_active && !browsing && wanted_path.is_none()
        && media.as_deref().and_then(|media| super::workspace::idle_model_tab(media, &state)).is_some()
        && matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
        && state.model.as_ref().is_some_and(|model| model.target == AssetPreviewModelTarget::Scene0)
        && !state.modeling_surface_active
        && state.displayed_document.as_ref().is_none_or(|shown| shown.valid && shown.complete_root);
    let tool_layer = in_scene.filter(|target| target.model_tool).map(|target| target.layer);
    let hide_sidebar_tools = idle || main_scene_file || compact_glb || embedded || in_scene.is_some() && tool_layer.is_none();
    if state.sidebar_model_tools_hidden != hide_sidebar_tools {
        state.sidebar_model_tools_hidden = hide_sidebar_tools;
    }
    // 侧栏放大只改变画布归属，直接接管该文件的模型和图元。关闭标签后仍须退休
    // 原编辑实例，避免同路径重开误接旧草稿或后台候选。仅将观察状态带回侧栏。
    let same_model = !controller_changed && !embedded && !preview_active && !state.is_embedded()
        && state.external_preview.is_none() && state.selected_path == wanted_path
        && matches!(state.content, AssetPreviewContent::Model { .. });
    if same_model && tool_layer.is_none() && state.selected_tab.is_none() && wanted_tab.is_some() {
        state.selected_tab = wanted_tab;
    }
    if !idle && (controller_changed || state.selected_path != wanted_path || state.selected_tab != wanted_tab
        || state.embedded_model != embedded_model || state.embedded_primitive != embedded_primitive
        || state.embedded_root != embedded_root
        || state.external_preview != wanted_identity
        || preview_active && external.constructed && state.scene_root() != external.root)
    {
        if projection.as_ref().is_some_and(|projection| projection.retirement_busy()) { return; }
        *controller_host = next_controller_host;
        // 装备版本也属于完整生命周期身份。
        // 同模型路径的动画、装备或缩放修改也必须换代。
        *navigation = if same_model && state.selected_tab.is_some() && wanted_tab.is_none() {
            // 恢复侧栏早于材质球退场。沿用进球前的观察状态，不能把球的取景交给 Scene0。
            let previous = match state.model.as_ref().map(|model| model.target) {
                Some(AssetPreviewModelTarget::Material(_)) =>
                    state.mounted_material().map(|p| p.navigation).unwrap_or_default(),
                _ => *navigation,
            };
            AssetPreviewNavigation { view: previous.view, framed: previous.framed, ..default() }
        } else {
            AssetPreviewNavigation::default()
        };
        if embedded_root.is_some() {
            if let Some(view) = embedded_root.and_then(|root| initial_views.get(root).ok()) {
                navigation.view = view.initial;
                navigation.framed = true;
            }
        }
        if let Some(root) = state.scene_root() {
            if state.embedded_root == Some(root) {
                // 资产视口让给其他文档时立即退场，样块实体由预设正文管理。
                commands.entity(root).try_insert(Visibility::Hidden);
            } else if state.embedded_model.is_some() {
                commands.entity(root).try_insert((Visibility::Hidden, super::mesh_assembly::Retired));
            } else {
                // 切走草稿根也可能包含大量实体；统一隐藏后按固定预算回收。
                commands.entity(root).try_insert((Visibility::Hidden, AssetPreviewRetiredRoot));
            }
        }
        super::subassets::retire_single_preview(&mut commands, &state);
        if let Some(projection) = projection.as_mut() { projection.retire_preview(&mut state); }
        state.bounds_scan = None; // 旧根的未完成工作不能污染新选择。
        state.model_bounds = None; // 旧模型取景范围不能用于新文件。
        state.displayed_document = None; // 新文件不得继承旧完整根的草稿身份。
        state.model = None; // 图片、数据和新GLB都不能继承旧候选、页码或材质引用。
        state.selected_path = wanted_path.clone();
        state.selected_tab = wanted_tab;
        state.embedded_primitive = embedded_primitive;
        state.embedded_model = embedded_model;
        state.embedded_root = embedded_root;
        state.external_preview = wanted_identity;
        state.external_constructed = preview_active && external.constructed;
        state.external_title = if preview_active { external.title.clone() } else { None };
        let assembly = combination.as_ref().map(|source| {
            let root = commands.spawn(super::mesh_assembly::root_bundle(
                source, feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER,
            )).id();
            commands.entity(root).insert(AssetPreviewModelRoot);
            root
        });
        (start.0)(&mut commands, &asset_server, &mut state, assembly, external.root.filter(|_| preview_active));
    }

    let model_ready = matches!(
        &state.content,
        AssetPreviewContent::Model {
            phase: AssetPreviewPhase::Ready,
            ..
        }
    );
    // 预设按唯一正文页裁剪。动画面板也使用同一通用滚动标记，不能以该标记定位草簇画布。
    let viewport = if embedded { preset_scroll.single().ok() }
        else if controller.is_some() { controller_hosts.single().ok() }
        else if central && media.as_ref().is_some_and(|media| media.editing_model()) { workbench.single().ok() }
        else if central { center_hosts.single().ok() } else { sidebar_pages.iter().find_map(|(page, node, transform)| {
        (page.0 == tool_page.map_or(crate::ui::sidebars::EditorSidebarTab::Right(EditorRightSidebarTab::Scene), crate::ui::sidebars::EditorSidebarTab::Left))
            .then_some((node, transform))
    }) }; // 中央与作者场景页使用自己的真实裁剪范围。
    let canvas_visible = (!embedded && controller.is_none() && !preview_active && !central)
        || preview_canvas
            .single()
            .ok()
            .zip(viewport) // 使用实际宿主所在的裁剪区域。
            .is_some_and(|((canvas, at), (viewport, view))| {
                if canvas.size().min_element() <= 0.0 || viewport.size().min_element() <= 0.0 {
                    return false; // 收起/首帧零尺寸页不能被正高度画布误认为仍可见。
                }
                let delta = (at.translation.y - view.translation.y).abs();
                delta < (canvas.size().y + viewport.size().y) * 0.5 && canvas.size().y > 0.0
            }); // 滚出真正宿主裁剪区后关闭额外View。
    if state.scene_tool_layer != tool_layer { state.scene_tool_layer = tool_layer; }
    let scene_tab = in_scene.filter(|_| editor.open && model_ready).map(|target| target.id);
    if state.scene_animation_tab != scene_tab { state.scene_animation_tab = scene_tab; }
    let render_active = editor.open && !idle && in_scene.is_none()
        && (embedded || controller.is_none() && central || layout.as_ref().is_none_or(|layout| layout.inspector_shown())) // 中央画布与右栏开关独立。
        && (if controller.is_some() { sidebar.tab_active(crate::ui::sidebars::EditorSidebarTab::Right(EditorRightSidebarTab::Scene)) }
            else { embedded || central || if preview_active { preview_page_visible } else { sidebar.right == EditorRightSidebarTab::Assets } }) // 隐藏页不继续执行额外渲染。
        && model_ready
        && (!central || media.as_ref().is_none_or(|media| !media.restore_view)) // 原primitive与观察状态尚未恢复时不绘制中途Scene0。
        && canvas_visible; // 右栏作者预览与普通资产共用唯一视图，隐藏时停止渲染。
    if state.render_visible != render_active {
        state.render_visible = render_active;
    } // 展示动作读取同一可见门。
    for mut visibility in &mut lights {
        let wanted = if render_active {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != wanted {
            *visibility = wanted;
        }
    }
}

#[cfg(test)]
pub(super) use feathrise_editor_asset_preview::testing::poll_asset_preview_loading;
