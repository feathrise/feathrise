//! 场景和独立文件使用同一个可见行池。字段和行内按钮由会话在分配时一次绑定。

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::{
    tree::{
        GltfRowCaption, GltfRowGuide, SceneEditorGltfBrowserList, SceneEditorGltfBrowserListContent,
        SceneEditorGltfBrowserRowText, Slot as AssetSlot, TreeRowBindings, TreeRowEntities, TreeRows, style::*,
    },
    workbench::{EditorTooltipTarget, SceneTreeName, TooltipAction},
};
use feathrise_editor_ui::{InteractionButton, colors, continuous_list::pool_capacity};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, spawn_gltf_browser_rows.in_set(TreeRows).in_set(SceneEditorSystemSet::Presentation));
}

/// 使用唯一的真实树视区。首次布局前可以按默认高度建池，隐藏后继续保留现有槽。
fn scene_tree_viewport_height(tree: &Query<&ComputedNode, With<SceneEditorGltfBrowserList>>) -> Option<f32> {
    tree.single().ok().and_then(measured_height)
}

/// 可见行池只随视口尺寸调整，展开模型继续复用现有行实体。
pub fn spawn_gltf_browser_rows(
    mut commands: Commands,
    bindings: Res<TreeRowBindings>,
    lists: Query<(Entity, Option<&Children>), With<SceneEditorGltfBrowserListContent>>,
    tree: Query<&ComputedNode, With<SceneEditorGltfBrowserList>>,
    asset_server: Res<AssetServer>, // 统一加载项目中文字体。
) {
    let height = scene_tree_viewport_height(&tree);
    let capacity = pool_capacity(height.unwrap_or(SCENE_OBJECT_DEFAULT_VIEWPORT_HEIGHT), 1, SCENE_OBJECT_ROW_PITCH);
    for (container, children) in &lists {
        let existing = children.map_or(0, |children| children.len());
        if height.is_none() && existing > 0 { continue; } // 隐藏页尚未测量，保留原行池。
        if let Some(children) = children {
            for row in children.iter().skip(capacity) {
                commands.entity(row).despawn();
            }
        }
        if existing >= capacity { continue; }
        let font = feathrise_editor_core::editor_font(&asset_server, "fonts/open_source/noto_sans/cjk/NotoSansCJKsc-VF.otf");
        for slot in existing..capacity {
            let row = commands.spawn((
                ChildOf(container),
                InteractionButton,
                EditorTooltipTarget(TooltipAction::SceneTreeName),
                bevy::ui::RelativeCursorPosition::default(),
                AssetSlot::default(),
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute, // 内容层布局保留完整树，行按实际索引定位。
                    width: percent(100),
                    min_width: px(0),
                    height: px(feathrise_editor_ui::metrics::ROW_HEIGHT),
                    flex_shrink: 0.0,
                    align_items: AlignItems::Center,
                    padding: UiRect { left: tree_row_left(0), right: px(5), ..UiRect::ZERO },
                    column_gap: px(TREE_BRANCH_GAP),
                    border_radius: BorderRadius::all(px(2)),
                    overflow: Overflow::clip_x(),
                    ..default()
                },
                BackgroundColor(colors::PANEL_BG),
                BorderColor::all(colors::COPPER_BORDER_WEAK),
            )).id();
            // 引导线画在父级缩进内，箭头与类型图标共用原行，保留名称的命中区。
            commands.spawn((ChildOf(row), GltfRowGuide, Pickable::IGNORE, Visibility::Hidden,
                Node { position_type: PositionType::Absolute, left: px(0), top: px(0),
                    width: px(1), height: px(SCENE_OBJECT_ROW_PITCH), ..default() },
                UiTransform::default(), BackgroundColor(colors::COPPER_BORDER_WEAK)));
            let branch = commands.spawn_scene(tree_object_branch_button()).insert((
                ChildOf(row),
                bevy::ui::InteractionDisabled, Visibility::Hidden, Pickable::IGNORE,
            )).id();
            // 单独裁切图标和文字区，为三个行内按钮保留固定宽度。
            let caption = commands.spawn((ChildOf(row), GltfRowCaption, Node {
                flex_grow: 1.0, flex_basis: px(0), min_width: px(0),
                align_items: AlignItems::Center, column_gap: px(TREE_CAPTION_GAP),
                overflow: Overflow::clip_x(), ..default()
            }, Pickable::IGNORE)).id();
            commands.spawn_scene(gltf_row_icon()).insert(ChildOf(caption));
            commands.spawn((
                ChildOf(caption),
                SceneEditorGltfBrowserRowText,
                SceneTreeName,
                Text::new(""),
                TextFont {
                    font: font.clone().into(),
                    font_size: feathrise_editor_ui::metrics::FONT_CONTROL.into(),
                    ..default()
                },
                TextColor(colors::TEXT_PRIMARY),
                TextLayout::no_wrap(),
                Node { min_width: px(0), ..default() },
                Pickable::IGNORE,
            ));
            let toggles = TreeRowToggle::ALL.map(|kind| {
                let button = commands.spawn_scene(tree_toggle_button(kind))
                    .insert((ChildOf(row), bevy::ui::InteractionDisabled)).id();
                commands.spawn_scene(tree_toggle_icon()).insert(ChildOf(button));
                (kind, button)
            });
            (bindings.0)(&mut commands, TreeRowEntities { slot, row, branch, toggles });
        }
    }
}
