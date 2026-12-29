//! 仅普通地形和独立对象需要一次后台补查。冻结原始点击，合并后续悬停，只有同代命中可采用。
use bevy::{prelude::*, tasks::AsyncComputeTaskPool};
use feathrise_editor_core::EditorTranslationSnap;
use feathrise_editor_scene_queries::snapping::{CursorFrame, MeshSnapCursor, SnapSurface, TerrainHeight, surface};
use feathrise_scene::ClipmapGroundHit;

pub(super) fn advance(state: &mut MeshSnapCursor, frame: CursorFrame, height: &dyn Fn() -> Option<Box<dyn TerrainHeight>>) {
    let CursorFrame { mut current, source, completion, raw_object_snap, ground_clicked, hovered, pressed } = frame;
    // 原始 Collider 尚无悬停结果也能捕获单击。按下时的 Ctrl 优先于补查完成时的偏好。
    if let Some(snap) = raw_object_snap {
        current.snap = snap;
        if !snap.active() {
            state.cancel(); // 新点击临时关闭吸附时，旧active pending不能把它挡在补查等待中。
        }
    }
    // 独立对象原始射线也在后台；先保留按下时Ctrl，再等待真实点击点，不能提交旧悬停点。
    let frozen_object_snap = state.pending.as_ref().filter(|key| key.scene_id == current.scene_id
        && key.target == current.target && key.author == current.author && key.terrain == current.terrain
        && key.camera == current.camera && key.camera_pose == current.camera_pose
        && key.view == current.view && key.projection == current.projection
        && key.render_size == current.render_size && key.snap.same_preferences(current.snap))
        .map(|key| key.snap);
    if state
        .pending
        .as_ref()
        .is_some_and(|pending| !pending.same_scope(&current))
        || state
            .completed
            .as_ref()
            .is_some_and(|(key, _)| !key.same_scope(&current))
    {
        state.cancel();
    }
    state.requires_query = current.snap.active();
    if pressed && hovered && current.snap.active() {
        state.pending = Some(current.clone());
        state.awaiting_object_hit = current.object.is_some();
        state.completed = None;
        state.last_started = None;
    }
    if current.object.is_some() && ground_clicked
        && raw_object_snap.or(frozen_object_snap).unwrap_or(current.snap).active()
    {
        let mut confirmed = current.clone();
        confirmed.snap = raw_object_snap.or(frozen_object_snap).unwrap_or(current.snap);
        state.pending = Some(confirmed);
        state.awaiting_object_hit = false;
        state.accepted = None;
        state.completed = None;
        state.last_started = None;
    }
    if let Some((key, hit)) = completion.filter(|(key, _)| key.same_scope(&current)) {
        state.accepted = Some((key, hit));
    }
    if !state.awaiting_object_hit
        && let Some(pending) = &state.pending
        && let Some((key, hit)) = &state.accepted
        && key == pending
    {
        state.completed = Some((key.clone(), *hit));
        state.pending = None;
    }
    let desired = state
        .pending
        .clone()
        .or_else(|| (hovered && current.snap.active()).then_some(current.clone()));
    if let Some(key) = desired
        && state.task.is_none()
        && state.last_started.as_ref() != Some(&key)
    {
        state.last_started = Some(key.clone());
        let sampler = if matches!(&source, SnapSurface::Legacy { .. }) { height() } else { None };
        state.task = Some(AsyncComputeTaskPool::get().spawn(async move {
            let point = Vec3::from_array(key.point.map(f32::from_bits));
            let bounds = key.bounds.map(f32::from_bits);
            let inside = key.snap.horizontal(point.to_array()).is_some_and(|point| {
                point[0] >= bounds[0]
                    && point[2] >= bounds[1]
                    && point[0] <= bounds[2]
                    && point[2] <= bounds[3]
            });
            let hit = match source {
                SnapSurface::Object(query) => object_hit(&query.into(), point, key.snap),
                SnapSurface::Legacy { mesh, index } if inside =>
                    surface::mesh_hit(&mesh, &index, point, key.snap, sampler.as_deref()),
                SnapSurface::Legacy { .. } => ClipmapGroundHit::Miss,
            };
            (key, hit)
        })); // 只移动Arc，完整BVH补查不在主帧执行。
    }
    let visible = state
        .pending
        .as_ref()
        .and_then(|pending| state.accepted.as_ref().filter(|(key, _)| key == pending))
        .or_else(|| {
            state.accepted.as_ref().filter(|(key, _)| {
                hovered
                    && current.snap.active()
                    && key.same_scope(&current)
                    && key.snap == current.snap
            })
        });
    state.preview = visible.and_then(|(_, hit)| match hit {
        ClipmapGroundHit::Hit(point) => Some(*point),
        _ => None,
    });
}

/// 独立对象按世界米制吸附，再沿冻结对象的真实连续表面补查；源姿态由同份查询处理。
fn object_hit(
    surface: &feathrise_scene_queries::TerrainObjectRaySnapshot,
    point: Vec3,
    snap: EditorTranslationSnap,
) -> ClipmapGroundHit {
    if !snap.active() {
        return ClipmapGroundHit::Hit(point);
    }
    let Some(snapped) = snap.horizontal(point.to_array()).map(Vec3::from_array) else {
        return ClipmapGroundHit::Failed;
    };
    if snapped.xz() == point.xz() {
        return ClipmapGroundHit::Hit(point);
    }
    surface.sample_support_along_surface(point, snapped.xz())
}
