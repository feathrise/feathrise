//! F12区域边界可视线、控制点、状态文本与未保存运行时覆盖同步。

mod faces;
use super::BoundaryShape;
use crate::viewport::placement_move::PlacementMoveState;
mod cache; // 后台可见段筛选，稳定帧只提交有界Gizmos。
use bevy::prelude::*; // Gizmos、Text、颜色与ECS资源。
use feathrise_scene_content::{SceneBoundaryCapture, SceneId};
use feathrise_scene::DynamicSceneBoundaryOverride; // 未保存碰撞与基础作者高度的独立正式来源。

use super::helpers::{confirmed_path, placing}; // 边界线贴当前GLB派生高度并保持可点击点尺寸。
use crate::authoring::resources::{
    BoundaryEditState, BoundaryLiveOverrideState, EditorAuthoringSession,
}; // 拖动高亮、发布身份和当前草稿。
use crate::components::SceneEditorBoundaryText; // 所选墙的状态摘要。
use crate::resources::{SceneCursorHit, SceneEditorState, SceneEditorViewportState}; // 工具显隐和视图缩放。
use crate::viewport::SceneEditorBrushGizmos; // 复用只进入F12离屏相机的独立渲染层配置。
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
    mut gizmos: Gizmos<SceneEditorBrushGizmos>, // 线条只渲染到编辑器RTT。
    mut cache: Local<cache::PreviewCache>, // 视口可见段缓存不改变正式墙数据。
    mut faces: faces::Faces,
    mut outline: ResMut<crate::viewport::selection_outline::WallOutline>,
) {
    outline.0.clear();
    faces.begin();
    let selecting = modes.mode == ViewportMode::Select;
    let placement = edit.sketch.as_ref().filter(|_| placing(&editor, Some(&modes)));
    let show_all_walls = matches!(modes.filter, SelectionFilter::All | SelectionFilter::Gameplay);
    let selected_wall = matches!(candidates.selected, Some(LayerTarget::Boundary(_)));
    let transforming = modes.mode.transforms_placement();
    if !editor.open || !(placement.is_some() || (selecting || transforming) && (show_all_walls || selected_wall)) {
        faces.end();
        cache.invalidate(); // 隐藏工具后不能复用同图重进的旧数组索引。
        return; // 非边界工具不增加视口线条干扰。
    }
    let Some(draft) = session.draft.as_ref() else {
        faces.end();
        cache.invalidate();
        return; // 作者数据尚未就绪时没有可显示边界。
    };
    // 草稿使用正式墙的面材质，临时描线提示落点和墙高。
    if let Some(sketch) = placement.filter(|sketch| sketch.scene == draft.scene_id)
        && let Some(&last) = sketch.path.points.last()
    {
        let tint = Color::srgb(1.0, 0.74, 0.20);
        let shape = BoundaryShape::from(&sketch.path);
        gizmos.sphere(Vec3::new(last[0], shape.top, last[1]), 0.28, tint);
        let cursor_segment = cursor_hit.cursor_world.and_then(|cursor| sketch.preview_segment(cursor));
        let segments = sketch.path.points.windows(2).rev().take(256).map(|pair| (pair[0], pair[1]));
        for (start, end) in cursor_segment.into_iter().chain(segments) {
            let _ = faces.segment(start, end, shape);
            draw_wall_outline(&mut gizmos, start, end, shape, tint);
        }
    }
    let Some(document) = draft.boundaries.as_ref() else {
        faces.end();
        cache.invalidate();
        return; // 专用静态场景没有数据驱动边界。
    };
    let selected_path = confirmed_path(&editor, &session, &candidates);
    let selected = selected_path.map(|(index, _)| index);
    // 手势中的选中墙优先占用绘制池，后台裁剪还在计算时也保持连续。正常墙面随后跳过同一位置。
    let editing = selected_path.filter(|(_, path)| path.visible).and_then(|(index, path)| {
        let (mesh, pose) = mesh_edit.as_ref()?.wall_surface(&draft.scene_id, index, &path.id, session.revision)?;
        faces.moving_surface(mesh.clone(), *pose).map(|_| index)
    });
    let preferred = selected.or(candidates.hover_author_index.filter(|&i| document.paths.get(i).is_some_and(|p|
        matches!(&candidates.hover, Some(LayerTarget::Boundary(id)) if *id == p.id))));
    let center = viewport
        .as_deref()
        .map_or(Vec2::ZERO, |view| view.center.xz());
    let radius = viewport.as_deref().map_or(10_000.0, |view| {
        view.extent * 4.0 * (view.render_size.x as f32 / view.render_size.y.max(1) as f32).max(1.0)
    }); // 保守包含当前轨道视野，后台剔除远处墙段。
    cache.update(
        document,
        session.boundary_revision,
        center,
        radius,
        preferred,
    );

    for (&path_index, segments) in cache.paths() {
        if editing == Some(path_index) || (!show_all_walls && selected != Some(path_index)) { continue; }
        let Some(path) = document.paths.get(path_index).filter(|path| path.visible) else {
            continue;
        };

        let outlined = selected == Some(path_index);
        let pose = movement.as_ref().and_then(|movement| movement.boundary_preview(path_index, path, session.boundary_revision));
        if let Some(surface) = &path.surface {
            let transform = pose.map_or_else(|| surface.transform(), |pose| pose.surface_transform(surface));
            let face = faces.surface(&surface.geometry, transform);
            if outlined { outline.0.extend(face); }
            continue;
        }
        let shape = pose.map_or_else(|| BoundaryShape::from(path), |pose| pose.shape(path));
        for &segment in segments {
            let Some(&start) = path.points.get(segment) else { continue; };
            let Some(&end) = path.points.get((segment + 1) % path.points.len()) else { continue; };
            let (a, b) = pose.map_or((start, end), |pose| (pose.point(start), pose.point(end)));
            let face = faces.segment(a, b, shape);
            if outlined { outline.0.extend(face); }
        }
    }
    faces.end();
}

/// 标出绘制中的墙高和端点，正式墙由公共对象与网格元素选择绘制高亮。
fn draw_wall_outline(gizmos: &mut Gizmos<SceneEditorBrushGizmos>, a: [f32;2], b: [f32;2], wall: BoundaryShape, color: Color) {
    let top = |point: [f32;2]| Vec3::new(point[0],wall.top,point[1]);
    let a = top(a);
    let b = top(b);
    gizmos.line(a, b, color);
    gizmos.line(a.with_y(wall.bottom), b.with_y(wall.bottom), color);
    gizmos.line(a, a.with_y(wall.bottom), color);
    gizmos.line(b, b.with_y(wall.bottom), color);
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

/// 把当前未保存边界专用修订发布给正式动态场景碰撞系统；保存后归还文件权威。
#[derive(Default)]
pub(crate) struct OverrideCapture {
    identity: Option<(SceneId, u64)>, // 捕获中途场景/修订变化时整体重启。
    capture: SceneBoundaryCapture,
}

/// 完整分帧快照才交给运行时，普通稳定帧不复制作者数组。
pub(crate) fn sync_live_boundary_override(
    session: Res<EditorAuthoringSession>, // 当前草稿、边界专用修订和脏状态。
    mut live: ResMut<BoundaryLiveOverrideState>, // 防止稳定帧重复写覆盖资源。
    mut boundary_override: ResMut<DynamicSceneBoundaryOverride>, // 正式场景唯一未保存覆盖入口。
    numeric: Option<Res<super::BoundaryThicknessInputState>>, // 数值scrub期间修订不变，需等事务结束。
    mut capture: Local<OverrideCapture>,                      // 固定预算保存当前最新待发布草稿。
) {
    let current_scene_id = session.draft.as_ref().map(|draft| draft.scene_id.clone()); // 轻量当前场景身份。
    if live.scene_id != current_scene_id {
        if live.active
            && let Some(old_scene_id) = live.scene_id.as_ref()
        {
            boundary_override.clear_for_scene(old_scene_id); // 切换场景先撤销旧场景未保存权威。
        }
        live.scene_id = current_scene_id.clone(); // 保存新草稿身份。
        live.revision = 0; // 新场景必须独立比较边界修订。
        live.active = false; // 尚未判断新场景是否需要内存接管。
    }
    let Some(draft) = session.draft.as_ref() else {
        return; // 空作者会话没有新的覆盖可发布。
    };
    let requires_override = draft.manifest.is_data_driven()
        && draft.boundaries.is_some()
        && (draft.boundaries_dirty || draft.boundary_catalog_registration_required); // 只有未保存边界变化取得文件之前的权威。
    if requires_override {
        if numeric.as_ref().is_some_and(|numeric| numeric.busy()) {
            capture.identity = None;
            capture.capture = default();
            return; // 松手后的单一作者修订才可以触发正式碰撞替换。
        }
        if live.active && live.revision == session.boundary_revision {
            return; // 拖动过程不推进修订，因此不会逐帧重建物理。
        }
        let Some(source) = draft.boundaries.as_ref() else {
            return; // requires_override已经保证存在，此处保持防御。
        };
        let identity = (draft.scene_id.clone(), session.boundary_revision);
        if capture.identity.as_ref() != Some(&identity) {
            capture.identity = Some(identity);
            capture.capture = default();
        }
        if !capture.capture.step(source, 4096, 64) {
            return;
        }
        let Some(document) = capture.capture.take() else {
            return;
        }; // 只有完整点集可以移交给Arc发布。
        boundary_override.publish(
            draft.scene_id.clone(),      // 覆盖严格绑定当前场景。
            session.boundary_revision, // 松手、按钮或撤销后才变化。
            document,                  // 小型完整文档由正式场景一次性派生碰撞。
        );
        live.revision = session.boundary_revision; // 保存最近发布修订。
        live.active = true; // 当前正式运行时由内存草稿接管。
    } else if live.active {
        boundary_override.clear_for_scene(&draft.scene_id); // 保存成功后正式文件重新取得权威。
        live.revision = session.boundary_revision; // 保存清除时的作者修订用于诊断。
        live.active = false; // 下一次真实修改可以重新发布。
    }
}
