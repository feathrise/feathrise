//! 场景与资产实例共用的视口画布；宿主只追加自己的渲染表面和业务叠层。

use bevy::{
    prelude::*,
    ui::{FocusPolicy, RelativeCursorPosition},
};
use feathrise_editor_ui::UiInteraction;

use super::components::{DocumentCanvas, MediaSurface, ViewportCanvas, ViewportHost, ViewportWorkspace};
use crate::ui::{asset_preview::types::AssetPreviewCanvas, viewport_toolbar::ViewportToolbarShell};
use crate::components::SceneEditorViewport;
use crate::ui::theme as colors;

/// 三维文档的唯一装配入口。标签只替换内容表面和当前编辑目标，不创建工作台。
pub(crate) fn workspace(scene_surface: impl Scene, docks: Vec<Box<dyn Scene>>) -> impl Scene {
    bsn! {
        ViewportWorkspace
        ~{workspace_node()}
        BackgroundColor(colors::MODEL_PREVIEW_BG)
        Children [
            @crate::ui::viewport_toolbar::viewport_toolbar()--
            DocumentCanvas @canvas(ViewportHost::Scene) Children [
                @scene_surface--
                // 关节点和其他操纵器跟随文档画布，切换场景与文件时只更换下方的内容。
                @crate::ui::asset_preview::rigging::scene::dots()
            ]--
            {docks}
        ]
    }
}

/// 只在切换文档种类时改挂内容层。编辑画布、工具栏、操纵器和停靠区始终存活。
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct DocumentViewport<'w, 's> {
    root: Query<'w, 's, Entity, With<ViewportWorkspace>>,
    canvas: Query<'w, 's, (Entity, &'static mut ViewportCanvas), With<DocumentCanvas>>,
    scene: Query<'w, 's, Entity, With<SceneEditorViewport>>,
    model: Query<'w, 's, Entity, With<MediaSurface>>,
    toolbar: Query<'w, 's, (Entity, &'static mut ViewportToolbarShell, &'static ChildOf)>,
    controls: Query<'w, 's, (&'static mut ViewportHost, Option<&'static mut feathrise_editor_ui::EditorButtonClick>)>,
}

impl DocumentViewport<'_, '_> {
    pub(crate) fn bind(&mut self, commands: &mut Commands, panel: Entity, document: ViewportHost, embedded: bool) {
        let (Ok(root), Ok((canvas, mut active)), Ok((toolbar, mut shell, parent))) =
            (self.root.single(), self.canvas.single_mut(), self.toolbar.single_mut()) else { return; };
        if active.0 != document {
            let (Ok(scene), Ok(model)) = (self.scene.single(), self.model.single()) else { return; };
            active.0 = document;
            let file = document == ViewportHost::Asset;
            commands.entity(scene).insert(surface_node(!file));
            if file {
                // 预览交出鼠标所有权，只有主画布拥有三维导航和快捷键。
                commands.entity(model).remove::<(ViewportCanvas, AssetPreviewCanvas, UiInteraction)>().insert(FocusPolicy::Pass);
                commands.entity(canvas).insert(AssetPreviewCanvas).insert_children(0, &[model]);
            } else {
                commands.entity(canvas).remove::<AssetPreviewCanvas>();
                commands.entity(model).insert((ViewportCanvas(ViewportHost::Asset), AssetPreviewCanvas, UiInteraction::default(), FocusPolicy::Block));
                commands.entity(panel).insert_children(0, &[model]);
            }
        }
        // 水体等预设借用同一条工具栏；侧栏文件预览不会创建编辑工具。
        let dock = if embedded { panel } else { root };
        if parent.parent() != dock {
            commands.entity(dock).insert_children(0, &[toolbar]);
        }
        let owner = if embedded { ViewportHost::Asset } else { document };
        if shell.0 != owner {
            shell.0 = owner;
            for (mut target, click) in &mut self.controls {
                target.set_if_neq(owner);
                if let Some(mut click) = click { click.invalidate(); }
            }
        }
    }
}

pub(crate) fn surface_node(visible: bool) -> Node {
    Node {
        display: if visible { Display::Flex } else { Display::None },
        position_type: PositionType::Absolute, width: percent(100), height: percent(100),
        ..default()
    }
}

/// 预览内容与三维工作台都按可用高度伸缩。
pub(crate) fn workspace_node() -> Node {
    Node {
        width: percent(100),
        flex_grow: 1.0,
        min_height: px(0),
        min_width: px(0),
        flex_direction: FlexDirection::Column,
        row_gap: px(0),
        ..default()
    }
}

/// 同一画布负责裁剪、伸缩与输入命中，宿主各自提供内容及相机。
pub(crate) fn canvas(host: ViewportHost) -> impl Scene {
    bsn! {
        ~{ViewportCanvas(host)}
        RelativeCursorPosition::default()
        UiInteraction::default()
        ~{FocusPolicy::Block}
        ~{canvas_node()}
        BackgroundColor(colors::MODEL_PREVIEW_BG)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

/// 场景动画和中央资产可随分隔条缩小；侧栏另外提供最小高度。
pub(crate) fn canvas_node() -> Node {
    Node {
        position_type: PositionType::Relative,
        width: percent(100),
        flex_grow: 1.0,
        min_height: px(0),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        overflow: Overflow::clip(),
        border: UiRect::all(px(1)),
        border_radius: BorderRadius::all(px(2)),
        ..default()
    }
}
