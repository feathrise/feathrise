//! 中央工作区底部分隔与尺寸分配。只移动唯一面板的布局和鼠标所有权。

use bevy::{
    prelude::*,
    text::FontSourceTemplate,
};
use feathrise_editor_ui::{UiInteraction, animation_timeline as timeline, metrics};

use feathrise_editor_animation_model::{
    media::{AssetPreviewNavigation, AssetPreviewState, AssetPreviewWorkspace},
};
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_ui::colors;
use super::{context::AnimationContext, docking, resources::AnimationEditorState};
pub(super) use feathrise_editor_core::animation_timeline::DockLayout as Layout;

#[cfg(feature = "validation")]
use feathrise_editor_animation_model::media::AssetPreviewCanvas;

use feathrise_editor_animation_model::assembly::{AnimationDock as Dock, AnimationSplitter as Splitter, SceneTimelineHost};

#[derive(Component, Clone, Copy, Default)]
pub(super) struct Body;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct Waiting;

pub fn scene() -> impl Scene {
    bsn! {
        Dock @timeline::dock()
        Children [
            Splitter @timeline::dock_splitter()
        --
            Body @timeline::dock_body()
            Children [
                Waiting
                Text("")
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(metrics::FONT_CONTROL) }
                TextColor(colors::TEXT_MUTED)
                Node { display: Display::None, padding: UiRect::all(px(8)) }
            ]
        ]
    }
}

/// 两类文档只发布当前来源身份，同一条分隔线在切换时取消旧捕获。
pub(super) fn publish_target(
    context: AnimationContext,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    animation: Res<AnimationEditorState>,
    navigation: Option<Res<AssetPreviewNavigation>>,
    scene: Option<Res<SceneTimelineHost>>,
    center: Query<&ComputedNode, With<feathrise_editor_core::viewport::ViewportWorkspace>>,
    mut splitter: Query<&mut timeline::DockTarget, With<Splitter>>,
) {
    let Ok(mut target) = splitter.single_mut() else { return; };
    *target = timeline::DockTarget::default();
    let Ok(center) = center.single() else { return; };
    let available = center.size().y * center.inverse_scale_factor();
    let can_start = !context.guard.blocked()
        && context.numeric.as_ref().is_none_or(|numeric| numeric.entity.is_none())
        && !context.host.layout_dragging && !context.host.scene_dragging;
    if let Some(scene) = scene.filter(|scene| scene.open) {
        *target = timeline::DockTarget { owner: Some(1), revision: scene.identity.unwrap_or_default(),
            available, can_start: can_start && scene.editable };
    } else if context.available(&preview, &media) && media.active(context.host.tab) && animation.timeline_shown()
        && let Some(file) = media.expanded.as_ref()
    {
        *target = timeline::DockTarget { owner: Some(file.id.wrapping_mul(2)), available,
            can_start: can_start && !animation.owns_mouse() && navigation.as_ref().is_none_or(|preview| !preview.dragging()),
            ..default() };
    }
}

pub(super) fn sync(
    context: docking::Context,
    animation: Res<AnimationEditorState>,
    layout: Res<Layout>,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    center: Query<&ComputedNode, With<feathrise_editor_core::viewport::ViewportWorkspace>>,
    mut nodes: Query<(&mut Node, Has<Dock>), Or<(With<Dock>, With<Waiting>)>>,
    mut splitter: Query<(&UiInteraction, &mut BackgroundColor), With<Splitter>>,
    mut status: Query<&mut Text, With<Waiting>>,
) {
    let glb = context.timeline_visible(&animation);
    let visible = context.scene().is_some() || glb;
    let waiting = glb && !animation.visible() && !animation.editing_animation();
    let available = center.single().ok().map(|node| node.size().y * node.inverse_scale_factor());
    let height = available.map_or(layout.preferred_height, |available| layout.height(available));
    for (mut node, dock) in &mut nodes {
        // 中央画布继续由资产预览表现系统分配剩余高度，分隔器只写下方宿主尺寸。
        let shown = if dock { visible } else { waiting };
        let display = if shown {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if dock && node.height != px(height) {
            node.height = px(height);
        }
    }
    if waiting && let Ok(mut status) = status.single_mut() {
        // 载入失败仍使用同一位置回显实际错误，不把失败显示成永久载入。
        let locale = locale.as_deref().copied().unwrap_or_default();
        let wanted = locale.editor_notice(&animation.status);
        if status.as_str() != wanted.as_ref() {
            **status = wanted.into_owned();
        }
    }
    if let Ok((interaction, mut color)) = splitter.single_mut() {
        color.set_if_neq(BackgroundColor(if layout.owner().is_some() {
            colors::SELECT_BG_PRESSED
        } else if *interaction != UiInteraction::None {
            colors::SELECT_BG_HOVER
        } else {
            colors::PANEL_BG_STRONG
        }));
    }
}

#[cfg(feature = "validation")]
pub struct AnimationTimelineDockProbe {
    pub splitter: Entity,
    pub splitter_center: Vec2,
    pub canvas_height: f32,
    pub timeline_height: f32,
    pub canvas_bottom: f32,
    pub timeline_top: f32,
    pub dragging: bool,
}

#[cfg(feature = "validation")]
pub fn timeline_dock_probe(world: &mut World) -> Option<AnimationTimelineDockProbe> {
    let (splitter, splitter_node, splitter_transform) = world
        .query_filtered::<(Entity, &ComputedNode, &bevy::ui::UiGlobalTransform), With<Splitter>>()
        .single(world).ok()?;
    let splitter_center = splitter_transform.affine().translation;
    if splitter_node.size().min_element() <= 1.0 {
        return None;
    }
    let (canvas, canvas_transform) = world
        .query_filtered::<(&ComputedNode, &bevy::ui::UiGlobalTransform), With<AssetPreviewCanvas>>()
        .single(world).ok()?;
    let canvas_height = canvas.size().y;
    let canvas_bottom = canvas_transform.affine().translation.y + canvas_height * 0.5;
    let (timeline, timeline_transform) = world
        .query_filtered::<(&ComputedNode, &bevy::ui::UiGlobalTransform), With<Body>>()
        .single(world).ok()?;
    let timeline_height = timeline.size().y;
    let timeline_top = timeline_transform.affine().translation.y - timeline_height * 0.5;
    (canvas_height > 1.0 && timeline_height > 1.0).then(|| AnimationTimelineDockProbe {
        splitter,
        splitter_center,
        canvas_height,
        timeline_height,
        canvas_bottom,
        timeline_top,
        dragging: world.resource::<Layout>().dragging(),
    })
}
