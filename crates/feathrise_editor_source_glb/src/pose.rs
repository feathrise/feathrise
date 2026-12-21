//! 在实际节点上叠加源姿态。交接时只归还仍由本次预览持有的分量。
use bevy::prelude::*;
use feathrise_editor_scene_model::source_glbs::inspector::PosePreview;

pub(super) struct AppliedPose {
    entity: Entity,
    index: usize,
    before: Transform,
    current: Transform,
}

impl AppliedPose {
    fn without_preview(&self, mut live: Transform) -> Transform {
        // 只归还预览仍持有的分量。运行时只刷新高度时，不能把已有水平差量加第二次。
        live.translation = Vec3::select(
            live.translation.cmpeq(self.current.translation), self.before.translation, live.translation,
        );
        live.scale = Vec3::select(live.scale.cmpeq(self.current.scale), self.before.scale, live.scale);
        if live.rotation == self.current.rotation {
            live.rotation = self.before.rotation;
        }
        live
    }
}

fn preview_pose(live: Transform, original: Transform, edited: Transform) -> Transform {
    // 在实际实例姿态上叠加源位移，保留运行时已经算出的贴地修正。
    let mut next = live;
    next.translation += edited.translation - original.translation;
    if edited.rotation != original.rotation {
        next.rotation = edited.rotation;
    }
    if edited.scale != original.scale {
        next.scale = edited.scale;
    }
    next
}

pub(super) fn preview(
    state: Res<PosePreview>,
    mut nodes: Query<(
        &feathrise_editor_animation_model::types::EmbeddedNodeIndex,
        &mut Transform,
    )>,
    mut applied: Local<Option<AppliedPose>>,
) {
    let wanted = match *state {
        PosePreview::Restore => None,
        PosePreview::Held => return,
        PosePreview::Apply { entity, index, original, edited } => Some((entity, index, original, edited)),
    };
    if let Some(old) = applied.as_ref()
        && wanted.is_none_or(|(entity, index, ..)| (entity, index) != (old.entity, old.index))
    {
        let old = applied.take().unwrap();
        if let Ok((index, mut transform)) = nodes.get_mut(old.entity)
            && index.0 == old.index
        {
            let restored = old.without_preview(*transform);
            transform.set_if_neq(restored);
        }
    }
    if let Some((entity, index, original, edited)) = wanted
        && let Ok((marker, mut transform)) = nodes.get_mut(entity)
        && marker.0 == index
    {
        let before = applied.as_ref().map_or(*transform, |old| old.without_preview(*transform));
        let next = preview_pose(before, original, edited);
        transform.set_if_neq(next);
        *applied = (next != before).then_some(AppliedPose { entity, index, before, current: next });
    }
}

#[test]
fn source_pose_preview_applies_authored_changes_to_settled_height() {
    let original = Transform::from_xyz(1.0, 0.0, 2.0);
    let live = Transform::from_xyz(1.0, 7.25, 2.0);
    assert_eq!(preview_pose(live, original, original), live);

    let edited = Transform::from_xyz(4.0, 0.0, 2.0)
        .with_rotation(Quat::from_rotation_y(0.5))
        .with_scale(Vec3::splat(2.0));
    let visual = preview_pose(live, original, edited);
    assert_eq!(visual.translation, Vec3::new(4.0, 7.25, 2.0));
    assert_eq!(visual.rotation, edited.rotation);
    assert_eq!(visual.scale, edited.scale);

    let preview = AppliedPose { entity: Entity::PLACEHOLDER, index: 0, before: live, current: visual };
    let mut refreshed = visual;
    refreshed.translation.y = 9.0;
    refreshed.rotation = Quat::from_rotation_x(0.75);
    let restored = preview.without_preview(refreshed);
    assert_eq!(restored.translation, Vec3::new(1.0, 9.0, 2.0));
    assert_eq!(restored.rotation, refreshed.rotation);
    assert_eq!(restored.scale, live.scale);
    assert_eq!(preview_pose(restored, original, edited).translation, Vec3::new(4.0, 9.0, 2.0));
}
