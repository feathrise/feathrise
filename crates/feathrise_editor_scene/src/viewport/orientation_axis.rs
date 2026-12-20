//! 中央视口右上角的Blender式XYZ方向轴。
//!
//! 方向轴复用现有轨道相机与正式释放点击：六个端点精确对轴，中心切换投影。

use bevy::prelude::*;
use feathrise_editor_core::viewport::{OrientationEndpoints, OrientationLines, ViewportControls};
pub(super) use feathrise_editor_core::viewport::OrientationProjectionToggle;
use feathrise_editor_ui::EditorButtonClick;
use crate::components::{SceneEditorCamera, SceneEditorOrientationAxisEndpoint, SceneEditorOrientationAxisLine, SceneEditorOrientationAxisRoot};
#[cfg(test)]
use crate::resources::{SceneEditorState, SceneEditorViewportState};
#[cfg(test)]
pub(crate) use feathrise_editor_viewport::axis_angles;
use super::{components::{DocumentCanvas, ViewportCanvas, ViewportHost}, context::Views, navigation::NavigationGate};

const ORIENTATION_FONT_PATH: &str = "fonts/open_source/noto_sans/cjk/NotoSansCJKsc-VF.otf"; // 与F12其余文字共享同一字体资产。

/// 为中央ViewportNode创建固定UI覆盖层；端点按松开执行，装饰层不截获点击。
pub(crate) fn setup_editor_orientation_axis(
    controls: Res<ViewportControls>,
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    viewports: Query<(Entity, &ViewportCanvas), Added<DocumentCanvas>>,
) {
    let font: Handle<Font> = feathrise_editor_core::editor_font(&asset_server, ORIENTATION_FONT_PATH); // 三个字母共享一个强类型句柄。
    for (entity, canvas) in &viewports {
        let host = canvas.0;
        commands.entity(entity).with_children(|viewport| {
            (controls.spawn_axis)(viewport, &font, host);
        });
    }
}

/// UI只更新观察状态，不改作者记录、对象选择或几何事务。
pub(crate) fn orientation_axis_input(
    controls: Res<ViewportControls>,
    mut views: Views,
    gate: NavigationGate,
    mesh: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    endpoints: Query<
        (
            Entity,
            &SceneEditorOrientationAxisEndpoint,
            &EditorButtonClick,
            &Visibility,
            Option<&ViewportHost>,
        ),
        Changed<EditorButtonClick>,
    >,
    toggles: Query<
        (Entity, &EditorButtonClick, Option<&ViewportHost>),
        (
            With<OrientationProjectionToggle>,
            Changed<EditorButtonClick>,
        ),
    >,
    nodes: Query<(&Node, Option<&ChildOf>)>,
) {
    if gate.blocked()
        || mesh.as_ref().is_some_and(|mesh| mesh.moving())
    {
        return;
    }
    for (entity, endpoint, click, visibility, host) in &endpoints {
        let host = host.copied().unwrap_or(ViewportHost::Scene);
        if !click.is_clicked()
            || *visibility == Visibility::Hidden
            || !super::modes::controls_visible(entity, &nodes)
            || !views.available(host)
        {
            continue;
        }
        let Some(mut view) = views.view(host) else { continue; };
        let base = views.front_yaw(host);
        (controls.align_axis)(&mut view, base, endpoint);
        views.set_view(host, view);
        views.capture_click(host);
        return;
    }
    for (entity, click, host) in &toggles {
        let host = host.copied().unwrap_or(ViewportHost::Scene);
        if !click.is_clicked() || !super::modes::controls_visible(entity, &nodes) || !views.available(host) { continue; }
        if let Some(mut view) = views.view(host) {
            view.orthographic = !view.orthographic;
            views.set_view(host, view);
            views.capture_click(host);
        }
        return;
    }
}

/// 相机旋转变化后原地更新三条线和六个端点；稳定姿态不触发UI布局改写。
pub(crate) fn sync_editor_orientation_axis(
    controls: Res<ViewportControls>,
    views: Views,
    cameras: Query<(Entity, &Transform, Has<SceneEditorCamera>)>,
    mut roots: Query<(Entity, &ViewportHost, &mut Node), (With<SceneEditorOrientationAxisRoot>, Without<SceneEditorOrientationAxisLine>, Without<SceneEditorOrientationAxisEndpoint>)>,
    mut cached_rotation: Local<Option<(Entity, Quat)>>,
    mut lines: OrientationLines,
    mut endpoints: OrientationEndpoints,
) {
    if !views.editor.open || lines.is_empty() || endpoints.is_empty() { return; }
    let Ok((entity, &host, mut root)) = roots.single_mut() else { return; };
    let visible = host == ViewportHost::Scene || views.preview.as_ref().is_some_and(|preview| {
        preview.render_visible && matches!(preview.content, crate::ui::asset_preview::types::AssetPreviewContent::Model {
            phase: crate::ui::asset_preview::types::AssetPreviewPhase::Ready, ..
        })
    });
    let display = if visible { Display::Flex } else { Display::None };
    if root.display != display { root.display = display; }
    if !visible { return; }
    let camera = views.camera(host).and_then(|id| cameras.get(id).ok())
        .or_else(|| (host == ViewportHost::Scene).then(|| cameras.iter().find(|(_, _, scene)| *scene)).flatten());
    let Some((_, camera, _)) = camera else { return; };
    // 只有一套方向轴。切回同一相机时要和上一次实际显示的旋转比较。
    let rotation = Quat::from_rotation_y(-views.front_yaw(host)) * camera.rotation;
    if *cached_rotation != Some((entity, rotation)) {
        (controls.sync_axis)(rotation, host, &mut lines, &mut endpoints);
        *cached_rotation = Some((entity, rotation));
    }
}

/// 资产未登记为场景时仍安装同一套方向球。
pub(crate) fn install(app: &mut App) {
    use crate::ui::tooltips::{EditorTooltipTarget, TooltipAction};
    // 方向轴不依赖场景的提示词枚举，创建按钮时由宿主一次性补齐同一提示组件。
    app.register_required_components_with::<SceneEditorOrientationAxisEndpoint, EditorTooltipTarget>(
        || EditorTooltipTarget(TooltipAction::OrientationAxis))
        .register_required_components_with::<OrientationProjectionToggle, EditorTooltipTarget>(
            || EditorTooltipTarget(TooltipAction::OrientationProjection))
        .add_systems(Update, setup_editor_orientation_axis)
        .add_systems(Update, orientation_axis_input.in_set(crate::SceneEditorSystemSet::Input)
            .after(crate::authoring::mesh_edit::MeshEditInput)
            .before(super::placement_move::handle_placement_move)
            .before(super::control_editor_viewport))
        .add_systems(Update, sync_editor_orientation_axis.in_set(crate::SceneEditorSystemSet::Cursor));
}

#[cfg(test)]
#[path = "orientation_axis_tests.rs"]
mod tests;
