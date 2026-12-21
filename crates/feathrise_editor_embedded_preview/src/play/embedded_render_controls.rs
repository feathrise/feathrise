//! 工程视口复用原显示控件及GPU实现；信息徽标保留可恢复底板，XYZ仅显示真实控件轮廓。

use bevy::prelude::*;
use feathrise_editor_scene_model::{
    embedded::EmbeddedSnapshotState, portals::components::SceneEditorSelectedPortalBadge,
    selection::multi::MultiSelectionBadge, water::SceneEditorSelectedWaterBadge,
};

#[derive(Component)]
pub(super) struct PanelBackgroundLease(Option<Color>);

pub(super) fn sync(
    mut commands: Commands,
    embedded: Option<Res<EmbeddedSnapshotState>>,
    axes: Query<
        (
            Entity,
            Option<&BackgroundColor>,
            Option<&PanelBackgroundLease>,
        ),
        Or<(
            With<MultiSelectionBadge>,
            With<SceneEditorSelectedPortalBadge>,
            With<SceneEditorSelectedWaterBadge>,
        )>,
    >,
) {
    let enabled = embedded.as_ref().is_some_and(|state| state.enabled);
    // XYZ通过原生圆环/斜线轮廓露出作者控件，根容器必须继续透明；不能给它补整块底板。
    for (entity, background, lease) in &axes {
        if enabled && lease.is_none() {
            commands.entity(entity).insert((
                PanelBackgroundLease(background.map(|color| color.0)),
                BackgroundColor(feathrise_editor_ui::colors::PANEL_BG_STRONG),
            ));
        } else if !enabled && let Some(lease) = lease {
            match lease.0 {
                Some(color) => {
                    commands.entity(entity).insert(BackgroundColor(color));
                }
                None => {
                    commands.entity(entity).remove::<BackgroundColor>();
                }
            }
            commands.entity(entity).remove::<PanelBackgroundLease>();
        }
    }
}
