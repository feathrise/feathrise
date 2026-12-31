//! 完整实例属性面板的显隐、摘要、数值模型和动作按钮视觉同步。

use feathrise_editor_ui::UiInteraction;
use super::batch::{MixedNumber, Value};
use bevy::prelude::*; // Commands、Node、文本、颜色、查询和资源。
use feathrise_editor_ui::{
    NumericFieldSync, NumericInputConfig, NumericInputDisabled, NumericInputScrubConfig,
    NumericInputValue, NumericRefresh, NumericValue,
    normalize_numeric_value, round_to_decimals,
};
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementHeightMode}; // 摘要与两种持久高度模式选中态读取正式数据枚举。
use feathrise_editor_core::EditorSettings; // 三类变换拖动手感的当前持久值。 // 公共输入继续拥有焦点、指针捕获、范围和权威显示同步。

use super::{
    SceneEditorPlacementTransformActionButton, SceneEditorPlacementTransformPanel,
    SceneEditorPlacementTransformSummary, PlacementTransformAction,
    PlacementTransformField, PlacementTransformInputState, selected_target,
    PlacementPropertiesSection, SceneEditorCuboidGeometryRow, SceneEditorAnimationRotationRow,
}; // 当前面板marker、字段、动作和吸附模式。
use crate::authoring::EditorAuthoringSession; // 当前完整记录和场景边界来自作者草稿。
use crate::resources::SceneEditorState; // F12生命周期、选择场景与保存状态。
use crate::ui::gltf_browser::EditorGltfBrowserState; // 完整实例选择和O(1)结构索引。

/// 选择、撤销、设置或结构换代后原地同步完整资产属性面板。
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_placement_transform_panel(
    modals: crate::ui::input_ownership::EditorModals,
    mut commands: Commands, // 切换源节点标记，按需挂载灯光和风场特有控件。
    special_controls: Query<(Entity, Has<super::scene::LightControlsInstalled>, Has<super::scene::WindZoneControlsInstalled>),
        With<SceneEditorPlacementTransformPanel>>,
    editor: Res<SceneEditorState>,          // F12与当前场景状态决定可编辑性。
    browser: Res<EditorGltfBrowserState>, // 当前完整实例选择。
    session: Res<EditorAuthoringSession>, // 当前记录、修订和场景清单。
    settings: (Res<EditorSettings>, Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
        Option<Res<crate::ui::scene_motion::Workbench>>, Option<Res<crate::viewport::placement_move::PlacementMoveState>>,
        Option<Res<crate::ui::scene_source_glb::SourceNodeInspector>>,
        Option<Res<feathrise_editor_ui::localization::EditorLocale>>), // 网格、动画和灯光手势共享所选对象的属性。
    mut state: ResMut<PlacementTransformInputState>, // 吸附目标失效时收口模式，活动期间禁用数字框。
    mut fields: NumericFieldSync,
    (sources, courtyard): (super::multi::Sources, Option<Res<crate::authoring::courtyards::CourtyardAuthoringState>>),
    mut panels: Query<
        (&mut Node, Option<&PlacementPropertiesSection>, Has<SceneEditorCuboidGeometryRow>, Has<SceneEditorAnimationRotationRow>, Has<super::scene::MixedMode>),
        (
            Or<(With<SceneEditorPlacementTransformPanel>, With<PlacementPropertiesSection>, With<SceneEditorCuboidGeometryRow>, With<SceneEditorAnimationRotationRow>)>,
            Without<super::PlacementTransformInputSlot>,
            Without<SceneEditorPlacementTransformActionButton>,
        ),
    >, // 与槽位Node显式互斥。
    mut slots: Query<
        (&super::PlacementTransformInputSlot, &mut Node),
        (Without<SceneEditorPlacementTransformPanel>, Without<PlacementPropertiesSection>, Without<SceneEditorCuboidGeometryRow>, Without<SceneEditorAnimationRotationRow>, Without<SceneEditorPlacementTransformActionButton>),
    >,
    mut summaries: Query<&mut Text, With<SceneEditorPlacementTransformSummary>>, // 唯一身份与变换摘要。
    mut inputs: Query<(
        Entity,                       // 公共NumericInput业务根。
        &PlacementTransformField,
        Has<super::SourceTransformField>,
        Has<MixedNumber>,
        &NumericInputValue,           // 当前规范化显示值。
        Has<NumericInputDisabled>,    // 当前禁用标记。
        &mut NumericInputConfig,      // X/Z随场景清单动态更新范围。
        &mut NumericInputScrubConfig, // 左拖范围和三类持久倍率。
    )>,
    mut buttons: Query<
        (
            &UiInteraction,
            &SceneEditorPlacementTransformActionButton,
            Option<&mut feathrise_editor_ui::EditorButtonClick>,
            &mut Node,
            &mut BackgroundColor,
            &mut BorderColor,
        ),
        (Without<SceneEditorPlacementTransformPanel>, Without<PlacementPropertiesSection>, Without<SceneEditorCuboidGeometryRow>, Without<SceneEditorAnimationRotationRow>),
    >, // 面板与按钮Node必须静态互斥，建筑旋转只在适用时显示。
) {
    let mesh_editing = settings.1.as_ref().is_some_and(|state| state.active());
    let animation = settings.2.as_deref();
    let moving = settings.3.as_deref();
    let source = settings.4.as_deref().filter(|source| source.visible);
    let axes = source.and_then(|source| source.axes.as_ref());
    let locale = settings.5.as_deref().copied().unwrap_or_default();
    let settings = &settings.0;
    let relocation_valid = state.relocation_target.as_ref().is_none_or(|target| {
        editor.open
            && !session.saving
            && !editor.new_scene_dialog_open
            && browser.transform_placement_id() == Some(target.placement_id.as_str())
            && target.structure_revision == session.placement_structure_revision
            && target.authoring_revision == session.revision
            && session.draft.as_ref().is_some_and(|draft| {
                draft.scene_id == target.scene_id
                    && draft
                        .placements
                        .placements
                        .get(target.record_index)
                        .is_some_and(|record| record.id == target.placement_id)
            })
    }); // 关闭、保存、切换场景、结构变化、另选资产或其他作者动作都不能保留旧落点意图。
    if !relocation_valid {
        state.relocation_target = None; // Presentation边沿及时归还新资产放置和数值输入的鼠标资格。
    }
    let input_allowed = !modals.blocks_scene_edit(&editor);
    let available = source.is_none() && input_allowed && !mesh_editing && !state.relocation_armed() && !state.transaction_active();
    let batch_changed = state.bypass_change_detection().multi.refresh(
        &sources, &editor, &browser, &session, courtyard.as_deref(), available);
    if batch_changed {
        state.focus = None;
    }
    let batch = state.multi.binding().filter(|b| b.writable > 0);
    let target = if source.is_some() || state.multi.bound() { None } else { selected_target(&browser, &session) };
    let record = target.as_ref().and_then(|target| {
        session
            .draft
            .as_ref()
            .filter(|draft| draft.scene_id == target.scene_id)
            .and_then(|draft| draft.placements.placements.get(target.record_index))
            .filter(|record| record.id == target.placement_id)
    });
    let animation_target = animation.zip(target.as_ref())
        .filter(|(workbench, target)| workbench.owns(&target.scene_id, &target.placement_id));
    let editing_animation = animation_target.is_some();
    let animation_pose = animation_target.zip(record)
        .and_then(|((workbench, target), record)| workbench.pose_for(record, &target.scene_id));
    // 普通网格的数值只供当前帧插键，切回静态属性后不开放配方写入。首图元未就绪时不显示假值。
    let material_pose = record.is_some_and(|record| record.supports_scene_motion_material())
        && animation_pose.is_some_and(|pose| pose.color().is_some() && pose.roughness().is_some());
    let supported = |field: PlacementTransformField| batch.is_some_and(|b| b.field(field) != Value::Unavailable)
        || record.is_some_and(|record| field.supported_by(record))
        || material_pose && (field.material_color_axis().is_some() || field == PlacementTransformField::CuboidRoughness);
    let visible = editor.open && (record.is_some() || batch.is_some());
    // 先选中对应对象才安装专用槽，后续属性切换复用同一数值输入树。
    if editor.open && let Some(record) = record && let Ok((panel, lights_installed, wind_installed)) = special_controls.single() {
        if !lights_installed && crate::authoring::local_lights::parameters(&record.asset_target).is_some() {
            commands.spawn_scene(super::scene::light_controls()).insert(ChildOf(panel));
            commands.entity(panel).insert(super::scene::LightControlsInstalled);
        }
        if !wind_installed && crate::authoring::wind_zones::parameters(&record.asset_target).is_some() {
            commands.spawn_scene(super::scene::wind_zone_controls()).insert(ChildOf(panel));
            commands.entity(panel).insert(super::scene::WindZoneControlsInstalled);
        }
    }
    let is_building = record.is_some_and(|record| record.building_preset_id.is_some());
    let is_terrain_patch = record.is_some_and(|record| record.terrain_patch.is_some());
    let is_builtin = record.is_some_and(|record| record.asset_target.is_builtin());
    let collision_state = record.and_then(super::cuboid::collision_state);
    let has_size_recipe = record.is_some_and(|record| matches!(record.asset_target, ScenePlacementAssetTarget::Cuboid { .. }));
    let has_cutout = record.is_some_and(|record| {
        record
            .terrain_patch
            .as_ref()
            .is_some_and(|patch| patch.cutout.is_some())
    });
    for (slot, mut node) in &mut slots {
        let show = if axes.is_some() { slot.0.is_axis() } else {
            slot.0.available_in_mode(editing_animation) && (!slot.0.is_cutout() || has_cutout)
                && supported(slot.0)
        };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
    let rotation_xyz = editing_animation || record.is_some_and(|record|
        PlacementTransformField::RotationX.supported_by(record) && PlacementTransformField::RotationX.available_in_mode(false));
    for (mut panel, section, cuboid_geometry, animation_rotation, mixed) in &mut panels {
        // 分组只取决于选中的对象。时间轴仅接管有动画通道的值与提交目标。
        let show = if let Some(batch) = batch {
            match section {
                None => !cuboid_geometry && !animation_rotation,
                Some(PlacementPropertiesSection::DisplayLod) => !mixed || batch.display == Value::Mixed,
                Some(PlacementPropertiesSection::CollisionLod) => !mixed || batch.collision == Value::Mixed,
                _ => false,
            }
        } else if mixed {
            false
        } else if source.is_some() {
            !cuboid_geometry && match section {
                None => !animation_rotation || axes.is_some(),
                Some(PlacementPropertiesSection::Transform) => axes.is_some(),
                _ => false,
            }
        } else {
            visible && (!cuboid_geometry || has_size_recipe)
                && (!animation_rotation || rotation_xyz)
                && section.is_none_or(|section| (material_pose && *section == PlacementPropertiesSection::Material)
                    || record.is_some_and(|record| section.supported_by(record)))
        };
        let display = if show { Display::Flex } else { Display::None };
        if panel.display != display {
            panel.display = display;
        }
    }
    let summary = record.map_or_else(
        || "请选择场景树中的资产实例".to_owned(),
        |record| {
            let height_description = match record.height_mode {
                ScenePlacementHeightMode::FollowTerrain => {
                    format!("跟随地形 · 离地 {:.3} m", record.terrain_offset) // 开发者直接核对真正保持的不变量。
                }
                ScenePlacementHeightMode::FixedHeight => "固定高度".to_owned(), // 世界Y由位置字段显示，无需重复数值。
            };
            if let ScenePlacementAssetTarget::Cuboid { collision, .. } = record.asset_target {
                format!("{height_description} · 盒碰撞{}", if collision { "开启" } else { "关闭" })
            } else if let ScenePlacementAssetTarget::EditableCuboid { collision, .. } = record.asset_target {
                format!("{height_description} · 8点 / 12边 / 6面 · 网格碰撞{}", if collision { "开启" } else { "关闭" })
            } else if let ScenePlacementAssetTarget::EditableMesh { geometry, collision, .. } = &record.asset_target {
                format!("{height_description} · {}点 / {}边 / {}面 · 网格碰撞{}", geometry.vertex_count(), geometry.edges().len(), geometry.face_count(), if *collision { "开启" } else { "关闭" })
            } else if record.building_preset_id.is_some() {
                "建筑高度由五点地基校验；请使用受检落点与旋转。".to_owned()
            } else if record.terrain_patch.is_some() {
                "三维地形 · 源局部位置/旋转/缩放 · 保存后应用洞口".to_owned()
            } else {
                height_description
            } // 身份与来源由概览承担，坐标由原公共字段实时回显。
        },
    );
    let summary = locale.editor_notice(&summary);
    for mut text in &mut summaries {
        if text.as_str() != summary {
            summary.as_ref().clone_into(&mut text.0);
        }
    }

    // 旧清单的占位矩形不限制普通摆放。只有地形块的局部 X/Z 使用所属地形范围。
    let bounds = record.filter(|record| record.terrain_patch.is_some())
        .and_then(|record| crate::authoring::placement_record_bounds(session.draft.as_ref()?, record).ok());
    let context_editable = visible && input_allowed && !mesh_editing && !session.saving && !state.relocation_armed(); // 建筑只能走五点地基受检动作，禁用七个普通任意数值入口。
    let displayed_record = record.map(|record| target.as_ref().and_then(|target| moving?.light_preview(&target.scene_id, &record.id)).unwrap_or(record));
    for (entity, field, was_source, was_mixed, current, disabled, mut config, mut scrub) in &mut inputs {
        let node = axes.filter(|_| field.is_axis());
        // 同一输入根只交给一个写入方。切换归属时取消旧缓冲，等待上一轮鼠标捕获释放。
        let switched = node.is_some() != was_source;
        if switched {
            if node.is_some() {
                commands.entity(entity).insert(super::SourceTransformField(*field));
            } else {
                commands.entity(entity).remove::<super::SourceTransformField>();
            }
        }
        let mixed = batch.is_some_and(|b| b.field(*field) == Value::Mixed);
        if mixed != was_mixed {
            if mixed { commands.entity(entity).insert(MixedNumber); }
            else { commands.entity(entity).remove::<MixedNumber>(); }
        }
        let rebound = switched || node.is_some_and(|node| node.changed) || (batch_changed && field.is_lod());
        let value = if let Some(node) = node {
            node.value(*field)
        } else if let Some(batch) = batch {
            batch.seed(*field)
        } else {
            displayed_record.map(|record| {
                let value = animation_pose.and_then(|pose| field.animation_value(pose))
                    .unwrap_or_else(|| field.value(record));
                round_to_decimals(value, field.decimals())
            })
        };
        let enabled = input_allowed && !rebound && value.is_some() && (!disabled || fields.active_scrub.entity != Some(entity))
            && node.map_or_else(|| context_editable && (!is_building || field.is_lod())
                && field.available_in_mode(editing_animation)
                && (!field.is_cutout() || has_cutout)
                && supported(*field)
                && animation_target.is_none_or(|(workbench, target)| !field.is_animation_pose()
                    || workbench.can_pose(&target.scene_id, &target.placement_id)), |node| node.enabled);
        let binding = if node.is_some() { super::TransformInputs::Source } else { super::TransformInputs::Placement };
        let property = field.numeric_property(bounds, editing_animation, binding)
            .with_sensitivity(settings, field.scrub_field());
        let next = value.map(|n| normalize_numeric_value(NumericValue::F32(n), property.input));
        // 实体跨来源复用时，即使新旧读数相同，也必须终止前一节点的字符和拖动会话。
        let policy = if rebound { NumericRefresh::Rebind } else { NumericRefresh::Idle };
        if !fields.sync(entity, current, disabled, enabled, next, policy) { continue; }
        if config.0 != property.input { config.0 = property.input; }
        let mut drag = property.scrub;
        if batch.is_some() && field.is_lod() {
            // 共同值和混合值都按输入精度吸附。拖回原点保留 1.234，不改变每像素距离或单选步长。
            drag.drag_step = 10_f32.powi(-i32::from(field.decimals()));
        }
        if node.is_some() && field.scale_axis().is_some() && let Some(shown) = next.and_then(|n| n.as_f32()) {
            drag = crate::ui::scene_source_glb::node_scale_scrub(drag, shown);
        }
        scrub.set_if_neq(drag);
    }

    for (interaction, button, click, mut node, mut background, mut border) in &mut buttons {
        if batch_changed && super::lod::is_action(button.0) && let Some(mut click) = click {
            // 原按钮从单选转多选、等量换选时不能把前一次按下投递给新目标。
            click.invalidate();
        }
        let preview = state.lod_preview.as_ref()
            .filter(|preview| target.as_ref().is_some_and(|target| preview.matches(target)));
        let display = if batch.is_some() && !super::lod::is_action(button.0) || source.is_some()
            || (button.0 == PlacementTransformAction::RotateQuarterTurn && !is_building)
            || (button.0 == PlacementTransformAction::Relocate && !(is_building || is_terrain_patch))
            || (button.0 == PlacementTransformAction::ToggleCuboidCollision && collision_state.is_none())
            || (button.0 == PlacementTransformAction::FollowTerrain && is_terrain_patch)
            || (super::lod::is_action(button.0) && is_terrain_patch)
            || (button.0 == PlacementTransformAction::ToggleLodPreview
                && !state.lod_preview_available)
            || (matches!(button.0, PlacementTransformAction::ToggleLodTriangles | PlacementTransformAction::CompareLodOriginal)
                && preview.is_none())
            || (is_builtin && matches!(button.0, PlacementTransformAction::ToggleTerrainPatch | PlacementTransformAction::ToggleTerrainCutout)) {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
        let armed = button.0 == PlacementTransformAction::Relocate && state.relocation_armed(); // “吸附地面”等待视口落点期间持续高亮。
        let mode_selected = !is_building
            && record.is_some_and(|record| {
                matches!(
                    (button.0, record.height_mode),
                    (
                        PlacementTransformAction::FollowTerrain,
                        ScenePlacementHeightMode::FollowTerrain
                    ) | (
                        PlacementTransformAction::FixedHeight,
                        ScenePlacementHeightMode::FixedHeight
                    )
                ) // 高度模式始终有且只有一个按钮保持选中铜底。
            });
        let terrain_selected = record.is_some_and(|record| match button.0 {
            PlacementTransformAction::ToggleTerrainPatch => record.terrain_patch.is_some(),
            PlacementTransformAction::ToggleTerrainCutout => has_cutout,
            PlacementTransformAction::ToggleCuboidCollision => collision_state == Some(true),
            _ => false,
        });
        let lod_selected = record.is_some_and(|record| super::lod::selected(button.0, record))
            || batch.is_some_and(|b| b.display == Value::Common(button.0) || b.collision == Value::Common(button.0));
        let preview_selected = preview.is_some_and(|preview| preview.selected(button.0));
        let selected = armed || mode_selected || terrain_selected || lod_selected || preview_selected;
        let (next_background, next_border) = super::property_button_visual(*interaction, selected);
        background.set_if_neq(next_background);
        border.set_if_neq(next_border);
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::{IntoSystem, System}; // 初始化真实生产系统即可触发Bevy的B0001查询校验。

    use super::*; // 直接锁定完整资产属性Presentation参数组合。

    #[test] // 面板、摘要、数值根和动作按钮的可变组件访问必须保持互斥。
    fn placement_transform_sync_initializes_without_query_conflicts() {
        let mut world = World::new(); // 查询初始化不需要构造完整编辑器资源或UI实体。
        let mut system = IntoSystem::into_system(sync_placement_transform_panel); // 使用真实生产系统而非简化替身。
        system.initialize(&mut world); // 任一重叠可变组件访问都会在本行以B0001失败。
    }
}
