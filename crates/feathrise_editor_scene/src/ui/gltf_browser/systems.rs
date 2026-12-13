//! GLB浏览器可见行池、滚动范围、展开选择与样式同步。

use feathrise_editor_ui::UiInteraction;
use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::EditorButtonClick;
use feathrise_editor_animation_model::request::GlbTreeRow;
use bevy::prelude::*; // ECS系统参数、UI组件和字体。
use crate::ui::theme as colors; // 固定行池复用全屏编辑器水墨铜边配色。

use crate::authoring::{EditorAuthoringSession, EditorSceneDraft};
use crate::authoring::scene_motion::SceneTreeClip;
use crate::resources::{
    EditorViewportSelectionState, SceneEditorNumericScrubMouseGuard, SceneEditorState,
}; // 场景树点击同时结束查看工具中的植被整层选择。
use crate::ui::continuous_list::{content_height, first_visible, pool_capacity, scroll_content_top};
use crate::ui::asset_icons;
use crate::ui::list_layout::{SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT, SCENE_OBJECT_ROW_PITCH, visible_delta};
use crate::ui::scene_sidebar::{
    TREE_BRANCH_GAP, TREE_CAPTION_GAP, TreeRowToggle, tree_object_branch_button, tree_parent_guide_x, tree_row_colors, tree_row_left,
    tree_toggle_button, tree_toggle_icon,
};
use crate::viewport::placement_move::PlacementMoveState;
use crate::viewport::SelectedPlacementViewportState;
use crate::ui::asset_preview::gltf_tree::{Branch as AssetBranch, Slot as AssetSlot, TreeInput, TreeView};

use super::{helpers::selection_matches, row_controls::BranchTarget}; // 选择身份不受热更索引漂移影响。
use super::{
    EditorGltfBrowserEntryKind, EditorGltfBrowserState, MainSceneGlbRow, MainSceneSelection, PlacementTreeDrag, PlacementTreeExpander, PlacementTreeToggle, SceneEditorGltfBrowserList,
    SceneEditorGltfBrowserListContent, SceneEditorGltfBrowserRow, SceneEditorGltfBrowserRowText,
    SceneEditorGltfBrowserStatusText, SceneTreeRootRow,
}; // 模块私有组件与公开资源。

#[cfg(test)]
#[path = "input_tests.rs"]
mod input_tests;

#[derive(Component, Clone, Copy, Default)]
pub(crate) struct GltfRowCaption;

#[derive(Component)]
pub(crate) struct GltfRowGuide;

pub(super) fn main_glb_draft<'a>(
    editor: &SceneEditorState, session: &'a EditorAuthoringSession,
) -> Option<&'a EditorSceneDraft> {
    // 只展示当前场景实际使用的 GLB，切换过程中不借用上一场景的动画目录。
    session.draft.as_ref().filter(|draft| {
        !editor.scene_transition_in_progress && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)
            && draft.placement_glb_hash.is_some()
    })
}

/// 固定行池只根据唯一滚动区的真实栏高分配，隐藏时保留已生成的槽位。
fn scene_tree_viewport_height(node: &ComputedNode) -> Option<f32> {
    let height = node.size().y * node.inverse_scale_factor();
    (height.is_finite() && height > 0.0).then_some(height)
}

/// 内置验收从已绑定的树行取得动画前缀，再按真实布局换算到统一滚动坐标。
#[cfg(any(test, feature = "validation"))]
pub(crate) fn validation_entry_top(world: &mut World, index: usize) -> Option<f32> {
    let mut views = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SceneEditorGltfBrowserList>>();
    let mut lists = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SceneEditorGltfBrowserListContent>>();
    let mut rows = world.query::<(&SceneEditorGltfBrowserRow, &Node)>();
    let (view, view_at) = views.single(world).ok()?;
    let (list, list_at) = lists.single(world).ok()?;
    if view.is_empty() || list.is_empty() { return None; }
    let browser = world.resource::<EditorGltfBrowserState>();
    let prefix = rows.iter(world).find_map(|(row, node)| {
        let bound = row.bound_entry(browser)?;
        let Val::Px(top) = node.top else { return None; };
        Some(top - bound as f32 * SCENE_OBJECT_ROW_PITCH)
    })?;
    Some(scroll_content_top(list, list_at, view, view_at) + prefix + index as f32 * SCENE_OBJECT_ROW_PITCH)
}

/// 选择行或回到场景都使用该场景保存的文件、实例和作者片段，统一决定属性页归属。
pub(crate) fn present_scene_properties(
    state: &EditorGltfBrowserState, session: &EditorAuthoringSession, input: &mut TreeInput,
    editor: &mut SceneEditorState, sidebar: Option<&mut crate::ui::sidebars::SceneEditorSidebarState>,
    with_modifiers: bool,
) {
    let draft = main_glb_draft(editor, session);
    let (relative, file, item, properties) = if let Some(file) = &state.picked_file {
        let relative = match &file.instance {
            Some(id) => state.placement_asset_paths.get(id).cloned(),
            None => draft.map(EditorSceneDraft::placements_path),
        };
        let Some(relative) = relative else { return; };
        (relative, &file.file, file.content_item(), file.properties(state))
    } else if let Some((scene, selected)) = &state.selected_main_row
        && let Some(draft) = draft.filter(|draft| &draft.scene_id == scene) && let Some(main) = draft.motion.main_file()
    {
        let (item, properties) = match selected {
            MainSceneSelection::File => (None, None),
            MainSceneSelection::Animation(id) => {
                let Some((raw, properties)) = draft.motion.tree_properties_for(id) else { return };
                (raw.and_then(|raw| main.file.index.get(raw)?.content_item()), Some(properties))
            }
            MainSceneSelection::AuthorCategory(_) => return,
        };
        (draft.placements_path(), &main.file, item, properties)
    } else { return; };
    let animating = input.animating_instance(state.selected_placement_id.as_deref(), &relative)
        && item.is_some_and(|item| item.kind == feathrise_editor_animation_model::data::ContentKind::Node);
    editor.selected_asset = Some(relative);
    if animating { input.inspect_tree_row(file.path.clone(), item, properties, with_modifiers); }
    else { input.inspect_content(file.path.clone(), item, properties, with_modifiers); }
    if let Some(sidebar) = sidebar {
        state.reveal_item_properties(editor, session, sidebar);
    }
}

impl EditorGltfBrowserState {
    /// 树、视口和时间轴按同一份选区决定属性页。播放片段不改变对象的属性归属。
    pub(in crate::ui) fn reveal_item_properties(&self, editor: &SceneEditorState, session: &EditorAuthoringSession,
        sidebar: &mut crate::ui::sidebars::SceneEditorSidebarState) {
        if self.picked_file.is_some() && (self.transform_placement_id().is_some()
            || crate::ui::scene_source_glb::selected_record(self, editor, session)
                .is_some_and(|(_, record)| editor.selected_asset.as_ref() == Some(&record.asset_path))) {
            sidebar.reveal_scene_properties();
        } else {
            sidebar.reveal_asset_properties();
        }
    }
}

/// 可见行池只随视口尺寸调整，展开模型继续复用现有行实体。
pub(crate) fn spawn_gltf_browser_rows(
    mut commands: Commands,
    lists: Query<(Entity, Option<&Children>), With<SceneEditorGltfBrowserListContent>>,
    tree: Query<&ComputedNode, With<SceneEditorGltfBrowserList>>,
    asset_server: Res<AssetServer>, // 统一加载项目中文字体。
) {
    let height = tree.single().ok().and_then(scene_tree_viewport_height);
    let capacity = pool_capacity(height.unwrap_or(SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT), 1, SCENE_OBJECT_ROW_PITCH);
    for (container, children) in &lists {
        let existing = children.map_or(0, |children| children.len());
        if height.is_none() && existing > 0 { continue; } // 隐藏页尚未测量，保留原行池。
        if let Some(children) = children {
            for row in children.iter().skip(capacity) {
                commands.entity(row).despawn();
            }
        }
        if existing >= capacity { continue; }
        let font = feathrise_editor_core::editor_font(&asset_server, "fonts/open_source/noto_sans/cjk/NotoSansCJKsc-VF.otf");
        for slot in existing..capacity {
            let row = commands.spawn((
                ChildOf(container),
                InteractionButton,
                crate::ui::tooltips::EditorTooltipTarget(crate::ui::tooltips::TooltipAction::SceneTreeName),
                bevy::ui::RelativeCursorPosition::default(),
                SceneEditorGltfBrowserRow { slot, entry_index: None, entries_revision: 0, main_glb: None },
                AssetSlot::default(),
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute, // 内容层布局保留完整树，行按实际索引定位。
                    width: percent(100),
                    min_width: px(0),
                    height: px(feathrise_editor_ui::metrics::ROW_HEIGHT),
                    flex_shrink: 0.0,
                    align_items: AlignItems::Center,
                    padding: UiRect { left: tree_row_left(0), right: px(5), ..UiRect::ZERO },
                    column_gap: px(TREE_BRANCH_GAP),
                    border_radius: BorderRadius::all(px(2)),
                    overflow: Overflow::clip_x(),
                    ..default()
                },
                BackgroundColor(colors::PANEL_BG),
                BorderColor::all(colors::COPPER_BORDER_WEAK),
            )).id();
            // 引导线画在父级缩进内，箭头与类型图标共用原行，保留名称的命中区。
            commands.spawn((ChildOf(row), GltfRowGuide, Pickable::IGNORE, Visibility::Hidden,
                Node { position_type: PositionType::Absolute, left: px(0), top: px(0),
                    width: px(1), height: px(SCENE_OBJECT_ROW_PITCH), ..default() },
                UiTransform::default(), BackgroundColor(colors::COPPER_BORDER_WEAK)));
            commands.spawn_scene(tree_object_branch_button()).insert((
                ChildOf(row), PlacementTreeExpander::default(), AssetBranch::default(),
                bevy::ui::InteractionDisabled, Visibility::Hidden, Pickable::IGNORE,
            ));
            // 单独裁切图标和文字区，为三个行内按钮保留固定宽度。
            let caption = commands.spawn((ChildOf(row), GltfRowCaption, Node {
                flex_grow: 1.0, flex_basis: px(0), min_width: px(0),
                align_items: AlignItems::Center, column_gap: px(TREE_CAPTION_GAP),
                overflow: Overflow::clip_x(), ..default()
            }, Pickable::IGNORE)).id();
            commands.spawn_scene(super::scene::gltf_row_icon()).insert(ChildOf(caption));
            commands.spawn((
                ChildOf(caption),
                SceneEditorGltfBrowserRowText,
                crate::ui::tooltips::SceneTreeName,
                Text::new(""),
                TextFont {
                    font: font.clone().into(),
                    font_size: feathrise_editor_ui::metrics::FONT_CONTROL.into(),
                    ..default()
                },
                TextColor(colors::TEXT_PRIMARY),
                TextLayout::no_wrap(),
                Node { min_width: px(0), ..default() },
                Pickable::IGNORE,
            ));
            for kind in TreeRowToggle::ALL {
                let button = commands.spawn_scene(tree_toggle_button(kind))
                    .insert((ChildOf(row), PlacementTreeToggle::new(kind), bevy::ui::InteractionDisabled)).id();
                commands.spawn_scene(tree_toggle_icon()).insert(ChildOf(button));
            }
        }
    }
}

/// 分支行由箭头和类型图标开合，名称区由整行负责选择。
pub(crate) fn handle_gltf_browser_input(
    mut editor: ResMut<SceneEditorState>,
    numeric_scrub_mouse: Res<SceneEditorNumericScrubMouseGuard>, // 数值拖动和弦期间丢弃点击。
    session: Res<EditorAuthoringSession>, // 当前草稿提供不可跨场景复用的SceneId。
    rows: Query<(Ref<EditorButtonClick>, &SceneEditorGltfBrowserRow, Option<&AssetSlot>, Has<SceneTreeRootRow>,
        Option<&crate::ui::scene_context_menu::SceneObjectRow>)>,
    expanders: Query<(&EditorButtonClick, &ChildOf, &PlacementTreeExpander, Option<&AssetBranch>), Changed<EditorButtonClick>>,
    movement: Option<Res<PlacementMoveState>>,
    mut state: ResMut<EditorGltfBrowserState>, // 只修改树的折叠和选择。
    mut selected_viewport: ResMut<SelectedPlacementViewportState>,
    mut viewport_selection: ResMut<EditorViewportSelectionState>, // 实际条目点击与植被整层保持单选语义。
    mut candidates: ResMut<crate::viewport::content_selection::LayerCandidateState>, // 显式场景树点击退出视口整实例选择。
    (keyboard, mut range, objects, reveal): (Option<Res<ButtonInput<KeyCode>>>, Option<ResMut<super::tree_range::TreeRange>>,
        Option<Res<crate::ui::scene_objects::SceneObjectState>>, Option<Res<super::TreeReveal>>),
    mut multi_selection: Option<ResMut<crate::viewport::multi_select::PlacementSelectionSet>>,
    mut sidebar: Option<ResMut<crate::ui::sidebars::SceneEditorSidebarState>>,
    mut layout: Option<ResMut<crate::resources::SceneEditorLayoutState>>,
    (workspace, host, weights, mut weight_picks): (Option<Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
        Option<Res<crate::workbench::WorkbenchModel>>,
        Option<Res<crate::ui::asset_preview::weights::WeightEditor>>,
        Option<ResMut<Messages<crate::ui::asset_preview::weights::TreePick>>>),
    mut asset: TreeInput,
) {
    let outside_scene = workspace.as_ref().is_some_and(|state| state.active_tab != crate::ui::vegetation_preset_editor::PresetWorkspaceTab::Scene);
    if state.outside_scene_tab != outside_scene {
        state.outside_scene_tab = outside_scene;
        if !outside_scene { present_scene_properties(&state, &session, &mut asset, &mut editor, sidebar.as_deref_mut(), false); }
    }
    if let Some((scene, MainSceneSelection::Animation(id))) = &state.selected_main_row
        && session.draft.as_ref().is_some_and(|draft| &draft.scene_id == scene && draft.motion.clip_name_for(id).is_none())
    {
        state.selected_main_row = None; // 原片段删除后清除高亮，保留摆放和网格选择。
    }
    if !editor.open || numeric_scrub_mouse.blocked()
        || movement.as_ref().is_some_and(|state| state.owns_mouse())
        || sidebar.as_ref().is_some_and(|state| !state.scene_tree_visible())
        || layout.as_ref().is_some_and(|state| !state.content_shown()) {
        return; // 系统持续推进Changed tick；隐藏或所有权帧保持选择且不延迟点击。
    }
    let asset_active = asset.active();
    let search_row = reveal.as_ref().and_then(|reveal| rows.get(reveal.search_click()?).ok())
        .filter(|(click, row, ..)| click.is_changed() && click.is_clicked()
            && (asset_active || row.entries_revision == state.published_entries_revision));
    let modifiers = if search_row.is_some() { super::TreeModifiers::default() }
        else { super::TreeModifiers::read(keyboard.as_deref()) };
    let open_materials = search_row.is_some() && reveal.as_ref().is_some_and(|reveal| reveal.open_materials);
    if asset_active {
        if !asset.allowed(&editor) { return; }
        if let Some((_, _, _, Some(branch))) = expanders.iter().find(|(click, ..)| click.is_clicked()) {
            asset.toggle(branch);
            return;
        }
        if let Some((_, _, slot, root, _)) = search_row.or_else(|| rows.iter().find(|(click, ..)| click.is_changed() && click.is_clicked())) {
            if root {
                if let (Some(slot), Some(sidebar)) = (slot, sidebar.as_mut()) { asset.select_root(slot, &mut editor, sidebar); }
            } else if let (Some(slot), Some(sidebar)) = (slot, sidebar.as_mut()) {
                asset.select(slot, &mut editor, sidebar, modifiers, open_materials);
            }
        }
        return;
    }
    if outside_scene && workspace.as_ref().is_none_or(|state| state.active_tab != feathrise_editor_core::PresetWorkspaceTab::Document) {
        return;
    }
    if !outside_scene && let Some((_, parent, expander, _)) = expanders.iter().find(|(click, ..)| click.is_clicked()) {
        if let Ok((_, row, ..)) = rows.get(parent.parent())
            && let Some(target) = expander.target(&editor, &state, &session, row)
        {
            match target {
                BranchTarget::Entry(index) => state.toggle_tree_branch(index),
                BranchTarget::MainGlb => {
                    let scene = editor.selected_scene_id.as_ref();
                    state.collapsed_main_glb = if state.collapsed_main_glb.as_ref() == scene { None } else { scene.cloned() };
                }
            }
        }
        return; // 箭头释放不会改派给名称行。
    }
    let Some((_, row, _, _, object)) = search_row.or_else(|| rows.iter().find(|(click, row, ..)|
        click.is_changed() && click.is_clicked() && row.entries_revision == state.published_entries_revision))
    else { return; }; // 点击只采用上一呈现阶段发布的树行身份。
    let cinematic = state.cinematic_row_file(row, &editor, &session, host.as_deref());
    if outside_scene && cinematic.is_none() { return; }
    let object = object.and_then(|row| row.0.as_ref());
    if let Some(range) = range.as_mut() { range.cancel(); }
    if cinematic.is_some() || row.main_glb == Some(MainSceneGlbRow::File) {
        // 文件行只接管属性选择，原视口对象不能继续接收属性操作。
        if let Some(file) = cinematic {
            if !asset.allowed(&editor) { return; }
            editor.selected_asset = Some(file.asset_path.clone());
            asset.inspect_content(file.path.clone(), None, None, false);
            state.clear_viewport_selection();
            if let Some(sidebar) = sidebar.as_deref_mut() { sidebar.reveal_asset_properties(); }
            if let Some(layout) = layout.as_deref_mut() { layout.inspector_visible = true; }
        } else {
            let Some(draft) = main_glb_draft(&editor, &session) else { return; };
            state.clear_viewport_selection();
            state.selected_main_row = Some((draft.scene_id.clone(), MainSceneSelection::File));
            present_scene_properties(&state, &session, &mut asset, &mut editor, sidebar.as_deref_mut(), true);
        }
        viewport_selection.clear_vegetation_selection();
        candidates.clear_for_scene_tree();
        selected_viewport.clear_click_sequence();
        if let Some(selection) = multi_selection.as_mut() { selection.clear(); }
        return;
    }
    if let Some(MainSceneGlbRow::Animation { index, id }) = &row.main_glb {
        if let Some(draft) = main_glb_draft(&editor, &session)
            && draft.motion.clip_at(*index).is_some_and(|(current, _)| current == id)
        {
            // 动画行选中后可经原菜单改名。保留视口姿势目标，双击仍由原时间轴入口处理。
            if state.picked_file.is_some() && state.transform_placement_id().is_none() && state.transform_source_node().is_none() {
                state.clear_viewport_selection(); // 刚浏览的文件数据行没有姿势目标可以移交给场景片段。
            }
            state.selected_main_row = Some((draft.scene_id.clone(), MainSceneSelection::Animation(id.clone())));
            state.selected_group = None;
            state.picked_file = None;
            state.clip_target = object.cloned();
            present_scene_properties(&state, &session, &mut asset, &mut editor, sidebar.as_deref_mut(), true);
        }
        return;
    }
    if let Some(MainSceneGlbRow::ReadOnlyAnimation(raw)) = row.main_glb {
        if let Some(draft) = main_glb_draft(&editor, &session)
            && let Some(main) = draft.motion.main_file()
            && main.file.index.get(raw).is_some_and(|row| row.kind == super::content::Kind::Animation)
        {
            state.picked_file = Some(super::mounted::FileRow::at(&main.file, None, raw, &state));
            state.selected_main_row = None;
            state.clip_target = object.cloned();
            present_scene_properties(&state, &session, &mut asset, &mut editor, sidebar.as_deref_mut(), true);
        }
        return;
    }
    if row.main_glb.is_some() { return; }
    let Some(entry_index) = row.entry_index else { return; };
    if state.signature_build.is_some() || state.entries_build.is_some() {
        state.status = "场景树正在更新，请完成后再选择或展开".to_owned();
        return; // 旧活动行保持完整，但其索引在新结构发布前不得继续接受输入。
    }
    let Some(entry) = state.entries.get(entry_index).cloned() else {
        return; // 热更错帧后的旧行索引不猜测目标。
    };
    if matches!(entry.kind, EditorGltfBrowserEntryKind::Cinematic(_)) { return; }
    if !matches!(entry.kind, EditorGltfBrowserEntryKind::FileContent(_)) && let Some(sidebar) = sidebar.as_mut() {
        sidebar.reveal_scene_properties(); // 左树选择后立即显示全高属性，保留导航和工具记忆。
    }
    viewport_selection.clear_vegetation_selection(); // 明确选择场景对象时隐藏旧植被覆盖。
    state.selected_main_row = None;
    state.picked_file = None;
    if let EditorGltfBrowserEntryKind::Group { name, .. } = &entry.kind {
        state.selected_group = Some(name.clone());
        state.selected_placement_id = None; state.selection = None;
        if let Some(selection) = multi_selection.as_mut() { selection.clear(); }
        candidates.clear_for_scene_tree(); selected_viewport.clear_click_sequence();
        return; // 组行直接选中该组，保留分支与子模型展开偏好。
    }
    state.selected_group = None;
    if let Some(selection) = multi_selection.as_mut() {
        let additive = modifiers.toggle;
        let id = entry.placement_id(&state);
        if let Some((index, record)) = id.and_then(|id| state.placement_record_index(id, session.placement_structure_revision))
            .and_then(|index| session.draft.as_ref()?.placements.placements.get(index).map(|record| (index, record))) {
            if record.building_preset_id.is_none() {
                if let Some(range) = range.as_mut() {
                    if modifiers.range && range.request(state.published_entries_revision, entry_index, selection, &session) {
                        candidates.clear_for_scene_tree();
                        selected_viewport.clear_click_sequence();
                        return;
                    }
                    range.anchor(&session.draft.as_ref().unwrap().scene_id, &record.id, entry_index, state.published_entries_revision);
                }
                let position = match crate::authoring::placement_pose::placement_record_world_position(session.draft.as_ref().unwrap(), record) {
                    Ok(position) => position,
                    Err(error) => {
                        selection.clear();
                        crate::viewport::multi_select::publish_primary(selection, &mut state, &mut candidates);
                        selected_viewport.clear_click_sequence();
                        state.status = error;
                        return; // 失败来源不能通过场景树保留可操作的旧主选择或局部锚点。
                    }
                };
                let member = crate::viewport::multi_select::SelectedMember { id: record.id.clone(), index, position };
                if let Err(error) = selection.click_from_tree(member, additive, &session, objects.as_deref()) {
                    state.status = error;
                    return;
                }
                if additive {
                    candidates.clear_for_scene_tree();
                    crate::viewport::multi_select::publish_primary(selection, &mut state, &mut candidates);
                    selected_viewport.clear_click_sequence();
                    state.status = format!("已选择{}个场景对象", selection.members.len()); return;
                }
            } else if additive && !selection.members.is_empty() { state.status = "建筑继续使用单栋或院落选择，不能加入普通资产多选".into(); return; }
            else { selection.clear(); }
        } else if !additive || matches!(entry.kind, EditorGltfBrowserEntryKind::FileContent(_)) { selection.clear(); }
    }
    match entry.kind {
        EditorGltfBrowserEntryKind::FileContent(file) => {
            let Some(row) = file.file.index.get(file.raw) else { return };
            let joint = matches!(row.kind, super::content::Kind::Node | super::content::Kind::Joint)
                && sidebar.as_ref().is_some_and(|sidebar| sidebar.right == crate::ui::sidebars::EditorRightSidebarTab::Weights)
                && session.draft.as_ref().zip(file.instance.as_deref()).zip(weights.as_deref())
                    .is_some_and(|((draft, placement), weights)| weights.scene_joint(&draft.scene_id, placement, row.index))
                && weight_picks.is_some();
            candidates.clear_for_scene_tree();
            selected_viewport.clear_click_sequence();
            state.select_file_row(&file, entry.selection);
            state.clip_target = object.filter(|_| row.kind == super::content::Kind::Animation).cloned();
            // 选中同一蒙皮的骨骼时保留权重页，并复用独立 GLB 的选骨消息。
            if joint && let Some(picks) = weight_picks.as_deref_mut() {
                picks.write(crate::ui::asset_preview::weights::TreePick::Joint(row.index));
            }
            present_scene_properties(&state, &session, &mut asset, &mut editor, if joint { None } else { sidebar.as_deref_mut() },
                modifiers.toggle || modifiers.range);
        }
        EditorGltfBrowserEntryKind::Group { .. } | EditorGltfBrowserEntryKind::Cinematic(_) => unreachable!("组行和文档行已由上方分派"),
        EditorGltfBrowserEntryKind::Placement { placement_id, .. } => {
            selected_viewport.clear_click_sequence(); // 明确选择新的树行时取消旧定位请求。
            if !state.placement_asset_paths.contains_key(&placement_id) {
                state.status = "该对象ID重复或已过期，不能稳定选择".to_owned();
                return; // 重复ID根只供诊断。
            }
            state.selected_placement_id = Some(placement_id.clone()); // 根行同时成为五类完整资产操作目标。
            candidates.clear_for_scene_tree(); // 即使重复点同一实例，也取消旧候选悬停及迟到查询。
            state.selection = None; // 根选择不冒充具体Blender网格，网格水属性随之收起。
            let target = state.placement_record_indices.get(&placement_id)
                .and_then(|index| state.signature.get(*index))
                .map(|signature| &signature.asset_target);
            state.status = if let Some(label) = target.and_then(crate::authoring::builtin_effect_label) {
                format!("已选{label} · {placement_id}")
            } else if target.is_some_and(|target| target.is_builtin()) {
                format!("已选网格 · 立方体 · {placement_id}")
            } else {
                format!("已选场景对象 · {placement_id}")
            };
        }
        EditorGltfBrowserEntryKind::MissingWaterBinding => {
            candidates.clear_for_scene_tree(); // 同一个网格再次点击也应切回精确网格查看。
            let selection = entry.selection; // 共用聚焦入口只接手已确认的双击，普通树行点击只选择。
            state.selected_placement_id = selection
                .as_ref()
                .map(|selection| selection.placement_id.clone()); // 任一网格行同样选中其所属完整实例。
            selected_viewport.clear_click_sequence();
            state.selection = selection; // 无效引用也保留，由valid明确要求后续动作拒绝。
        }
    }
}

/// 可见行池按滚动窗口原地更新文本、缩进和选中样式。
pub(crate) fn sync_gltf_browser_rows(
    editor: Res<SceneEditorState>,        // 编辑器打开时才刷新可见行。
    session: Res<EditorAuthoringSession>,
    state: Res<EditorGltfBrowserState>, // 公开扁平条目与当前选择。
    view: (Option<Res<PlacementTreeDrag>>, Option<Res<feathrise_editor_ui::localization::EditorLocale>>, TreeView,
        Option<Res<super::TreeReveal>>, Option<Res<crate::ui::sidebars::SceneEditorSidebarState>>, Commands),
    multi_selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    asset_server: Option<Res<AssetServer>>,
    images: Option<Res<Assets<Image>>>,
    mut presented_scope: Local<Option<(bool, Option<feathrise_scene_content::SceneId>, u64, feathrise_editor_ui::localization::EditorLocale)>>,
    mut glyphs: Query<&mut ImageNode, With<crate::components::SceneEditorGltfBrowserRowGlyph>>,
    mut guides: Query<(&mut UiTransform, &mut Visibility), With<GltfRowGuide>>,
    captions: Query<&Children, With<GltfRowCaption>>,
    mut rows: Query<
        (
            Entity,
            &UiInteraction,                 // 当前hover或按压反馈。
            Option<&mut EditorButtonClick>,
            &mut SceneEditorGltfBrowserRow, // 写回当前窗口绑定的索引。
            Option<&mut AssetSlot>,
            &mut Node,                    // 隐藏空槽并调整Blender层级缩进。
            &mut BackgroundColor,         // 选择和hover底色。
            &mut BorderColor,             // 选择和hover铜边。
            &Children,                    // 唯一文本子实体。
        ),
        (
            With<SceneEditorGltfBrowserRow>,
            Without<SceneTreeRootRow>, // 主 GLB 根行固定，不参与滚动槽位换绑。
            Without<SceneEditorGltfBrowserList>,
            Without<SceneEditorGltfBrowserListContent>,
        ),
    >,
    mut row_texts: Query<(&mut Text, &mut TextColor), With<SceneEditorGltfBrowserRowText>>, // 行文字和有效性颜色。
    mut status_texts: Query<
        (&mut Text, &mut Node),
        (
            With<SceneEditorGltfBrowserStatusText>,
            Without<SceneEditorGltfBrowserRowText>,
            Without<SceneEditorGltfBrowserRow>,
            Without<SceneEditorGltfBrowserList>,
            Without<SceneEditorGltfBrowserListContent>,
        ),
    >,
    mut layouts: (
        Query<(&ComputedNode, &UiGlobalTransform, &mut ScrollPosition), With<SceneEditorGltfBrowserList>>,
        Query<
            (&mut Node, &ComputedNode, &UiGlobalTransform),
            (
                With<SceneEditorGltfBrowserListContent>,
                Without<SceneEditorGltfBrowserList>,
                Without<SceneEditorGltfBrowserRow>,
            ),
        >,
    ),
) {
    if !editor.open {
        // 工程预览临时隐藏编辑器时保留树位置，真正关闭才清除会话滚动身份。
        if !state.initialized {
            *presented_scope = None;
        }
        return; // 隐藏UI无需重复写文本和样式。
    }
    let (drag, locale, asset, reveal, sidebar, mut commands) = view;
    let asset_active = asset.path().is_some();
    let main_glb = (!asset_active).then(|| main_glb_draft(&editor, &session)).flatten();
    let motion = main_glb.map(|draft| &draft.motion);
    let selected_animation = main_glb.and_then(|draft| {
        let id = state.selected_scene_animation(&draft.scene_id)?;
        draft.motion.clip_name_for(id).map(|_| id)
    });
    let selected_file = (state.entries_revision == state.published_entries_revision
        && sidebar.as_ref().is_some_and(|sidebar| sidebar.inspector == crate::ui::sidebars::EditorInspectorTarget::Asset))
        .then_some(editor.selected_asset.as_deref()).flatten();
    let empty_hint = usize::from(state.main_glb_entry_count == 0);
    // 主文件在独立根行，滚动列表从动画和内嵌网格开始，再列引用与文件夹。
    let main_rows = motion.map_or(0, |motion| motion.tree_clip_count().max(empty_hint));
    let total_rows = if asset_active { asset.len() } else { main_rows.saturating_add(state.entries.len()) };
    let locale = locale.as_deref().copied().unwrap_or_default();
    let scroll_revision = if asset_active { asset.scroll_revision() } else { 0 };
    let revision = if asset_active { asset.revision() } else { state.published_entries_revision };
    let locale_changed = presented_scope.as_ref().is_some_and(|previous| previous.3 != locale);
    let scene_changed = presented_scope.as_ref().is_none_or(|(was_asset, scene, scroll, _)|
        *was_asset != asset_active || if asset_active { *scroll != scroll_revision } else { scene != &editor.selected_scene_id });
    *presented_scope = Some((asset_active, editor.selected_scene_id.clone(), scroll_revision, locale));
    let mut start = 0;
    if let (Ok((viewport, view_at, mut scroll)), Ok((mut content, list, list_at))) = (layouts.0.single_mut(), layouts.1.single_mut()) {
        let row_height = feathrise_editor_ui::metrics::ROW_HEIGHT;
        let height = px(content_height(total_rows, 1, row_height, SCENE_OBJECT_ROW_PITCH - row_height));
        let display = if total_rows == 0 { Display::None } else { Display::Flex };
        if content.height != height { content.height = height; }
        if content.display != display { content.display = display; }

        let mut position = ScrollPosition(Vec2::new(scroll.x, if scene_changed { 0.0 } else { scroll.y }));
        if let Some(view_height) = scene_tree_viewport_height(viewport) {
            let maximum = (viewport.content_size().y - viewport.size().y).max(0.0) * viewport.inverse_scale_factor();
            position.y = position.y.clamp(0.0, maximum);
            // 靠一次真实布局取得工具分组的高度。待加入布局的目标保留定位请求，下一帧再露出。
            let reveal_index = state.created_row.as_ref().and_then(|created| created.index)
                .filter(|_| !asset_active).map(|index| main_rows + index).or_else(|| {
                    let reveal = reveal.as_ref()?;
                    if asset_active { reveal.inner_index() } else { reveal.scene_inner_index(main_rows) }
                });
            if let Some(index) = reveal_index.filter(|index| *index < total_rows && list.size().y > 0.0) {
                let top = scroll_content_top(list, list_at, viewport, view_at) + index as f32 * SCENE_OBJECT_ROW_PITCH;
                let visible = Rect::new(0.0, position.y, 0.0, position.y + view_height);
                let item = Rect::new(0.0, top, 0.0, top + row_height);
                position.y = (position.y + visible_delta(visible, item)).clamp(0.0, maximum);
            }
            start = first_visible(list, list_at, viewport, view_at, &position, 1, SCENE_OBJECT_ROW_PITCH, total_rows)
                .saturating_sub(1);
        }
        if scroll.0 != position.0 { *scroll = position; }
    }
    for (entity, interaction, mut click, mut row, mut asset_slot, mut node, mut background, mut border, children) in &mut rows {
        let tree_index = start.saturating_add(row.slot);
        let asset_row = asset_active.then(|| asset.row(tree_index)).flatten();
        let clip = motion.and_then(|motion| motion.tree_clip_at(tree_index));
        let (animation, read_only, clip_source) = match clip {
            Some(SceneTreeClip::Editable { author_index, id, name, source }) => (Some((author_index, id, name)), None, source),
            Some(SceneTreeClip::ReadOnly { source, name }) => (None, Some((source, name)), Some(source)),
            None => (None, None, None),
        };
        let empty = tree_index < main_rows && animation.is_none() && read_only.is_none();
        // 只读当前可见槽，ID 仅在换绑时复制。
        let same_main_row = match (&row.main_glb, animation, read_only, empty) {
            (Some(MainSceneGlbRow::Animation { index, id: previous }), Some((author, id, _)), _, _) =>
                *index == author && previous == id,
            (Some(MainSceneGlbRow::ReadOnlyAnimation(previous)), _, Some((index, _)), _) =>
                *previous == index,
            (Some(MainSceneGlbRow::Empty), None, None, true) | (None, None, None, false) => true,
            _ => false,
        };
        let binding = (!asset_active).then(|| tree_index.checked_sub(main_rows)).flatten()
            .filter(|&index| index < state.entries.len());
        let asset_binding = asset_row.as_ref().map(|item| (revision, item.raw, tree_index, locale));
        let rebound = scene_changed || locale_changed || row.entries_revision != revision
            || row.entry_index != binding || !same_main_row
            || asset_slot.as_ref().is_some_and(|slot| slot.bound != asset_binding);
        if rebound {
            if let Some(click) = click.as_deref_mut() {
                click.invalidate();
            }
            row.entry_index = binding;
            row.main_glb = animation.map(|(index, id, _)| MainSceneGlbRow::Animation { index, id: id.to_owned() })
                .or_else(|| read_only.map(|(index, _)| MainSceneGlbRow::ReadOnlyAnimation(index)))
                .or_else(|| empty.then_some(MainSceneGlbRow::Empty));
            row.entries_revision = revision;
            if let Some(slot) = asset_slot.as_deref_mut() { slot.bound = asset_binding; }
        }
        let placement = binding.and_then(|index| state.entries.get(index));
        let source = placement.and_then(|entry| match &entry.kind {
            EditorGltfBrowserEntryKind::FileContent(file) => Some(file), _ => None,
        });
        let source_row = source.and_then(|file| file.file.index.get(file.raw));
        let clip_row = clip_source.and_then(|raw| motion?.main_file()?.file.index.get(raw));
        if rebound {
            let bound = asset_row.as_ref().and_then(|row| asset.content_row(row.raw)).or_else(||
                Some(GlbTreeRow { path: source?.file.path.clone(), item: source?.content_item()? })).or_else(|| {
                    let main = motion?.main_file()?;
                    Some(GlbTreeRow { path: main.file.path.clone(), item: clip_row?.content_item()? })
                });
            if let Some(bound) = bound { commands.entity(entity).insert(bound); }
            else { commands.entity(entity).remove::<GlbTreeRow>(); }
        }
        let asset_label = rebound.then(|| asset_row.as_ref().and_then(|row| asset.label(row.raw, locale))
            .or_else(|| source.map(|row| row.label(&state, locale)))
            .or_else(|| clip_row.filter(|_| read_only.is_some()).map(|row| row.label(locale)))).flatten();
        let clip_kind = super::content::Kind::Animation;
        let (depth, name, prefix, base_color, icon, selected) = if let Some(item) = asset_row.as_ref() {
            (item.depth, asset_label.as_ref().map_or("", |(title, _)| title.as_str()), "", item.color, item.icon, item.selected)
        } else if asset_active {
            node.display = Display::None;
            continue;
        } else if let Some((_, id, name)) = animation {
            (0, name, "", clip_kind.color(), clip_kind.icon(), selected_animation == Some(id))
        } else if let Some((raw, name)) = read_only {
            let selected = state.picked_file.as_ref().is_some_and(|file|
                file.builtin.is_none() && file.instance.is_none() && file.raw == raw);
            let label = asset_label.as_ref().map_or(name, |(name, _)| name.as_str());
            (0, label, "", clip_kind.color(), clip_kind.icon(), selected)
        } else if empty {
            (0, locale.text("label.main-scene-no-animations"), "", colors::TEXT_MUTED, clip_kind.icon(), false)
        } else if let Some(entry) = placement {
            let placement_selected = |id: &str| state.picked_file.is_none() && state.selection.is_none()
                && (state.selected_placement_id.as_deref() == Some(id) || multi_selection.as_ref().is_some_and(|selection| selection.contains(id)));
            let selected = selected_animation.is_none() && match &entry.kind {
                EditorGltfBrowserEntryKind::Group { name, .. } => state.selected_group.as_ref() == Some(name),
                EditorGltfBrowserEntryKind::Cinematic(index) => selected_file.is_some_and(|path|
                    state.cinematic_file(*index).is_some_and(|file| file.asset_path == path)),
                EditorGltfBrowserEntryKind::Placement { placement_id, .. } => placement_selected(placement_id),
                EditorGltfBrowserEntryKind::MissingWaterBinding =>
                    selection_matches(state.selection.as_ref(), entry.selection.as_ref()),
                EditorGltfBrowserEntryKind::FileContent(file) => if let Some(picked) = &state.picked_file {
                    if state.compact_tree && picked.compact_selects_owner(file) {
                        true
                    } else if file.builtin.is_some() || picked.builtin.is_some() {
                        picked.same_row(file)
                    } else {
                        picked.instance == file.instance && std::sync::Arc::ptr_eq(&picked.file, &file.file)
                            && file.content_item().and_then(|item| asset.content_selected(&file.file.path, item))
                                .unwrap_or(picked.raw == file.raw)
                    }
                } else if let Some(id) = file.main_placement_id(&state) {
                    placement_selected(id)
                } else {
                    selection_matches(state.selection.as_ref(), entry.selection.as_ref())
                        && file.source_mesh().and_then(|binding| binding.node_index)
                            .and_then(|node| file.file.index.viewport_node_row(node, state.compact_tree)) == Some(file.raw)
                },
            };
            let (prefix, base_color, icon) = match &entry.kind {
                EditorGltfBrowserEntryKind::Group { collapsed, .. } => ("", colors::TEXT_PRIMARY, asset_icons::folder(!*collapsed)),
                EditorGltfBrowserEntryKind::Cinematic(_) => ("", colors::TEXT_ACCENT, "icons/editor/tree_camera.png"),
                EditorGltfBrowserEntryKind::Placement { glb, .. } => ("", colors::TEXT_ACCENT,
                    if *glb { asset_icons::GLB } else { asset_icons::MESH }),
                EditorGltfBrowserEntryKind::MissingWaterBinding => ("×", colors::DANGER_TEXT, "icons/editor/tool_missing_assets.png"),
                EditorGltfBrowserEntryKind::FileContent(file) => ("", source_row.unwrap().kind.color(),
                    file.file.index.row_icon(source_row.unwrap(), file.collapsed == Some(false))),
            };
            // 文件夹和 GLB 共享真实的可见层级，直属网格和动画也占下一档。
            let name = asset_label.as_ref().map_or(entry.display_name.as_str(), |(label, _)| label.as_str());
            (entry.depth, name, prefix, base_color, icon, selected)
        } else {
            node.display = Display::None; // 实体池保留但不参与布局。
            continue;
        };
        node.display = Display::Flex; // 当前条目原地复用槽位。
        node.top = px(tree_index as f32 * SCENE_OBJECT_ROW_PITCH);
        let depth = depth.min(8);
        node.padding.left = tree_row_left(depth);
        for child in children.iter() {
            if let Ok((mut transform, mut visibility)) = guides.get_mut(child) {
                visibility.set_if_neq(if depth > 0 { Visibility::Inherited } else { Visibility::Hidden });
                let translation = Val2::px(tree_parent_guide_x(depth), 0.0);
                if transform.translation != translation { transform.translation = translation; }
            }
        }
        let interaction = if empty || drag.as_ref().is_some_and(|drag| drag.owns_mouse()) {
            UiInteraction::None
        } else { *interaction };
        // 行池同帧滚动换绑时，不把上一行的有效落点高亮借给新条目。
        let drop_target = !rebound && drag.as_ref().is_some_and(|drag| drag.highlights(entity));
        let (fill, outline) = tree_row_colors(selected, drop_target, interaction);
        node.border = if drop_target { UiRect::all(px(1)) } else { UiRect::ZERO };
        background.set_if_neq(BackgroundColor(fill));
        border.set_if_neq(outline);
        let Some(caption) = children.iter().find_map(|entity| captions.get(entity).ok()) else { continue; };
        for child in caption.iter() {
            if images.is_some() && let Some(server) = asset_server.as_ref()
                && let Ok(mut image) = glyphs.get_mut(child)
            {
                let handle = server.load(icon);
                if image.image != handle { image.image = handle; }
                let tint = asset_icons::tint(icon, base_color);
                if image.color != tint { image.color = tint; }
            }
            if let Ok((mut text, mut color)) = row_texts.get_mut(child) {
                if (asset_active || source.is_some() || read_only.is_some()) && !rebound {
                    // 已绑定的 GLB 行沿用名称，避免在每帧重新分配格式化字符串。
                } else if prefix.is_empty() && text.as_str() != name {
                    name.clone_into(&mut **text);
                } else if !prefix.is_empty() {
                    **text = format!("{prefix} {name}");
                }
                color.0 = if selected {
                    colors::TEXT_ACCENT // 选中态优先于行类型色。
                } else {
                    base_color // 根、有效网格和无效网格各自可辨。
                };
            }
        }
    }

    if asset_active {
        let heading = asset.status(locale).unwrap_or_default();
        for (mut text, mut node) in &mut status_texts {
            node.display = if heading.is_empty() { Display::None } else { Display::Flex };
            if text.as_str() != heading { text.0.clone_from(&heading); }
        }
        return;
    }
    let selection_hint = state.selection.as_ref().map_or_else(
        || {
            state
                .selected_placement_id
                .as_ref()
                .map_or(String::new(), |placement_id| {
                    format!(" · 已选对象 {placement_id}")
                })
        },
        |selection| {
            if selection.orphaned_water_binding {
                " · 失效水绑定（可点“取消水体”清除）".to_owned() // 删除或改名目标不能继续改参数，但必须可恢复作者数据。
            } else if selection.valid {
                format!(
                    " · 已选 {} / {}",
                    selection.placement_id, selection.mesh_name
                ) // 回显可供后续动作采用的身份。
            } else {
                " · 当前选择不可引用（请在Blender显式命名节点与网格）".to_owned() // 无效选择不静默丢失。
            }
        },
    );
    for (mut text, mut node) in &mut status_texts {
        let visible = !state.initialized || !state.draft_available || state.source_placement_count > 0
            || state.loading_asset_count > 0 || state.failed_asset_count > 0;
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        **text = format!("{}{selection_hint}", state.status);
    }
}
