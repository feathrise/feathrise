//! 只把实质变化的观察姿态和投影提交给真实相机。

use bevy::prelude::*;
use feathrise_editor_core::viewport::ViewportView;

pub(super) fn project(view: ViewportView, size: Vec2, mut transform: Mut<Transform>, mut projection: Mut<Projection>) {
    // 稳定画面不发布 Changed，避免骨骼、权重与渲染监听被空刷新；镜头内容覆盖仍可在下帧归还。
    let mut next_transform = *transform;
    let mut next_projection = projection.clone();
    view.apply(
        size.x / size.y.max(1.0),
        &mut next_transform,
        &mut next_projection,
    );
    transform.set_if_neq(next_transform);
    // Bevy 的无限反向 Z 透视矩阵不包含远平面，视锥裁剪另读 far。
    if std::mem::discriminant(&*projection) != std::mem::discriminant(&next_projection)
        || projection.far() != next_projection.far()
        || projection.get_clip_from_view() != next_projection.get_clip_from_view()
    {
        *projection = next_projection;
    }
}
