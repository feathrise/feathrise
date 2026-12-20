//! 右栏动态工具页。场景与独立 GLB 共享一次挂载的面板、选面和同一条网格命令通道。
use super::*;
use crate::{
    SceneEditorSystemSet,
    authoring::mesh_edit::{MeshEditInput, MeshUvPreview, PaintAction},
    resources::SceneEditorLayoutState,
    ui::{
        color_picker::{ColorSlider, Picker, PickerUi},
        sidebars::{EditorRightSidebarTab as Page, EditorSidebarTab, SceneEditorSidebarPage, SceneEditorSidebarState},
        text_input::EditorTextInputGuard,
    },
};
use bevy::{ecs::system::SystemParam, ui_widgets::ValueChange};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, EditorUiSystemSet, NumericInputCommitted, NumericInputCommitOutcome,
    NumericInputDisabled, NumericInputScrubConfig, NumericInputSetValue, NumericInputSpec, NumericInputValue,
    NumericScrubFieldOptions, NumericValue, spawn_localized_numeric_scrub_field,
};
use MeshSurfaceAction as Action;

#[derive(Component)]
pub(crate) struct Channel(pub usize);

pub(in crate::viewport::modes) fn install(app: &mut App) {
    app.add_observer(change_slider)
        .add_systems(Update, read_channels.after(EditorUiSystemSet::NumericInput).before(MeshEditInput))
        .add_systems(Update, (mount, follow).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, (sync_color, sync_editor).in_set(SceneEditorSystemSet::Presentation));
}

#[derive(Component)]
pub(in crate::viewport::modes) struct UvEditor;

fn canvas(size: f32) -> impl Bundle {
    (MeshUvPreview, UiInteraction::default(), ImageNode { color: Color::NONE, ..default() },
        FocusPolicy::Block, Node { width: px(size), height: px(size), flex_shrink: 0., ..default() })
}

/// 只替换当前文档中央工作区，右栏仍然操作同一个 SurfacePanel。大小视图共用图像和命中逻辑。
pub(in crate::viewport::modes) fn spawn_editor(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, host: ViewportHost,
    toolbar: &feathrise_editor_mesh_model::toolbar::Toolbar) {
    parent.spawn((UvEditor, host, RelativeCursorPosition::default(), FocusPolicy::Block, ZIndex(60),
        BackgroundColor(colors::PANEL_BG_STRONG),
        Node { position_type: PositionType::Absolute, display: Display::None, width: percent(100), height: percent(100),
            flex_direction: FlexDirection::Column, overflow: Overflow::clip(), ..default() }))
        .with_children(|editor| {
            editor.spawn(Node { flex_shrink: 0., flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Center,
                padding: UiRect::all(px(5)), column_gap: px(4), row_gap: px(3), ..default() }).with_children(|bar| {
                let uv = |a| MeshEditAction::Surface(Action::Uv(a));
                for (label, action, width) in [
                    ("返回 3D", uv(UvAction::Expand), 72.),
                    ("岛", uv(UvAction::Mode(UvMode::Island)), 40.),
                    ("面", uv(UvAction::Mode(UvMode::Face)), 40.),
                    ("边", uv(UvAction::Mode(UvMode::Edge)), 40.),
                    ("移动", uv(UvAction::Mode(UvMode::Move)), 50.),
                    ("全选 A", MeshEditAction::SelectAll, 62.),
                    ("−", uv(UvAction::Zoom(-1)), 28.), ("+", uv(UvAction::Zoom(1)), 28.),
                    ("适配", uv(UvAction::Fit), 48.),
                ] { (toolbar.button)(bar, font, label, action, width, true, false); }
            });
            editor.spawn((UvArea, BackgroundColor(colors::SLOT_BG), Node { width: percent(100), flex_grow: 1.,
                flex_basis: px(0.), min_height: px(0.), justify_content: JustifyContent::Center,
                align_items: AlignItems::Center, overflow: Overflow::clip(), ..default() }))
                .with_children(|root| { root.spawn((host, canvas(0.))); });
        });
}

#[derive(Component)]
struct UvArea;

fn sync_editor(state: Res<MeshEditState>, host: super::super::ui::WorkbenchHost,
    mut panels: Query<(&ViewportHost, &mut Node), With<UvEditor>>,
    areas: Query<&ComputedNode, With<UvArea>>,
    mut views: Query<(&ChildOf, &mut Node), (With<MeshUvPreview>, With<ViewportHost>, Without<UvEditor>)>) {
    let active = host.active().filter(|h| state.uv_expanded() && state.viewport_host() == Some(*h));
    for (owner, mut panel) in &mut panels {
        let display = if active == Some(*owner) { Display::Flex } else { Display::None };
        if panel.display != display { panel.display = display; }
    }
    if active.is_none() { return; }
    for (parent, mut view) in &mut views {
        let Ok(area) = areas.get(parent.parent()) else { continue; };
        let side = px(area.size().min_element() * area.inverse_scale_factor());
        if view.width != side { view.width = side; view.height = side; }
    }
}

fn mount(mut commands: Commands, assets: Res<AssetServer>, ops: Res<feathrise_editor_mesh_model::MeshOperations>,
    pages: Query<(Entity, &SceneEditorSidebarPage), Added<SceneEditorSidebarPage>>) {
    for (entity, page) in &pages {
        if page.0 == EditorSidebarTab::Right(Page::Surface) {
            let font = feathrise_editor_core::editor_font(&assets, crate::ui::scene::FONT_PATH);
            commands.entity(entity).with_children(|root| controls(root, &font, ops.toolbar));
        }
    }
}

fn follow(state: Res<MeshEditState>, mut sidebar: ResMut<SceneEditorSidebarState>, mut layout: ResMut<SceneEditorLayoutState>) {
    // 只在进入时揭示右栏。选面、文档换代和手动查看属性均不能重新抢页。
    if state.surface_active() == sidebar.surface_return.is_some() { return; }
    if state.surface_active() {
        sidebar.surface_return = Some((sidebar.right, layout.inspector_visible));
        sidebar.right = Page::Surface;
        layout.inspector_visible = true;
    } else if let Some((previous, visible)) = sidebar.surface_return.take() && sidebar.right == Page::Surface {
        sidebar.right = match previous {
            Page::Tools | Page::Environment | Page::Weights | Page::Rigging => sidebar.dynamic_tool_page(),
            _ => previous,
        };
        if !visible { layout.inspector_visible = false; }
    }
}

fn controls(root: &mut ChildSpawnerCommands, font: &Handle<Font>, toolbar: &feathrise_editor_mesh_model::toolbar::Toolbar) {
    use MeshEditInfo as Info;
    let line = Node { width: percent(100), min_width: px(0), align_items: AlignItems::Center, flex_wrap: FlexWrap::Wrap,
        column_gap: px(3), row_gap: px(3), flex_shrink: 0., ..default() };
    let add = |row: &mut ChildSpawnerCommands, label: &str, action, width|
        (toolbar.button)(row, font, label, MeshEditAction::Surface(action), width, false, false);
    let text = |row: &mut ChildSpawnerCommands, item, full| {
        row.spawn((item, Text::default(), Pickable::IGNORE,
            TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
            TextColor(colors::TEXT_PRIMARY), Node { min_width: px(0), flex_grow: 1.,
                flex_basis: if full { percent(100) } else { px(0) }, ..default() }));
    };
    root.spawn(Node { width: percent(100), flex_direction: FlexDirection::Column, flex_shrink: 0.,
        padding: UiRect::all(px(4)), row_gap: px(5), ..default() }).with_children(|panel| {
        panel.spawn(line.clone()).with_children(|row| {
            text(row, Info::SurfaceSource, false);
            add(row, "退出 UV", Action::Toggle, 66.);
        });
        panel.spawn(line.clone()).with_children(|row| {
            add(row, "UV 检查", Action::Check(UvCheck::Toggle), 69.);
            add(row, "纹理绘制", Action::Paint(PaintAction::Toggle), 69.);
            add(row, "材质节点", Action::Nodes(NodeAction::Toggle), 69.);
        });
        panel.spawn((Info::SurfacePreview, Node { justify_content: JustifyContent::Center, ..line.clone() }))
            .with_children(|uv| {
                uv.spawn((Info::UvThumbnail, Node { justify_content: JustifyContent::Center, ..line.clone() }))
                    .with_children(|row| {
                        row.spawn(canvas(174.));
                        add(row, "UV 编辑器", Action::Uv(UvAction::Expand), 100.);
                    });
                text(uv, Info::UvSummary, true);
                text(uv, Info::UvHint, true);
                text(uv, Info::NodeStatus, true);
                text(uv, Info::UvStatus, true);
                for (label, action) in [("上一节点", NodeAction::Select(-1)), ("下一节点", NodeAction::Select(1)),
                    ("输入 A", NodeAction::Link(0)), ("输入 B", NodeAction::Link(1))] {
                    add(uv, label, Action::Nodes(action), 56.);
                }
                for (label, category) in [("选重叠", UvCheck::Overlap), ("选拉伸", UvCheck::Stretch),
                    ("选退化", UvCheck::Collapsed), ("选缺 UV", UvCheck::Missing)] {
                    add(uv, label, Action::Check(category), 56.);
                }
            });
        panel.spawn((Info::UvTools, line.clone())).with_children(|tools| {
            for (label, op) in [("标记接缝", UvAction::Mark(true)), ("清除接缝", UvAction::Mark(false)),
                ("按缝展开", UvAction::UnwrapSeams), ("自动排列", UvAction::Pack)] {
                add(tools, label, Action::Uv(op), 100.);
            }
        });
        panel.spawn(line.clone()).with_children(|uv| {
            add(uv, "自动展开 UV", Action::Unwrap, 91.);
            for (label, x, y) in [("U−", -1, 0), ("U+", 1, 0), ("V−", 0, -1), ("V+", 0, 1)] {
                add(uv, label, Action::Translate(x,y), 30.);
            }
        });
        panel.spawn(line.clone()).with_children(|uv| {
            for (label, action) in [("−15°", Action::Rotate(-1)), ("+15°", Action::Rotate(1)),
                ("缩小 UV", Action::Scale(-1)), ("放大 UV", Action::Scale(1))] {
                add(uv, label, action, 54.);
            }
        });
        panel.spawn(line.clone()).with_children(|row| {
            Picker::Surface.button(row, font, Srgba::WHITE, MeshEditButton(MeshEditAction::Surface(Action::Palette)), Some("自定义颜色"));
        });
        Picker::Surface.channels(panel, font, Srgba::WHITE, false, |row, channel| {
            let spec = NumericInputSpec::u32().with_min(NumericValue::U32(0))
                .with_max(NumericValue::U32(255)).with_replace_on_first_key(true);
            let mut options = NumericScrubFieldOptions::new("", "", NumericValue::U32(255), spec,
                NumericInputScrubConfig::linear(1., 1., 0., 255., 1.));
            options.style.width = 58.;
            options.style.height = 23.;
            spawn_localized_numeric_scrub_field(row, Channel(channel), font.clone(), options);
        });
        panel.spawn(line.clone()).with_children(|row| {
            for index in 0..SWATCHES.len() { add(row, "", Action::Color(index), 24.); }
        });
        panel.spawn(line.clone()).with_children(|row| {
            add(row, "新建并分配", Action::NewMaterial, 100.);
            add(row, "图片材质", Action::Texture, 100.);
        });
        panel.spawn(line.clone()).with_children(|slots| {
            add(slots, "‹", Action::StepMaterial(-1), 24.);
            text(slots, Info::SurfaceMaterial, false);
            add(slots, "›", Action::StepMaterial(1), 24.);
            add(slots, "分配到选面", Action::Assign, 80.);
        });
        panel.spawn((MeshEditInfo::NodePanel, line.clone())).with_children(|tools| {
            use NodeAction::*;
            for (label, action, width) in [
                ("＋颜色", Add(NodeKind::Color), 58.), ("＋棋格", Add(NodeKind::Checker), 58.),
                ("＋渐变", Add(NodeKind::Gradient), 58.), ("＋噪波", Add(NodeKind::Noise), 58.),
                ("＋混合", Add(NodeKind::Mix), 58.), ("＋叠底", Add(NodeKind::Multiply), 58.),
                ("参数 −", Adjust(-1), 58.), ("参数 +", Adjust(1), 58.),
                ("接基础色", Output(0), 58.), ("接粗糙度", Output(1), 58.),
                ("接金属度", Output(2), 58.), ("接发光", Output(3), 58.),
                ("写入颜色", Tint, 58.), ("删除节点", Remove, 58.),
                ("读取节点", Load, 58.), ("烘焙选面", Apply, 58.),
            ] { add(tools, label, Action::Nodes(action), width); }
        });
        panel.spawn((MeshEditInfo::PaintPanel, line)).with_children(|tools| {
            use PaintAction::*;
            for (label, action, width) in [
                ("画笔", Brush, 58.), ("橡皮擦", Erase, 58.), ("填充", Fill, 58.), ("吸色", Sample, 58.),
                ("笔径 −", Radius(-1), 58.), ("笔径 +", Radius(1), 58.), ("X 镜像", Mirror, 110.),
                ("空白贴图", Blank, 110.),
            ] { add(tools, label, Action::Paint(action), width); }
            // 贴图随所属文档保存，和顶栏共享按下时的文档绑定、确认排队和禁用条件。
            let panel = tools.target_entity();
            tools.commands().spawn_scene(crate::ui::scene::editor_button("保存贴图", crate::types::EditorAction::Save, 110.))
                .insert(ChildOf(panel));
            tools.spawn((MeshEditInfo::PaintStatus, Text::default(), Pickable::IGNORE,
                TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                TextColor(colors::TEXT_PRIMARY), Node { width: percent(100), ..default() }));
        });
    });
}

#[derive(SystemParam)]
struct ColorContext<'w> {
    sidebar: Res<'w, SceneEditorSidebarState>,
    layout: Res<'w, SceneEditorLayoutState>,
    editor: Res<'w, SceneEditorState>,
    guard: Res<'w, EditorTextInputGuard>,
}

impl ColorContext<'_> {
    // 右栏折叠、切页或打开模态窗口后，失焦产生的迟到提交不能写入下一次选色。
    fn enabled(&self, state: &MeshEditState) -> bool {
        self.sidebar.right == Page::Surface && self.layout.inspector_shown()
            && action_available(state, MeshEditAction::Surface(Action::Palette))
            && state.surface_selected(Action::Palette) && !self.guard.block_shortcuts
            && self.editor.open && !self.editor.close_requested && !self.editor.new_scene_dialog_open
            && self.editor.pending_scene_transition.is_none()
    }
}

fn change_slider(event: On<ValueChange<f32>>, sliders: Query<(&ColorSlider, &InheritedVisibility)>,
    mut state: ResMut<MeshEditState>, context: ColorContext) {
    let Ok((slider, visible)) = sliders.get(event.source) else { return; };
    if slider.target == Picker::Surface && visible.get() && context.enabled(&state) {
        state.set_surface_channel(slider.channel, (event.value * 255.).round() as u8);
    }
}

fn read_channels(mut commits: MessageReader<NumericInputCommitted>, fields: Query<&Channel, Without<NumericInputDisabled>>,
    mut state: ResMut<MeshEditState>, context: ColorContext) {
    for event in commits.read() {
        if let Ok(channel) = fields.get(event.entity) && event.outcome == NumericInputCommitOutcome::Accepted
            && (event.edited || event.changed) && let NumericValue::U32(n) = event.value
            && context.enabled(&state) {
            state.set_surface_channel(channel.0, n as u8);
        }
    }
}

fn sync_color(mut commands: Commands, state: Res<MeshEditState>, context: ColorContext, mut picker: PickerUi,
    mut seen: Local<Option<([u8; 3], bool)>>, fields: Query<(Entity, &Channel, &NumericInputValue, Has<NumericInputDisabled>)>,
    owners: (Res<ActiveNumericInput>, Res<ActiveNumericInputScrub>), mut values: MessageWriter<NumericInputSetValue>) {
    let color = state.surface_color();
    let open = state.surface_selected(Action::Palette);
    if context.sidebar.right != Page::Surface { *seen = None; }
    else if *seen != Some((color, open)) {
        let [r, g, b] = color;
        if picker.sync(Picker::Surface, Srgba::rgb_u8(r, g, b).to_f32_array(), open) {
            *seen = Some((color, open));
        }
    }
    let enabled = context.enabled(&state);
    for (entity, channel, current, disabled) in &fields {
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<NumericInputDisabled>(); }
            else { commands.entity(entity).insert(NumericInputDisabled); }
        }
        let active = owners.0.entity == Some(entity) || owners.1.entity == Some(entity);
        if active && enabled { continue; }
        let value = NumericValue::U32(color[channel.0] as u32);
        if current.0 != value || active {
            values.write(NumericInputSetValue { entity, value, cancel_edit: active });
        }
    }
}
