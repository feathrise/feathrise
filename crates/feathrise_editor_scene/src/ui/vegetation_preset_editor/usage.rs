//! 全局库使用位置列表，定位与勾选各用独立按钮，选中稳定身份后复用更换预设流程。

use feathrise_editor_core::PresetWorkspaceState;
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

use bevy::{ecs::system::SystemParam, prelude::*, tasks::{IoTaskPool, Task, futures::check_ready},
    text::FontSourceTemplate, ui::RelativeCursorPosition, window::PrimaryWindow};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, UiInteraction, metrics};
use feathrise_scene_content::{SceneContentRegistry, SceneId, SceneManifestAsset, SceneVegetationAsset,
    VegetationPresetDescriptor, VegetationPresetRegistry};

use super::{PresetEditorAction, PresetEditorButton, PresetWorkspaceTab, VegetationPresetEditorState,
    interaction::{activate_tab, commit_pending_input},
    references::{DraftCapture, References, Usage, preset_reference_names, scan_scene_references}};
use crate::{SceneEditorSystemSet, authoring::{AuthoringRetirement, EditorAuthoringSession, migrated_author_layer_id, workspace_asset_root},
    resources::{SceneEditorLayoutState, SceneEditorState},
    ui::{gltf_browser::TreeReveal, list_layout::*, preset_reference_check::CHECKS_PER_FRAME, scene::FONT_PATH,
        scene_context_menu::SceneObjectKey, scene_documents::SceneDocuments,
        scene_layers::{LayerInventory, VegetationCatalogAssets}, scene_sidebar::tree_row_colors,
        sidebars::{EditorLeftSidebarTab, EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarPage, SceneEditorSidebarState},
        terrain_objects::PanelWorkspaceGate, theme as colors,
        vegetation_layers::{PresetChangeSelection, VegetationPresetChange, batch_canvas_locked}}};

#[derive(PartialEq, Eq)]
struct ScanKey {
    preset: String,
    registry_revision: u64,
    scene_revision: Option<u64>,
    disk_revision: u64,
    active_scene: Option<SceneId>,
    vegetation_revision: u64,
    terrain_revision: u64,
    paint_groups_address: usize,
    parked_count: usize,
}

#[derive(SystemParam)]
struct Sources<'w> {
    session: Res<'w, EditorAuthoringSession>,
    documents: Option<Res<'w, SceneDocuments>>,
    scenes: Option<Res<'w, SceneContentRegistry>>,
    registry: Option<Res<'w, VegetationPresetRegistry>>,
}

impl Sources<'_> {
    fn selected(&self, editor: &SceneEditorState) -> Option<&VegetationPresetDescriptor> {
        self.registry.as_deref()?.resolve(editor.vegetation_selected_preset_id.as_deref()?)
    }

    fn key(&self, editor: &SceneEditorState, disk_revision: u64) -> Option<ScanKey> {
        let registry = self.registry.as_deref()?;
        let preset = registry.resolve(editor.vegetation_selected_preset_id.as_deref()?)?;
        let draft = self.session.draft.as_ref();
        let documents = self.documents.as_deref();
        if editor.selected_scene_id.as_ref() != draft.map(|draft| &draft.scene_id)
            || draft.is_some_and(|draft| draft.terrain_documents.loading)
            || documents.is_some_and(|docs| docs.history_task.is_some() || docs.pending_history.is_some()
                || docs.preparing_target.is_some() || docs.close_requested.is_some() || docs.closing.is_some())
        { return None; }
        Some(ScanKey {
            preset: preset.id.clone(), registry_revision: registry.revision,
            scene_revision: self.scenes.as_ref().map(|scenes| scenes.revision), disk_revision,
            active_scene: draft.map(|draft| draft.scene_id.clone()),
            vegetation_revision: self.session.vegetation_structure_revision,
            terrain_revision: self.session.terrain_revision,
            paint_groups_address: draft.map_or(0, |draft| Arc::as_ptr(&draft.manifest.vegetation_paint_groups) as *const () as usize),
            // 停放内容经切图交接或移出，标签的逐帧后台维护不改变引用来源。
            parked_count: documents.map_or(0, |docs| docs.parked.len()),
        })
    }
}

struct Locate {
    usage: Usage,
    cursor: usize,
    revision: Option<(u64, u64)>,
}

#[derive(Resource, Default)]
pub(in crate::ui) struct State {
    open: bool,
    key: Option<ScanKey>,
    generation: u64,
    disk_revision: u64,
    capture: Option<(BTreeSet<String>, DraftCapture)>,
    scan: Option<(u64, Task<Result<References, String>>)>,
    result: Option<Result<References, String>>,
    locate: Option<Locate>,
    checked: BTreeSet<usize>,
    pending_batch: Option<PresetChangeSelection>,
}

impl State {
    pub(in crate::ui) fn disk_revision(&self) -> u64 { self.disk_revision }
}

pub(super) fn install(app: &mut App) {
    use crate::ui::vegetation_layers::{PresetChangeWork, poll_batch_change};
    app.init_resource::<State>()
        .init_resource::<PresetChangeWork>()
        .add_systems(Update, input.after(super::interaction::handle_buttons).in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, (poll, poll_batch_change.after(poll),
            navigate.after(poll).after(crate::ui::scene_documents::restore_scene_document_selection))
            .in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, present.in_set(SceneEditorSystemSet::Presentation));
}

fn in_library(editor: &SceneEditorState, sidebar: &SceneEditorSidebarState) -> bool {
    editor.open && !editor.close_requested && editor.vegetation_preset_change.is_none()
        && sidebar.tool_page_visible(EditorLeftSidebarTab::Vegetation)
}

fn can_check(usage: &Usage, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
    usage.editable && editor.selected_scene_id.as_ref() == Some(&usage.scene)
        && session.draft.as_ref().is_some_and(|draft|
            crate::authoring::layer_categories::edit_error(draft, true).is_none()
            && !batch_canvas_locked(editor, draft, usage.terrain.as_ref()))
}

fn input(mut commands: Commands, buttons: Query<(&PresetEditorButton, &EditorButtonClick), Changed<EditorButtonClick>>,
    rows: Query<(&UsageSlot, &EditorButtonClick), Changed<EditorButtonClick>>, gate: PanelWorkspaceGate,
    sidebar: Res<SceneEditorSidebarState>, sources: Sources, mut editor: ResMut<SceneEditorState>,
    mut state: ResMut<State>) {
    if !in_library(&editor, &sidebar) || !gate.creation_buttons_allowed()
        || editor.new_scene_dialog_open || editor.unsaved_changes_confirmation_open()
        || editor.scene_transition_in_progress || editor.pending_scene_transition.is_some() { return; }
    if buttons.iter().any(|(button, click)| button.0 == PresetEditorAction::ViewUsages && click.is_clicked()) {
        if !state.open && sources.selected(&editor).is_none() {
            editor.status = "请先选中库中已保存的植被预设".into();
        } else {
            state.open = !state.open;
            state.checked.clear();
            // 公共交互门会读取工作区；输入收口后再清除原删除确认。
            commands.queue(|world: &mut World| {
                world.resource_mut::<VegetationPresetEditorState>().delete_confirmation_id = None;
            });
        }
        return;
    }
    if !state.open || state.key != sources.key(&editor, state.disk_revision) { return; }
    let Some(Ok(result)) = state.result.as_ref() else { return; };
    if buttons.iter().any(|(button, click)| button.0 == PresetEditorAction::BatchChangeUsages && click.is_clicked()) {
        let Some((scene, preset)) = editor.selected_scene_id.as_ref().zip(sources.selected(&editor)) else { return; };
        let mut layers = BTreeMap::<_, BTreeSet<_>>::new();
        for index in &state.checked {
            let Some(row) = result.usages.get(*index).filter(|row| can_check(row, &editor, &sources.session)) else {
                editor.status = "已勾选的图层状态变化，请重新勾选".into();
                state.checked.clear();
                return;
            };
            layers.entry(row.terrain.clone()).or_default().insert(row.id.clone());
        }
        if !layers.is_empty() {
            state.pending_batch = Some(PresetChangeSelection { scene: scene.clone(), source: preset.id.clone(),
                disk_revision: state.disk_revision, layers });
        }
        return;
    }
    let Some((slot, index, usage)) = rows.iter().find_map(|(slot, click)| {
        let (generation, index) = slot.bound?;
        (generation == state.generation && click.is_clicked())
            .then(|| result.usages.get(index).map(|row| (slot, index, row))).flatten()
    }) else { return; };
    if slot.check {
        if can_check(usage, &editor, &sources.session) && !state.checked.remove(&index) {
            state.checked.insert(index);
        }
        return;
    }
    let usage = usage.clone();
    commands.queue(move |world: &mut World| {
        if world.resource::<SceneEditorState>().selected_scene_id.as_ref() != Some(&usage.scene)
            && let Err(error) = crate::standalone::request_open_scene(world, usage.scene.as_str())
        {
            world.resource_mut::<SceneEditorState>().status = error;
            return;
        }
        world.resource_mut::<State>().locate = Some(Locate { usage, cursor: 0, revision: None });
    });
}

fn poll(mut state: ResMut<State>, sources: Sources, editor: Res<SceneEditorState>, sidebar: Res<SceneEditorSidebarState>,
    (mut vegetation, mut manifests): (MessageReader<AssetEvent<SceneVegetationAsset>>, MessageReader<AssetEvent<SceneManifestAsset>>),
    mut retire: ResMut<AuthoringRetirement>) {
    // 文件热更也令正在计算的结果失效；笔刷像素本身不参与引用索引。
    let vegetation_changed = file_changed(&mut vegetation);
    let manifest_changed = file_changed(&mut manifests);
    if vegetation_changed || manifest_changed { state.disk_revision = state.disk_revision.wrapping_add(1); }
    if !editor.open { state.open = false; }
    let key = (state.open && in_library(&editor, &sidebar) && !editor.scene_transition_in_progress
        && editor.pending_scene_transition.is_none()).then(|| sources.key(&editor, state.disk_revision)).flatten();
    if key != state.key {
        state.key = key;
        state.generation = state.generation.wrapping_add(1);
        state.checked.clear();
        state.pending_batch = None;
        if let Some(old) = state.capture.take() { retire.push(old); }
        if let Some(old) = state.result.take() { retire.push(old); }
    }
    if let Some((generation, task)) = state.scan.as_mut() && let Some(result) = check_ready(task) {
        let current = *generation == state.generation;
        state.scan = None;
        if current { state.result = Some(result); }
        else { retire.push(result); }
    }
    if state.scan.is_some() || state.result.is_some() { return; } // 过期任务也保留原槽直到真正结束。
    let Some(preset) = state.key.as_ref().and_then(|key| sources.registry.as_ref()?.resolve(&key.preset)) else { return; };
    let (names, capture) = state.capture.get_or_insert_with(|| (preset_reference_names(preset), DraftCapture::default()));
    if capture.advance(&sources.session, sources.documents.as_deref(), names, CHECKS_PER_FRAME) {
        let (names, capture) = state.capture.take().expect("已完成当前作者快照");
        let root = workspace_asset_root();
        state.scan = Some((state.generation, IoTaskPool::get().spawn(async move {
            scan_scene_references(&root, &names, Some(capture))
        })));
    }
}

fn file_changed<A: Asset>(events: &mut MessageReader<AssetEvent<A>>) -> bool {
    let changed = events.len() > CHECKS_PER_FRAME || events.read().any(|event|
        matches!(event, AssetEvent::Modified { .. } | AssetEvent::Removed { .. }));
    events.clear();
    changed
}

fn navigate(mut state: ResMut<State>, mut editor: ResMut<SceneEditorState>, session: Res<EditorAuthoringSession>,
    inventory: Res<LayerInventory>, assets: VegetationCatalogAssets, mut reveal: ResMut<TreeReveal>,
    mut sidebar: ResMut<SceneEditorSidebarState>, mut layout: ResMut<SceneEditorLayoutState>,
    mut presets: ResMut<VegetationPresetEditorState>, mut workspace: ResMut<PresetWorkspaceState>, mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut pages: Query<(&SceneEditorSidebarPage, &mut ScrollPosition)>) {
    if let Some(selection) = state.pending_batch.take() {
        match VegetationPresetChange::begin_batch(&editor, &session, selection)
            .and_then(|request| show_scene(&mut presets, &mut workspace, &mut windows).map(|()| request))
        {
            Ok(request) => {
                editor.vegetation_preset_change = Some(request);
                if let Some((_, mut scroll)) = pages.iter_mut().find(|(page, _)|
                    page.0 == EditorSidebarTab::Left(EditorLeftSidebarTab::Vegetation))
                {
                    scroll.y = 0.0;
                }
            }
            Err(error) => editor.status = error,
        }
        return;
    }
    let Some(mut request) = state.locate.take() else { return; };
    let usage = &request.usage;
    if !editor.open || editor.close_requested { return; }
    if let Some(target) = &editor.pending_scene_transition {
        if target == &usage.scene { state.locate = Some(request); }
        return;
    }
    if editor.scene_transition_in_progress {
        state.locate = Some(request);
        return;
    }
    let Some(draft) = session.draft.as_ref().filter(|draft|
        draft.scene_id == usage.scene && editor.selected_scene_id.as_ref() == Some(&usage.scene)) else { return; };
    let asset = match inventory.vegetation_for_location(draft, usage.terrain.as_ref(), &assets) {
        Ok(Some(asset)) => asset,
        Ok(None) => { state.locate = Some(request); return; }
        Err(error) => { editor.status = error.into(); return; }
    };
    let revision = (session.vegetation_structure_revision, inventory.generation());
    if request.revision.replace(revision) != Some(revision) { request.cursor = 0; }
    let authoring = asset.authoring.as_ref();
    let output = authoring.is_none() && usage.legacy_output;
    let migrated = (usage.legacy_output && authoring.is_some()).then(|| migrated_author_layer_id(&usage.id));
    let id = migrated.as_deref().unwrap_or(&usage.id);
    let length = authoring.map_or_else(|| if output { asset.layers.len() } else { 0 }, |authoring| authoring.layers.len());
    let matches = |index: usize| {
        if output { asset.layers.get(index).is_some_and(|layer| layer.id == id) }
        else { authoring.and_then(|authoring| authoring.layers.get(index)).is_some_and(|layer| layer.id == id) }
    };
    // 下标只是快速提示。换图或当前顺序改变时，以现有行的稳定身份重新求位置。
    let end = (request.cursor + CHECKS_PER_FRAME).min(length);
    let index = matches(usage.index).then_some(usage.index)
        .or_else(|| (request.cursor..end).find(|index| matches(*index)));
    let Some(index) = index else {
        if end < length { request.cursor = end; state.locate = Some(request); }
        else { editor.status = "该植被图层已变化，请重新查看使用位置".into(); }
        return;
    };
    if let Err(error) = show_scene(&mut presets, &mut workspace, &mut windows) {
        editor.status = error;
        return;
    }
    sidebar.navigator = EditorNavigatorTab::SceneTree;
    if let Some((_, inspector)) = layout.focus_restore.take() { layout.inspector_visible = inspector; }
    layout.content_visible = true;
    reveal.find_object(usage.scene.clone(), SceneObjectKey::Vegetation {
        index, id: id.to_owned(), output, terrain: usage.terrain.clone(), cold: None,
    }); // 原树负责展开、滚动和触发真实行选择，冷画布也沿用同一入口。
}

fn show_scene(state: &mut VegetationPresetEditorState, workspace: &mut PresetWorkspaceState, windows: &mut Query<&mut Window, With<PrimaryWindow>>)
    -> Result<(), String> {
    if workspace.active_tab == PresetWorkspaceTab::Scene { return Ok(()); }
    commit_pending_input(state, workspace, windows)?;
    activate_tab(Some(state), workspace, PresetWorkspaceTab::Scene, windows)
}

#[derive(Clone, Component, Default)]
struct UsagePanel;
#[derive(Clone, Component, Default)]
struct UsageStatus;
#[derive(Clone, Component, Default)]
struct UsageList;
#[derive(Clone, Component, Default)]
struct UsageContent;
#[derive(Clone, Component)]
struct UsageRow(usize);
#[derive(Clone, Component)]
struct UsageSlot { check: bool, bound: Option<(u64, usize)> }
#[derive(Clone, Component, Default)]
struct UsageBatchButton;

fn present(state: Res<State>, sources: Sources, editor: Res<SceneEditorState>, sidebar: Res<SceneEditorSidebarState>,
    mut panel: Query<&mut Node, (With<UsagePanel>, Without<UsageList>, Without<UsageContent>, Without<UsageRow>, Without<UsageSlot>)>,
    mut list: Query<(&mut Node, &mut ScrollPosition), (With<UsageList>, Without<UsageContent>, Without<UsageRow>, Without<UsageSlot>)>,
    mut content: Query<&mut Node, (With<UsageContent>, Without<UsageRow>, Without<UsageSlot>)>,
    mut rows: Query<(&UsageRow, &mut Node, &Children), Without<UsageSlot>>,
    mut buttons: Query<(&mut UsageSlot, &mut Node, &mut EditorButtonClick, &UiInteraction, &mut BackgroundColor, &mut BorderColor, &Children)>,
    mut batch: Query<&mut Node, (With<UsageBatchButton>, Without<UsagePanel>, Without<UsageList>,
        Without<UsageContent>, Without<UsageRow>, Without<UsageSlot>)>,
    mut labels: Query<&mut Text>, status: Query<Entity, With<UsageStatus>>, mut shown: Local<Option<(u64, usize)>>,
) {
    let Ok(mut panel) = panel.single_mut() else { return; };
    let visible = state.open && in_library(&editor, &sidebar);
    let display = if visible { Display::Flex } else { Display::None };
    if panel.display != display { panel.display = display; }
    if !visible { return; }
    let preset = sources.selected(&editor);
    let published = state.result.as_ref().filter(|_| state.key == sources.key(&editor, state.disk_revision));
    let result = published.and_then(|result| result.as_ref().ok());
    let count = result.map_or(0, |result| result.usages.len());
    let selected = if result.is_some() { state.checked.len() } else { 0 };
    if let Ok(mut node) = batch.single_mut() {
        let display = if selected > 0 { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    if let Ok(entity) = status.single() && let Ok(mut text) = labels.get_mut(entity) {
        let message = match (preset, published) {
            (None, _) => "请先选中库中已保存的植被预设".into(),
            (Some(preset), None) => format!("正在查找「{}」的使用位置…", preset.label),
            (_, Some(Err(error))) => format!("无法查看使用位置：{error}"),
            (Some(preset), Some(Ok(_))) if count == 0 => format!("「{}」未找到使用图层", preset.label),
            (Some(preset), Some(Ok(_))) => format!("「{}」的使用位置 · {count} 个图层\n勾选当前场景可编辑图层 · 已选 {selected} 个", preset.label),
        };
        text.set_if_neq(Text::new(message));
    }
    let (Ok((mut list, mut scroll)), Ok(mut content)) = (list.single_mut(), content.single_mut()) else { return; };
    let reset = shown.is_none_or(|(generation, _)| generation != state.generation);
    let identity = Some((state.generation, count));
    let start = if *shown != identity || scroll.is_changed() || list.is_added() {
        *shown = identity;
        fit_scene_object_list(count, reset, None, &mut list, &mut content, &mut scroll)
    } else { ((scroll.y / SCENE_OBJECT_ROW_PITCH).floor() as usize).saturating_sub(1) };
    for (slot, mut node, controls) in &mut rows {
        let index = start + slot.0;
        let row = result.and_then(|result| result.usages.get(index));
        let display = if row.is_some() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        let top = px(index as f32 * SCENE_OBJECT_ROW_PITCH);
        if row.is_some() && node.top != top { node.top = top; }
        for control in controls.iter() {
            let Ok((mut button, mut node, mut click, interaction, mut fill, mut border, children)) = buttons.get_mut(control)
                else { continue; };
            let bound = row.filter(|row| !button.check || can_check(row, &editor, &sources.session))
                .map(|_| (state.generation, index));
            if button.bound != bound {
                click.invalidate(); // 两个热区各自失效旧按压，滚动换绑后不能定位或勾选上一行。
                button.bound = bound;
                if !button.check && let Some(row) = row {
                    for (child, value) in children.iter().zip([&row.label, &row.location]) {
                        if let Ok(mut text) = labels.get_mut(child) { text.0.clone_from(value); }
                    }
                }
            }
            let display = if bound.is_some() { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
            if bound.is_none() { continue; }
            let checked = button.check && state.checked.contains(&index);
            if button.check && let Some(child) = children.first() && let Ok(mut text) = labels.get_mut(*child) {
                let mark = if checked { "✓" } else { "" };
                if text.as_str() != mark { text.0 = mark.into(); }
            }
            let (background, outline) = tree_row_colors(checked, false, *interaction);
            fill.set_if_neq(BackgroundColor(background));
            border.set_if_neq(outline);
        }
    }
}

fn caption(color: Color, size: f32) -> impl Scene {
    bsn! { Text::default() TextColor(color) Pickable::IGNORE
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(size) } }
}

fn row(slot: usize) -> impl Scene {
    bsn! {
        ~{UsageRow(slot)}
        Node { display: Display::None, position_type: PositionType::Absolute, left: px(0), width: percent(100), height: px(24),
            column_gap: px(3), align_items: AlignItems::Center }
        Children [
            InteractionButton ~{UsageSlot { check: true, bound: None }} ~{Name::new("勾选植被使用位置")}
            Node { display: Display::None, width: px(21), height: px(21), flex_shrink: 0.0,
                align_items: AlignItems::Center, justify_content: JustifyContent::Center,
                border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)) }
            BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::COPPER_BORDER_WEAK)
            Children [ @caption(colors::TEXT_PRIMARY, metrics::FONT_CONTROL) ]--
            InteractionButton ~{UsageSlot { check: false, bound: None }} ~{Name::new("植被预设使用位置结果")}
            Node { flex_grow: 1.0, min_width: px(0), height: percent(100),
                padding: UiRect::horizontal(px(5)), column_gap: px(6), border: UiRect::all(px(1)),
                align_items: AlignItems::Center, border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip_x() }
            BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::COPPER_BORDER_WEAK)
            Children [
                @caption(colors::TEXT_PRIMARY, metrics::FONT_CONTROL) TextLayout::no_wrap()
                Node { max_width: percent(55), flex_shrink: 0.0, overflow: Overflow::clip_x() }--
                @caption(colors::TEXT_MUTED, metrics::FONT_HINT) TextLayout::no_wrap()
                Node { min_width: px(0), overflow: Overflow::clip_x() }
            ]
        ]
    }
}

pub(super) fn panel() -> impl Scene {
    let rows: Vec<_> = (0..SCENE_OBJECT_LIST_ROWS).map(row).collect();
    bsn! {
        UsagePanel
        Node { display: Display::None, width: percent(100), flex_direction: FlexDirection::Column,
            flex_shrink: 0.0, row_gap: px(3), padding: UiRect::all(px(4)) }
        BackgroundColor(colors::PANEL_BG_SECTION)
        Children [
            UsageStatus @caption(colors::TEXT_VALUE, metrics::FONT_CONTROL)
            Node { width: percent(100), min_width: px(0) } TextLayout { linebreak: LineBreak::WordOrCharacter }--
            UsageList SceneObjectListScroll RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
            Node { display: Display::None, width: percent(100), overflow: Overflow::scroll_y(), flex_shrink: 0.0 }
            Children [UsageContent Node { width: percent(100), flex_shrink: 0.0 } Children [{rows}]]--
            UsageBatchButton
            Node { display: Display::None, width: percent(100), flex_shrink: 0.0 }
            Children [ @super::scene::preset_button("批量更换预设", PresetEditorAction::BatchChangeUsages) ]
        ]
    }
}

#[cfg(feature = "validation")]
pub(crate) fn usage_list_open(world: &World) -> bool {
    world.resource::<State>().open
}

#[cfg(feature = "validation")]
pub(crate) fn usage_checked_count(world: &World) -> usize {
    world.resource::<State>().checked.len()
}

#[cfg(feature = "validation")]
pub(crate) fn usage_probe(world: &mut World, preset: &str, layer: Option<(&str, bool)>)
    -> Result<Option<(Vec<String>, Option<Entity>)>, String> {
    let state = world.resource::<State>();
    if state.key.as_ref().is_none_or(|key| key.preset != preset) { return Ok(None); }
    let Some(result) = &state.result else { return Ok(None); };
    let result = result.as_ref().map_err(String::clone)?;
    let rows = result.usages.iter().map(|row| format!("{}/{}/{}", row.scene,
        row.terrain.as_ref().map_or("root", |terrain| terrain.as_str()), row.id)).collect();
    let generation = state.generation;
    let bound = layer.and_then(|(layer, check)| result.usages.iter().position(|row| row.id == layer)
        .map(|index| ((generation, index), check)));
    let entity = bound.and_then(|(bound, check)| crate::ui::file_manager_validation::visible(world,
        |slot: &UsageSlot| slot.check == check && slot.bound == Some(bound)));
    Ok(Some((rows, entity)))
}
