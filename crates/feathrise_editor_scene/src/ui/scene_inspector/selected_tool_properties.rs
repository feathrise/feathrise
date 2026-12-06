//! 空气墙属性固定在检查器，地表与传送沿用各自已有的单一表单。

use bevy::prelude::*;
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::{SceneSurfaceLayer, SurfacePresetRegistry};

use super::{components::{SelectedToolProperties, SelectedToolPropertiesHost}, types::SelectedToolPropertiesKind};
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::{
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
    viewport::{LayerCandidateState, LayerTarget},
};

enum SelectedProperties<'a> {
    Surface(&'a SceneSurfaceLayer),
    Portal,
    Boundary,
}

impl SelectedProperties<'_> {
    fn kind(&self) -> SelectedToolPropertiesKind {
        match self {
            Self::Surface(_) => SelectedToolPropertiesKind::Surface,
            Self::Portal => SelectedToolPropertiesKind::Portal,
            Self::Boundary => SelectedToolPropertiesKind::Boundary,
        }
    }
}

#[derive(Component, Clone, Default)]
pub(crate) struct SelectedSurfacePreset {
    // 只保存画面已绑定的作者修订、正式选择修订和目录规范 ID。
    bound: Option<((u64, u64), String)>,
}

impl SelectedSurfacePreset {
    pub(crate) fn verified_id(
        &self,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
        selection: &LayerCandidateState,
        registry: &SurfacePresetRegistry,
    ) -> Option<&str> {
        let (revisions, id) = self.bound.as_ref()?;
        if editor.close_requested || editor.new_scene_dialog_open
            || *revisions != (session.revision, selection.selection_revision)
        {
            return None;
        }
        // 松手时重验当前场景、活动画布、稳定层 ID 及实际引用，拒绝刷新前的旧边沿。
        let SelectedProperties::Surface(layer) = selected_properties(editor, session, selection)? else {
            return None;
        };
        (registry.resolve(&layer.preset_id)?.id == *id).then_some(id.as_str())
    }
}

/// 只核对已采用选择的单一下标与稳定ID，不为显隐扫描场景或把旧画布身份借给新场景。
fn selected_properties<'a>(
    editor: &SceneEditorState,
    session: &'a EditorAuthoringSession,
    selection: &LayerCandidateState,
) -> Option<SelectedProperties<'a>> {
    let draft = session.draft.as_ref().filter(|draft| {
        editor.open && !editor.scene_transition_in_progress
            && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)
    })?;
    let index = selection.selected_author_index?;
    if !selection.selected_matches_session(session) { return None; }
    match selection.selected.as_ref()? {
        LayerTarget::Surface(id) if selection.author_canvas_matches(draft) =>
            draft.surface.as_ref()?.layers.get(index)
                .filter(|layer| layer.id == *id).map(SelectedProperties::Surface),
        LayerTarget::Portal(id) if draft.portals.portals.get(index)?.id == *id =>
            Some(SelectedProperties::Portal),
        LayerTarget::Boundary(_) if crate::authoring::boundary::confirmed_path(editor, session, selection).is_some() =>
            Some(SelectedProperties::Boundary),
        _ => None,
    }
}

/// 在正式点选/作者采用之后运行；工具页重新打开、清选或切换场景时，原表单回到各自工具宿主。
pub(crate) fn sync_selected_tool_properties(
    mut commands: Commands,
    editor: Option<Res<SceneEditorState>>,
    session: Option<Res<EditorAuthoringSession>>,
    selection: Option<Res<LayerCandidateState>>,
    sidebar: Option<Res<SceneEditorSidebarState>>,
    workspace: Option<Res<VegetationPresetEditorState>>,
    registry: Option<Res<SurfacePresetRegistry>>,
    mut hosts: Query<(Entity, &mut Node), (With<SelectedToolPropertiesHost>, Without<SelectedToolProperties>)>,
    mut forms: Query<(Entity, &mut SelectedToolProperties, &ChildOf, &mut Node), Without<SelectedToolPropertiesHost>>,
    mut preset_rows: Query<(&mut SelectedSurfacePreset, &mut Node, &Children),
        (Without<SelectedToolProperties>, Without<SelectedToolPropertiesHost>)>,
    mut row_children: Query<(Option<&mut EditorButtonClick>, Option<&mut Text>)>,
) {
    let Ok((host, mut host_node)) = hosts.single_mut() else { return; };
    let selected = editor.as_deref().zip(session.as_deref()).zip(selection.as_deref())
        .and_then(|((editor, session), selection)| {
            (sidebar.as_deref()?.right == EditorRightSidebarTab::Scene).then_some(())?;
            Some((selected_properties(editor, session, selection)?, (session.revision, selection.selection_revision)))
        });
    let kind = selected.as_ref().map(|(target, _)| target.kind());
    let mut mounted = false;
    for (entity, mut form, parent, mut node) in &mut forms {
        let home = if let Some(home) = form.home { home } else {
            let home = parent.parent(); form.home = Some(home); home
        };
        let show = kind == Some(form.kind);
        if form.in_inspector != show { form.in_inspector = show; }
        if home == host {
            // 其它作者表单也可使用这个宿主，固定的空气墙属性需要单独隐藏。
            let display = if show { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
        }
        let target = if show { host } else { home };
        if parent.parent() != target {
            commands.entity(entity).insert(ChildOf(target));
        }
        if show {
            mounted = true;
            if node.display != Display::Flex { node.display = Display::Flex; }
            // 原工具页的折叠祖先不再决定所选对象属性的显隐。
        }
    }
    let display = if mounted { Display::Flex } else { Display::None };
    if host_node.display != display { host_node.display = display; }

    let preset = selected.and_then(|(target, revisions)| {
        let SelectedProperties::Surface(layer) = target else { return None; };
        (mounted && workspace.as_ref().is_none_or(|workspace| workspace.active_tab == PresetWorkspaceTab::Scene))
            .then_some(())?;
        registry.as_deref()?.resolve(&layer.preset_id).map(|preset| (revisions, preset))
    });
    for (mut row, mut node, children) in &mut preset_rows {
        let target = preset.map(|(revisions, preset)| (revisions, preset.id.as_str()));
        let rebound = row.bound.as_ref().map(|(revisions, id)| (*revisions, id.as_str())) != target;
        if rebound {
            row.bound = target.map(|(revisions, id)| (revisions, id.to_owned()));
        }
        let display = if preset.is_some() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        for child in children.iter() {
            let Ok((click, text)) = row_children.get_mut(child) else { continue; };
            if rebound && let Some(mut click) = click {
                click.invalidate(); // 已按下的按钮不能在图层或目录目标换绑后补开标签。
            }
            if let (Some(mut text), Some((_, preset))) = (text, preset) && text.0 != preset.label {
                text.0.clone_from(&preset.label);
            }
        }
    }
}

#[cfg(test)]
#[path = "selected_tool_properties_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) use tests::{set_selected_tool_properties_fixture, install_selected_tool_properties_snapshot_presentation};
