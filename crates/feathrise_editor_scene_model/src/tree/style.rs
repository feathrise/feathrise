//! 根行与虚拟行池共用交互优先级，选中、悬停和有效落点不互相掩盖。

use feathrise_editor_ui::{InteractionButton, UiInteraction};
use feathrise_editor_ui::colors;
use crate::workbench::EditorTooltipTarget;
pub use crate::browser::TreeRowToggle;
use bevy::prelude::*;
use super::SceneEditorGltfBrowserRowGlyph;

const TREE_BRANCH_SLOT_WIDTH: f32 = 12.0;
const TREE_BRANCH_MARGIN_LEFT: f32 = -4.0;
const TREE_ROW_INSET: f32 = 5.0;
pub const TREE_DISCLOSURE_WIDTH: f32 = 18.0;
pub const TREE_DISCLOSURE_ICON_SIZE: f32 = 14.0;
pub const TREE_INDENT: f32 = 14.0;
pub const TREE_CONTENT_INSET: f32 = TREE_INDENT;
pub const TREE_ROOT_BORDER: f32 = 1.0;
pub const TREE_ICON_SIZE: f32 = 16.0;
pub const TREE_BRANCH_GAP: f32 = 2.0;
pub const TREE_CAPTION_GAP: f32 = 5.0;

pub fn tree_row_left(depth: usize) -> Val {
    px(TREE_ROW_INSET + depth as f32 * TREE_INDENT)
}

/// 同级类型图标同列；每行只占一个窄箭头槽，层级变化只增加缩进。
pub fn tree_row_icon_left(depth: usize, width: f32) -> Val {
    px(TREE_ROW_INSET + depth as f32 * TREE_INDENT + TREE_BRANCH_SLOT_WIDTH + TREE_BRANCH_GAP + (TREE_ICON_SIZE - width) * 0.5)
}

/// 根行的边框计入左边距，正文从根行的下一档开始。
pub fn tree_root_row_left() -> Val {
    px(TREE_ROW_INSET - TREE_ROOT_BORDER)
}

pub fn tree_parent_guide_x(depth: usize) -> f32 {
    TREE_ROW_INSET + depth.saturating_sub(1) as f32 * TREE_INDENT + TREE_BRANCH_MARGIN_LEFT + TREE_DISCLOSURE_WIDTH * 0.5
}

fn tree_branch_node(width: f32) -> Node {
    Node {
        width: px(width), height: px(21), flex_shrink: 0.0,
        // 展开控件可以覆盖类型图标列，抵消新增宽度后，图标和名称仍在原位。
        margin: UiRect {
            left: px(TREE_BRANCH_MARGIN_LEFT),
            right: px(TREE_BRANCH_SLOT_WIDTH - width - TREE_BRANCH_MARGIN_LEFT),
            ..UiRect::ZERO
        },
        padding: UiRect::left(px((TREE_DISCLOSURE_WIDTH - TREE_DISCLOSURE_ICON_SIZE) * 0.5)),
        align_items: AlignItems::Center,
        border_radius: BorderRadius::all(px(3)), ..default()
    }
}

/// 没有类型图标的显示入口使用单独的箭头槽。
pub fn tree_branch_button() -> impl Scene {
    tree_branch_control(TREE_DISCLOSURE_WIDTH)
}

/// 对象分支的展开区延伸到名称起点，覆盖箭头和类型图标。
pub fn tree_object_branch_button() -> impl Scene {
    tree_branch_control(TREE_DISCLOSURE_WIDTH + TREE_ICON_SIZE + TREE_CAPTION_GAP)
}

fn tree_branch_control(width: f32) -> impl Scene {
    bsn! { InteractionButton ~{tree_branch_node(width)} BackgroundColor(Color::NONE)
        Children [ImageNode::default()
            Node { width: px(TREE_DISCLOSURE_ICON_SIZE), height: px(TREE_DISCLOSURE_ICON_SIZE), flex_shrink: 0.0 } Pickable::IGNORE] }
}

pub fn tree_section_header() -> Node {
    Node {
        width: percent(100), min_width: px(0), height: px(24),
        // 分类复用普通容器的箭头槽，名称、同级图标和右侧操作按固定列排列。
        padding: UiRect { left: tree_row_left(0), right: px(4), ..UiRect::ZERO },
        border_radius: BorderRadius::all(px(2)), align_items: AlignItems::Center,
        column_gap: px(TREE_BRANCH_GAP), flex_shrink: 0.0, ..default()
    }
}

pub fn load_tree_branch_images(server: &AssetServer) -> [Handle<Image>; 2] {
    ["tree_expand", "tree_collapse"].map(|name| server.load(format!("icons/editor/{name}.png")))
}

pub fn sync_tree_branch_icon(
    collapsed: bool, available: bool, images: &[Handle<Image>; 2], image: &mut Mut<'_, ImageNode>,
) {
    let handle = &images[usize::from(!collapsed)];
    if &image.image != handle { image.image = handle.clone(); }
    let color = if available { colors::TEXT_PRIMARY } else { colors::TEXT_MUTED };
    if image.color != color { image.color = color; }
}

pub fn tree_branch_fill(available: bool, interaction: UiInteraction) -> BackgroundColor {
    BackgroundColor(match (available, interaction) {
        (true, UiInteraction::Pressed) => colors::SELECT_BG_PRESSED,
        (true, UiInteraction::Hovered) => colors::SELECT_BG_HOVER,
        _ => Color::NONE,
    })
}

pub fn tree_row_colors(
    selected: bool,
    drop_target: bool,
    interaction: UiInteraction,
) -> (Color, BorderColor) {
    let background = if drop_target {
        colors::SELECT_BG_HOVER
    } else {
        match interaction {
            UiInteraction::Pressed => colors::SELECT_BG_PRESSED,
            UiInteraction::Hovered => colors::SELECT_BG_HOVER,
            UiInteraction::None if selected => colors::SELECT_BG,
            UiInteraction::None => colors::PANEL_BG,
        }
    };
    let border = BorderColor::all(
        if drop_target || selected || interaction != UiInteraction::None {
            colors::COPPER_BORDER
        } else {
            colors::COPPER_BORDER_WEAK
        },
    );
    (background, border)
}

#[derive(Component, Clone, Copy)]
pub struct TreeToggleControl(pub TreeRowToggle);

/// 场景树各对象共用固定按钮尺寸、提示和图标，由各列表绑定自己的作者目标。
pub fn tree_toggle_button(toggle: TreeRowToggle) -> impl Scene {
    let tooltip = toggle.tooltip();
    bsn! { InteractionButton EditorTooltipTarget(tooltip) ~{TreeToggleControl(toggle)}
        Node { width: px(18), height: px(21), flex_shrink: 0.0, border: px(0),
            border_radius: BorderRadius::all(px(3)), align_items: AlignItems::Center, justify_content: JustifyContent::Center }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK) }
}

pub fn tree_toggle_icon() -> impl Scene {
    bsn! { ImageNode::default()
        Node { width: px(14), height: px(14), flex_shrink: 0.0 } Pickable::IGNORE }
}

pub fn load_tree_toggle_images(server: &AssetServer) -> [Handle<Image>; 6] {
    ["enabled", "disabled", "visible", "hidden", "locked", "unlocked"]
        .map(|name| server.load(format!("icons/editor/mesh_{name}.png")))
}

pub fn tree_toggle_colors(
    available: bool, active: bool, interaction: UiInteraction,
) -> (BackgroundColor, BorderColor) {
    let fill = match (available, interaction, active) {
        (true, UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
        (true, UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
        (_, _, true) => colors::SELECT_BG,
        _ => colors::BUTTON_DEV_SMALL_NORMAL,
    };
    let border = if active { colors::COPPER_BORDER } else { colors::COPPER_BORDER_WEAK };
    (BackgroundColor(fill), BorderColor::all(border))
}

pub fn sync_tree_toggle_icon(
    toggle: TreeRowToggle, active: bool, images: &[Handle<Image>; 6], image: &mut Mut<'_, ImageNode>,
) {
    let pair = match toggle {
        TreeRowToggle::Participation => 0,
        TreeRowToggle::Visibility => 2,
        TreeRowToggle::Lock => 4,
    };
    let handle = &images[pair + usize::from(!active)];
    if &image.image != handle { image.image = handle.clone(); }
    let color = if !active && toggle != TreeRowToggle::Lock { colors::TEXT_MUTED } else { colors::TEXT_PRIMARY };
    if image.color != color { image.color = color; }
}


/// 场景网格与子场景的连续滚动入口，滚轮先交给列表，到达首尾才交还场景树。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneObjectListScroll;

pub const SCENE_OBJECT_LIST_ROWS: usize = 10;
pub const SCENE_OBJECT_ROW_PITCH: f32 = 27.0;
pub const SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT: f32 =
    (SCENE_OBJECT_LIST_ROWS - 2) as f32 * SCENE_OBJECT_ROW_PITCH - 3.0;

/// 类型图标不独占输入，由树行或其展开控件接收点击。
pub fn gltf_row_icon() -> impl Scene {
    bsn! { SceneEditorGltfBrowserRowGlyph ImageNode::default() Pickable::IGNORE
        Node { width: px(TREE_ICON_SIZE), height: px(TREE_ICON_SIZE), flex_shrink: 0.0 } }
}

/// 固定行池只根据唯一滚动区的真实栏高分配，隐藏时保留已生成的槽位。
pub fn measured_height(node: &ComputedNode) -> Option<f32> {
    let height = node.size().y * node.inverse_scale_factor();
    (height.is_finite() && height > 0.0).then_some(height)
}

/// 摆放树以实际栏高为上限，窗口留有空间时直接显示八行以后的对象。
pub fn fit_scene_object_list_in_height(
    count: usize, height_limit: f32, reset: bool, reveal: Option<usize>,
    viewport: &mut Node, content: &mut Node, scroll: &mut ScrollPosition,
) -> usize {
    let content_height = (count as f32 * SCENE_OBJECT_ROW_PITCH - 3.0).max(0.0);
    let viewport_height = content_height.min(height_limit);
    viewport.display = if count == 0 { Display::None } else { Display::Flex };
    viewport.height = px(viewport_height);
    content.height = px(content_height);
    if reset { scroll.y = 0.0; }
    if let Some(index) = reveal.filter(|index| *index < count) {
        let top = index as f32 * SCENE_OBJECT_ROW_PITCH;
        if top < scroll.y { scroll.y = top; }
        else if top + 24.0 > scroll.y + viewport_height {
            scroll.y = top + 24.0 - viewport_height;
        }
    }
    scroll.y = scroll.y.clamp(0.0, content_height - viewport_height);
    ((scroll.y / SCENE_OBJECT_ROW_PITCH).floor() as usize).saturating_sub(1)
}
