//! F12区域边界可视线、控制点、状态文本与未保存运行时覆盖同步。

use feathrise_editor_scene_model::boundary::{BoundaryDraw, BoundaryFrame, BoundaryPreview};
use feathrise_editor_scene_queries::boundary::BoundaryOverride;
use crate::viewport::placement_move::PlacementMoveState;
use bevy::prelude::*; // Gizmos、Text、颜色与ECS资源。
use feathrise_scene::DynamicSceneBoundaryOverride; // 未保存碰撞与基础作者高度的独立正式来源。

use super::helpers::{confirmed_path, placing}; // 边界线贴当前GLB派生高度并保持可点击点尺寸。
use crate::authoring::resources::{
    BoundaryEditState, BoundaryLiveOverrideState, EditorAuthoringSession,
}; // 拖动高亮、发布身份和当前草稿。
use crate::components::SceneEditorBoundaryText; // 所选墙的状态摘要。
use crate::resources::{SceneCursorHit, SceneEditorState, SceneEditorViewportState}; // 工具显隐和视图缩放。
use crate::viewport::content_selection::{LayerCandidateState, LayerTarget}; // 跨类型选择与悬停共用视觉身份。
use crate::viewport::modes::{SelectionFilter, ViewportMode, ViewportModeState}; // 选择模式显示可点击墙轮廓。


/// 每帧按固定控制点预算绘制主边界线、控制点和开放路径下一段预览。
pub(crate) fn draw_scene_boundaries(
    editor: Res<SceneEditorState>,
    cursor_hit: Res<SceneCursorHit>,          // 当前工具、光标与F12显隐。
    session: Res<EditorAuthoringSession>, // 当前小型边界草稿与GLB派生高度。
    edit: Res<BoundaryEditState>,
    movement: Option<Res<PlacementMoveState>>,
    mesh_edit: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    candidates: Res<LayerCandidateState>, // 只读临时预高亮，不改变控制点。
    modes: Res<ViewportModeState>,        // 仅全部/玩法筛选显示普通边界轮廓。
    viewport: Option<Res<SceneEditorViewportState>>, // 控制点球体保持固定像素可见尺寸。
    mut preview: ResMut<BoundaryPreview>,
    output: BoundaryDraw,
    mut outline: ResMut<crate::viewport::selection_outline::WallOutline>,
) {
    let selecting = modes.mode == ViewportMode::Select;
    let placement = edit.sketch.as_ref().filter(|_| placing(&editor, Some(&modes)));
    let show_all_walls = matches!(modes.filter, SelectionFilter::All | SelectionFilter::Gameplay);
    let selected_wall = matches!(candidates.selected, Some(LayerTarget::Boundary(_)));
    let transforming = modes.mode.transforms_placement();
    let visible = editor.open && (placement.is_some()
        || (selecting || transforming) && (show_all_walls || selected_wall));
    let draft = session.draft.as_ref().filter(|_| visible);
    let document = draft.and_then(|draft| draft.boundaries.as_ref());
    let sketch = placement.filter(|sketch| draft.is_some_and(|d| d.scene_id == sketch.scene));
    let selected = document.and_then(|_| confirmed_path(&editor, &session, &candidates));
    let moving = selected.filter(|(_, path)| path.visible).and_then(|(index, path)|
        mesh_edit.as_ref()?.wall_surface(&draft?.scene_id, index, &path.id, session.revision));
    let hovered = candidates.hover_author_index.filter(|&i| document.and_then(|doc| doc.paths.get(i))
        .is_some_and(|path| matches!(&candidates.hover, Some(LayerTarget::Boundary(id)) if *id == path.id)));
    // 隐藏帧也交给同一绘制器，及时收回旧辅助面与裁剪身份。
    (preview.0)(BoundaryFrame {
        document, revision: session.boundary_revision, viewport: viewport.as_deref(),
        sketch: sketch.map(|sketch| &sketch.path),
        cursor_segment: sketch.and_then(|sketch| sketch.preview_segment(cursor_hit.cursor_world?)),
        show_all: show_all_walls, selected: selected.map(|(index, _)| index), hovered, moving,
        pose: &|index, path| movement.as_ref()?.boundary_preview(index, path, session.boundary_revision),
        outline: &mut outline.0,
    }, output);
}

/// 属性面板只显示当前墙的形状和开关状态，轮廓提示由交互页提供。
pub(crate) fn sync_boundary_text(
    editor: Res<SceneEditorState>,          // 工具选择变化需要更新提示。
    session: Res<EditorAuthoringSession>, // 边界文档变化需要更新规格。
    candidates: Res<LayerCandidateState>, // 选中整路径时摘要显示该路径，不固定首条。
    mut texts: Query<&mut Text, With<SceneEditorBoundaryText>>, // 固定BSN文本节点原地更新。
) {
    if !editor.is_changed() && !session.is_changed() && !candidates.is_changed() {
        return; // 稳定帧不分配状态字符串。
    }
    let value = confirmed_path(&editor, &session, &candidates).map_or_else(String::new, |(_, path)| {
        let collision = if path.enabled { "已启用" } else { "已停用" };
        let visible = if path.visible { "已显示" } else { "已隐藏" };
        let summary = if let Some(surface) = &path.surface {
            format!("{} 点 · {} 边 · {} 面", surface.geometry.vertex_count(), surface.geometry.edges().len(), surface.geometry.face_count())
        } else if path.points.len() >= 2 {
            let count = path.points.len();
            format!("{} 点 · {} 面", count * 2, count - usize::from(!path.closed))
        } else {
            "待放置".into()
        };
        format!("{summary}\n碰撞{collision} · 辅助线{visible}")
    });
    for mut text in &mut texts {
        **text = value.clone(); // 固定节点通常唯一，防御重复节点时保持一致。
    }
}

/// 完整分帧快照才交给运行时，普通稳定帧不复制作者数组。
pub(crate) fn sync_live_boundary_override(
    session: Res<EditorAuthoringSession>, // 当前草稿、边界专用修订和脏状态。
    live: ResMut<BoundaryLiveOverrideState>, // 防止稳定帧重复写覆盖资源。
    boundary_override: ResMut<DynamicSceneBoundaryOverride>, // 正式场景唯一未保存覆盖入口。
    numeric: Option<Res<super::BoundaryThicknessInputState>>, // 数值scrub期间修订不变，需等事务结束。
    mut publisher: ResMut<BoundaryOverride>,
) {
    let draft = session.draft.as_ref();
    let source = draft.filter(|d| d.manifest.is_data_driven()
        && (d.boundaries_dirty || d.boundary_catalog_registration_required))
        .and_then(|d| d.boundaries.as_ref());
    (publisher.0)(draft.map(|d| &d.scene_id), session.boundary_revision, source,
        numeric.as_ref().is_some_and(|input| input.busy()), live, boundary_override);
}
