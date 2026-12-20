//! 场景持有拼接预览，沿用场景身份、选择与回收规则。
use bevy::tasks::AsyncComputeTaskPool;

pub(super) fn cancel(
    state: &mut super::resources::TerrainObjectsEditorState,
    preview: &mut feathrise_scene::TerrainObjectTransformPreview,
) {
    if let Some(held) = state.stitch_preview.take() {
        release(state, held);
    }
    state.stitch_apply = false;
    state.stitch_cancel = false;
    preview.pose = None;
}

/// 迟到集合也可能是最后一份大快照；实际释放完成前继续占用原任务门。
pub(super) fn release<T: Send + 'static>(
    state: &mut super::resources::TerrainObjectsEditorState,
    value: T,
) {
    debug_assert!(state.stitch_release.is_none());
    state.stitch_release = Some(AsyncComputeTaskPool::get().spawn(async move {
        drop(value);
    }));
}

pub(super) fn draw_preview(
    state: bevy::prelude::Res<super::resources::TerrainObjectsEditorState>,
    gizmos: Option<bevy::prelude::Gizmos>,
) {
    use bevy::prelude::*;
    let Some(held) = &state.stitch_preview else {
        return;
    };
    let Some(mut gizmos) = gizmos else {
        return;
    };
    let Some(object) = held
        .prepared
        .selected_index
        .and_then(|i| held.prepared.objects.get(i))
    else {
        return;
    };
    let Some(link) = object.clipmap_stitches.last() else {
        return;
    };
    let axis = link.edge.axis();
    let normal = 1 - axis;
    let matrix = object.transform.as_transform().to_matrix();
    let mut previous = None;
    for (i, height) in link.profile.samples.iter().enumerate() {
        let mut p = object.world_min;
        p[axis] = (p[axis] + i as f32 * link.profile.step).min(object.world_max[axis]);
        p[normal] = if link.edge.index() % 2 == 0 {
            object.world_min[normal]
        } else {
            object.world_max[normal]
        };
        let point = matrix.transform_point3(Vec3::new(p[0], *height, p[1]));
        if let Some(before) = previous {
            gizmos.line(before, point, Color::srgb(0.9, 0.65, 0.25));
        }
        previous = Some(point);
    }
}
