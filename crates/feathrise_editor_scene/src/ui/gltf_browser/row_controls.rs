//! 场景树摆放和逻辑组的小箭头与行内开关，共用可见行的身份校验。

use super::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, MainSceneGlbRow, SceneEditorGltfBrowserRow, systems::main_glb_draft};
use crate::{
    authoring::{EditorAuthoringSession, placement_deletion::PlacementDeletionIdentity, placement_participation},
    resources::SceneEditorState,
    ui::{
        scene_objects::{SceneObjectState, effective_metadata},
        scene_sidebar::{
            TreeRowToggle, load_tree_branch_images, load_tree_toggle_images, sync_tree_branch_icon, sync_tree_toggle_icon,
            tree_branch_fill, tree_toggle_colors,
        },
        tooltips::{EditorTooltipTarget, TooltipAction},
        theme as colors,
    },
};
use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
use feathrise_scene_content::ScenePlacementRecord;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BranchTarget {
    MainGlb,
    Entry(usize),
}

#[derive(Clone)]
struct RowBinding {
    document: PlacementDeletionIdentity,
    revision: u64,
    entries_revision: u64,
    target: BranchTarget,
}

impl RowBinding {
    fn matches(&self, session: &EditorAuthoringSession, row: &SceneEditorGltfBrowserRow, target: BranchTarget) -> bool {
        self.document.matches(&session.placement_deletions) && self.revision == session.revision
            && self.entries_revision == row.entries_revision && self.target == target
    }

    fn sync(
        binding: &mut Option<Self>, session: &EditorAuthoringSession, row: &SceneEditorGltfBrowserRow,
        target: Option<BranchTarget>, click: Option<&mut EditorButtonClick>,
    ) {
        let unchanged = match (&*binding, target) {
            (Some(binding), Some(target)) => binding.matches(session, row, target),
            (None, None) => true,
            _ => false,
        };
        if unchanged { return; }
        *binding = target.map(|target| Self {
            document: session.placement_deletions.identity(),
            revision: session.revision, entries_revision: row.entries_revision, target,
        }); // 同场景重开或虚拟行换绑后，旧按压不得落在新对象。
        if let Some(click) = click { click.invalidate(); }
    }
}

fn published_index(
    browser: &EditorGltfBrowserState, session: &EditorAuthoringSession, row: &SceneEditorGltfBrowserRow,
) -> Option<usize> {
    let draft = session.draft.as_ref()?;
    if !browser.placement_index_ready(session.placement_structure_revision)
        || browser.entries_build.is_some()
        || browser.observation.scene_objects_revision != session.scene_objects_revision
        || browser.observation.draft_scene_id.as_deref() != Some(draft.scene_id.as_str())
        || row.entries_revision != browser.published_entries_revision
    {
        return None;
    }
    row.entry_index
}

#[derive(Clone, Component)]
pub(crate) struct PlacementTreeToggle {
    pub(crate) kind: TreeRowToggle,
    binding: Option<RowBinding>,
    asset_binding: Option<(u64, usize)>,
}

/// 独立小箭头复用虚拟行的释放身份校验。
#[derive(Component, Clone, Default)]
pub(crate) struct PlacementTreeExpander(Option<RowBinding>);

impl PlacementTreeExpander {
    pub(super) fn target(
        &self, editor: &SceneEditorState, browser: &EditorGltfBrowserState,
        session: &EditorAuthoringSession, row: &SceneEditorGltfBrowserRow,
    ) -> Option<BranchTarget> {
        let target = if row.main_glb == Some(MainSceneGlbRow::File) {
            main_glb_draft(editor, session)?;
            BranchTarget::MainGlb
        } else {
            BranchTarget::Entry(published_index(browser, session, row)?)
        };
        self.0.as_ref()?.matches(session, row, target).then_some(target)
    }
}

impl PlacementTreeToggle {
    pub(super) fn new(kind: TreeRowToggle) -> Self {
        Self { kind, binding: None, asset_binding: None }
    }

    pub(crate) fn target<'a>(
        &self, browser: &'a EditorGltfBrowserState, session: &EditorAuthoringSession,
        row: &SceneEditorGltfBrowserRow,
    ) -> Option<&'a EditorGltfBrowserEntryKind> {
        let index = published_index(browser, session, row)?;
        if !self.binding.as_ref()?.matches(session, row, BranchTarget::Entry(index)) { return None; }
        Some(&browser.entries.get(index)?.kind)
    }
}

/// 图标状态和释放共用同一摆放身份，草稿与接管后的对象都走原管理事务。
pub(crate) fn placement_toggle_record<'a>(
    browser: &EditorGltfBrowserState, session: &'a EditorAuthoringSession, kind: &EditorGltfBrowserEntryKind,
) -> Option<(usize, &'a ScenePlacementRecord)> {
    let placement_id = match kind {
        EditorGltfBrowserEntryKind::Placement { placement_id, .. } => placement_id.as_str(),
        EditorGltfBrowserEntryKind::FileContent(row) if row.builtin.is_some() => row.main_placement_id(browser)?,
        _ => return None,
    };
    let index = browser.placement_record_index(placement_id, session.placement_structure_revision)?;
    let record = session.draft.as_ref()?.placements.placements.get(index)?;
    (record.id == placement_id).then_some((index, record))
}

pub(crate) fn sync(
    mut commands: Commands,
    browser: Res<EditorGltfBrowserState>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    objects: Res<SceneObjectState>,
    server: Res<AssetServer>,
    (asset, preview, asset_eyes, root_eyes): (crate::ui::asset_preview::gltf_tree::TreeView,
        Option<Res<crate::ui::asset_preview::AssetPreviewState>>,
        Option<Res<crate::ui::asset_preview::tree_eyes::AssetTreeEyes>>, Option<Res<super::TreeEyePress>>),
    mut images: Local<Option<[Handle<Image>; 6]>>,
    mut arrow_images: Local<Option<[Handle<Image>; 2]>>,
    rows: Query<(&SceneEditorGltfBrowserRow, Option<&crate::ui::asset_preview::gltf_tree::Slot>, Has<super::SceneTreeRootRow>)>,
    mut buttons: Query<(
        Entity, &ChildOf, &Children, &mut PlacementTreeToggle, &mut Node,
        Option<&mut EditorButtonClick>, &UiInteraction, Has<InteractionDisabled>,
        &mut BackgroundColor, &mut BorderColor, Option<&mut EditorTooltipTarget>,
    ), Without<PlacementTreeExpander>>,
    mut expanders: Query<(
        Entity, &ChildOf, &Children, &mut PlacementTreeExpander, Option<&mut EditorButtonClick>,
        &UiInteraction, Has<InteractionDisabled>, &mut BackgroundColor, &mut Visibility,
        Option<&mut crate::ui::asset_preview::gltf_tree::Branch>,
    ), Without<PlacementTreeToggle>>,
    mut icons: Query<&mut ImageNode>,
) {
    let images = images.get_or_insert_with(|| load_tree_toggle_images(&server));
    let ready = editor.open && !editor.close_requested && !editor.new_scene_dialog_open
        && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none()
        && !editor.unsaved_changes_confirmation_open() && !session.saving && objects.accepts_commands()
        && session.draft.as_ref().is_some_and(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id));
    for (entity, parent, children, mut toggle, mut node, mut click, interaction, disabled, mut fill, mut border, tooltip) in &mut buttons {
        let Ok((row, slot, root)) = rows.get(parent.parent()) else { continue; };
        let kind = row.entry_index.and_then(|index| browser.entries.get(index)).map(|entry| &entry.kind);
        let asset_open = asset.path().is_some();
        let asset_state = if asset_open && toggle.kind == TreeRowToggle::Visibility {
            asset_eyes.as_deref().zip(preview.as_deref()).and_then(|(eyes, preview)| {
                let (revision, raw, ..) = slot?.bound?;
                if revision != asset.revision() { return None; }
                if root { eyes.root_state(&asset, preview) }
                else { eyes.row_state(&asset, preview, raw).map(|visible| (visible, false)) }
            })
        } else { None };
        let scene_root = (!asset_open && root && toggle.kind == TreeRowToggle::Visibility)
            .then(|| session.draft.as_ref()).flatten();
        let record = kind.and_then(|kind| placement_toggle_record(&browser, &session, kind)).map(|(_, record)| record);
        let show = if asset_open { root && toggle.kind == TreeRowToggle::Visibility || asset_state.is_some() }
            else { scene_root.is_some() || record.is_some()
                || matches!(kind, Some(EditorGltfBrowserEntryKind::Placement { .. } | EditorGltfBrowserEntryKind::Group { first_member: Some(_), .. })) };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        let metadata = record.map(|record| effective_metadata(Some(&objects), &session, record));
        let (active, mixed, locked) = match kind {
            _ if asset_open => asset_state.map_or((false, false, false), |(active, mixed)| (active, mixed, false)),
            _ if scene_root.is_some() => {
                let hidden = scene_root.zip(root_eyes.as_deref()).is_some_and(|(draft, eyes)| eyes.suppressed(&draft.scene_id));
                (!hidden, false, false)
            }
            Some(EditorGltfBrowserEntryKind::Group { count, toggles, .. }) => {
                let on = match toggle.kind {
                    TreeRowToggle::Participation => toggles.participating,
                    TreeRowToggle::Visibility => toggles.visible,
                    TreeRowToggle::Lock => toggles.locked,
                };
                (on > 0, on > 0 && on < *count, toggles.locked > 0)
            }
            _ => (metadata.is_some_and(|metadata| match toggle.kind {
                TreeRowToggle::Participation => placement_participation::participates(metadata),
                TreeRowToggle::Visibility => !metadata.hidden,
                TreeRowToggle::Lock => metadata.locked,
            }), false, metadata.is_some_and(|metadata| metadata.locked)),
        };
        let target = if show && ready && !asset_open {
            if scene_root.is_some() { Some(BranchTarget::MainGlb) }
            else if record.is_some() || matches!(kind, Some(EditorGltfBrowserEntryKind::Group { .. })) {
                published_index(&browser, &session, row).map(BranchTarget::Entry)
            } else { None }
        } else { None };
        RowBinding::sync(&mut toggle.binding, &session, row, target, click.as_deref_mut());
        let asset_binding = asset_state.and_then(|_| slot?.bound.map(|(rev, raw, ..)| (rev, raw)));
        if toggle.asset_binding != asset_binding {
            toggle.asset_binding = asset_binding;
            if let Some(mut click) = click { click.invalidate(); }
        }
        let available = asset_binding.is_some() || target.is_some()
            && (toggle.kind != TreeRowToggle::Participation || placement_participation::available() && !locked);
        if available == disabled {
            let mut entity = commands.entity(entity);
            if available { entity.remove::<InteractionDisabled>(); }
            else { entity.insert(InteractionDisabled); }
        }
        // 下划线与提示共同区分混合状态，仍保留每个开关对应的图标。
        let edge = UiRect::bottom(px(if mixed { 2 } else { 0 }));
        if node.border != edge { node.border = edge; }
        let (color, mut outline) = tree_toggle_colors(available, active && !mixed, *interaction);
        if mixed { outline = BorderColor::all(colors::TEXT_ACCENT); }
        fill.set_if_neq(color);
        border.set_if_neq(outline);
        if let Some(mut tooltip) = tooltip {
            let action = if mixed { TooltipAction::SceneTreeMixed(toggle.kind) } else { toggle.kind.tooltip() };
            if tooltip.0 != action { tooltip.0 = action; }
        }
        if let Some(icon) = children.first() && let Ok(mut image) = icons.get_mut(*icon) {
            sync_tree_toggle_icon(toggle.kind, active, images, &mut image);
        }
    }

    let main_glb = main_glb_draft(&editor, &session);
    let arrow_images = arrow_images.get_or_insert_with(|| load_tree_branch_images(&server));
    for (entity, parent, children, mut expander, mut click, interaction, disabled, mut fill, mut visibility, mut asset_branch) in &mut expanders {
        let Ok((row, slot, root)) = rows.get(parent.parent()) else { continue; };
        let entry = row.entry_index.and_then(|index| browser.entries.get(index));
        let (scene_collapsed, target) = match (row.main_glb.as_ref(), entry.map(|entry| &entry.kind)) {
            (Some(MainSceneGlbRow::File), _) => (
                main_glb.map(|draft| browser.collapsed_main_glb.as_ref() == Some(&draft.scene_id)),
                main_glb.map(|_| BranchTarget::MainGlb),
            ),
            (_, Some(EditorGltfBrowserEntryKind::Group { collapsed, expandable: true, .. })) =>
                (Some(*collapsed), published_index(&browser, &session, row).map(BranchTarget::Entry)),
            (_, Some(EditorGltfBrowserEntryKind::FileContent(file))) if file.collapsed.is_some() =>
                (file.collapsed, published_index(&browser, &session, row).map(BranchTarget::Entry)),
            (_, Some(EditorGltfBrowserEntryKind::Placement { collapsed, expandable: true, placement_id, .. })) => {
                let target = browser.placement_asset_paths.contains_key(placement_id)
                    .then(|| published_index(&browser, &session, row)).flatten().map(BranchTarget::Entry);
                (Some(*collapsed), target)
            }
            _ => (None, None),
        };
        let asset_target = asset.path().and_then(|_| {
            let raw = slot.and_then(|slot| slot.bound)
                .filter(|(revision, _, _, _)| *revision == asset.revision()).map(|(_, raw, _, _)| raw);
            asset.branch(raw, root)
        });
        let target = target.filter(|_| ready && asset.path().is_none());
        RowBinding::sync(&mut expander.0, &session, row, target, click.as_deref_mut());
        let binding = asset_target.map(|(_, binding)| binding);
        if let Some(branch) = asset_branch.as_deref_mut() && branch.bound != binding {
            branch.bound = binding;
            if let Some(click) = click.as_deref_mut() { click.invalidate(); }
        }
        let collapsed = if asset.path().is_some() { asset_target.map(|(collapsed, _)| collapsed) } else { scene_collapsed };
        let available = target.is_some() || binding.is_some();
        if available == disabled {
            let mut entity = commands.entity(entity);
            if available {
                // 展开区包含类型图标，父行仍参与右键和拖放命中。
                entity.remove::<InteractionDisabled>().insert((
                    Pickable { should_block_lower: false, is_hoverable: true },
                    EditorTooltipTarget(TooltipAction::SceneTreeBranch),
                ));
            } else {
                entity.remove::<EditorTooltipTarget>().insert((InteractionDisabled, Pickable::IGNORE));
            }
        }
        fill.set_if_neq(tree_branch_fill(available, *interaction));
        // 叶行保留同级图标的对齐位置，箭头槽只在分支行绘制和接收点击。
        visibility.set_if_neq(if collapsed.is_some() { Visibility::Inherited } else { Visibility::Hidden });
        if let Some(collapsed) = collapsed && let Some(icon) = children.first()
            && let Ok(mut image) = icons.get_mut(*icon)
        {
            sync_tree_branch_icon(collapsed, available, arrow_images, &mut image);
        }
    }
}
