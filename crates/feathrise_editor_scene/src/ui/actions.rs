//! 编辑器工具按钮、快捷键与选中态回显。

use feathrise_editor_ui::{ButtonColors, UiInteraction};
use bevy::prelude::*; // ECS、按钮交互与键盘输入。
use bevy::ecs::system::SystemParam;
use bevy::input_focus::InputFocus;
use feathrise_editor_core::EditorSettings;
use feathrise_editor_core::EditorShortcutAction;
use bevy::ui::{InteractionDisabled, RelativeCursorPosition}; // 不支持样条水的地形仍保留按钮并明确禁用。
use bevy::window::{PrimaryWindow, Window}; // 关闭弹框时同步中文IME状态。
use feathrise_scene_content::{SceneSkyMode, SceneVegetationKind, VegetationPresetDescriptor}; // 天空按钮读取草稿模式；植被选择读取开发者目录项并只保存稳定预设身份。
use feathrise_scene::DynamicMeshProfileRequests; // 动态场景Mesh画布选择时按需请求既有正式四级原型。
use crate::ui::theme as colors;
use feathrise_editor_ui::{ActiveNumericInput}; // 字符焦点与场景编辑器鼠标门共同隔离快捷键。
use feathrise_editor_surface_model::types::SaveSurfacePreset;

use crate::authoring::{EditorAuthoringSession, WaterNetworkEditState, selected_vegetation_layer}; // 作者层到固定正式profile的唯一映射。
use crate::components::{SceneEditorActionButton, SceneEditorBrushSliderKind}; // 静态与动态作者按钮共享统一视觉回显。
use crate::resources::{
    SceneDeletionTask, SceneEditorNumericScrubMouseGuard, SceneEditorState, SceneEditorViewportState,
}; // 快捷键在删除模态或数值拖动和弦期间停用。
use crate::types::{EditorAction, EditorTool, EditorView, NewSceneInputField};
use crate::viewport::{components::{ViewportCanvas, ViewportHost}, context::Views,
    navigation::{NavigationGate, ViewportNavigationState}};
use crate::workbench::WorkbenchHeaderItem;

use super::brush_controls::{
    brush_radius_bounds, brush_shortcut_start, remember_brush_value, BRUSH_STRENGTH_MAX, BRUSH_STRENGTH_MIN,
}; // 键盘快捷键和中央滑杆必须共享完全相同的正式范围。
use super::surface_preset_editor::SurfacePresetEditorState;
use super::action_availability::{EditorActionAvailability, EditorActionInputs};
use super::asset_preview::AnimationEditorState;
use super::asset_preview::weights::RequestWeightCommand;
use super::asset_preview::documents::RequestDocumentCommand;
use super::scene_motion::Workbench as SceneMotionWorkbench;
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use super::vegetation_preset_editor::SaveVegetationPreset; // 预设名称或数值聚焦时必须独占字符快捷键。 // PBR预设输入与植被表单具有同等键盘所有权。
use super::water_preset_editor::WaterPresetEditorState; // 水体波浪表单同样拥有当前字符输入。
mod buttons; // 静态BSN按钮的一帧结构化动作分派。
#[cfg(test)]
mod shortcut_tests;

pub(crate) use buttons::handle_editor_action_buttons; // 保持UI模块既有系统注册路径不变。

/// 侧栏页签和雕刻按钮复用同一工具请求；真正写入资格仍由视口选择/编辑模式门决定。
pub(crate) fn request_terrain_tool(action: EditorAction, editor: &mut SceneEditorState) {
    let previous_volume = editor.tool.is_volume_sculpt();
    editor.tool = match action {
        EditorAction::ToolRaise => EditorTool::Raise,
        EditorAction::ToolLower => EditorTool::Lower,
        EditorAction::ToolSmooth => EditorTool::Smooth,
        EditorAction::ToolFlatten => EditorTool::Flatten,
        EditorAction::ToolVolumeDig => EditorTool::VolumeDig,
        EditorAction::ToolVolumeFill => EditorTool::VolumeFill,
        EditorAction::ToolVolumeSmooth => EditorTool::VolumeSmooth,
        EditorAction::ToolVolumeFlatten => EditorTool::VolumeFlatten,
        EditorAction::ToolSurface => EditorTool::Surface,
        EditorAction::ToolPuddles => {
            editor.status = "积水潜力：左键绘制，Shift擦除；首次落笔创建独立层。屋内、桥下保持零值；切换工具查看实际天气效果".into();
            EditorTool::Puddles // 选择不创建画布，首次真实落笔仍由原积水域受理。
        }
        _ => return,
    };
    editor.domain_brush_active = false; // 地形入口退出外部刷子上下文，参数工具条恢复通用状态。
    if editor.tool.is_volume_sculpt() || previous_volume {
        let (minimum, maximum) = brush_radius_bounds(editor);
        editor.brush_radius = editor.brush_radius.clamp(minimum, maximum);
    }
    if editor.tool.is_volume_sculpt() {
        editor.status = if editor.tool == EditorTool::VolumeFlatten {
            "三维整平：按下锁定首个落点的水平高度，拖动削高补低；方盒适合规则地面，竖直半高控制修整厚度".into()
        } else {
            "三维雕刻：左键挖掘/填充/平滑；可选球形、方盒、圆柱，规则刷支持独立竖直半高".into()
        };
    }
}

/// 名称和备注共用官方文本焦点与中文IME。
pub(super) fn focus_new_scene_field(
    editor: &mut SceneEditorState,
    field: NewSceneInputField,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) {
    editor.new_scene_input_field = field;
    set_ime_enabled(windows, true);
}

/// 激活一张现有正式密度画布；动态Mesh层同时发出幂等原型预加载请求。
pub(crate) fn activate_vegetation_layer(
    editor: &mut SceneEditorState,
    session: &EditorAuthoringSession,
    index: usize,
    mesh_profile_requests: Option<&mut DynamicMeshProfileRequests>,
) -> bool {
    let Some((kind, profile, dynamic_scene)) = session.draft.as_ref().and_then(|draft| {
        let layer = selected_vegetation_layer(draft, index)?; // UI索引始终指独立作者画布。
        Some((
            layer.output.kind,                    // 预览后端仍由固定正式层决定。
            layer.output.runtime_profile.clone(), // 稳定预设 ID 成为后续新建层的默认目标。
            draft.manifest.is_data_driven(),
        ))
    }) else {
        editor.status = "选择的正式植被密度层不存在".to_owned();
        return false;
    };
    editor.selected_vegetation_layer = index;
    editor.vegetation_selected_preset_id = profile.clone(); // 选择作者层时同步预设，而不是保存易冲突的场景输出 ID。
    editor.tool = EditorTool::Vegetation;
    if kind == SceneVegetationKind::Mesh && dynamic_scene {
        let Some(profile) = profile.as_deref() else {
            editor.status = "当前Mesh密度层没有正式运行时profile".to_owned();
            return false;
        };
        let Some(requests) = mesh_profile_requests else {
            editor.status = "正式Mesh原型加载器未安装，当前密度画布无法预览".to_owned();
            return false;
        };
        match requests.request(profile) {
            Ok(_) => {
                editor.status =
                    "已选择正式Mesh密度画布；四级LOD与风材质正在按需加载，左键绘制".to_owned();
            }
            Err(error) => {
                editor.status = error;
                return false;
            }
        }
    } else {
        editor.status = "已选择正式植被密度画布；左键绘制，Shift+左键擦除".to_owned();
    }
    true // 调用方据此判断能否用图层操作状态覆盖原型加载错误。
}

/// 选择开发者预设；已有作者层时激活首层，未使用过时只保存稳定 ID 等待延迟创建。
pub(crate) fn select_vegetation_preset(
    editor: &mut SceneEditorState,
    session: &EditorAuthoringSession,
    preset: &VegetationPresetDescriptor,
    mesh_profile_requests: Option<&mut DynamicMeshProfileRequests>,
) {
    // 【修复】目录选择是全局预设管理状态，不能因为当前场景草稿尚未加载或没有植被文件而拒绝选择。
    editor.vegetation_selected_preset_id = Some(preset.id.clone()); // 先保存规范稳定ID，编辑/删除入口与场景作者数据彻底解耦。
    editor.tool = EditorTool::Vegetation; // 有场景时立即进入笔刷；无场景时也保持用户明确选择，待进入场景后继续使用。
    let Some(draft) = session
        .draft
        .as_ref()
        .filter(|draft| Some(&draft.scene_id) == editor.selected_scene_id.as_ref())
    else {
        editor.status = format!(
            "已选择预设“{}”；等待当前场景作者数据，全局植被预设仍可管理",
            preset.label
        ); // 选择成功必须有明确回显，场景缺失只限制落笔而不撤销全局目录选择。
        return; // 没有场景作者数据时不尝试解析正式输出或作者层。
    };
    if let Some(message) = super::vegetation_layers::vegetation_canvas_unavailable(editor, draft) {
        editor.status = format!("已选择预设“{}”；{message}", preset.label);
        return; // 载入前只选择全局预设，绝不创建默认文件或沿用上一网格图层。
    }
    let vegetation = draft.vegetation.as_ref().expect("已核对当前网格植被作者数据");
    let output = vegetation.layers.iter().find(|output| {
        output.runtime_profile.as_deref().is_some_and(|profile| {
            profile == preset.id || preset.aliases.iter().any(|alias| alias == profile)
        })
    }); // 历史别名场景仍映射到当前规范预设，下一次创建只写当前 ID。
    let selected = output.and_then(|output| {
        vegetation.authoring.as_ref().and_then(|authoring| {
            authoring
                .layers
                .iter()
                .position(|layer| layer.output_layer_id == output.id)
        })
    });
    if let Some(index) = selected {
        activate_vegetation_layer(editor, session, index, mesh_profile_requests);
        editor.vegetation_selected_preset_id = Some(preset.id.clone()); // 作者层可能保存历史别名，UI始终回显规范 ID。
    } else {
        editor.status = format!(
            "已选择预设“{}”；点击“新空白层”后才为本场景创建正式输出",
            preset.label
        );
    }
}

pub(super) const SAVE_PENDING: ButtonColors = ButtonColors::new(
    Color::srgb(0.50, 0.30, 0.10),
    Color::srgb(0.59, 0.37, 0.13),
    Color::srgb(0.45, 0.26, 0.08),
);
pub(super) const HISTORY_READY: ButtonColors = ButtonColors::new(
    Color::srgb(0.17, 0.33, 0.51),
    Color::srgb(0.22, 0.41, 0.61),
    Color::srgb(0.14, 0.28, 0.45),
);
const HEADER_IDLE: ButtonColors = ButtonColors::new(
    Color::NONE,
    colors::BUTTON_DEV_SMALL_HOVERED,
    colors::BUTTON_DEV_SMALL_PRESSED,
);

/// 当前工具保持高亮，顶栏用琥珀色反馈草稿及其保存过程，用蓝色标记可用的历史操作。
pub(crate) fn sync_editor_action_button_styles(
    mut commands: Commands,               // 按当前地形能力增删Bevy正式禁用标记。
    editor: Res<SceneEditorState>,          // 视图、工具与预览按钮仍读取编辑器交互状态。
    session: Res<EditorAuthoringSession>, // 天空二选一必须直接回显当前场景草稿，而不是一次点击后的临时状态。
    availability: EditorActionInputs,
    viewport: Option<Res<SceneEditorViewportState>>,
    header_slots: Query<&WorkbenchHeaderItem>,
    time: Option<Res<Time<Real>>>,
    mut captions: Query<&mut TextColor>,
    mut buttons: Query<
        (
            Entity,
            &UiInteraction,
            &SceneEditorActionButton,
            Has<InteractionDisabled>,
            &mut BackgroundColor,
            Option<&mut ButtonColors>,
            Option<&Children>,
            Option<&ChildOf>,
        ),
        Without<crate::components::SceneEditorCustomActionStyle>,
    >, // 地形域自行显示预备工具，避免选择模式下两套系统交替改色。
) {
    let spline_unsupported = session
        .draft
        .as_ref()
        .is_some_and(|draft| !draft.manifest.terrain.kind.supports_spline_water());
    let availability = availability.snapshot(&editor, viewport.as_deref());
    for (entity, interaction, button, disabled, mut background, palette, children, parent) in &mut buttons {
        let managed = EditorActionAvailability::supports(button.0);
        let should_disable = availability.reason(button.0).is_some()
            || (spline_unsupported && super::water_actions::spline_edit_action(button.0, editor.tool));
        let saving_preset = button.0 == EditorAction::Save && availability.preset_save_in_progress();
        if should_disable != disabled {
            if should_disable {
                commands.entity(entity).insert(InteractionDisabled);
            } else {
                commands.entity(entity).remove::<InteractionDisabled>();
            }
        }
        if managed && let Some(children) = children {
            let color = if should_disable && !saving_preset {
                colors::TEXT_MUTED
            } else {
                colors::TEXT_PRIMARY
            };
            for child in children {
                if let Ok(mut caption) = captions.get_mut(*child) {
                    caption.0 = color; // 禁用仍可命中悬停，但不显示按下/选中态；不改字号、尺寸或层级。
                }
            }
        }
        let header_action = parent
            .and_then(|parent| header_slots.get(parent.parent()).ok())
            .is_some_and(|slot| matches!(slot,
                WorkbenchHeaderItem::Save | WorkbenchHeaderItem::Undo | WorkbenchHeaderItem::Redo));
        if header_action {
            let feedback = match button.0 {
                EditorAction::Save if saving_preset => {
                    // 写盘和热采用共用保存动画，禁用按钮在等待期间仍保留琥珀色。
                    let seconds = time.as_ref().map_or(0.0, |time| time.elapsed_secs());
                    let wave = 0.5 + 0.5 * (seconds * std::f32::consts::TAU / 1.4).sin();
                    let amber = Color::srgb(0.47 + 0.16 * wave, 0.26 + 0.12 * wave, 0.07 + 0.05 * wave);
                    ButtonColors::new(amber, amber, amber)
                }
                EditorAction::Save if !should_disable && availability.needs_save() => SAVE_PENDING,
                EditorAction::Undo | EditorAction::Redo if !should_disable => HISTORY_READY,
                _ => HEADER_IDLE,
            };
            if let Some(mut palette) = palette {
                palette.set_if_neq(feedback);
            }
            let color = if should_disable && feedback == HEADER_IDLE {
                colors::SLOT_BG_DISABLED
            } else {
                match interaction {
                    UiInteraction::Pressed if !should_disable => feedback.pressed,
                    UiInteraction::Hovered if !should_disable => feedback.hovered,
                    _ => feedback.normal,
                }
            };
            background.set_if_neq(BackgroundColor(color));
            continue;
        }
        let active = match button.0 {
            EditorAction::ViewPerspective => editor.view == EditorView::Perspective,
            EditorAction::ViewTop => editor.view == EditorView::Top,
            EditorAction::ViewFront => editor.view == EditorView::Front,
            EditorAction::ViewSide => editor.view == EditorView::Side,
            EditorAction::ToggleOrthographic => editor.orthographic,
            EditorAction::ToolRaise => editor.tool == EditorTool::Raise,
            EditorAction::ToolVolumeDig => editor.tool == EditorTool::VolumeDig,
            EditorAction::ToolVolumeFill => editor.tool == EditorTool::VolumeFill,
            EditorAction::ToolVolumeSmooth => editor.tool == EditorTool::VolumeSmooth,
            EditorAction::ToolVolumeFlatten => editor.tool == EditorTool::VolumeFlatten,
            EditorAction::ToolLower => editor.tool == EditorTool::Lower,
            EditorAction::ToolSmooth => editor.tool == EditorTool::Smooth,
            EditorAction::ToolFlatten => editor.tool == EditorTool::Flatten,
            EditorAction::ToolPlaceAsset => editor.tool == EditorTool::PlaceAsset,
            EditorAction::ToolPortal => editor.tool == EditorTool::Portal,
            EditorAction::ToolSurface => editor.tool == EditorTool::Surface,
            EditorAction::ToolPuddles => editor.tool == EditorTool::Puddles, // 积水按钮使用当前工具状态统一高亮。
            EditorAction::VegetationPreviewNext => {
                editor.vegetation_preview_mode != crate::types::VegetationPreviewMode::Source
            }
            EditorAction::SkyModeDynamic => session.draft.as_ref().is_some_and(|draft| {
                draft.manifest.environment.sky_mode == SceneSkyMode::Dynamic // 旧场景反序列化后也会稳定回显兼容默认值。
            }),
            EditorAction::SkyModeSkybox => session.draft.as_ref().is_some_and(|draft| {
                draft.manifest.environment.sky_mode == SceneSkyMode::Skybox // 只有已通过作者校验的天空盒草稿才显示选中态。
            }),
            EditorAction::FocusNewSceneName => editor.new_scene_input_field == NewSceneInputField::Name,
            _ => false,
        }; // 水域独立工具按钮移除后，通用按钮样式只需处理仍存在的可选入口。
        let input_field = button.0 == EditorAction::FocusNewSceneName; // 仅名称仍使用旧表单按钮；长宽公共控件自行管理视觉。
        background.0 = if should_disable {
            colors::SLOT_BG_DISABLED
        } else if active {
            colors::SELECT_BG
        } else if input_field {
            colors::INPUT_BG
        } else {
            match interaction {
                UiInteraction::Pressed => colors::BUTTON_DEV_SMALL_PRESSED,
                UiInteraction::Hovered => colors::BUTTON_DEV_SMALL_HOVERED,
                UiInteraction::None => colors::BUTTON_DEV_SMALL_NORMAL,
            }
        };
    }
}

/// 顶栏和快捷键向同一个活动预设分派保存，具体目录事务由所属预设编辑器处理。
#[derive(SystemParam)]
struct PresetSaveCommands<'w> {
    water: Option<ResMut<'w, Messages<super::water_preset_editor::SaveWaterPreset>>>,
    surface: Option<ResMut<'w, Messages<SaveSurfacePreset>>>,
    vegetation: Option<ResMut<'w, Messages<SaveVegetationPreset>>>,
}

impl PresetSaveCommands<'_> {
    fn dispatch(&mut self, availability: &EditorActionAvailability, action: EditorAction) -> bool {
        if action != EditorAction::Save { return false; }
        let Some(tab) = availability.preset_save_tab() else { return false; };
        if availability.reason(action).is_none() {
            match tab {
                PresetWorkspaceTab::Water(id) => {
                    if let Some(messages) = &mut self.water { messages.write(super::water_preset_editor::SaveWaterPreset(id)); }
                }
                PresetWorkspaceTab::Surface(id) => {
                    if let Some(messages) = &mut self.surface { messages.write(SaveSurfacePreset(id)); }
                }
                PresetWorkspaceTab::Vegetation(id) => {
                    if let Some(messages) = &mut self.vegetation { messages.write(SaveVegetationPreset(id)); }
                }
                _ => return false,
            }
        }
        true // 当前标签拥有保存，即使暂时忙碌也不能回落到旁边的工具或场景。
    }
}

/// 原生文本焦点与IME候选的保护集中在一个参数，避免漏掉传送名称等静态文本槽。
#[derive(SystemParam)]
pub(crate) struct EditorShortcutInputContext<'w, 's> {
    vegetation: Option<Res<'w, crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    workbench: crate::viewport::modes::WorkbenchHost<'w>,
    key_events: Option<Res<'w, bevy::ecs::message::Messages<bevy::input::keyboard::KeyboardInput>>>,
    tool_labels: Option<Res<'w, crate::game_authoring::DomainToolLabels>>,
    sidebar: Option<Res<'w, super::sidebars::SceneEditorSidebarState>>,
    settings: ResMut<'w, EditorSettings>,
    focus: Option<Res<'w, InputFocus>>,
    fields: Query<'w, 's, (), With<super::text_input::EditorTextInput>>,
    native_text: Query<'w, 's, (), With<bevy::text::EditableText>>,
    water_numbers: Query<'w, 's, &'static super::water_preset_editor::WaterNumericField>,
    water_fields: Query<'w, 's, (), With<super::water_preset_editor::WaterPresetButton>>,
    text_guard: Option<Res<'w, super::text_input::EditorTextInputGuard>>,
    mouse: Option<Res<'w, ButtonInput<MouseButton>>>,
    mode: Option<ResMut<'w, crate::viewport::modes::ViewportModeState>>,
    availability: EditorActionInputs<'w>,
    weight_commands: Option<ResMut<'w, Messages<RequestWeightCommand>>>,
    document_commands: Option<ResMut<'w, Messages<RequestDocumentCommand>>>,
    preset_saves: PresetSaveCommands<'w>,
    viewport: Option<Res<'w, SceneEditorViewportState>>,
    shapes: Option<ResMut<'w, crate::authoring::basic_shapes::BasicShapeState>>,
    mesh_edit: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>,
}

/// 场景与资产可以同屏；优先命中鼠标所在画布，未悬停时使用当前中央页。
#[derive(SystemParam)]
pub(crate) struct ShortcutViewportInput<'w, 's> {
    canvases: Query<'w, 's, (&'static ViewportCanvas, &'static ComputedNode,
        &'static RelativeCursorPosition, &'static UiInteraction)>,
    scene_timeline: Option<Res<'w, SceneMotionWorkbench>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    navigation: Option<Res<'w, ViewportNavigationState>>,
}

impl ShortcutViewportInput<'_, '_> {
    fn target(&self, tab: PresetWorkspaceTab) -> Option<ViewportHost> {
        let hovered = |host| self.canvases.iter().any(|(canvas, node, cursor, interaction)|
            canvas.0 == host && !node.is_empty() && node.size().is_finite()
                && cursor.cursor_over() && *interaction != UiInteraction::None);
        if hovered(ViewportHost::Asset) { return Some(ViewportHost::Asset); }
        if hovered(ViewportHost::Scene) { return Some(ViewportHost::Scene); }
        match tab {
            PresetWorkspaceTab::Scene => Some(ViewportHost::Scene),
            PresetWorkspaceTab::AssetPreview => Some(ViewportHost::Asset),
            _ => None,
        }
    }

    fn blocked(&self) -> bool {
        self.scene_timeline.as_ref().is_some_and(|timeline| timeline.owns_wheel())
            || self.animation.as_ref().is_some_and(|timeline| timeline.owns_wheel())
            || self.navigation.as_ref().is_some_and(|navigation| navigation.owns_mouse())
    }
}

/// 场景、GLB 和权重共用可配置快捷键；文本和其他中央文档拥有各自的输入。
pub(crate) fn handle_editor_shortcuts(
    scene_characters: Option<Res<crate::game_authoring::scene_interaction::SceneInteractionState>>, // 场景角色自由文字独占快捷键。
    keyboard: Res<ButtonInput<KeyCode>>,
    active_numeric_input: Res<ActiveNumericInput>, // 延迟取消的一帧内仍必须阻止负号等按键泄漏给笔刷。
    numeric_scrub_mouse: Res<SceneEditorNumericScrubMouseGuard>, // 捕获指针时仅让保存键进入统一资格判断。
    deletion: Res<SceneDeletionTask>, // 删除二次确认属于模态步骤，不能同时保存、撤销或改笔刷。
    water_edit: Res<WaterNetworkEditState>, // 控制点拖动途中不得并发保存、撤销或改通用参数。
    workspace: Res<PresetWorkspaceState>, // 全局预设字段输入期间屏蔽方括号、负号和Ctrl快捷键泄漏。
    surface_preset_editor: Res<SurfacePresetEditorState>, // 地表名称或PBR数值输入同样独占字符键。
    water_preset_editor: Res<WaterPresetEditorState>, // 水体名称、波浪与法线数值输入期间屏蔽编辑器快捷键。
    building_preset_editor: Res<super::building_presets::BuildingPresetEditorState>, // 建筑名称与空间数值输入不能泄漏到底层场景工具。
    documents: Option<Res<super::asset_preview::DocumentState>>, // 文档预览/编辑页的Ctrl+S只能保存当前文档，不能保存隐藏场景。
    mut dispatch: ParamSet<((ResMut<SceneEditorState>, EditorShortcutInputContext), (Views, NavigationGate))>,
    viewport_input: ShortcutViewportInput,
) {
    let mut viewport_request = None;
    {
        let (mut editor, mut input) = dispatch.p0();
        let focus = input.focus.as_ref().and_then(|focus| focus.get());
        let water_number = active_numeric_input.entity.and_then(|id| input.water_numbers.get(id).ok())
            .is_some_and(|binding| workspace.active_tab == PresetWorkspaceTab::Water(binding.tab));
        let water_field = water_number || water_preset_editor.text_input_active()
            && matches!(workspace.active_tab, PresetWorkspaceTab::Water(_))
            && focus.is_none_or(|entity| input.water_fields.contains(entity));
        if !editor.open
            || editor.close_requested
            || editor.scene_transition_in_progress
            || editor.pending_scene_transition.is_some()
            || editor.unsaved_changes_confirmation_open()
            || !water_field && focus.is_some_and(|e| input.fields.contains(e) || input.native_text.contains(e))
            || input.text_guard.as_ref().is_some_and(|guard| guard.block_shortcuts)
            || scene_characters.as_ref().is_some_and(|state|state.text_input_active)
            || editor.new_scene_dialog_open
            || active_numeric_input.entity.is_some() && !water_number
            || editor.water_level_input_target.is_some()
            || deletion.busy()
            || water_edit.dragging()
            || input.vegetation.as_ref().is_some_and(|state| state.text_input_active())
            || surface_preset_editor.text_input_active()
            || water_preset_editor.text_input_active() && !water_field
            || building_preset_editor.text_input_active()
        {
            return;
        } // 文本输入、确认、切换场景等待和回收任务期间都不登记迟到的保存或编辑快捷键。
        let (radius_min, radius_max) = brush_radius_bounds(&editor);
        let timeline_command = viewport_input.animation.as_deref().and_then(|animation| {
            animation.timeline_document_command.filter(|(revision, _)| *revision == animation.source_revision())
                .map(|(_, command)| command)
        });
        for action in EditorShortcutAction::ALL {
            // 水体字段和环境拖动都通过公共入口保存，其他快捷键继续由当前输入拦截。
            if (water_field || numeric_scrub_mouse.blocked()) && action != EditorShortcutAction::Save {
                continue;
            }
            let timeline_owns_action = timeline_command == Some(action);
            if !timeline_owns_action && !input.settings.editor_keybindings.pressed(action, &keyboard, input.key_events.as_deref()) { continue; }
            if let Some(command) = EditorActionAvailability::shortcut_action(action) {
                let availability = input.availability.snapshot(&editor, input.viewport.as_deref());
                if input.preset_saves.dispatch(&availability, command) { continue; }
                if availability.uses_document_context(command) {
                    if availability.reason(command).is_none() {
                        input.availability.send_document_command(command, input.document_commands.as_deref_mut());
                    }
                    continue; // 中央文档拥有保存与历史，不能回落到旁边的工具或场景。
                }
                if timeline_owns_action { continue; } // 只读或暂无作者来源的时间轴不能改动旁边的场景。
            }
            if matches!(action, EditorShortcutAction::FocusSelected | EditorShortcutAction::FrameScene) {
                if viewport_input.blocked()
                    || input.mouse.as_ref().is_some_and(|mouse| mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle]))
                    || documents.as_ref().is_some_and(|state| state.owns_shortcuts())
                { continue; }
                let Some(host) = viewport_input.target(workspace.active_tab) else { continue; };
                if host == ViewportHost::Scene {
                    let Some(command) = EditorActionAvailability::shortcut_action(action) else { continue; };
                    if input.availability.snapshot(&editor, input.viewport.as_deref()).reason(command).is_some() { continue; }
                }
                viewport_request = Some((host, action == EditorShortcutAction::FocusSelected));
                continue; // 公共视口统一执行；不可用的资产不会退回修改场景。
            }
            // 右侧原生工具拥有自己的保存/历史，中央仍为场景时也不能同时撤销场景。
            if matches!(action, EditorShortcutAction::Save | EditorShortcutAction::Undo | EditorShortcutAction::Redo)
                && input.sidebar.as_ref().zip(input.tool_labels.as_ref()).is_some_and(|(sidebar, labels)| {
                    matches!(sidebar.left, super::sidebars::EditorLeftSidebarTab::Domain(id)
                        if labels.0.contains_key(id) && sidebar.tool_page_visible(sidebar.left))
                }) { continue; }
            if input.mesh_edit.as_ref().is_some_and(|state| state.active())
                && !matches!(action, EditorShortcutAction::Save | EditorShortcutAction::Undo | EditorShortcutAction::Redo)
            { continue; } // 元素快捷键由网格编辑域消费；已确认几何仍可沿原事务保存或撤销，完整对象工具不得串线。
            if action != EditorShortcutAction::AddObjectMenu
                && documents.as_ref().is_some_and(|state| state.owns_shortcuts()) {
                continue; // 文档仍优先消费自己的快捷键。
            }
            if let Some(command) = EditorActionAvailability::shortcut_action(action) {
                let availability = input.availability.snapshot(&editor, input.viewport.as_deref());
                if availability.reason(command).is_some() {
                    continue; // 与鼠标入口和悬停说明共用实时资格。
                }
                if availability.uses_weight_context(command) {
                    input.availability.send_weight_command(
                        command,
                        input.weight_commands.as_deref_mut(),
                    );
                    continue;
                }
            }
            // W/E/R 与左侧工具栏共用画布归属。独立 GLB 可以变换，侧栏预览和其他文档不接管工具。
            let transform = matches!(action, EditorShortcutAction::MoveSelected | EditorShortcutAction::RotateSelected | EditorShortcutAction::ScaleSelected);
            if transform {
                if input.workbench.active().is_none() || viewport_input.blocked() { continue; }
            } else if action != EditorShortcutAction::AddObjectMenu && workspace.active_tab != PresetWorkspaceTab::Scene {
                continue;
            }
            if (transform || matches!(action, EditorShortcutAction::ToggleSnapping | EditorShortcutAction::AddObjectMenu))
                && input.mouse.as_ref().is_some_and(|mouse| mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])) {
                continue; // 拖动时不切换工具；笔刷快捷调节仍沿用原有行为。
            }
            match action {
                EditorShortcutAction::AddObjectMenu => {
                    if let Some(shapes) = input.shapes.as_deref_mut() { shapes.request_menu = true; }
                }
                EditorShortcutAction::FocusSelected | EditorShortcutAction::FrameScene => unreachable!(),
                EditorShortcutAction::MoveSelected => crate::viewport::placement_move::toggle_placement_move(&mut editor, input.mode.as_deref_mut()),
                EditorShortcutAction::RotateSelected => crate::viewport::placement_move::toggle_placement_mode(&mut editor, input.mode.as_deref_mut(), crate::viewport::modes::ViewportMode::Rotate),
                EditorShortcutAction::ScaleSelected => crate::viewport::placement_move::toggle_placement_mode(&mut editor, input.mode.as_deref_mut(), crate::viewport::modes::ViewportMode::Scale),
                EditorShortcutAction::ToggleSnapping => {
                    input.settings.editor_snapping.enabled = !input.settings.editor_snapping.enabled;
                    editor.status = if input.settings.editor_snapping.enabled { "吸附常开；按住Ctrl临时关闭" } else { "吸附已关闭；按住Ctrl临时启用" }.into();
                }
                EditorShortcutAction::Save => editor.save_requested = true,
                EditorShortcutAction::Undo => editor.undo_requested = true,
                EditorShortcutAction::Redo => editor.redo_requested = true,
                EditorShortcutAction::DecreaseRadius | EditorShortcutAction::IncreaseRadius => {
                    let kind = SceneEditorBrushSliderKind::Radius;
                    let before = brush_shortcut_start(kind, &editor, &input.settings);
                    let after = if action == EditorShortcutAction::DecreaseRadius { before / 1.25 } else { before * 1.25 };
                    editor.brush_radius = after.clamp(radius_min, radius_max);
                    remember_brush_value(kind, &editor, &mut input.settings);
                }
                EditorShortcutAction::DecreaseStrength | EditorShortcutAction::IncreaseStrength => {
                    let kind = SceneEditorBrushSliderKind::Strength;
                    let before = brush_shortcut_start(kind, &editor, &input.settings);
                    let step = if action == EditorShortcutAction::DecreaseStrength { -0.05 } else { 0.05 };
                    editor.brush_strength = (before + step).clamp(BRUSH_STRENGTH_MIN, BRUSH_STRENGTH_MAX);
                    remember_brush_value(kind, &editor, &mut input.settings);
                }
            } // 快捷键和原按钮登记同一种一帧请求，导航不进入作者事务。
        }
    }
    if let Some((host, selected)) = viewport_request {
        let (mut views, gate) = dispatch.p1();
        if !gate.blocked() && !views.rigging_owns_mouse() && views.available(host) {
            views.focus(host, selected);
        }
    }
}

pub(crate) fn set_ime_enabled(
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
    enabled: bool,
) {
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    // 候选位置由官方 EditableText 布局按文字光标更新，不能用鼠标位置覆盖。
    if window.ime_enabled != enabled {
        window.ime_enabled = enabled; // 最终仲裁每帧运行，但稳定焦点不反复标记Window变化。
    }
}

#[cfg(test)]
mod tests {
    use feathrise_scene_content::VegetationPresetCatalogAsset; // 使用随包真实普通草描述覆盖完整数据Blade结构。

    use super::*; // 直接验证生产选择入口，不复制弱化版目录状态逻辑。

    #[test]
    fn global_vegetation_preset_selection_does_not_require_a_loaded_scene() {
        let catalog: VegetationPresetCatalogAsset = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"), // 测试从当前scene_editor crate定位工作区资产根。
            "/tests/fixtures/vegetation_presets.vegetation_presets.json" // 随包目录第一项就是用户报告的普通草。
        )))
        .expect("随包植被预设目录必须可解析"); // 真实目录损坏应由本测试直接暴露。
        let preset = catalog.presets.first().expect("随包目录必须保留普通草预设"); // 不用伪造不完整Blade描述。
        let session = EditorAuthoringSession::default(); // 明确模拟草稿尚未加载或当前场景没有植被文件。
        let mut editor = SceneEditorState::default(); // 初始全局预设选择为空。

        select_vegetation_preset(&mut editor, &session, preset, None); // 点击仍必须先采用稳定预设ID。

        assert_eq!(
            editor.vegetation_selected_preset_id.as_deref(), // 读取管理选择而不是作者层回退值。
            Some("hn01_ordinary_grass"), // 第一项零索引和无场景都不能再被当成未选择。
        ); // 编辑与删除入口现在能取得同一个规范ID。
        assert_eq!(editor.tool, EditorTool::Vegetation); // 进入场景后可以直接延续植被作者工具。
        assert!(editor.status.contains("已选择预设“普通草”")); // UI必须向用户确认点击已经生效。
        assert!(editor.status.contains("全局植被预设仍可管理"));
        assert!(!editor.status.contains("进入含植被作者文件的场景"));
        assert!(session.draft.is_none() && session.undo.is_empty()); // 全局选择不能替用户创建场景文件。
    }
}
