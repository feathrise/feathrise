//! 唯一资产画布在侧栏、中央媒体页和应用提交的实际宿主间迁移；不包含任何游戏预设类型。

use bevy::{ecs::system::SystemParam, prelude::*};
use crate::{game_authoring::ExternalAssetPreviewRequest, resources::SceneEditorState};
use super::{EmbeddedPrimitivePreviewHost, types::{AssetPreviewPanel, AssetPreviewState}, components::{AssetPreviewCenterHost, AssetPreviewSidebarFrame}, AssetPreviewWorkspace};
use crate::ui::vegetation_preset_editor::VegetationPresetEditorState;

#[derive(SystemParam)]
pub(crate) struct AssetPreviewMounts<'w, 's> {
    panels: Query<'w, 's, (Entity, Option<&'static ChildOf>), With<AssetPreviewPanel>>,
    homes: Query<'w, 's, Entity, With<AssetPreviewSidebarFrame>>,
    embedded: Query<'w, 's, Entity, With<EmbeddedPrimitivePreviewHost>>,
}

impl AssetPreviewMounts<'_, '_> {
    pub(crate) fn park_embedded_panel(&self, commands: &mut Commands) {
        let Ok((panel, Some(parent))) = self.panels.single() else { return; };
        if self.embedded.contains(parent.parent()) {
            // 先解除父子关系，再由工作台销毁旧正文。公共画布和输入实体必须存活。
            if let Ok(home) = self.homes.single() {
                commands.entity(panel).insert(ChildOf(home));
            } else {
                commands.entity(panel).remove::<ChildOf>();
            }
        }
    }
}

pub(super) fn mount_asset_preview_panel(
    mut commands: Commands,
    editor: Res<SceneEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    media: Option<Res<AssetPreviewWorkspace>>,
    external: Res<ExternalAssetPreviewRequest>,
    controller: Option<Res<super::documents::animation_controller::ControllerPreviewRequest>>,
    preview: Option<Res<AssetPreviewState>>,
    mounts: AssetPreviewMounts,
    mut centers: Query<(Entity, &mut Node), With<AssetPreviewCenterHost>>,
    mut idle: Query<&mut Node, (With<super::EmbeddedPreviewIdle>, Without<AssetPreviewCenterHost>)>,
    mut original: Local<Option<Entity>>,
) {
    let Ok((panel, parent)) = mounts.panels.single() else { return; };
    let parent = parent.map(ChildOf::parent);
    let center = centers.single_mut().ok();
    let central = editor.open && media.as_ref().is_some_and(|media| media.active(workspace.active_tab));
    let controller = controller.as_deref().filter(|_| editor.open).and_then(|request| request.host);
    let embedded = editor.open && preview.as_ref().is_some_and(|state| state.embedded_primitive.is_some());
    if original.is_none() && let Some(parent) = parent
        && center.as_ref().is_none_or(|(id, _)| *id != parent)
        && external.host != Some(parent) && controller != Some(parent) && !mounts.embedded.contains(parent)
    {
        *original = Some(parent);
    }
    let home = mounts.homes.single().ok().or(*original);
    let target = if controller.is_some() { controller }
        else if central { center.as_ref().map(|(id, _)| *id) }
        else if embedded { mounts.embedded.single().ok().or(home) }
        else if editor.open && external.active { external.host.or(home) }
        else { home };
    if let Some(target) = target && Some(target) != parent {
        commands.entity(panel).insert(ChildOf(target));
    }
    for mut node in &mut idle {
        let display = if embedded { Display::None } else { Display::Flex };
        if node.display != display { node.display = display; }
    }
    if let Some((_, mut node)) = center {
        let display = if central { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
}
