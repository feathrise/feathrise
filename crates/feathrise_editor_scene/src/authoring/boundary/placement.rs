//! 空气墙的逐点放置。完成前的点独立于可保存的作者场景。
use super::{helpers::validate_path_geometry, path_history::commit_path_change};
use crate::{authoring::EditorAuthoringSession, resources::{SceneCursorHit, SceneEditorState}};
use bevy::prelude::*;
use feathrise_scene_content::{
    SCENE_SCHEMA_VERSION, SceneBoundariesAsset, SceneBoundaryPath, SceneBoundaryRole, SceneId,
};

pub(crate) struct BoundarySketch {
    pub scene: SceneId,
    pub revision: u64,
    pub path: SceneBoundaryPath,
    pub original: Option<SceneBoundaryPath>,
}

impl BoundarySketch {
    pub fn new(
        session: &EditorAuthoringSession,
        path: SceneBoundaryPath,
        existing: bool,
    ) -> Self {
        let original = existing.then(|| path.clone());
        let mut path = path;
        path.points.clear();
        path.surface = None;
        path.closed = false;
        Self {
            scene: session.draft.as_ref().unwrap().scene_id.clone(),
            revision: session.boundary_revision,
            path,
            original,
        }
    }

    /// 待放置行没有正式路径，只接受仍属于这次放置的树行身份。
    pub(crate) fn matches_pending_row(
        &self,
        target: &crate::ui::scene_context_menu::SceneObjectTarget,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
    ) -> bool {
        use crate::ui::scene_context_menu::SceneObjectKey;
        let Some(draft) = session.draft.as_ref() else { return false; };
        let index = draft.boundaries.as_ref().map_or(0, |doc| doc.paths.len());
        self.original.is_none() && self.revision == session.boundary_revision
            && target.revision == session.revision && self.scene == draft.scene_id
            && target.scene_id == self.scene && editor.selected_scene_id.as_ref() == Some(&self.scene)
            && super::helpers::placing(editor, None)
            && session.selected_boundary_path.as_ref().is_some_and(|(scene, id)| {
                *scene == self.scene && *id == self.path.id
            })
            && matches!(&target.key, SceneObjectKey::Boundary { index: slot, id }
                if *slot == index && *id == self.path.id)
    }

    pub fn hint(&self) -> &'static str {
        match self.path.points.len() {
            0 => "点击空气墙起点",
            _ if self.can_finish() => "继续点选，或点击「完成空气墙」",
            _ => "点击空气墙的下一个点",
        }
    }

    pub fn can_finish(&self) -> bool {
        self.path.points.len() >= if self.path.role == SceneBoundaryRole::Outer { 3 } else { 2 }
    }

    pub fn preview_segment(&self, at: Vec3) -> Option<([f32; 2], [f32; 2])> {
        let start = *self.path.points.last()?;
        let end = at.xz();
        let min = feathrise_scene_content::MIN_SCENE_BOUNDARY_SEGMENT_METERS;
        (at.is_finite() && end.distance_squared(Vec2::from_array(start)) >= min * min)
            .then_some((start, end.to_array()))
    }

    pub fn push_point(&mut self, at: Vec3) -> Result<(), &'static str> {
        if self.path.points.len() >= feathrise_scene_content::MAX_SCENE_BOUNDARY_POINTS_PER_PATH {
            return Err("空气墙控制点已达文件上限");
        }
        if self.path.points.is_empty() {
            if self.original.is_none() {
                // 第一落点给出新墙的世界高度，多段墙共用这一组高度。
                self.path.bottom_y = at.y - 0.5;
                self.path.top_y = at.y + 3.0;
            }
        } else if self.preview_segment(at).is_none() {
            return Err("落点离上一个点太近");
        }
        self.path.points.push(at.xz().to_array());
        Ok(())
    }

    pub fn commit(
        &self,
        path: SceneBoundaryPath,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
    ) -> Result<usize, String> {
        let draft = session
            .draft
            .as_mut()
            .filter(|d| d.scene_id == self.scene)
            .ok_or("场景已切换")?;
        if session.boundary_revision != self.revision {
            return Err("空气墙已变化，请重新放置".into());
        }
        let bounds = draft.manifest.world_bounds().ok_or("场景范围无效")?;
        validate_path_geometry(&path, &self.scene, bounds)?;
        if path.points.len() < 2
            || (path.role == SceneBoundaryRole::Outer && !path.closed)
            || (path.closed && path.points.len() < 3)
        {
            return Err("内部墙至少需要两个点，闭合围挡至少需要三个点".into());
        }
        let paths = draft
            .boundaries
            .as_ref()
            .map_or(&[][..], |doc| doc.paths.as_slice());
        let index = if let Some(original) = &self.original {
            paths
                .iter()
                .position(|current| current == original)
                .ok_or("原墙已改变，无法应用本次轮廓")?
        } else {
            if paths.len() >= feathrise_scene_content::MAX_SCENE_BOUNDARY_PATHS {
                return Err("空气墙数量已达文件上限".into());
            }
            if path.role == SceneBoundaryRole::Outer && paths.iter().any(|p| p.role == path.role) {
                return Err("场景已有外框".into());
            }
            paths.len()
        };
        if draft.boundaries.is_none() {
            draft.boundaries = Some(SceneBoundariesAsset {
                schema_version: SCENE_SCHEMA_VERSION,
                scene_id: self.scene.clone(),
                paths: vec![],
            });
            draft.boundary_catalog_registration_required = true;
        }
        commit_path_change(
            session,
            editor,
            index,
            self.original.clone(),
            Some(path),
            "空气墙已就位 · Tab 网格编辑",
        )?;
        Ok(index)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct BoundaryView<'w> {
    pub mode: Option<ResMut<'w, crate::viewport::modes::ViewportModeState>>,
    pub sidebar: Option<ResMut<'w, crate::ui::sidebars::SceneEditorSidebarState>>,
    pub candidates: Option<ResMut<'w, crate::viewport::LayerCandidateState>>,
    gameplay: Option<ResMut<'w, crate::ui::gameplay_sidebar::GameplaySidebarState>>,
    browser: Option<ResMut<'w, crate::ui::gltf_browser::EditorGltfBrowserState>>,
    reveal: Option<ResMut<'w, crate::ui::gltf_browser::TreeReveal>>,
    multi: Option<ResMut<'w, crate::viewport::multi_select::PlacementSelectionSet>>,
    domain: Option<Res<'w, crate::game_authoring::scene_interaction::SceneInteractionState>>,
}

impl BoundaryView<'_> {
    /// 右栏和场景树菜单共用同一草稿，点完成时才登记正式对象。
    pub(crate) fn create(
        &mut self,
        editor: &mut SceneEditorState,
        session: &mut EditorAuthoringSession,
        edit: &mut crate::authoring::BoundaryEditState,
    ) {
        let Some(draft) = session.draft.as_ref().filter(|draft| {
            editor.open && !editor.close_requested && !editor.scene_transition_in_progress
                && !editor.new_scene_dialog_open && !editor.save_requested && !session.saving
                && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)
        }) else { return; };
        if !draft.manifest.is_data_driven() {
            editor.status = "当前场景不支持数据驱动空气墙".into();
            return;
        }
        if edit.sketch.is_some() {
            return;
        }
        let count = draft.boundaries.as_ref().map_or(0, |doc| doc.paths.len());
        if count >= feathrise_scene_content::MAX_SCENE_BOUNDARY_PATHS {
            editor.status = "空气墙数量已达文件安全上限".into();
            return;
        }
        let scene = draft.scene_id.clone();
        let id = crate::authoring::next_author_id(session, "wall");
        let sketch = BoundarySketch::new(session, SceneBoundaryPath {
            id: id.clone(),
            label: format!("空气墙 {}", count + 1),
            role: SceneBoundaryRole::Internal,
            enabled: true,
            visible: true,
            closed: false,
            points: vec![],
            bottom_y: 0.0,
            top_y: 3.5,
            surface: None,
        }, false);
        session.selected_boundary_path = Some((scene.clone(), id.clone()));
        self.scroll_to_wall(&scene, &id, count);
        self.confirm(session, id, None);
        self.arm(editor, &sketch);
        edit.sketch = Some(sketch);
    }

    pub(super) fn tool_page_visible(&self) -> bool {
        use crate::ui::{gameplay_sidebar::GameplaySidebarPage, sidebars::EditorLeftSidebarTab};
        self.sidebar.as_ref().is_none_or(|sidebar| sidebar.tool_page_visible(EditorLeftSidebarTab::Gameplay))
            && self.gameplay.as_ref().is_none_or(|gameplay| gameplay.page == GameplaySidebarPage::Boundary)
    }

    pub(super) fn scroll_to_wall(&mut self, scene: &SceneId, id: &str, index: usize) {
        if let Some(reveal) = self.reveal.as_deref_mut() {
            reveal.scroll_to_object(scene.clone(), crate::ui::scene_context_menu::SceneObjectKey::Boundary {
                index, id: id.to_owned(),
            });
        }
    }

    pub(super) fn arm(&mut self, editor: &mut SceneEditorState, sketch: &BoundarySketch) {
        use crate::{
            types::EditorTool,
            ui::{
                gameplay_sidebar::GameplaySidebarPage,
                sidebars::{EditorLeftSidebarTab, EditorNavigatorTab},
            },
            viewport::modes::ViewportMode,
        };
        // 准备临时轮廓时打开空气墙工具页，并让主场景树揭示待放置行。
        if let Some(gameplay) = self.gameplay.as_deref_mut() {
            gameplay.page = GameplaySidebarPage::Boundary;
        }
        if let Some(sidebar) = self.sidebar.as_deref_mut() {
            sidebar.left = EditorLeftSidebarTab::Gameplay;
            sidebar.right = sidebar.left.work_page();
            sidebar.observed_tool = EditorTool::Boundary;
            sidebar.navigator = EditorNavigatorTab::SceneTree;
        }
        if let Some(mode) = self.mode.as_deref_mut() {
            mode.mode = ViewportMode::Edit;
        }
        editor.tool = EditorTool::Boundary;
        editor.status = format!("{} · Esc 取消", sketch.hint());
    }

    pub(super) fn confirm(
        &mut self,
        session: &EditorAuthoringSession,
        id: String,
        index: Option<usize>,
    ) {
        // 公开同一正式选择前撤下原模型及框选。场景树、属性和视口使用同一对象。
        if let Some(browser) = self.browser.as_deref_mut() {
            browser.clear_viewport_selection();
        }
        if let Some(multi) = self.multi.as_deref_mut() {
            multi.clear();
        }
        if let Some(candidates) = self.candidates.as_deref_mut() {
            candidates.confirm_tree_author(
                crate::viewport::LayerTarget::Boundary(id),
                index,
                session,
                self.domain.as_ref().map_or(0, |d| d.observed_generation),
                self.mode
                    .as_ref()
                    .map_or_else(Default::default, |m| m.filter),
            );
        }
    }

    /// 属性与树菜单使用同一删除事务，撤销恢复原序和几何。
    pub(crate) fn delete_path(
        &mut self,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
        index: usize,
        before: SceneBoundaryPath,
    ) -> Result<(), String> {
        commit_path_change(session, editor, index, Some(before), None, "已删除空气墙，可撤销恢复")?;
        let next = session.draft.as_ref().and_then(|draft| {
            let paths = &draft.boundaries.as_ref()?.paths;
            let index = index.min(paths.len().saturating_sub(1));
            paths.get(index).map(|path| (draft.scene_id.clone(), path.id.clone(), index))
        });
        if let Some((scene, id, index)) = next {
            self.scroll_to_wall(&scene, &id, index);
            session.selected_boundary_path = Some((scene, id.clone()));
            self.confirm(session, id, Some(index));
        } else {
            session.selected_boundary_path = None;
            if let Some(candidates) = self.candidates.as_deref_mut() {
                candidates.clear_for_scene_tree();
            }
        }
        Ok(())
    }

    /// Esc 和删除待放置行都撤回尚未提交的点与点击权限。
    pub(crate) fn discard_sketch(
        &mut self,
        edit: &mut crate::authoring::BoundaryEditState,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
        cursor_hit: &mut SceneCursorHit,
        ground: Option<&mut crate::viewport::vegetation_ground::VegetationGroundCursor>,
    ) {
        let Some(sketch) = edit.sketch.take() else { return; };
        if sketch.original.is_none() {
            if session.selected_boundary_path.as_ref().is_some_and(|(scene, id)|
                *scene == sketch.scene && *id == sketch.path.id)
            {
                session.selected_boundary_path = None;
                if let Some(candidates) = self.candidates.as_deref_mut() {
                    candidates.clear_for_scene_tree();
                }
            }
            if let Some(reveal) = self.reveal.as_deref_mut() {
                let index = session.draft.as_ref().and_then(|draft| draft.boundaries.as_ref())
                    .map_or(0, |doc| doc.paths.len());
                reveal.cancel_object(&sketch.scene, &crate::ui::scene_context_menu::SceneObjectKey::Boundary {
                    index, id: sketch.path.id,
                });
            }
        }
        if let Some(ground) = ground {
            ground.cancel_boundary_click();
        }
        cursor_hit.ground_click_world = None;
        if editor.tool == crate::types::EditorTool::Boundary {
            if let Some(mode) = self.mode.as_deref_mut()
                && mode.mode == crate::viewport::modes::ViewportMode::Edit
            {
                mode.mode = crate::viewport::modes::ViewportMode::Select;
            }
            editor.tool = crate::types::EditorTool::Inspect;
        }
    }

    pub(super) fn finish(
        &mut self,
        edit: &mut crate::authoring::BoundaryEditState,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
    ) {
        let Some(sketch) = edit.sketch.as_ref().filter(|sketch| sketch.can_finish()) else {
            return;
        };
        let mut path = sketch.path.clone();
        path.closed = path.role == SceneBoundaryRole::Outer;
        let id = path.id.clone();
        let scene = sketch.scene.clone();
        match sketch.commit(path, session, editor) {
            Ok(index) => {
                self.scroll_to_wall(&scene, &id, index);
                self.confirm(session, id, Some(index));
                edit.sketch = None;

                if let Some(mode) = self.mode.as_deref_mut() {
                    mode.mode = crate::viewport::modes::ViewportMode::Select;
                }
                editor.tool = crate::types::EditorTool::Inspect;
                if let Some(sidebar) = self.sidebar.as_deref_mut() {
                    sidebar.reveal_scene_properties();
                }
            }
            Err(error) => editor.status = error,
        }
    }
}

/// Esc 先归还本次手势；切图、换对象、切文档永远不能把迟到落点用到另一堵墙。
pub(crate) fn cancel_sketch(
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut edit: ResMut<crate::authoring::BoundaryEditState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut cursor_hit: ResMut<SceneCursorHit>,
    mut view: BoundaryView,
    mut ground: Option<ResMut<crate::viewport::vegetation_ground::VegetationGroundCursor>>,
    workspace: Option<Res<feathrise_editor_core::PresetWorkspaceState>>,
) {
    let Some(sketch) = &edit.sketch else {
        return;
    };
    let selected = session
        .selected_boundary_path
        .as_ref()
        .is_some_and(|(scene, id)| *scene == sketch.scene && *id == sketch.path.id);
    let escaped = keys.just_pressed(KeyCode::Escape);
    let current = selected
        && editor.open
        && !editor.close_requested
        && !editor.scene_transition_in_progress
        && editor.selected_scene_id.as_ref() == Some(&sketch.scene)
        && session.boundary_revision == sketch.revision
        && super::helpers::placing(&editor, view.mode.as_deref())
        && workspace
            .as_ref()
            .is_none_or(|w| w.active_tab == feathrise_editor_core::PresetWorkspaceTab::Scene);
    if current && !escaped {
        return;
    }
    if current
        && escaped
        && sketch.original.is_some()
        && let Some(sidebar) = view.sidebar.as_deref_mut()
    {
        sidebar.reveal_scene_properties();
    }
    view.discard_sketch(&mut edit, &mut session, &mut editor, &mut cursor_hit, ground.as_deref_mut());
    if escaped {
        keys.clear_just_pressed(KeyCode::Escape);
        editor.status = "已取消放置空气墙".into();
    }
}
