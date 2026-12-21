//! 目录完成反馈与所选文件只读同步；显式复制核验按钮绑定，不启动资源任务。

use crate::ui::scene_context_menu::SceneObjectAccess;
use feathrise_editor_ui::UiInteraction;
use bevy::clipboard::Clipboard;
use bevy::prelude::*;

use super::{components::*, types::*};
use crate::authoring::EditorAuthoringSession;
use crate::resources::{EditorAssetCatalog, SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::ui::asset_context_menu::helpers::copy_asset_text_status;
use crate::ui::asset_preview::types::{AssetPreviewFileKind, preview_file_kind};
use crate::ui::scene_sidebar::{load_tree_branch_images, sync_tree_branch_icon};
use crate::ui::sidebars::{EditorRightSidebarTab, EditorSidebarHelp, SceneEditorSidebarHelpButton, SceneEditorSidebarState};
use crate::ui::theme as colors;
use crate::ui::gltf_browser::EditorGltfBrowserState;
use crate::ui::{placement_transform::SceneEditorPlacementTransformPanel, scene_inspector::InspectorSection,
    scene_source_glb::SourceNodeInspector};
use feathrise_editor_animation_model::{data::ContentKind, request::{GlbTreeAction, GlbTreeSelection, OpenTreeClip}};

/// 失败只有同修订完成证据才有效；刷新期不把保留的旧条目冒充新目录就绪。
pub(super) fn directory_feedback(catalog: &EditorAssetCatalog) -> (&str, bool) {
    if catalog.requested_revision != catalog.applied_revision {
        return ("正在同步目录 · 暂时保留已显示条目", false);
    }
    if let Some(feedback) = &catalog.feedback {
        match &feedback.result {
            Err(error) if feedback.revision == catalog.applied_revision => return (error, true),
            Ok(()) => {
                return (
                    if catalog.entries.is_empty() {
                        "当前目录没有资源"
                    } else {
                        ""
                    },
                    false,
                );
            }
            Err(_) => return ("目录请求已取消 · 保留已显示条目", false),
        }
    }
    ("等待目录同步", false)
}

pub(super) fn kind_label(path: &str) -> String {
    if feathrise_cinematic::is_cinematic_path(std::path::Path::new(path)) {
        return "剧情演出".into();
    }
    let kind = match preview_file_kind(path) {
        AssetPreviewFileKind::Image => "图片 / 纹理",
        AssetPreviewFileKind::Model => "模型",
        AssetPreviewFileKind::Audio => "音频 / 试听",
        AssetPreviewFileKind::Document => crate::asset_catalog::document_format(path)
            .map_or("文本文档", |format| format.label()),
        AssetPreviewFileKind::Data => "二进制数据",
        AssetPreviewFileKind::Unsupported => "其他文件 · 只读说明",
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or_default();
    if extension.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind} · {}", extension.to_ascii_uppercase())
    }
}

fn shows_scene_item(sidebar: &SceneEditorSidebarState, browser: Option<&EditorGltfBrowserState>) -> bool {
    sidebar.right == EditorRightSidebarTab::Scene && browser.is_some_and(EditorGltfBrowserState::selected_file_item)
}

/// 名称、变换已有正式编辑区时，原文件摘要作为来源信息下放。图元、关节等仍以摘要为主。
fn editable_item(browser: &EditorGltfBrowserState) -> Option<(&str, Option<usize>)> {
    if let Some(id) = browser.transform_placement_id() { return Some((id, None)); }
    let node = browser.transform_source_node()?;
    Some((&node.placement_id, node.node_index))
}

/// 中央视口和右栏可查看不同文件，紧凑布局只属于活动标签所打开的同一个文件。
pub(in crate::ui::asset_preview) fn standalone_model_tab(media: &super::super::AssetPreviewWorkspace, selected: Option<&str>) -> Option<u64> {
    let tab = media.expanded.as_ref()?;
    (media.central_active && selected == Some(tab.path.as_str()) && crate::ui::asset_icons::is_glb(&tab.path))
        .then_some(tab.id)
}

#[derive(Default)]
pub(super) struct InspectorDisclosure {
    tab: Option<u64>,
    more: bool,
    file_info: bool,
    object: Option<(feathrise_scene_content::SceneId, String, Option<usize>)>,
    file_node: Option<(Option<u64>, usize)>,
    object_info: bool,
    collision_lod: bool,
}

pub(super) fn sync_glb_inspector(
    mut commands: Commands,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    media: Option<Res<super::super::AssetPreviewWorkspace>>,
    selection: (Option<Res<super::super::DocumentState>>, Option<Res<GlbTreeSelection>>,
        Option<Res<EditorGltfBrowserState>>, Option<Res<SourceNodeInspector>>),
    input: (Option<Res<ButtonInput<MouseButton>>>, Option<Res<ButtonInput<KeyCode>>>),
    mut disclosure: Local<InspectorDisclosure>,
    clicks: Query<(&GlbInspectorToggle, &feathrise_editor_ui::EditorButtonClick), Changed<feathrise_editor_ui::EditorButtonClick>>,
    mut nodes: Query<(Entity, &mut Node, Option<&GlbInspectorToggle>, Option<&GlbInspectorGroup>,
        Option<&SceneEditorSidebarHelpButton>, Option<&AssetSidebarText>),
        Or<(With<GlbInspectorToggle>, With<GlbInspectorGroup>, With<SceneEditorSidebarHelpButton>, With<AssetSidebarText>)>>,
    mut arrows: Query<(&GlbInspectorArrow, &mut ImageNode)>,
    mut icons: (Option<Res<AssetServer>>, Local<Option<[Handle<Image>; 2]>>),
    info_home: Query<Entity, With<AssetFileInfoHome>>,
    details: Query<(Entity, &ChildOf), With<AssetFileInfoContent>>,
    path_row: Query<Entity, With<AssetSidebarPathRow>>,
    mut copy: Query<(Entity, &ChildOf, &mut Node, &mut feathrise_editor_ui::EditorButtonClick),
        (With<AssetSidebarCopyPath>, Without<GlbInspectorToggle>, Without<GlbInspectorGroup>,
            Without<SceneEditorSidebarHelpButton>, Without<AssetSidebarText>)>,
) {
    let selected = editor.selected_asset.as_deref();
    let file_selected = selected.is_some_and(|path| selection.1.as_ref().zip(selection.0.as_ref())
        .is_none_or(|(tree, doc)| tree.properties_for(doc.asset_root(), path).is_none()));
    let tab = if editor.open && sidebar.right == EditorRightSidebarTab::Assets && file_selected {
        media.as_ref().and_then(|media| standalone_model_tab(media, selected))
    } else { None };
    let active = tab.is_some();
    // 来源信息按场景、摆放与节点重置开合，改名和数值回显时保留用户的选择。
    let object = selection.2.as_deref().filter(|_| editor.open && sidebar.right == EditorRightSidebarTab::Scene)
        .and_then(|browser| editor.selected_scene_id.as_ref().zip(editable_item(browser)));
    let has_source = matches!(object, Some((_, (_, Some(_)))));
    let file_node = selection.3.as_deref().and_then(|inspector| inspector.file_node()).map(|(tab, index, _, _)| (tab, index));
    let has_summary = file_node.is_some() || object.is_some() && shows_scene_item(&sidebar, selection.2.as_deref());
    let changed_tab = disclosure.tab != tab;
    if changed_tab {
        disclosure.tab = tab;
        disclosure.more = false;
        disclosure.file_info = false;
    }
    let changed_object = disclosure.file_node != file_node
        || disclosure.object.as_ref().map(|(scene, id, node)| (scene, (id.as_str(), *node))) != object;
    if changed_object {
        disclosure.object = object.map(|(scene, (id, node))| (scene.clone(), id.to_owned(), node));
        disclosure.file_node = file_node;
        disclosure.object_info = has_source || file_node.is_some(); // 源节点默认展示父级和网格身份。
        disclosure.collision_lod = false;
    }
    let mut toggled_more = false;
    for (toggle, click) in &clicks {
        if !click.is_clicked() { continue; }
        match toggle {
            GlbInspectorToggle::More if active && !changed_tab => {
                disclosure.more = !disclosure.more;
                toggled_more = true;
            }
            GlbInspectorToggle::FileInfo if active && !changed_tab => disclosure.file_info = !disclosure.file_info,
            GlbInspectorToggle::ObjectInfo if has_summary && !changed_object => disclosure.object_info = !disclosure.object_info,
            GlbInspectorToggle::CollisionLod if has_source && !changed_object => disclosure.collision_lod = !disclosure.collision_lod,
            _ => {}
        }
    }
    if (!toggled_more && input.0.is_some_and(|mouse| mouse.just_released(MouseButton::Left)))
        || input.1.is_some_and(|keys| keys.just_pressed(KeyCode::Escape)) {
        disclosure.more = false;
    }
    let (mut menu, mut info) = (None, None);
    for (entity, mut node, toggle, group, help, field) in &mut nodes {
        let shown = match (toggle, group) {
            (Some(GlbInspectorToggle::ObjectInfo), _) => has_summary,
            (Some(GlbInspectorToggle::CollisionLod), _) => has_source,
            (Some(_), _) => active,
            (_, Some(GlbInspectorGroup::More)) => { menu = Some(entity); active && disclosure.more }
            (_, Some(GlbInspectorGroup::FileInfo)) => { info = Some(entity); active && disclosure.file_info }
            (_, Some(GlbInspectorGroup::ObjectInfo)) => !has_summary || disclosure.object_info,
            (_, Some(GlbInspectorGroup::CollisionLod)) => has_source && disclosure.collision_lod,
            (_, Some(GlbInspectorGroup::Overrides)) => has_source && selection.3.as_deref().is_some_and(SourceNodeInspector::has_collision_lod_overrides),
            _ if help.is_some_and(|help| help.0 == EditorSidebarHelp::Assets) =>
                !active && sidebar.right == EditorRightSidebarTab::Assets,
            _ => {
                if field.is_some_and(|field| field.0 == SidebarField::Name) {
                    let padding = UiRect::right(px(if active { 32 } else { 0 }));
                    if node.padding != padding { node.padding = padding; }
                }
                continue;
            }
        };
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    if (active || has_summary || has_source) && let Some(server) = icons.0.as_deref() {
        let images = icons.1.get_or_insert_with(|| load_tree_branch_images(server));
        for (kind, mut arrow) in &mut arrows {
            let open = match kind.0 {
                GlbInspectorToggle::ObjectInfo => disclosure.object_info,
                GlbInspectorToggle::CollisionLod => disclosure.collision_lod,
                _ => disclosure.file_info,
            };
            sync_tree_branch_icon(!open, true, images, &mut arrow);
        }
    }
    if let Ok((entity, parent)) = details.single()
        && let Some(target) = if active { info } else { info_home.single().ok() }
        && target != parent.parent() {
        commands.entity(entity).insert(ChildOf(target));
    }
    if let Ok((entity, parent, mut node, mut click)) = copy.single_mut()
        && let Some(target) = if active { menu } else { path_row.single().ok() }
        && target != parent.parent() {
        // 同一复制按钮保留路径身份。移挂时取消旧按下，以免切换选项后复制另一文件。
        click.invalidate();
        node.width = if active { percent(100) } else { Val::Auto };
        if active { commands.entity(target).insert_child(1, entity); }
        else { commands.entity(entity).insert(ChildOf(target)); }
    }
}

/// 场景的可编辑网格仍有实例变换，来源字段借到同一滚动正文，两种入口始终只有一套字段实体。
pub(super) fn mount_item_summary(
    mut commands: Commands,
    sidebar: Res<SceneEditorSidebarState>,
    browser: Option<Res<EditorGltfBrowserState>>,
    summary: Query<(Entity, &ChildOf), With<AssetItemSummary>>,
    home: Query<Entity, With<AssetSummaryHome>>,
    scene: Query<Entity, With<crate::ui::scene_inspector::InspectorBody>>,
    footer: Query<Entity, With<crate::ui::scene_inspector::SceneInspectorMetadata>>,
) {
    let Ok((summary, parent)) = summary.single() else { return };
    let target = if shows_scene_item(&sidebar, browser.as_deref()) {
        if browser.as_deref().and_then(editable_item).is_some() { footer.single().ok() }
        else { scene.single().ok() }
    } else { home.single().ok() };
    if let Some(target) = target && target != parent.parent() {
        commands.entity(target).insert_child(0, summary);
    }
}

/// 属性按钮与左树双击共用片段打开入口，场景动作保留冻结的实例或场景草稿身份。
pub(in crate::ui::asset_preview) fn open_tree_clip(
    buttons: Query<(&OpenTreeClip, &feathrise_editor_ui::EditorButtonClick), Changed<feathrise_editor_ui::EditorButtonClick>>,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    documents: Res<super::super::DocumentState>,
    media: Res<super::super::AssetPreviewWorkspace>,
    workspace: Res<feathrise_editor_core::PresetWorkspaceState>,
    browser: Option<Res<EditorGltfBrowserState>>,
    session: Res<crate::authoring::EditorAuthoringSession>,
    mut tree: ResMut<GlbTreeSelection>,
    mut scene_opens: MessageWriter<crate::ui::scene_motion::OpenSceneAnimation>,
) {
    if !editor.open || editor.close_requested || editor.pending_scene_transition.is_some()
        || guard.blocked() || sidebar.right != EditorRightSidebarTab::Assets
        || !buttons.iter().any(|(bound, click)| click.is_clicked() && bound.0 == tree.revision)
    { return; }
    let Some(path) = editor.selected_asset.as_deref() else { return };
    if tree.properties_for(documents.asset_root(), path).is_none() { return; }
    if media.active(workspace.active_tab) {
        if media.expanded.as_ref().is_some_and(|tab| tab.path == path)
            && tree.item.is_some_and(|item| item.kind == ContentKind::Animation) {
            tree.open = true;
            tree.revision = tree.revision.wrapping_add(1);
        }
    } else if let Some(mut target) = browser.as_ref().and_then(|browser| browser.selected_tree_clip()).cloned() {
        // 作者片段使用稳定 ID。属性改名或撤销后仍能打开当前所选片段，外部文件仍须通过原冻结版本。
        if matches!(target.key, crate::ui::scene_context_menu::SceneObjectKey::MainSceneAnimation(_)) {
            target.revision = session.revision;
        }
        if target.current(&editor, &session) {
            scene_opens.write(crate::ui::scene_motion::OpenSceneAnimation(target));
        }
    }
}

#[cfg(feature = "validation")]
pub(crate) fn validation_object_info_toggle(world: &mut World) -> Option<Entity> {
    validation_inspector_toggle(world, GlbInspectorToggle::ObjectInfo)
}

#[cfg(feature = "validation")]
pub(crate) fn validation_glb_more_toggle(world: &mut World) -> Option<Entity> {
    validation_inspector_toggle(world, GlbInspectorToggle::More)
}

#[cfg(feature = "validation")]
fn validation_inspector_toggle(world: &mut World, kind: GlbInspectorToggle) -> Option<Entity> {
    world.query::<(Entity, &GlbInspectorToggle, &ComputedNode, &InheritedVisibility)>()
        .iter(world).find_map(|(entity, toggle, node, visible)|
            (*toggle == kind && visible.get() && node.size().min_element() > 0.)
                .then_some(entity))
}

#[cfg(feature = "validation")]
pub(crate) fn validation_item_fields(world: &mut World) -> Vec<String> {
    let Ok(summary) = world.query_filtered::<Entity, With<AssetItemSummary>>().single(world) else { return Vec::new() };
    let mut text = Vec::new();
    let mut pending = vec![summary];
    while let Some(entity) = pending.pop() {
        if let (Some(value), Some(node), Some(visible)) =
            (world.get::<Text>(entity), world.get::<ComputedNode>(entity), world.get::<InheritedVisibility>(entity))
            && visible.get() && node.size().min_element() > 0. && !value.is_empty() {
            text.push(value.0.clone());
        }
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter().rev()); }
    }
    text
}

/// 同名动作和同源摆放可以分别打开。按树行绑定的片段身份判断，不能只看时间轴是否可见。
fn tree_clip_open(
    tree: &GlbTreeSelection, media: &super::super::AssetPreviewWorkspace, browser: Option<&EditorGltfBrowserState>,
    animation: Option<&super::super::AnimationEditorState>, scene: Option<&crate::ui::scene_motion::Workbench>,
) -> bool {
    use crate::ui::scene_context_menu::SceneObjectKey;
    let target = browser.filter(|_| !media.central_active).and_then(EditorGltfBrowserState::selected_tree_clip);
    if let Some(target) = target && let SceneObjectKey::MainSceneAnimation(id) = &target.key {
        return media.scene_animation.is_none() && scene.is_some_and(|scene| scene.shows_clip(&target.scene_id, id));
    }
    let Some(animation) = animation.filter(|a| a.visible() && a.timeline_shown() && a.source() == tree.path.as_deref())
        else { return false; };
    let Some(session) = animation.current() else { return false; };
    if let Some(source) = &media.scene_animation {
        let Some(target) = target else { return false; };
        return matches!(&target.key, SceneObjectKey::SourceGlbAnimation { id, clip, .. }
            if source.scene == target.scene_id && source.instance == *id
                && clip.position(session, &target.name) == Some(session.clip));
    }
    media.central_active && tree.item.is_some_and(|item| item.kind == ContentKind::Animation
        && session.document.clips.get(session.clip).is_some_and(|clip| clip.source_index == item.id))
}

pub(super) fn sync_sidebar(
    editor: Res<SceneEditorState>,
    catalog: Res<EditorAssetCatalog>,
    sidebar: Res<SceneEditorSidebarState>,
    documents: Option<Res<super::super::DocumentState>>,
    tree: Option<Res<GlbTreeSelection>>,
    browser: Option<Res<EditorGltfBrowserState>>,
    model: (Option<Res<super::super::AssetPreviewWorkspace>>, Option<Res<super::super::AssetPreviewState>>,
        Option<Res<Assets<bevy::gltf::Gltf>>>),
    timelines: (Option<Res<super::super::AnimationEditorState>>, Option<Res<crate::ui::scene_motion::Workbench>>),
    mut commands: Commands,
    fields_host: Query<Entity, With<AssetItemFields>>,
    mut previous: Local<SidebarObservation>,
    mut buttons: Query<(
        &mut AssetSidebarCopyPath,
        &UiInteraction,
        &mut BackgroundColor,
        &mut BorderColor,
        Option<&mut feathrise_editor_ui::EditorButtonClick>,
    )>,
    mut texts: Query<
        (&AssetSidebarText, &mut Text, &mut TextColor, &mut Node),
        (Without<AssetSidebarPathRow>, Without<AssetFileProperties>),
    >,
    mut path_rows: Query<&mut Node, (With<AssetSidebarPathRow>, Without<AssetSidebarText>, Without<AssetFileProperties>)>,
    mut file_properties: Query<&mut Node, With<AssetFileProperties>>,
) {
    if !editor.open || (!sidebar.assets_browser_visible() && sidebar.right != EditorRightSidebarTab::Assets
        && !shows_scene_item(&sidebar, browser.as_deref())) {
        return; // 隐藏页不构造显示字符串，再次显示时从当前输入一次同步。
    }
    let Ok((mut button, interaction, mut background, mut border, click)) = buttons.single_mut() else {
        return;
    };
    let selected = editor.selected_asset.as_deref();
    if button.path.as_deref() != selected {
        if let Some(mut click) = click { click.invalidate(); } // 属性切换文件时取消旧复制按钮的按住意图。
        button.path = editor.selected_asset.clone();
        button.feedback.clear(); // 旧文件复制回执不能串入新文件。
    }
    let color = match interaction {
        UiInteraction::Pressed => colors::SELECT_BG_PRESSED,
        UiInteraction::Hovered => colors::SELECT_BG_HOVER,
        UiInteraction::None => colors::BUTTON_DEV_SMALL_NORMAL,
    };
    background.set_if_neq(BackgroundColor(color));
    border.set_if_neq(BorderColor::all(if *interaction == UiInteraction::None {
        colors::COPPER_BORDER_WEAK
    } else {
        colors::COPPER_BORDER
    }));
    let directory_changed = !previous.initialized
        || previous.folder != catalog.current_folder
        || previous.requested != catalog.requested_revision
        || previous.applied != catalog.applied_revision
        || previous.count != catalog.entries.len()
        || previous.feedback != catalog.feedback;
    let tree_revision = tree.as_ref().map_or(0, |tree| tree.revision);
    let item = tree.as_ref().zip(documents.as_ref()).zip(selected)
        .and_then(|((tree, documents), path)| tree.properties_for(documents.asset_root(), path));
    // 打开、收起或切换片段不一定会重选树行，按钮状态也参与右栏刷新。
    let show_open_clip = item.is_some_and(|item| item.action == Some(GlbTreeAction::OpenClip))
        && !tree.as_deref().zip(model.0.as_deref()).is_some_and(|(tree, media)|
            tree_clip_open(tree, media, browser.as_deref(), timelines.0.as_deref(), timelines.1.as_deref()));
    let skinned_model = model.0.as_ref().is_some_and(|media| standalone_model_tab(media, selected).is_some())
        && model.1.as_ref().zip(model.2.as_ref()).is_some_and(|(preview, gltfs)| {
            preview.selected_path.as_deref() == selected && preview.external_preview.is_none()
                && preview.model.as_ref().and_then(|model| gltfs.get(&model.catalog.gltf))
                    .is_some_and(|gltf| !gltf.skins.is_empty() && !gltf.meshes.is_empty())
        });
    let selection_changed = !previous.initialized || previous.selected.as_deref() != selected
        || previous.tree_revision != tree_revision || previous.showing_item != item.is_some()
        || previous.show_open_clip != show_open_clip || previous.skinned_model != skinned_model;
    let copy_changed = !previous.initialized || previous.copied != button.feedback;
    if !directory_changed && !selection_changed && !copy_changed {
        return; // 其他工具的底栏、预览旋转或文档逐字编辑不能重写静态文件信息。
    }
    let (directory, failed) = directory_feedback(&catalog);
    let name = selected
        .map(|path| path.rsplit('/').next().unwrap_or(path))
        .unwrap_or("尚未选择文件");
    let kind = if selection_changed {
        if skinned_model { "蒙皮模型".into() } else { selected.map(kind_label).unwrap_or_default() }
    } else {
        String::new()
    };
    let path = if selection_changed {
        selected
            .map(|path| format!("assets/{path}"))
            .unwrap_or_default()
    } else {
        String::new()
    };
    for (field, mut text, mut text_color, mut node) in &mut texts {
        let wanted = match field.0 {
            SidebarField::DirectoryFeedback if directory_changed => directory,
            SidebarField::Name if selection_changed => item.map_or(name, |item| item.name.as_str()),
            SidebarField::Kind if selection_changed => item.map_or(kind.as_str(), |item| item.kind),
            SidebarField::Section if selection_changed => item.map_or("", |item| item.section),
            SidebarField::Path if selection_changed => &path,
            SidebarField::CopyFeedback if copy_changed => &button.feedback,
            _ => continue,
        };
        if text.as_str() != wanted {
            **text = wanted.to_owned();
        }
        let color = match field.0 {
            SidebarField::DirectoryFeedback if failed => colors::TEXT_ACCENT,
            SidebarField::DirectoryFeedback | SidebarField::Kind => colors::TEXT_MUTED,
            SidebarField::Name => colors::TEXT_PRIMARY,
            SidebarField::CopyFeedback => colors::TEXT_ACCENT,
            SidebarField::Path => colors::TEXT_VALUE,
            SidebarField::Section => colors::TEXT_ACCENT,
        };
        text_color.set_if_neq(TextColor(color));
        let hidden =
            matches!(field.0, SidebarField::Kind | SidebarField::Section | SidebarField::CopyFeedback) && wanted.is_empty();
        let display = if hidden { Display::None } else { Display::Flex };
        if node.display != display {
            node.display = display;
        }
    }
    if selection_changed {
        if let Ok(host) = fields_host.single() {
            commands.entity(host).despawn_children();
            if let Some(item) = item {
                if item.local.is_some() {
                    for field in [LocalField::Position, LocalField::Rotation, LocalField::Scale, LocalField::Matrix] {
                        commands.spawn_scene(super::scene::property_row(field.label(), "", Some(field))).insert(ChildOf(host));
                    }
                }
                for (label, value) in &item.fields {
                    commands.spawn_scene(super::scene::property_row(label, value, None)).insert(ChildOf(host));
                }
                if show_open_clip {
                    commands.spawn_scene(super::scene::open_clip(tree_revision)).insert(ChildOf(host));
                }
            }
        }
        for mut node in &mut path_rows {
            let display = if selected.is_some() {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
        }
        if let Ok(mut node) = file_properties.single_mut() {
            let display = if item.is_some() { Display::None } else { Display::Flex };
            if node.display != display { node.display = display; }
        }
        previous.tree_revision = tree_revision;
        previous.showing_item = item.is_some();
        previous.show_open_clip = show_open_clip;
        previous.skinned_model = skinned_model;
        previous.selected = editor.selected_asset.clone();
    }
    if directory_changed {
        previous.folder = catalog.current_folder.clone();
        previous.requested = catalog.requested_revision;
        previous.applied = catalog.applied_revision;
        previous.count = catalog.entries.len();
        previous.feedback = catalog.feedback.clone(); // 仅一次受检完成诊断，不复制完整目录或文档。
    }
    if copy_changed {
        previous.copied = button.feedback.clone();
    }
    previous.initialized = true;
}

/// 播放或拖骨时原位刷新当前节点的四个字段槽，不重建属性实体或重新采样整个骨架。
pub(super) fn sync_local_transform(
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    browser: Option<Res<EditorGltfBrowserState>>,
    documents: Option<Res<super::super::DocumentState>>,
    tree: Option<Res<GlbTreeSelection>>,
    animation: Option<Res<feathrise_editor_animation_model::resources::AnimationEditorState>>,
    runtime: Option<Res<feathrise_editor_animation_model::preview::PreviewRuntime>>,
    model: (Option<Res<super::super::AssetPreviewState>>, Option<Res<feathrise_editor_animation_model::resources::BindingState>>,
        Query<&Transform>, Query<&Visibility>),
    media: Option<Res<super::super::AssetPreviewWorkspace>>,
    workspace: Option<Res<feathrise_editor_core::PresetWorkspaceState>>,
    source: (Option<Res<EditorAuthoringSession>>, Option<Res<SourceNodeInspector>>),
    mut previous: Local<Option<(u64, bool, bool, feathrise_editor_animation_model::request::GlbNodeTransform)>>,
    added: Query<(), Added<ItemValue>>,
    mut values: Query<(&ItemValue, &ChildOf, &mut Text), Without<AssetSidebarText>>,
    mut headings: Query<(Entity, &AssetSidebarText, &mut Text), Without<ItemValue>>,
    mut layout: ParamSet<(
        Query<(&InspectorSection, &Node)>,
        Query<&Node, With<SceneEditorPlacementTransformPanel>>,
        Query<&mut Node>,
    )>,
) {
    use feathrise_editor_animation_model::{media::central_glb, request::GlbNodeTransform};
    if !editor.open || sidebar.right != EditorRightSidebarTab::Assets && !shows_scene_item(&sidebar, browser.as_deref()) {
        *previous = None; return;
    }
    let target = tree.as_deref().zip(documents.as_deref()).zip(editor.selected_asset.as_deref())
        .and_then(|((tree, documents), file)| Some((tree, file, tree.properties_for(documents.asset_root(), file)?.local?)));
    let Some((tree, file, rest)) = target else { *previous = None; return; };
    // 同一份公共控件已接管该节点时收起静态行，外部重定向、只读和未就绪的目标仍显示实际姿态。
    let editable = source.1.as_deref().and_then(|inspector| inspector.file_node()).is_some_and(|(_, node, path, _)|
        path == file && tree.item.is_some_and(|item| item.kind == ContentKind::Node && item.id == node))
        || browser.as_deref().is_some_and(|browser| {
        shows_scene_item(&sidebar, Some(browser))
            && tree.path.as_deref().is_some_and(|path| browser.is_current_file_item(path, tree.item))
            && layout.p0().iter().any(|(section, node)|
                *section == InspectorSection::PlacementControls && node.display != Display::None)
            && (browser.transform_placement_id().is_some()
                && layout.p1().single().is_ok_and(|node| node.display != Display::None)
                || source.0.as_deref().zip(source.1.as_deref())
                    .is_some_and(|(session, node)| node.displays_full_transform(browser, &editor, session)))
    });
    let live = (!editable).then(|| {
        let animation = animation.as_deref()?;
        let node = tree.item.filter(|item| item.kind == ContentKind::Node)?.id;
        let (media, tab, preview) = (media.as_deref()?, workspace.as_deref()?.active_tab, model.0.as_deref()?);
        let runtime = runtime.as_deref()?;
        let identity = runtime.identity.as_ref()?;
        if central_glb(media, tab) != Some(file) || preview.selected_tab != Some(media.expanded.as_ref()?.id)
            || preview.selected_path.as_deref() != Some(file) || !preview.render_visible || preview.external_preview.is_some()
            || !animation.visible() || animation.weight_rest_active() || animation.active.as_deref() != tree.path.as_deref()
            || Some(identity.path.as_path()) != animation.source() || identity.revision != animation.source_revision()
            || Some(identity.scene) != preview.scene_root() || !runtime.complete { return None; }
        let session = animation.current().filter(|session| !session.source_changed)?;
        let rig = animation.rig_preview.as_ref();
        let displayed = if rig.is_some() || animation.embedded_motion || runtime.in_place_hidden_scene.is_some() {
            let binding = model.1.as_deref()?;
            let root = runtime.weight_frame_root(binding, file)?;
            let id = binding.identity.as_ref()?;
            let asset_root = documents.as_deref()?.asset_root();
            if !runtime.model_pose_published(animation, preview, binding)
                || model.3.get(root).ok() != Some(&Visibility::Inherited)
                || id.retarget != rig.is_some() || id.embedded_generation != rig.is_none().then_some(preview.model.as_ref()?.generation)
                || rig.is_some_and(|rig| rig.failed || rig.request.model_path != file
                    || !rig.request.matches(preview, media, tab, asset_root)) { return None; }
            // 两种动作都按模型节点号读取前台实体。工程动作的源节点号、骨长和局部轴可能完全不同。
            *model.2.get(binding.model_node(runtime.front, node)?).ok()?
        } else {
            // 纯动作文件没有蒙皮容器，仍由已发布的骨架姿态提供字段。
            *runtime.published_pose.as_ref().filter(|pose| pose.matches_session(session))?.local.get(node)?
        };
        // 同源未插帧的手柄值是直接作者输入。外部动作的临时姿势须等重定向后的角色发布。
        if rig.is_none() && let Some(draft) = session.pose.as_ref().and_then(|draft| draft.get(node)) {
            return Some(draft.transform);
        }
        Some(displayed)
    }).flatten();
    let value = live.map_or(rest, GlbNodeTransform::Trs);
    let snapshot = (tree.revision, editable, live.is_some(), value);
    if *previous == Some(snapshot) && added.is_empty() { return; }
    *previous = Some(snapshot);
    let mut nodes = layout.p2();
    for (ItemValue(field), parent, mut text) in &mut values {
        let Some(field) = field else { continue; };
        let content = (!editable).then(|| field.text(value)).flatten();
        if let Ok(mut row) = nodes.get_mut(parent.parent()) {
            let display = if content.is_some() { Display::Flex } else { Display::None };
            if row.display != display { row.display = display; }
        }
        let content = content.unwrap_or_default();
        if text.as_str() != content { text.0 = content; }
    }
    let heading = if editable { "" } else if live.is_some() { "局部变换 · 当前姿势" } else { "局部变换 · 静置" };
    for (entity, field, mut text) in &mut headings {
        if field.0 != SidebarField::Section { continue; }
        if text.as_str() != heading { text.0 = heading.into(); }
        if let Ok(mut node) = nodes.get_mut(entity) {
            let display = if editable { Display::None } else { Display::Flex };
            if node.display != display { node.display = display; }
        }
    }
}

/// 与右键菜单共用真实剪贴板结果；旧按下被消费而不复制当前新绑定的文件。
pub(super) fn copy_selected_path(
    mut buttons: Query<(&feathrise_editor_ui::EditorButtonClick, &mut AssetSidebarCopyPath), Changed<feathrise_editor_ui::EditorButtonClick>>,
    mut editor: ResMut<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    scene_tree: Option<Res<EditorGltfBrowserState>>,
    mut clipboard: Option<ResMut<Clipboard>>,
    documents: Option<Res<super::super::DocumentState>>,
    windows: Query<&Window>,
    modals: (
        Option<Res<crate::resources::EditorTextInputGuard>>,
        Option<Res<crate::resources::SceneEditorSettingsState>>,
        Option<Res<crate::resources::SceneBrowserState>>,
        Option<Res<crate::resources::SceneDeletionTask>>,
        Option<Res<crate::authoring::TerrainExternalChangeState>>,
    ),
) {
    let (text, settings, browser, deletion, conflict) = modals;
    if !editor.open
        || editor.close_requested
        || editor.pending_scene_transition.is_some()
        || editor.new_scene_dialog_open
        || (sidebar.right != EditorRightSidebarTab::Assets && !shows_scene_item(&sidebar, scene_tree.as_deref()))
        || guard.blocked()
        || windows.iter().any(|window| !window.focused)
        || text.is_some_and(|guard| guard.block_shortcuts)
        || settings.is_some_and(|state| state.open)
        || browser.is_some_and(|state| state.dialog.is_some())
        || deletion.is_some_and(|state| state.confirmation.is_some())
        || conflict.is_some_and(|state| state.modal_open())
    {
        return;
    }
    for (interaction, mut button) in &mut buttons {
        if !interaction.is_clicked() {
            continue;
        }
        let Some(path) = button.path.as_deref().filter(|path| !path.is_empty()) else {
            continue;
        };
        if editor.selected_asset.as_deref() != Some(path)
            || documents.as_ref().is_some_and(|documents| documents.file_change_pending(path))
        {
            continue;
        }
        let status = if let Some(clipboard) = clipboard.as_mut() {
            copy_asset_text_status("路径", path, |value| clipboard.set_text(value))
        } else {
            "复制失败：系统剪贴板尚未就绪，请稍后重试".to_owned()
        };
        button.feedback = status.clone();
        editor.status = status; // 不改变预览来源、原生输入、场景脏位或撤销历史。
    }
}
