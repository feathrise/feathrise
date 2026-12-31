//! 单个场景摆放的来源。只在真实选区变更时改绑，换源由作者事务复核并提交。
use crate::{
    authoring::{EditorAuthoringSession, blender_mesh::{PlacementCopyAction, PlacementCopyPhase as Phase, PlacementCopyState, can_preview}},
    resources::SceneEditorState,
    ui::{asset_preview::{DocumentState, OpenAssetReferences}, gltf_browser::EditorGltfBrowserState,
        placement_transform::{property_button, property_button_visual}, scene::FONT_PATH, theme},
    viewport::{LayerCandidateState, LayerTarget, multi_select::PlacementSelectionSet},
};
use bevy::{prelude::*, text::{FontSourceTemplate, LineBreak}};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, localization::EditorLocale};

#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InstanceAction { References, Preview, Confirm, Cancel, Previous, Next }

#[derive(Component, Clone, Default)]
pub(crate) struct Host;
#[derive(Component, Clone, Default)]
pub(crate) struct Summary;

pub(super) fn section() -> impl Scene {
    use InstanceAction::*;
    bsn! {
        Host
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column, row_gap: px(4) }
        Children [
            Summary ~{Name::new("placement-copy-summary")} Text("") TextLayout { linebreak: LineBreak::WordOrCharacter }
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(12) }
                TextColor(theme::TEXT_PRIMARY) Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }--
            Node { width: percent(100), flex_wrap: FlexWrap::Wrap, row_gap: px(4), column_gap: px(4), flex_shrink: 0.0 }
                Children [
                    @property_button("查看引用", References, 118.)--
                    @property_button("只改当前摆放", Preview, 118.)--
                    @property_button("上一项", Previous, 90.)--
                    @property_button("下一项", Next, 90.)--
                    @property_button("创建并换用副本", Confirm, 118.)--
                    @property_button("取消", Cancel, 76.)
                ]
        ]
    }
}

/// 入口和后台采用使用同一判据。树上文件后代、网格和未展开完成的多选都不具有整件换源资格。
pub(crate) fn single_placement<'a>(
    browser: &'a EditorGltfBrowserState,
    session: &EditorAuthoringSession,
    multi: Option<&PlacementSelectionSet>,
) -> Option<&'a str> {
    let id = browser.transform_placement_id()?;
    let draft = session.draft.as_ref()?;
    if browser.selection.is_some() || browser.selected_group.is_some()
        || browser.selected_author_category(&draft.scene_id).is_some()
        || browser.selected_tree_clip().is_some()
        || multi.is_some_and(|set| set.box_busy() || set.members.len() > 1
            || set.members.first().is_some_and(|m| !set.ready_for(session) || m.id != id)) {
        return None;
    }
    let index = browser.placement_record_index(id, session.placement_structure_revision)?;
    draft.placements.placements.get(index).filter(|p| p.id == id && p.editor.selectable()
        && can_preview(draft, p)).map(|_| id)
}

#[derive(Default)]
pub(crate) struct Panel {
    target: Option<(feathrise_scene_content::SceneId, String, u64, u64, Phase)>,
    document: Option<std::sync::Arc<()>>,
    source: String,
    user: usize,
    cursor: usize,
    placements: Vec<usize>,
}

pub(crate) fn sync_instance(
    editor: Res<SceneEditorState>,
    browser: Res<EditorGltfBrowserState>,
    session: Res<EditorAuthoringSession>,
    selection: Option<Res<PlacementSelectionSet>>,
    layers: Option<Res<LayerCandidateState>>,
    mesh: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    sidebar: Option<Res<crate::ui::sidebars::SceneEditorSidebarState>>,
    copy: Res<PlacementCopyState>,
    mut actions: MessageWriter<PlacementCopyAction>,
    mut search: Option<ResMut<Messages<OpenAssetReferences>>>,
    (documents, scenes): (Option<Res<DocumentState>>, Option<Res<crate::ui::scene_documents::SceneDocuments>>),
    locale: Option<Res<EditorLocale>>,
    mut panel: Local<Panel>,
    mut hosts: Query<&mut Node, (With<Host>, Without<InstanceAction>)>,
    mut labels: Query<&mut Text, With<Summary>>,
    mut buttons: Query<(&InstanceAction, &mut Node, &mut EditorButtonClick, &UiInteraction, &mut BackgroundColor, &mut BorderColor)>,
) {
    use InstanceAction::*;
    let Ok(mut host) = hosts.single_mut() else { return };
    let selected = single_placement(&browser, &session, selection.as_deref()).filter(|id| {
        editor.open && !editor.close_requested && !editor.scene_transition_in_progress
            && editor.pending_scene_transition.is_none()
            && !mesh.as_ref().is_some_and(|m| m.active())
            && !sidebar.as_ref().is_some_and(|s| s.right == crate::ui::sidebars::EditorRightSidebarTab::Assets)
            && layers.as_ref().and_then(|state| state.selected.as_ref())
                .is_none_or(|target| matches!(target, LayerTarget::Placement(found) if found == *id))
            && session.draft.as_ref().is_some_and(|d| Some(&d.scene_id) == editor.selected_scene_id.as_ref())
    });
    let Some(id) = selected else {
        if host.display != Display::None { host.display = Display::None; }
        panel.target = None;
        panel.document = None;
        return;
    };
    let draft = session.draft.as_ref().unwrap();
    let index = browser.placement_record_index(id, session.placement_structure_revision).unwrap();
    let record = &draft.placements.placements[index];
    let phase = copy.visible_phase(&session, record, scenes.as_deref());
    let ready = phase == Phase::Ready;
    let revision = selection.as_ref().map_or(0, |s| s.revision);
    // 重开同名文档可能复用文档内的 ID 和修订。旧按钮的按下不能授权新文档的松开。
    let document = scenes.as_ref().and_then(|docs| docs.sessions.identity(&draft.scene_id));
    let rebound = panel.target.as_ref().is_none_or(|(scene, old, rev, select, step)| {
        scene != &draft.scene_id || old != id || *rev != session.revision || *select != revision || *step != phase
            || record.asset_path != panel.source
            || !crate::authoring::blender_mesh::same_identity(panel.document.as_ref(), document)
    });
    if rebound {
        panel.source.clone_from(&record.asset_path);
        panel.document = document.cloned();
        panel.target = Some((draft.scene_id.clone(), id.to_owned(), session.revision, revision, phase));
        panel.user = 0;
        panel.cursor = 0;
        panel.placements.clear();
    }
    let mut refresh = rebound || copy.is_changed() || host.display != Display::Flex
        || locale.as_ref().is_some_and(|l| l.is_changed());
    // 只在明确预览后读取当前草稿，每帧沿用树的记录和字符串预算。工程范围由已有引用页查询。
    let records = &draft.placements.placements;
    if ready && panel.cursor < records.len() {
        use crate::ui::gltf_browser::{MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME, MAX_GLTF_SIGNATURE_STRING_BYTES_PER_FRAME};
        let mut bytes = 0;
        for (slot, row) in records.iter().enumerate().skip(panel.cursor).take(MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME) {
            bytes += row.asset_path.len();
            if crate::authoring::blender_mesh::matches_path(&row.asset_path, &record.asset_path) {
                panel.placements.push(slot);
            }
            panel.cursor += 1;
            if bytes >= MAX_GLTF_SIGNATURE_STRING_BYTES_PER_FRAME { break; }
        }
        refresh |= panel.cursor == records.len();
    }
    let complete = ready && panel.cursor == records.len();
    let pages = panel.placements.len().max(copy.shared.len());
    if host.display != Display::Flex { host.display = Display::Flex; }
    for (&action, mut node, mut click, interaction, mut bg, mut border) in &mut buttons {
        let visible = match action {
            References => !ready && !copy.busy() && documents.is_some() && search.is_some(),
            Preview => !ready && !copy.busy() && !session.saving,
            Confirm => complete && copy.can_confirm() && !session.saving,
            Cancel => phase != Phase::Idle && copy.can_cancel(),
            Previous | Next => complete && pages > 1,
        };
        let display = if visible { Display::Flex } else { Display::None };
        if rebound || node.display != display {
            click.invalidate();
            node.display = display;
        }
        if !visible { continue; }
        let (color, edge) = property_button_visual(*interaction, false);
        bg.set_if_neq(color);
        border.set_if_neq(edge);
        if !click.is_clicked() || editor.new_scene_dialog_open { continue; }
        match action {
            References => {
                if let (Some(files), Some(search)) = (&documents, search.as_deref_mut()) {
                    // 摆放的子目标另存于 asset_target。文件名中的 # 是实体路径的一部分。
                    search.write(OpenAssetReferences { root: files.asset_root().to_owned(),
                        path: record.asset_path.clone() });
                }
            }
            Preview => { actions.write(PlacementCopyAction::Preview { scene_id: draft.scene_id.clone(), placement_id: id.into() }); }
            Confirm => { actions.write(PlacementCopyAction::Confirm); }
            Cancel => { actions.write(PlacementCopyAction::Cancel); }
            Previous | Next => {
                panel.user = (panel.user + if action == Next { 1 } else { pages - 1 }) % pages;
                refresh = true;
            }
        }
    }
    if !refresh { return; }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let mut text = record.asset_path.clone();
    text.push('\n');
    match phase {
        Phase::Ready => {
            text.push_str(&format!("{}\n{}", locale.format("placement.copy.destination", &[("file", copy.destination.clone())]),
                locale.text("placement.copy.scope")));
            if !complete {
                text.push('\n');
                text.push_str(locale.text("placement.copy.checking"));
            } else if let Some(&slot) = panel.placements.get(panel.user) {
                let user = &records[slot];
                let name = if user.editor.name.is_empty() || user.editor.name == user.id {
                    user.id.clone()
                } else {
                    format!("{} ({})", user.editor.name, user.id)
                };
                text.push('\n');
                text.push_str(&locale.format("placement.copy.users", &[("index", (panel.user + 1).to_string()),
                    ("count", panel.placements.len().to_string()), ("name", name)]));
            }
            if let Some(file) = copy.shared.get(panel.user) {
                text.push('\n');
                text.push_str(&locale.format("placement.copy.link", &[("index", (panel.user + 1).to_string()),
                    ("count", copy.shared.len().to_string()), ("file", file.clone())]));
            }
        }
        Phase::Idle => text.push_str(locale.text("placement.copy.range")),
        Phase::Checking => text.push_str(locale.text("placement.copy.checking")),
        Phase::Writing => text.push_str(locale.text("placement.copy.writing")),
        Phase::Loading => text.push_str(locale.text("placement.copy.loading")),
        Phase::Applied => text.push_str(locale.text("placement.copy.done")),
        Phase::Failed | Phase::Cancelled => text.push_str(&locale.editor_notice(&copy.notice())),
    }
    if let Ok(mut label) = labels.single_mut() { label.set_if_neq(Text(text)); }
}

#[test]
fn placement_copy_references_keep_hash_in_filename_and_reject_clicks_from_the_old_source() {
    let (mut app, _, _) = crate::viewport::placement_move::interaction_tests::app();
    app.init_resource::<PlacementCopyState>().init_resource::<DocumentState>()
        .add_message::<PlacementCopyAction>().add_message::<OpenAssetReferences>();
    let world = app.world_mut();
    world.spawn((Host, Node::default()));
    let button = world.spawn((InstanceAction::References, Node::default(), EditorButtonClick::default(),
        UiInteraction::Pressed, BackgroundColor::default(), BorderColor::default())).id();
    let mut schedule = Schedule::default();
    schedule.add_systems(sync_instance);
    schedule.run(world);

    let path = "doors/east#wing.glb";
    world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap()
        .placements.placements[0].asset_path = path.into();
    world.entity_mut(button).insert(EditorButtonClick::triggered());
    schedule.run(world);
    assert!(world.resource::<Messages<OpenAssetReferences>>().is_empty());
    world.entity_mut(button).insert(EditorButtonClick::triggered());
    schedule.run(world);
    let mut messages = world.resource_mut::<Messages<OpenAssetReferences>>();
    let mut requests = messages.drain();
    assert_eq!(requests.next().unwrap().path, path);
    assert!(requests.next().is_none());
}
