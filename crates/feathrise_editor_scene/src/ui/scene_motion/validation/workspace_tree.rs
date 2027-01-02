//! 从真实公共树进入 GLB 配置，核对预览与已有场景的隔离。

use super::*;
use crate::{
    components::{TerrainCollisionButton, TerrainGridButton, TerrainShadingButton},
    ui::{gltf_browser::{SceneTreePanel, SceneTreeRootRow},
        sidebars::{SceneConfigAction, SceneConfigPage, SceneConfigUnregistered}},
    viewport::shading::ModelSurfaceDisplay,
};
use feathrise_editor_animation_model::request::GlbContentDropTarget;
use feathrise_editor_ui::workspace_tabs::WorkspaceTabButton;
use feathrise_scene::{TerrainGridPreview, TerrainShadingPreview};

#[derive(Clone, Copy, Debug, Default)]
enum Step {
    #[default] OpenTree, Expand, SelectPreview, InspectPreview, AssetInput,
    CaptureAsset, Collision, SwitchScene, CaptureScene, SceneInput, SwitchAsset,
    RestoreAssetInput, Select, Inspect, Restore, RestoreRoot, Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Controls { smooth: Entity, flat: Entity, triangles: Entity, collision: Entity }

#[derive(Debug, Default)]
pub(super) struct Check {
    step: Step,
    page: usize,
    was_expanded: bool,
    baseline: Option<(Option<feathrise_scene_content::SceneId>, u64, u64)>,
    controls: Option<Controls>,
    scene_before: Option<(bool, bool)>,
    asset_before: Option<(bool, bool)>,
    physics_before: Option<bool>,
    input_index: usize,
    awaiting_input: bool,
    screenshot_pending: bool,
    collision_input: u8,
    input_receipts: Vec<Value>,
    labels: Vec<String>,
}

fn config_button(world: &mut World, page: Option<SceneConfigPage>) -> Option<Entity> {
    world.query::<(Entity, &SceneConfigAction, &ComputedNode, &InheritedVisibility)>()
        .iter(world).find_map(|(entity, action, node, visibility)| {
            let matches = match (action, page) {
                (SceneConfigAction::Toggle, None) => true,
                (SceneConfigAction::Select(actual), Some(page)) => *actual == page,
                _ => false,
            };
            (matches && visibility.get() && !node.is_empty()).then_some(entity)
        })
}

fn controls(world: &mut World) -> Option<Controls> {
    let (mut smooth, mut flat) = (None, None);
    for (entity, value, node, visible) in world.query::<(Entity, &TerrainShadingButton, &ComputedNode, &InheritedVisibility)>().iter(world) {
        if !node.is_empty() && visible.get() {
            if value.0 { flat = Some(entity); } else { smooth = Some(entity); }
        }
    }
    Some(Controls {
        smooth: smooth?, flat: flat?,
        triangles: visible::<TerrainGridButton>(world)?, collision: visible::<TerrainCollisionButton>(world)?,
    })
}

fn asset_values(world: &World) -> (bool, bool) {
    let shading = world.resource::<ModelSurfaceDisplay>();
    (shading.flat, shading.triangles)
}

fn scene_values(world: &World) -> (bool, bool) {
    (world.resource::<TerrainShadingPreview>().flat, world.resource::<TerrainGridPreview>().visible)
}

fn selected_colors(world: &World, controls: Controls, values: (bool, bool)) -> bool {
    let selected = |entity| world.get::<BackgroundColor>(entity)
        .is_some_and(|color| color.0 == crate::ui::theme::SELECT_BG);
    selected(controls.smooth) == !values.0 && selected(controls.flat) == values.0
        && selected(controls.triangles) == values.1
}

// 切回标签后，页签和选中底色会先于模型恢复。等待真实预览就绪且三项操作重新可用。
fn asset_controls_ready(world: &World, controls: Controls, values: (bool, bool)) -> bool {
    model_ready(world) && selected_colors(world, controls, values)
        && world.get::<InteractionDisabled>(controls.collision).is_some()
        && [controls.smooth, controls.flat, controls.triangles].into_iter().all(|id| world.get::<InteractionDisabled>(id).is_none())
}

// 切回场景后标题先更新，数值框还要消费换绑消息。两框都属于当前片段且已显示原帧位才取图。
fn scene_frames_ready(world: &mut World) -> bool {
    use crate::standalone::validation_fixture::numeric_displayed;
    use feathrise_editor_animation::{AnimationNumericField, AnimationNumericInput};
    use feathrise_editor_animation_model::assembly::SceneTimelineHost;
    let host = world.resource::<SceneTimelineHost>();
    if !host.open || host.identity.is_none() || !current_scene_timeline(world) || !at_frame(world, PEAK_FRAME) {
        return false;
    }
    let binding = host.button_binding();
    [(SceneMotionField::Frame, PEAK_FRAME), (SceneMotionField::EndFrame, END_FRAME)].into_iter().all(|(slot, expected)| {
        let Some(root) = field(world, slot) else { return false; };
        world.get::<AnimationNumericInput>(root).is_some_and(|input|
            input.field == AnimationNumericField::Range(slot) && input.binding == binding)
            && numeric_displayed(world, root, expected)
    })
}

fn asset_tab(world: &mut World) -> Option<Entity> {
    world.query_filtered::<(Entity, &GlbContentDropTarget, &ComputedNode, &InheritedVisibility), With<WorkspaceTabButton>>()
        .iter(world).find_map(|(entity, target, node, visible)|
            (target.0 == MODEL && !node.is_empty() && visible.get()).then_some(entity))
}

fn collision_hint_visible(world: &mut World) -> bool {
    world.query::<(&Text, &ComputedNode, &InheritedVisibility)>().iter(world)
        .any(|(text, node, visible)| text.contains("此 GLB 预览未加载碰撞体") && !node.is_empty() && visible.get())
}

impl Check {
    fn capture(&mut self, world: &mut World, run: &Run, name: &str) -> Result<bool, String> {
        if !self.screenshot_pending {
            request_screenshot(world, run.directory.join(name));
            self.screenshot_pending = true;
        } else if let Some(result) = screenshot_result(world) {
            result?;
            self.screenshot_pending = false;
            return Ok(true);
        }
        Ok(false)
    }

    /// 只发送原窗口点击；等待业务状态和选中底色同时到位后才进行下一项。
    fn exercise(&mut self, world: &mut World, run: &mut Run, controls: Controls,
        asset: bool, initial: (bool, bool), targets: &[(bool, bool)]) -> Result<bool, String> {
        if self.input_index == targets.len() {
            self.input_index = 0;
            return Ok(true);
        }
        let current = if asset { asset_values(world) } else { scene_values(world) };
        let target = targets[self.input_index];
        if self.awaiting_input {
            if current != target || !selected_colors(world, controls, target) { return Ok(false); }
            self.input_receipts.push(json!({"target":if asset {"GLB"} else {"场景"},
                "flat":current.0,"triangles":current.1}));
            self.input_index += 1;
            self.awaiting_input = false;
        } else {
            let previous = if self.input_index == 0 { initial } else { targets[self.input_index - 1] };
            if current != previous { return Err(format!("预览控件在点击前发生意外变化：{previous:?} -> {current:?}")); }
            let button = match (previous.0 != target.0, previous.1 != target.1) {
                (true, false) => if target.0 { controls.flat } else { controls.smooth },
                (false, true) => controls.triangles,
                _ => return Err("预览验收步骤必须恰好改变一个控件".into()),
            };
            if world.get::<InteractionDisabled>(button).is_some() { return Err("预览按钮被意外禁用".into()); }
            if click(world, run, Some(button))? { self.awaiting_input = true; }
        }
        Ok(false)
    }

    pub(super) fn advance(&mut self, world: &mut World, run: &mut Run) -> Result<bool, String> {
        use self::Step::*;
        let baseline = || {
            let session = world.resource::<EditorAuthoringSession>();
            (world.resource::<SceneEditorState>().selected_scene_id.clone(), session.revision, session.successful_save_sequence)
        };
        if self.baseline.as_ref().is_some_and(|saved| *saved != baseline()) {
            return Err("未登记 GLB 的场景配置改变了已打开场景的身份、草稿或保存序号".into());
        }
        if self.physics_before.is_some_and(|saved|
            world.resource::<feathrise_editor_core::EditorSettings>().scene.show_physics_debug != saved) {
            return Err("GLB 或场景预览验收意外改变了全局碰撞显示".into());
        }
        let scene_before = self.scene_before.unwrap_or_default();
        let asset_before = self.asset_before.unwrap_or_default();
        let asset_changed = (!asset_before.0, !asset_before.1);
        match self.step {
            OpenTree => {
                if self.baseline.is_none() {
                    self.baseline = Some(baseline());
                    self.scene_before = Some(scene_values(world));
                    self.asset_before = Some(asset_values(world));
                    self.physics_before = Some(world.resource::<feathrise_editor_core::EditorSettings>().scene.show_physics_debug);
                    self.was_expanded = world.resource::<SceneEditorSidebarState>().scene_config_expanded;
                }
                let tab = sidebar(world, EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
                if (world.resource::<SceneEditorSidebarState>().scene_tree_visible() && !click_pending(run))
                    || click(world, run, tab)? { self.step = Expand; }
            }
            Expand => {
                let (Some(panel), Some(root)) = (visible::<SceneTreePanel>(world), visible::<SceneTreeRootRow>(world))
                    else { return Ok(false); };
                if !under(world, root, panel) || !tree_label(world, root).is_some_and(|label|
                    label.contains("主场景") && label.contains(MODEL)) {
                    return Err("GLB 没有进入公共场景树的主场景根".into());
                }
                if world.resource::<SceneEditorSidebarState>().scene_config_expanded {
                    self.step = SelectPreview;
                } else {
                    let button = config_button(world, None);
                    if click(world, run, button)? { self.step = SelectPreview; }
                }
            }
            SelectPreview => {
                if !world.resource::<SceneEditorSidebarState>().scene_config_expanded { return Ok(false); }
                let button = config_button(world, Some(SceneConfigPage::Preview));
                if click(world, run, button)? { self.step = InspectPreview; }
            }
            InspectPreview => {
                if world.resource::<SceneEditorSidebarState>().scene_config_page() != Some(SceneConfigPage::Preview) { return Ok(false); }
                let Some(found) = controls(world) else { return Ok(false); };
                if !asset_controls_ready(world, found, asset_before) || !collision_hint_visible(world)
                    || visible::<SceneConfigUnregistered>(world).is_some()
                { return Ok(false); }
                self.controls = Some(found);
                self.step = AssetInput;
            }
            AssetInput => {
                if scene_values(world) != scene_before { return Err("GLB 预览设置改变了场景的显示设置".into()); }
                let found = self.controls.ok_or("缺少公共预览控件")?;
                let targets = [(!asset_before.0, asset_before.1), asset_changed,
                    (asset_before.0, asset_changed.1), asset_changed];
                if self.exercise(world, run, found, true, asset_before, &targets)? { self.step = CaptureAsset; }
            }
            CaptureAsset => if self.capture(world, run, "glb-scene-config-preview.png")? { self.step = Collision; },
            Collision => {
                let found = self.controls.ok_or("缺少公共碰撞按钮")?;
                if world.get::<InteractionDisabled>(found.collision).is_none() { return Err("单 GLB 的碰撞按钮没有禁用".into()); }
                let window = window(world)?;
                // 禁用按钮不会进入 Hovered，仍按真实窗口顺序投递移动、按下和释放。
                match self.collision_input {
                    0 if point(world, window, found.collision).is_some() => self.collision_input = 1,
                    1 => { mouse(world, window, ButtonState::Pressed); self.collision_input = 2; }
                    2 => { mouse(world, window, ButtonState::Released); self.collision_input = 3; }
                    3 => {
                        if scene_values(world) != scene_before || asset_values(world) != asset_changed {
                            return Err("点击禁用的 GLB 碰撞按钮改变了预览设置".into());
                        }
                        self.step = SwitchScene;
                    }
                    _ => {}
                }
            }
            SwitchScene => {
                if world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::Scene || click_pending(run) {
                    let tab = scene_tab(world);
                    click(world, run, tab)?;
                    return Ok(false);
                }
                if world.resource::<SceneEditorSidebarState>().scene_config_page() != Some(SceneConfigPage::Preview) { return Ok(false); }
                let Some(found) = controls(world) else { return Ok(false); };
                if Some(found) != self.controls { return Err("场景与 GLB 未使用同一组预览控件实体".into()); }
                if scene_values(world) != scene_before || asset_values(world) != asset_changed {
                    return Err("切回场景时预览状态未按来源隔离".into());
                }
                if world.get::<InteractionDisabled>(found.collision).is_some() || !selected_colors(world, found, scene_before) { return Ok(false); }
                self.step = CaptureScene;
            }
            CaptureScene => {
                if !self.screenshot_pending && !scene_frames_ready(world) { return Ok(false); }
                if self.capture(world, run, "scene-config-preview.png")? { self.step = SceneInput; }
            }
            SceneInput => {
                if asset_values(world) != asset_changed { return Err("场景预览设置改变了 GLB 的显示设置".into()); }
                let found = self.controls.ok_or("缺少公共预览控件")?;
                let targets = [(!scene_before.0, scene_before.1), (!scene_before.0, !scene_before.1),
                    (scene_before.0, !scene_before.1), scene_before];
                if self.exercise(world, run, found, false, scene_before, &targets)? { self.step = SwitchAsset; }
            }
            SwitchAsset => {
                if world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::AssetPreview || click_pending(run) {
                    let tab = asset_tab(world);
                    click(world, run, tab)?;
                    return Ok(false);
                }
                let Some(found) = controls(world) else { return Ok(false); };
                if Some(found) != self.controls { return Err("切回 GLB 后公共预览控件被替换".into()); }
                if scene_values(world) != scene_before || asset_values(world) != asset_changed {
                    return Err("切回 GLB 后没有保留各自的预览设置".into());
                }
                if !asset_controls_ready(world, found, asset_changed) { return Ok(false); }
                self.step = RestoreAssetInput;
            }
            RestoreAssetInput => {
                if scene_values(world) != scene_before { return Err("恢复 GLB 预览改变了场景设置".into()); }
                let found = self.controls.ok_or("缺少公共预览控件")?;
                let targets = [(asset_before.0, asset_changed.1), asset_before];
                if self.exercise(world, run, found, true, asset_changed, &targets)? { self.step = Select; }
            }
            Select => {
                let page = [SceneConfigPage::Variables, SceneConfigPage::Triggers][self.page];
                let button = config_button(world, Some(page));
                if click(world, run, button)? { self.step = Inspect; }
            }
            Inspect => {
                let Some(hint) = visible::<SceneConfigUnregistered>(world) else { return Ok(false); };
                let expected = ["场景变量", "场景触发"][self.page];
                let Some(text) = world.get::<Text>(hint) else { return Ok(false); };
                if !text.contains(MODEL) || !text.contains(expected) || !text.contains("尚未登记") {
                    return Err(format!("未登记 GLB 的配置来源错误：{text:?}"));
                }
                self.labels.push(text.to_string());
                self.page += 1;
                self.step = if self.page == 2 { Restore } else { Select };
            }
            Restore => {
                if !self.was_expanded && world.resource::<SceneEditorSidebarState>().scene_config_expanded {
                    let button = config_button(world, None);
                    if !click(world, run, button)? { return Ok(false); }
                }
                // 释放折叠按钮后先等待业务状态落稳，不能同帧把光标移到另一个按钮。
                self.step = RestoreRoot;
            }
            RestoreRoot => {
                if !self.was_expanded && world.resource::<SceneEditorSidebarState>().scene_config_expanded {
                    return Ok(false);
                }
                let root = visible::<SceneTreeRootRow>(world);
                if click(world, run, root)? { self.step = Done; }
            }
            Done => return Ok(world.resource::<SceneEditorSidebarState>().right == EditorRightSidebarTab::Assets),
        }
        Ok(false)
    }

    pub(super) fn report(&self) -> Value {
        json!({"passed":true,"main_glb":MODEL,"configuration_pages":self.labels,
            "preview_controls":{"same_entities":true,"scene_before":self.scene_before,
                "asset_before":self.asset_before,"click_receipts":self.input_receipts,
                "collision_disabled_and_global_unchanged":true,
                "screenshots":["glb-scene-config-preview.png","scene-config-preview.png"],
                "rendering":"动画夹具无网格，仅验证控件和状态路由"},
            "registered_scene_unchanged":true,"input":"公共树原按钮与真实窗口事件"})
    }
}
