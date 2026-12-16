//! 在原窗口里驱动公共场景／资产视口，结果仅来自真实按钮与窗口输入。

use super::*;
use bevy::{input::{ButtonState, mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel}, touch::TouchPhase}, ui::widget::ViewportNode};
use feathrise_editor_core::{EditorSelectionColor, EditorSettings, viewport::ViewportView};
use feathrise_editor_ui::UiInteraction;
use crate::{
    components::SceneEditorActionButton,
    ui::asset_preview::{AssetPreviewNavigation, rigging_validation::{viewport_expand_button, viewport_more_button, viewport_restore_button}},
    viewport::{components::{ViewportCamera, ViewportCanvas, ViewportHost, ViewportSurface, ViewportWorkspace}, navigation::ViewportNavigationState},
    workbench::WorkbenchModel,
};

#[derive(Clone, Copy, Debug, Default)]
enum PreflightStep { #[default] Reveal, Open, Ready, More, Return, Returned, Done }

#[derive(Debug, Default)]
pub(super) struct Preflight { step: PreflightStep }

impl Preflight {
    pub(super) fn advance(&mut self, world: &mut World, run: &mut Run) -> Result<bool, String> {
        use self::PreflightStep::*;
        // 验收驱动早于编辑器插件启动；资源尚未安装时等待，而不是提前断言失败。
        if !world.get_resource::<SceneEditorState>().is_some_and(|state| state.open)
            || world.get_resource::<EditorAssetCatalog>().is_none()
            || world.get_resource::<SceneEditorSidebarState>().is_none()
            || world.get_resource::<AssetPreviewState>().is_none()
            || world.get_resource::<AssetPreviewWorkspace>().is_none() { return Ok(false); }
        match self.step {
            Reveal => {
                if world.get_resource::<WorkbenchModel>().is_some_and(|model| model.active_scene.is_some())
                    || world.get_resource::<SceneEditorViewportState>().is_some() {
                    return Err("资产预检开始前已有活动场景，不能证明无活动场景运行".into());
                }
                world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                    world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                        request_asset_reveal(&mut catalog, &mut editor, &mut world.resource_mut::<SceneEditorSidebarState>(), MODEL)
                    })
                })?;
                self.step = Open;
            }
            Open => {
                if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(MODEL)
                    || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets { return Ok(false); }
                world.write_message(OpenAssetPreview { path: MODEL.into() });
                self.step = Ready;
            }
            Ready => {
                if world.get_resource::<WorkbenchModel>().is_some_and(|model| model.active_scene.is_some())
                    || world.get_resource::<SceneEditorViewportState>().is_some() {
                    return Err("资产预检期间意外打开了场景".into());
                }
                let preview = world.resource::<AssetPreviewState>();
                if !world.resource::<AssetPreviewWorkspace>().central_active || !preview.render_visible
                    || preview.selected_path.as_deref() != Some(MODEL) || preview.model_bounds.is_none()
                    || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
                    || instance(world, ViewportHost::Asset).is_none() { return Ok(false); }
                self.step = More;
            }
            More => {
                let button = viewport_more_button(world);
                if click(world, run, button)? { self.step = Return; }
            }
            Return => {
                let button = viewport_restore_button(world);
                if click(world, run, button)? { self.step = Returned; }
            }
            Returned => if !world.resource::<AssetPreviewWorkspace>().central_active { self.step = Done; },
            Done => return Ok(true),
        }
        Ok(false)
    }
}

/// 相机是文档状态；切回侧栏时，模型可继续用原相机做小预览。
fn camera(world: &World, host: ViewportHost) -> Option<Entity> {
    let camera = match host {
        ViewportHost::Scene => world.get_resource::<SceneEditorViewportState>()?.camera,
        ViewportHost::Asset => world.get_resource::<AssetPreviewState>()?.camera?,
    };
    if world.get::<ViewportCamera>(camera).is_none_or(|owner| owner.0 != host)
        || world.get::<Camera3d>(camera).is_none() { return None; }
    Some(camera)
}

fn instance(world: &mut World, host: ViewportHost) -> Option<(Entity, Entity)> {
    let canvas = world.query::<(Entity, &ViewportCanvas)>().iter(world)
        .find_map(|(entity, canvas)| (canvas.0 == host).then_some(entity))?;
    let camera = camera(world, host)?;
    let (surface, camera) = world.query::<(Entity, &ViewportSurface, &ViewportNode)>().iter(world)
        .find_map(|(entity, surface, node)| (surface.0 == host && node.camera == Some(camera)).then_some((entity, camera)))?;
    if !under(world, surface, canvas) { return None; }
    Some((canvas, camera))
}

fn view(world: &World, host: ViewportHost) -> Option<ViewportView> {
    match host {
        ViewportHost::Scene => {
            let editor = world.resource::<SceneEditorState>();
            Some(world.get_resource::<SceneEditorViewportState>()?.view(editor.orthographic, editor.shading))
        }
        ViewportHost::Asset => Some(world.get_resource::<AssetPreviewNavigation>()?.view),
    }
}

fn same_view(a: ViewportView, b: ViewportView) -> bool {
    a.center == b.center && a.extent == b.extent && a.yaw == b.yaw && a.pitch == b.pitch && a.orthographic == b.orthographic
}

fn action(world: &mut World, host: ViewportHost, action: EditorAction) -> Option<Entity> {
    world.query::<(Entity, &SceneEditorActionButton, &ViewportHost, &Node, &ComputedNode, &InheritedVisibility, Option<&InteractionDisabled>)>()
        .iter(world).find_map(|(entity, button, owner, node, computed, visible, disabled)| {
            (*owner == host && button.0 == action && node.display != Display::None
                && !computed.is_empty() && visible.get() && disabled.is_none()).then_some(entity)
        })
}

/// 实窗同时核对完整宿主和实际几何，防止只复用内部按钮却保留两套外壳。
#[derive(Clone, Debug)]
pub(super) struct ChromeLayout {
    root: Entity,
    canvas: Entity,
    toolbar: Entity,
    controls: Vec<Entity>,
    overlays: [Entity; 3],
    tools: Vec<Entity>,
    step: f32,
    color: EditorSelectionColor,
    origin: Vec2,
    toolbar_offset: Vec2,
    canvas_offset: Vec2,
    toolbar_size: Vec2,
    button_rects: Vec<(Vec2, Vec2)>,
    neutral_colors: Vec<[f32; 4]>,
}

impl ChromeLayout {
    pub(super) fn compare(&self, asset: &Self) -> Result<(), String> {
        if (self.root, self.toolbar, self.canvas) != (asset.root, asset.toolbar, asset.canvas)
            || self.controls != asset.controls || self.overlays != asset.overlays || self.tools != asset.tools {
            return Err(format!("切换文档后工作台或控件实体被替换：{self:?} / {asset:?}"));
        }
        if asset.color != self.color || asset.step != self.step {
            return Err("切换文档后丢失工作台的选色或网格步长".into());
        }
        let near = |a: Vec2, b: Vec2| (a - b).abs().max_element() <= 1.0;
        if !near(self.origin, asset.origin)
            || !near(self.toolbar_offset, asset.toolbar_offset)
            || !near(self.canvas_offset, asset.canvas_offset)
            || !near(self.toolbar_size, asset.toolbar_size)
            || self.button_rects.len() != asset.button_rects.len()
            || !self.button_rects.iter().zip(&asset.button_rects)
                .all(|((a, size_a), (b, size_b))| near(*a, *b) && near(*size_a, *size_b))
            || self.neutral_colors != asset.neutral_colors
        {
            return Err(format!("场景与 GLB 的完整视口宿主布局或工具栏表面不同：{self:?} / {asset:?}"));
        }
        Ok(())
    }

    pub(super) fn report(&self) -> serde_json::Value {
        json!({"root":self.root.to_bits(),"toolbar":self.toolbar.to_bits(),"canvas":self.canvas.to_bits(),
            "overlays":self.overlays.map(Entity::to_bits),
            "tools":self.tools.iter().map(|id| id.to_bits()).collect::<Vec<_>>(),
            "grid_meters":self.step,"selection":format!("{:?}",self.color),
            "controls":self.controls.iter().map(|id| id.to_bits()).collect::<Vec<_>>(),"origin":self.origin.to_array(),"toolbar_offset":self.toolbar_offset.to_array(),
            "canvas_offset":self.canvas_offset.to_array(),"toolbar_size":self.toolbar_size.to_array(),
            "buttons":self.button_rects.iter().map(|(position,size)|json!({"position":position.to_array(),"size":size.to_array()})).collect::<Vec<_>>(),
            "neutral_colors":self.neutral_colors})
    }
}

fn chrome_layout(world: &mut World, host: ViewportHost) -> Result<Option<ChromeLayout>, String> {
    let Some((canvas, _)) = instance(world, host) else { return Ok(None); };
    let root = world.query_filtered::<Entity, With<ViewportWorkspace>>().single(world)
        .map_err(|_| "三维工作台必须有且仅有一个根")?;
    let (toolbar, owner) = world.query::<(Entity, &crate::ui::viewport_toolbar::ViewportToolbarShell)>()
        .single(world).map_err(|_| "三维工作台必须有且仅有一条工具栏")?;
    if owner.0 != host { return Ok(None); }
    use feathrise_editor_ui::viewport_tools::{Tool, ToolRail};
    let rail = world.query_filtered::<Entity, With<ToolRail>>().single(world).map_err(|_| "文档竖栏数量不唯一")?;
    let axis = world.query_filtered::<Entity, With<crate::components::SceneEditorOrientationAxisRoot>>()
        .single(world).map_err(|_| "方向球数量不唯一")?;
    let shading = world.query_filtered::<Entity, With<crate::viewport::shading::ShadingToolbarRoot>>()
        .single(world).map_err(|_| "着色工具栏数量不唯一")?;
    let overlays = [rail, axis, shading];
    if overlays.iter().any(|&id| !under(world, id, canvas)) { return Err("视口工具离开公共画布".into()); }
    // 使用实体身份对照，专用编辑状态仅允许切换按钮用途和显隐。
    let tools: Vec<_> = world.get::<Children>(rail).ok_or("文档竖栏为空")?.iter()
        .filter(|&id| world.get::<Tool>(id).is_some()).collect();
    if tools.len() != 6 { return Err(format!("文档竖栏缺少原工具，实际有 {} 个", tools.len())); }
    let mut controls = Vec::new();
    if [canvas, toolbar].into_iter().any(|entity|
        world.get::<ChildOf>(entity).is_none_or(|parent| parent.parent() != root))
    {
        return Err("工具栏和画布没有直接挂在同一个公共视口宿主下".into());
    }
    fn rect(world: &World, entity: Entity) -> Option<(Vec2, Vec2)> {
        let node = world.get::<ComputedNode>(entity)?;
        if node.is_empty() { return None; }
        let scale = node.inverse_scale_factor();
        let size = node.size() * scale;
        Some((world.get::<UiGlobalTransform>(entity)?.translation * scale - size * 0.5, size))
    }
    let (Some((origin, _)), Some((toolbar_origin, toolbar_size)), Some((canvas_origin, _))) =
        (rect(world, root), rect(world, toolbar), rect(world, canvas)) else { return Ok(None); };
    let mut button_rects = Vec::new();
    let mut neutral_colors = Vec::new();
    for kind in [EditorAction::ViewPerspective, EditorAction::ViewTop, EditorAction::ViewFront,
        EditorAction::ViewSide, EditorAction::ToggleOrthographic, EditorAction::FocusSelected, EditorAction::FrameScene, EditorAction::ToggleWindPreview]
    {
        let Some(button) = world.query::<(Entity, &SceneEditorActionButton, &ViewportHost)>().iter(world)
            .find_map(|(entity, action, owner)| (*owner == host && action.0 == kind).then_some(entity))
            else { return Ok(None); };
        if !under(world, button, toolbar) { return Err("视图按钮位于公共工具栏之外".into()); }
        let Some((position, size)) = rect(world, button) else { return Ok(None); };
        controls.push(button);
        button_rects.push((position - origin, size));
        // 前视与侧视均未被本阶段选中，颜色不受自由/正交实例状态差异影响。
        if matches!(kind, EditorAction::ViewFront | EditorAction::ViewSide) {
            let Some(color) = world.get::<BackgroundColor>(button) else { return Ok(None); };
            let color = color.0.to_srgba();
            neutral_colors.push([color.red, color.green, color.blue, color.alpha]);
        }
    }
    for kind in [crate::viewport::snapping::SnapAction::Grid, crate::viewport::snapping::SnapAction::Enabled,
        crate::viewport::snapping::SnapAction::Mode, crate::viewport::snapping::SnapAction::Step] {
        let Some(id) = world.query::<(Entity, &crate::viewport::snapping::SnapButton, &ViewportHost)>().iter(world)
            .find_map(|(entity, action, owner)| (*owner == host && action.0 == kind).then_some(entity)) else { return Ok(None); };
        if !under(world, id, toolbar) { return Err("吸附控件被拆到其他工具栏".into()); }
        controls.push(id);
    }
    let swatch = world.query::<(Entity, &Name, &ViewportHost)>().iter(world)
        .find_map(|(id, name, owner)| (*owner == host && name.as_str() == "选中颜色").then_some(id))
        .ok_or("公共选中颜色入口缺失")?;
    if !under(world, swatch, toolbar) { return Err("选中颜色入口不属于该工作台".into()); }
    controls.push(swatch);
    let settings = world.resource::<EditorSettings>();
    Ok(Some(ChromeLayout { root, canvas, toolbar, controls, overlays, tools,
        step: settings.editor_snapping.translation_meters, color: settings.editor_selection_color, origin, toolbar_offset: toolbar_origin - origin, canvas_offset: canvas_origin - origin,
        toolbar_size, button_rects, neutral_colors }))
}

#[derive(Clone, Copy, Debug, Default)]
enum InputStep { #[default] Top, TopDone, Projection, ProjectionDone, Point, Wheel, Wheeled, Press, Drag, Dragged, Release, SelectAssetNode, Focus, Focused, Expand, Step, OpenPalette, Choose, Applied, Collapse, Done }

#[derive(Debug, Default)]
pub(super) struct InputCheck {
    step: InputStep,
    before: Option<ViewportView>,
    passive: Option<ViewportView>,
    expand: Option<Entity>,
    pub(super) chrome: Option<ChromeLayout>,
}

impl InputCheck {
    pub(super) fn advance(&mut self, world: &mut World, run: &mut Run, host: ViewportHost) -> Result<bool, String> {
        use self::InputStep::*;
        let window = window(world)?;
        let Some(current) = view(world, host) else { return Ok(false); };
        if let Some(saved) = self.passive && !view(world, ViewportHost::Scene).is_some_and(|now| same_view(saved, now)) {
            return Err("操作资产视口时场景视角发生变化".into());
        }
        match self.step {
            Top => {
                if self.chrome.is_none() {
                    let Some(chrome) = chrome_layout(world, host)? else { return Ok(false); };
                    self.chrome = Some(chrome);
                }
                if host == ViewportHost::Asset && self.passive.is_none() { self.passive = view(world, ViewportHost::Scene); }
                let button = action(world, host, EditorAction::ViewTop);
                if click(world, run, button)? { self.step = TopDone; }
            }
            TopDone => if current.direction(0.0) == EditorView::Top { self.step = Projection; },
            Projection => {
                if self.before.is_none() { self.before = Some(current); }
                let button = action(world, host, EditorAction::ToggleOrthographic);
                if click(world, run, button)? { self.step = ProjectionDone; }
            }
            ProjectionDone => if current.orthographic != self.before.unwrap().orthographic {
                self.before = None; self.step = Point;
            },
            Point => {
                let Some((canvas, _)) = instance(world, host) else { return Ok(false); };
                let Some(center) = world.get::<UiGlobalTransform>(canvas).map(|v| v.translation.as_dvec2()) else { return Ok(false); };
                crate::ui::file_manager_validation::move_cursor(world, window, center);
                if world.get::<RelativeCursorPosition>(canvas).is_some_and(RelativeCursorPosition::cursor_over)
                    && world.get::<UiInteraction>(canvas).is_some_and(|v| *v != UiInteraction::None) { self.step = Wheel; }
            }
            Wheel => {
                self.before = Some(current);
                crate::standalone::validation_fixture::window_event(world, MouseWheel {
                    window, unit: MouseScrollUnit::Line, x: 0.0, y: 2.0, phase: TouchPhase::Moved,
                });
                self.step = Wheeled;
            }
            Wheeled => if current.extent < self.before.unwrap().extent { self.before = Some(current); self.step = Press; },
            Press => {
                crate::standalone::validation_fixture::window_event(world, MouseButtonInput { window, button: MouseButton::Right, state: ButtonState::Pressed });
                self.step = Drag;
            }
            Drag => {
                let Some((canvas, _)) = instance(world, host) else { return Ok(false); };
                if world.resource::<ViewportNavigationState>().drag_target() == Some((canvas, MouseButton::Right)) {
                    world.write_message(MouseMotion { delta: Vec2::new(36.0, -16.0) });
                    self.step = Dragged;
                }
            }
            Dragged => if current.yaw != self.before.unwrap().yaw && current.pitch != self.before.unwrap().pitch {
                crate::standalone::validation_fixture::window_event(world, MouseButtonInput { window, button: MouseButton::Right, state: ButtonState::Released });
                self.step = Release;
            },
            Release => if world.resource::<ViewportNavigationState>().drag_target().is_none() {
                self.before = Some(current);
                self.step = if host == ViewportHost::Asset { SelectAssetNode } else { Focus };
            },
            SelectAssetNode => {
                let row = crate::ui::asset_preview::gltf_tree::validation_node_row(world, 6);
                if click(world, run, row)? { self.step = Focus; }
            }
            Focus => {
                let button = action(world, host, EditorAction::FocusSelected);
                if click(world, run, button)? { self.step = Focused; }
            }
            Focused => if !same_view(current, self.before.unwrap()) {
                self.expand = world.query_filtered::<(Entity, &ComputedNode), With<crate::ui::viewport_toolbar::ViewportToolbarExpandButton>>()
                    .iter(world).find_map(|(id, node)| (!node.is_empty()).then_some(id));
                self.step = Expand;
            },
            Expand => if self.expand.is_none() || click(world, run, self.expand)? {
                self.step = if host == ViewportHost::Scene { Step } else { OpenPalette };
            },
            Step => {
                let step = world.query::<(Entity, &crate::viewport::snapping::SnapButton)>().iter(world)
                    .find_map(|(id, action)| (action.0 == crate::viewport::snapping::SnapAction::Step).then_some(id));
                if click(world, run, step)? { self.step = OpenPalette; }
            },
            OpenPalette => {
                let button = world.query::<(Entity, &Name, &ViewportHost)>().iter(world)
                    .find_map(|(id, name, target)| (name.as_str() == "选中颜色" && *target == host).then_some(id));
                if click(world, run, button)? { self.step = Choose; }
            },
            Choose => {
                let choice = world.query::<(Entity, &Name, &ComputedNode)>().iter(world)
                    .find_map(|(id, name, node)| (name.as_str() == "选中颜色：亮紫" && !node.is_empty()).then_some(id));
                if click(world, run, choice)? { self.step = Applied; }
            },
            Applied => {
                let settings = world.resource::<EditorSettings>();
                if settings.editor_selection_color != EditorSelectionColor::Violet { return Ok(false); }
                if host == ViewportHost::Scene {
                    let chrome = self.chrome.as_mut().ok_or("缺少设置修改前的视口记录")?;
                    if settings.editor_snapping.translation_meters == chrome.step { return Err("网格步长点击没有生效".into()); }
                    chrome.step = settings.editor_snapping.translation_meters;
                    chrome.color = settings.editor_selection_color;
                }
                self.step = Collapse;
            },
            Collapse => if self.expand.is_none() || click(world, run, self.expand)? { self.step = Done; },
            Done => return Ok(true),
        }
        Ok(false)
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum SwitchStep { #[default] FileProperties, More, Side, SideReady, Center, CenterReady, Done }

#[derive(Debug, Default)]
pub(super) struct Switch { step: SwitchStep, asset: Option<(Entity, Entity)>, scene: Option<Entity>, saved: Option<ViewportView>, scene_view: Option<ViewportView> }

impl Switch {
    pub(super) fn advance(&mut self, world: &mut World, run: &mut Run) -> Result<bool, String> {
        use self::SwitchStep::*;
        match self.step {
            FileProperties => {
                // 前一步已聚焦动画节点。缩放预览是文件操作，先从同一棵树切回文件属性。
                let row = crate::ui::asset_preview::gltf_tree::validation_root(world);
                if click(world, run, row)? { self.step = More; }
            }
            More => {
                if self.asset.is_none() {
                    self.asset = instance(world, ViewportHost::Asset);
                    self.scene = camera(world, ViewportHost::Scene);
                    self.saved = view(world, ViewportHost::Asset);
                    self.scene_view = view(world, ViewportHost::Scene);
                    if self.asset.is_none() || self.scene.is_none() || self.asset.map(|(_, id)| id) == self.scene { return Ok(false); }
                }
                // 中央 GLB 从文件属性的更多菜单返回，侧栏仍用预览的原展开按钮重新开启。
                let button = viewport_more_button(world);
                if click(world, run, button)? { self.step = Side; }
            }
            Side => {
                let button = viewport_restore_button(world);
                if click(world, run, button)? { self.step = SideReady; }
            }
            SideReady => {
                if world.resource::<AssetPreviewWorkspace>().central_active || !world.resource::<AssetPreviewState>().render_visible { return Ok(false); }
                let (Some(asset), Some(scene)) = (instance(world, ViewportHost::Asset), instance(world, ViewportHost::Scene)) else { return Ok(false); };
                // 侧栏保留文件相机，刚才的编辑画布立即交回场景。
                if Some((scene.0, asset.1)) != self.asset || Some(scene.1) != self.scene || asset.0 == scene.0
                    || !view(world, ViewportHost::Asset).is_some_and(|v| same_view(v, self.saved.unwrap()))
                    || !self.scene_retained(world) {
                    return Err("侧栏与场景并列时，相机、画布或资产视角未保留".into());
                }
                self.step = Center;
            }
            Center => {
                let button = viewport_expand_button(world);
                if click(world, run, button)? { self.step = CenterReady; }
            }
            CenterReady => {
                if !world.resource::<AssetPreviewWorkspace>().central_active || world.resource::<AssetPreviewWorkspace>().restore_view { return Ok(false); }
                let Some(asset) = instance(world, ViewportHost::Asset) else { return Ok(false); };
                if Some(asset) != self.asset || camera(world, ViewportHost::Scene) != self.scene
                    || !view(world, ViewportHost::Asset).is_some_and(|v| same_view(v, self.saved.unwrap()))
                    || !self.scene_retained(world) {
                    return Err("返回中央时相机、画布或资产视角未保留".into());
                }
                self.step = Done;
            }
            Done => return Ok(true),
        }
        Ok(false)
    }

    pub(super) fn scene_retained(&self, world: &World) -> bool {
        self.scene_view.zip(view(world, ViewportHost::Scene)).is_some_and(|(saved, now)| same_view(saved, now))
    }
}
