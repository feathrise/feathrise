//! 资产选择、异步加载和离屏视图生命周期。

use bevy::asset::{DependencyLoadState, LoadState, RecursiveDependencyLoadState}; // Scene0完整依赖失败诊断。
use bevy::gltf::Gltf;
use bevy::prelude::*; // ECS、UI、相机、灯光与资产类型。
use bevy::world_serialization::{WorldAsset, WorldAssetRoot}; // Scene0按需生成。

use super::resources::AssetPreviewNavigation; // 换资产时清除前一个预览的缩放与视角。
use super::compatible_texture::{CompatiblePreviewTexture, retry_capacity, sample_compatible};
use super::types::*; // 预览状态、阶段和全部专用marker。
use crate::components::SceneEditorOwnedEntity; // 资源审计可识别预览相机、灯光和Scene0根。
use crate::resources::SceneEditorState; // 当前F12显隐与所选资产路径。
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}; // 非资产页停止额外3D渲染。

/// Scene0本体或任一依赖失败时返回作者可读的确定原因。
fn scene_load_failure(asset_server: &AssetServer, handle: &Handle<WorldAsset>) -> Option<String> {
    let (direct, dependencies, recursive) = asset_server.get_load_states(handle.id())?;
    match direct {
        LoadState::Failed(error) => Some(format!("Scene0加载失败：{error}")),
        _ if matches!(dependencies, DependencyLoadState::Failed(_)) => {
            Some("Scene0直接依赖加载失败，请检查模型引用的纹理或缓冲文件".to_owned())
        }
        _ if matches!(recursive, RecursiveDependencyLoadState::Failed(_)) => {
            Some("Scene0递归依赖加载失败，请检查模型引用链".to_owned())
        }
        _ => None,
    }
}

/// 纯动作可以没有Scene0，但根文件或依赖失败仍须报告，不能被旧缓存元数据掩盖。
fn gltf_source_load_failure(asset_server: &AssetServer, handle: &Handle<Gltf>) -> Option<String> {
    let (direct, dependencies, recursive) = asset_server.get_load_states(handle.id())?;
    match direct {
        LoadState::Failed(error) => Some(format!("GLTF源文件加载失败：{error}")),
        _ if matches!(dependencies, DependencyLoadState::Failed(_)) => {
            Some("GLTF源文件直接依赖加载失败，请检查纹理或缓冲文件".to_owned())
        }
        _ if matches!(recursive, RecursiveDependencyLoadState::Failed(_)) => {
            Some("GLTF源文件递归依赖加载失败，请检查资源引用链".to_owned())
        }
        _ => None,
    }
}

/// 所选路径变化或F12关闭时，只切换当前一个强句柄并精确回收旧Scene0根。
pub(super) fn sync_asset_preview_selection(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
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
            AssetPreviewNavigation { view: navigation.view, framed: navigation.framed, ..default() }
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
        if let Some(root) = state.model.as_ref().and_then(|model| model.primitive_root) {
            commands.entity(root).try_despawn(); // 单体副本与Scene0根使用同一个文件生命周期回收。
        }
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
        state.content = AssetPreviewContent::None;
        state.texture_preview = None;
        state.display_image = None;
        state.status.clear();
        if let Some(source) = &combination {
            let root = commands.spawn(super::mesh_assembly::root_bundle(
                source, feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER,
            )).id();
            commands.entity(root).insert(AssetPreviewModelRoot);
            let generation = state.allocate_model_generation();
            state.content = AssetPreviewContent::Model { handle: Handle::default(), root, phase: AssetPreviewPhase::Loading };
            state.model = Some(AssetPreviewModelSession::new(generation, Handle::default()));
            state.status = "正在组装当前档的模型部件与材质".into();
        } else if let Some(root) = embedded_root.or_else(|| external.root.filter(|_| preview_active && external.constructed)) {
            // 正文和领域应用提交的实体沿用公共范围扫描，不必提供虚构的 GLB 路径。
            commands.entity(root).try_insert((AssetPreviewModelRoot, SceneEditorOwnedEntity));
            let generation = state.allocate_model_generation();
            state.content = AssetPreviewContent::Model {
                handle: Handle::default(), root, phase: AssetPreviewPhase::Loading,
            };
            state.model = Some(AssetPreviewModelSession::new(generation, Handle::default()));
            if embedded_root.is_some() {
                state.begin_external_bounds_scan(root);
                state.status = "正在准备样块取景".into();
            } else {
                state.status = "正在本地准备完整作者模型、附件与动画".into();
            }
        } else if let Some((path, _)) = primitive {
            let generation = state.allocate_model_generation();
            state.content = AssetPreviewContent::Model {
                handle: Handle::default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Loading,
            };
            state.model = Some(AssetPreviewModelSession::new(generation, asset_server.load(path.to_owned())));
            state.status = "正在加载所选档位的 GLTF 图元".into();
        } else if let Some(path) = wanted_path {
            match preview_file_kind(&path) {
                AssetPreviewFileKind::Image => {
                    state.texture_preview = Some(asset_server.load(path.clone())); // 画面和元数据始终来自同一私有安全发布。
                    state.content = AssetPreviewContent::Image {
                        handle: Handle::default(), // 不再额外请求原Image；采用后记录同一安全label供原会话使用。
                        phase: AssetPreviewPhase::Loading,
                    };
                    state.status = format!("正在异步加载图片 assets/{path}");
                }
                AssetPreviewFileKind::Model => {
                    let generation = state.allocate_model_generation(); // Scene、目录和单体加载共享同一换代身份。
                    let gltf: Handle<Gltf> = asset_server.load(path.clone()); // 根元数据只异步加载一次并保活全部子资产。
                    let root = if let Some(root) = external.root.filter(|_| preview_active) {
                        root // 应用只提交已冻结完整来源的展示根，生命周期、扫描与唯一RTT仍由本预览接管。
                    } else {
                        super::model::spawn_scene0(&mut commands, &path, None)
                    };
                    state.content = AssetPreviewContent::Model {
                        handle: Handle::default(), // 只在真实 GLTF 根目录中认领 Scene0 后设置。
                        root,
                        phase: AssetPreviewPhase::Loading,
                    };
                    state.model = Some(AssetPreviewModelSession::new(generation, gltf)); // 默认Scene0，同时后台枚举全部primitive。
                    state.status = format!("正在异步加载模型Scene0 assets/{path}");
                }
                AssetPreviewFileKind::Audio => {
                    state.content = AssetPreviewContent::Audio { phase: AssetPreviewPhase::Loading };
                    state.status = format!("正在异步加载音频 assets/{path}"); // 只发布来源；试听模块按同一身份准备完整音频。
                }
                AssetPreviewFileKind::Data => {
                    state.content = AssetPreviewContent::Data;
                    state.status =
                        "作者数据文件不提供图形画面；当前只显示所选路径与格式".to_owned();
                }
                AssetPreviewFileKind::Document => {
                    state.content = AssetPreviewContent::Document; // 独立后台IO读文档，不要求AssetServer注册文本加载器。
                    state.status.clear(); // 文档自己的工具栏回显读取、草稿和保存状态。
                }
                AssetPreviewFileKind::Unsupported => {
                    state.content = AssetPreviewContent::Unsupported;
                    state.status = "当前文件格式没有可视预览器".to_owned();
                }
            }
        }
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

/// 每帧只轮询当前一个图片或Scene0句柄；加载失败不阻塞，文件热更后仍可恢复。
pub(super) fn poll_asset_preview_loading(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    scene_roots: Query<&WorldAssetRoot>,
    images: Res<Assets<Image>>,
    previews: Option<Res<Assets<CompatiblePreviewTexture>>>,
    animation: Option<Res<super::animation::AnimationEditorState>>,
    skeleton: Option<Res<super::animation::AnimationPreviewRuntime>>,
    gltfs: Option<Res<Assets<Gltf>>>,
    mut state: ResMut<AssetPreviewState>,
    mut model_roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>,
) {
    enum PollResult {
        Waiting(String),
        Ready(String),
        Failed(String),
    }

    let previewing_scene = !state.is_embedded() && state.model.as_ref().is_some_and(|model| {
        model.target == AssetPreviewModelTarget::Scene0 // 单体模式由独立子资产状态机诊断，不拿Scene句柄覆盖它。
    });
    // 合法纯动画可没有 Scene0 或 Mesh。只有源文档成功、GLTF根真实就绪、完整骨架已经发布时，
    // 才让骨架接管这一种预览；带网格的依赖损坏仍沿原失败诊断，不能被动画草稿遮掩。
    let animation_only_ready = animation.as_ref().zip(skeleton.as_ref()).is_some_and(|(animation, skeleton)| {
        skeleton.document_ready(animation, &state)
            && state.model.as_ref().filter(|model| asset_server.is_loaded_with_dependencies(model.catalog.gltf.id()))
                .and_then(|model| gltfs.as_ref().and_then(|gltfs| gltfs.get(&model.catalog.gltf)))
                .is_some_and(|gltf| gltf.scenes.is_empty() || gltf.meshes.is_empty())
    });
    // 初载只请求 GLTF 根。实际目录和依赖完整后才挂入 Scene0，来源无此场景时仍允许纯动画接管。
    let mut scene_error = None;
    if !state.is_embedded() && !state.external_constructed && !animation_only_ready
        && let AssetPreviewContent::Model { handle, root, phase: AssetPreviewPhase::Loading | AssetPreviewPhase::Failed } = &state.content
        && *handle == Handle::default()
        && let Some((model, gltfs)) = state.model.as_ref().zip(gltfs.as_deref())
        && model.catalog.gltf != Handle::default() {
        match super::scene0(&asset_server, gltfs, &model.catalog.gltf) {
            Ok(Some(scene)) => {
                if scene_roots.get(*root).is_err() {
                    commands.entity(*root).try_insert(WorldAssetRoot(scene.clone()));
                }
                if let AssetPreviewContent::Model { handle, .. } = &mut state.content { *handle = scene; }
            }
            Ok(None) => {}
            Err(error) => scene_error = Some(error),
        }
    }
    // Ready仍须复验；主图只采用私有label，原图热更不会把整数纹理直接塞进UI绑定。
    let image_source = match &state.content {
        AssetPreviewContent::Image { handle, phase } => Some((handle.clone(), *phase)),
        _ => None,
    };
    let result = if let Some((_source, _phase)) = image_source {
        if state.texture_preview.is_none() && let Some(path) = state.selected_path.clone() {
            state.texture_preview = Some(asset_server.load(path));
        }
        state.texture_preview.clone().map(|handle| match asset_server.load_state(handle.id()) {
            LoadState::Failed(error) => {
                let diagnostic = error.to_string();
                if retry_capacity(&asset_server, &handle, &diagnostic) {
                    PollResult::Waiting("正在等待兼容预览后台槽".to_owned())
                } else { PollResult::Failed(format!("图片兼容预览失败：{diagnostic}")) }
            }
            LoadState::Loaded => {
                if let Some(preview) = previews.as_ref().and_then(|assets| assets.get(&handle)) {
                    if let Some(failure) = &preview.failure {
                        PollResult::Failed(format!("{} · {failure}", preview.description))
                    } else if images.get(&preview.image).is_some_and(sample_compatible) {
                        let display = Some(preview.image.clone());
                        if state.display_image != display { state.display_image = display; }
                        if let AssetPreviewContent::Image { handle, .. } = &mut state.content
                            && *handle != preview.image { *handle = preview.image.clone(); }
                        PollResult::Ready(preview.description.clone())
                    } else {
                        PollResult::Waiting("图片已解码，正在采用安全预览".to_owned())
                    }
                } else { PollResult::Waiting("图片已解码，正在采用安全预览".to_owned()) }
            }
            LoadState::NotLoaded | LoadState::Loading => PollResult::Waiting("正在后台准备图片预览".to_owned()),
        })
    } else { match &state.content {
        AssetPreviewContent::Model {
            handle,
            root,
            phase,
        } if !matches!(
            phase,
            AssetPreviewPhase::Scanning | AssetPreviewPhase::RevealPending
        ) && previewing_scene =>
        {
            if animation_only_ready {
                None // 骨架已采用；不在每帧把同一个合法纯动作重新置为Scene0失败。
            } else if let Some(error) = state.model.as_ref()
                .and_then(|model| gltf_source_load_failure(&asset_server, &model.catalog.gltf))
                .or(scene_error).or_else(|| scene_load_failure(&asset_server, handle)) {
                if let Ok(mut visibility) = model_roots.get_mut(*root) {
                    *visibility = Visibility::Hidden; // 热更失败也不留下与新文件不一致的旧画面。
                }
                Some(PollResult::Failed(error))
            } else if *phase == AssetPreviewPhase::Failed
                && state.model.as_ref().is_some_and(|model| !model.scene_ready)
            {
                // Scene0 已实例化时，空网格等扫描失败须保留，等真实热更新或显式选择后再扫描。
                Some(PollResult::Waiting(
                    "模型文件已更新，正在重新加载Scene0".to_owned(),
                ))
            } else {
                None // WorldInstanceReady是完整模型可用的唯一成功门。
            }
        }
        _ => None,
    }};

    let Some(result) = result else {
        return;
    };
    match result {
        PollResult::Waiting(status) => {
            if state.display_image.is_some() { state.display_image = None; }
            if matches!(&state.content, AssetPreviewContent::Image { phase: AssetPreviewPhase::Loading, .. }) && state.status == status { return; }
            match &mut state.content {
                AssetPreviewContent::Image { phase, .. }
                | AssetPreviewContent::Model { phase, .. } => *phase = AssetPreviewPhase::Loading,
                _ => return,
            }
            state.status = status;
        }
        PollResult::Ready(status) => {
            if matches!(&state.content, AssetPreviewContent::Image { phase: AssetPreviewPhase::Ready, .. }) && state.status == status { return; }
            if let AssetPreviewContent::Image { phase, .. } = &mut state.content {
                *phase = AssetPreviewPhase::Ready;
                state.status = status;
            }
        }
        PollResult::Failed(status) => {
            if state.display_image.is_some() { state.display_image = None; }
            let already_reported = matches!(
                &state.content,
                AssetPreviewContent::Image {
                    phase: AssetPreviewPhase::Failed,
                    ..
                } | AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Failed,
                    ..
                }
            ) && state.status == status;
            if already_reported {
                return; // 持续失败也是稳定状态，不每帧唤醒整块预览UI。
            }
            match &mut state.content {
                AssetPreviewContent::Image { phase, .. }
                | AssetPreviewContent::Model { phase, .. } => *phase = AssetPreviewPhase::Failed,
                _ => return,
            }
            state.bounds_scan = None;
            state.model_bounds = None;
            state.status = status;
        }
    }
}
