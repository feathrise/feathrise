//! 对照真实编辑器3D视口保存前、热接管后和重开的同一普通立方体。

use super::{driver::{click_text, text_button}, fixture::SavedCube};
use crate::locale_validation::click_entity;
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::IoTaskPool,
    window::PrimaryWindow,
};
use feathrise_editor_scene::standalone::{
    self,
    scene_format_validation::{self, Observation, PlacementTreeView, cube_save as author},
};
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget, ScenePlacementRecord};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::{Duration, Instant}};

pub(super) const BEFORE: &str = "cube-wire-before-save";
pub(super) const AFTER: &str = "cube-wire-after-save";
pub(super) const REOPENED: &str = "cube-wire-reopened";
pub(super) const SOURCE_SAVED: &str = "source-saved";
pub(super) const SOURCE_REOPENED: &str = "source-reopened";
const TREE_FOCUSED: &str = "cube-tree-focused";

#[derive(Clone, Copy, Debug)]
enum Phase {
    Frame,
    SwitchWire,
    ExpandMainGlb,
    BeforeSave,
    Controls(u8),
    ExpandCubeObject,
    ExpandCubeMesh,
    SelectCubePrimitive,
    Save,
    AwaitAdoption,
    ReopenWire,
    TreeFocus,
    SelectObjectInfo,
    CheckObjectProperties,
    OpenObjectInfo,
    InspectObjectInfo,
}

pub(super) struct Probe {
    pub reopen: Option<SavedCube>,
    phase: Phase,
    record: Option<ScenePlacementRecord>,
    capture: ViewCapture,
    rev_before: u64,
    save_before: u64,
    adopted_since: Option<Instant>,
    after_framed: bool,
    tree_click: Option<(Entity, bool)>,
    tree_focus: TreeFocusProbe,
    collision: super::collisions::Probe,
}

impl Probe {
    pub(super) fn new(reopen: Option<SavedCube>) -> Self {
        Self {
            reopen, phase: Phase::Frame, record: None,
            capture: ViewCapture::default(),
            rev_before: 0, save_before: 0, adopted_since: None, after_framed: false,
            tree_click: None, tree_focus: TreeFocusProbe::default(), collision: Default::default(),
        }
    }

    pub(super) fn advance(
        &mut self,
        world: &mut World,
        scene: &SceneId,
        observed: &Observation,
        pulse: &mut Option<Entity>,
        directory: &Path,
        proof: &mut Value,
    ) -> Result<bool, String> {
        let viewport_ready = standalone::preview_ready_for(world, scene.as_str());
        if !viewport_ready && (self.reopen.is_some() || !super::collision_probe()) { return Ok(false); }
        let record = author::draft_record(world, scene).ok_or("目标草稿没有恰好一个立方体")?;
        let testing_controls = matches!(self.phase, Phase::Controls(_));
        // 碰撞管理页可暂停场景相机。行控件临时关闭参与时碰撞体会退出，恢复参与后再核对绑定。
        if super::collision_probe() && (!testing_controls || author::placement_flags(&record)[0])
            && !self.collision.advance(world, &record, self.reopen.is_some(), pulse, directory, proof)?
        {
            return Ok(false);
        }
        if !viewport_ready { return Ok(false); }
        if record.asset_target != ScenePlacementAssetTarget::DEFAULT_CUBOID
            || record.translation != [0.0; 3]
            || !testing_controls && (record.editor.hidden
                || self.record.as_ref().is_some_and(|old| old != &record)
                || self.reopen.as_ref().is_some_and(|saved| saved.record != record))
        {
            return Err("作者记录不再是已冻结的未细分普通立方体".into());
        }
        proof["phase"] = json!(format!("{:?}", self.phase));
        if matches!(self.phase, Phase::BeforeSave | Phase::ReopenWire)
            && !scene_display_ready(world, scene, &record.id, observed, pulse, proof)?
        {
            return Ok(false);
        }
        let state = author::cube_state(world, scene, &record);
        proof["last"] = state.details.clone();
        match self.phase {
            Phase::Frame => {
                if self.reopen.is_none() && !observed.dirty {
                    return Ok(false);
                }
                self.record = Some(record.clone());
                author::frame_cube(world, &record, false)?;
                self.phase = Phase::SwitchWire;
            }
            Phase::SwitchWire => {
                if author::wireframe_capture(world, &record).is_none() {
                    if let Ok(entity) = author::press_wireframe(world) { *pulse = Some(entity); }
                } else {
                    self.phase = Phase::ExpandMainGlb;
                }
            }
            Phase::ExpandMainGlb => {
                if !observed.tree_visible {
                    *pulse = click_text(world, "场景树");
                    return Ok(false);
                }
                // 主 GLB 默认展开，等待根行和内置立方体由正式树投影一同呈现。
                if scene_format_validation::main_glb_tree_arrow(world, scene)?.is_some()
                    && scene_format_validation::empty_terrain_placement_tree_labels(world, scene, &record.id)?.is_some()
                {
                    if self.reopen.is_some() {
                        let Some(tree) = author::tree_view(world, scene, &record.id)? else { return Ok(false); };
                        if !tree.published { return Ok(false); }
                        if tree.mesh.is_some() || tree.primitive.is_some() {
                            return Err("重开后立方体应默认折叠网格与图元".into());
                        }
                        proof["cube_tree_reopened_default_fold"] = json!(true);
                        self.phase = Phase::ReopenWire;
                    } else {
                        self.phase = Phase::BeforeSave;
                    }
                }
            }
            Phase::BeforeSave => {
                if state.visible_preview
                    && self.capture.poll(world, &record, directory, BEFORE, proof)?
                {
                    proof["before"] = state.details;
                    self.phase = Phase::Controls(0);
                }
            }
            Phase::Controls(step) => {
                let baseline = self.record.as_ref().ok_or("还没有立方体作者记录")?;
                let mut expected = author::placement_flags(baseline);
                let index = usize::from(step / 2);
                if step % 2 == 1 { expected[index] = !expected[index]; }
                if author::placement_flags(&record) != expected { return Ok(false); }
                if step == 6 {
                    if &record != baseline { return Err("恢复行按钮状态后改变了立方体的其他记录".into()); }
                    let evidence = json!({"participation": true, "visibility": true, "lock": true, "restored": expected});
                    if self.reopen.is_some() {
                        proof["saved_cube_controls"] = evidence;
                        return Ok(true);
                    }
                    proof["draft_cube_controls"] = evidence;
                    self.phase = Phase::ExpandCubeObject;
                    return Ok(false);
                }
                let Some(tree) = author::tree_view(world, scene, &record.id)? else { return Ok(false); };
                let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else {
                    return Ok(false);
                };
                // 每次通过真实控件按下与松开，再观察原作者记录，确认正反操作都生效。
                if click_entity(world, &mut self.tree_click, window, tree.controls[index], MouseButton::Left) {
                    self.phase = Phase::Controls(step + 1);
                }
            }
            Phase::ExpandCubeObject | Phase::ExpandCubeMesh | Phase::SelectCubePrimitive => {
                let Some(tree) = author::tree_view(world, scene, &record.id)? else { return Ok(false); };
                let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else {
                    return Ok(false);
                };
                let (target, next) = match self.phase {
                    Phase::ExpandCubeObject => {
                        if tree.mesh.is_some() || tree.primitive.is_some() {
                            return Err("新建立方体应只显示折叠的对象行".into());
                        }
                        (Some(tree.object_arrow), Phase::ExpandCubeMesh)
                    }
                    Phase::ExpandCubeMesh => {
                        if tree.primitive.is_some() {
                            return Err("展开立方体对象时，网格应默认折叠图元".into());
                        }
                        (tree.mesh_arrow, Phase::SelectCubePrimitive)
                    }
                    _ => (tree.primitive, Phase::Save),
                };
                if click_entity(world, &mut self.tree_click, window, target, MouseButton::Left) {
                    self.phase = next;
                }
            }
            Phase::Save => {
                if proof["cube_tree_before"].is_null() {
                    let Some(tree) = author::tree_view(world, scene, &record.id)? else { return Ok(false); };
                    let Some(labels) = tree.labels else { return Ok(false); };
                    if !tree.selected_primitive || tree.published { return Ok(false); }
                    proof["cube_tree_before"] = json!({"placement_id": record.id, "labels":labels,
                        "selected":"primitive", "default_fold_checked":true});
                }
                self.rev_before = state.runtime_revision;
                self.save_before = observed.save_sequence;
                if let Some(entity) = author::press_save(world)? {
                    *pulse = Some(entity);
                    self.phase = Phase::AwaitAdoption;
                }
            }
            Phase::AwaitAdoption => {
                if observed.save_sequence <= self.save_before || observed.dirty {
                    return Ok(false);
                }
                proof["after"] = state.details.clone();
                proof["save_sequence"] = json!(observed.save_sequence);
                if !self.after_framed {
                    author::frame_cube(world, &record, true)?;
                    self.after_framed = true;
                    return Ok(false);
                }
                // 等待新一版正式摆放，同步保存回执不等于渲染采用。失败时仍回读原相机的实际画面。
                let adopted = state.runtime_ready && state.runtime_revision > self.rev_before
                    && state.placement_count == 1 && state.visible_formal && !state.visible_preview;
                // 运行时接管和树的文件索引分别发布，等待实际行完成接管后再比较可见层级和选中图元。
                let tree_adopted = if let Some(tree) = author::tree_view(world, scene, &record.id)? {
                    proof["cube_tree_after"] = json!({"placement_id":record.id, "labels":tree.labels,
                        "selected_primitive":tree.selected_primitive, "published":tree.published});
                    tree.published && tree.selected_primitive
                        && proof["cube_tree_after"]["labels"] == proof["cube_tree_before"]["labels"]
                } else { false };
                let clock = self.adopted_since.get_or_insert_with(Instant::now);
                if adopted && tree_adopted || clock.elapsed() >= Duration::from_secs(9) {
                    if self.capture.poll(world, &record, directory, AFTER, proof)? {
                        if !adopted {
                            return Err("原保存已完成，普通立方体未以同身份可见正式根接替作者预览".into());
                        }
                        if !tree_adopted {
                            return Err("保存接管后的立方体树未保留网格标签、展开状态或选中的图元".into());
                        }
                        return Ok(true);
                    }
                }
            }
            Phase::ReopenWire => {
                let adopted = state.runtime_ready && state.placement_count == 1
                    && state.visible_formal && !state.visible_preview && !observed.dirty;
                let clock = self.adopted_since.get_or_insert_with(Instant::now);
                if (adopted || clock.elapsed() >= Duration::from_secs(9))
                    && self.capture.poll(world, &record, directory, REOPENED, proof)?
                {
                    proof["reopened"] = state.details;
                    if !adopted {
                        return Err("已保存记录重开后未生成同身份可见正式网格".into());
                    }
                    author::frame_cube(world, &record, false)?;
                    self.phase = Phase::TreeFocus;
                }
            }
            Phase::TreeFocus => {
                if self.tree_focus.advance(world, scene, &record, &mut proof["tree_focus"])?
                    && self.capture.poll(world, &record, directory, TREE_FOCUSED, proof)?
                {
                    self.phase = Phase::SelectObjectInfo;
                }
            }
            Phase::SelectObjectInfo => {
                // 右键聚焦作用于整个摆放。名称行左击才进入该对象的 GLB 来源属性。
                let Some(view) = scene_format_validation::placement_tree_view(world, scene, &record.id)? else { return Ok(false); };
                let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else {
                    return Ok(false);
                };
                if click_entity(world, &mut self.tree_click, window, Some(view.row), MouseButton::Left) {
                    self.phase = Phase::CheckObjectProperties;
                }
            }
            Phase::CheckObjectProperties => {
                let Some((_, fields)) = author::object_transform_fields(world, true)? else { return Ok(false); };
                if fields != ["来源信息"] { return Err(format!("来源信息应默认折叠，实际显示 {fields:?}")); }
                self.phase = Phase::OpenObjectInfo;
            }
            Phase::OpenObjectInfo => {
                let Some((toggle, _)) = author::object_transform_fields(world, false)? else { return Ok(false); };
                let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else {
                    return Ok(false);
                };
                if click_entity(world, &mut self.tree_click, window, Some(toggle), MouseButton::Left) {
                    proof["object_info_default_folded"] = json!(true);
                    self.phase = Phase::InspectObjectInfo;
                }
            }
            Phase::InspectObjectInfo => {
                let Some((_, fields)) = author::object_transform_fields(world, false)? else { return Ok(false); };
                proof["object_info_fields_after_click"] = json!(fields);
                if fields.iter().any(|text| text == "对象") && fields.iter().any(|text| text == "复制路径") {
                    if self.capture.poll(world, &record, directory, "cube-object-info-expanded", proof)? {
                        proof["object_has_single_transform_editor"] = json!(fields);
                        self.phase = Phase::Controls(0);
                    }
                }
            }
        }
        Ok(false)
    }
}

/// 同一组主窗口回读、稳定帧和重试条件。续作保留用户的默认实心视图，不改相机或选择。
#[derive(Default)]
pub(super) struct ViewCapture {
    pending: Option<async_channel::Receiver<Result<(bool, Value), String>>>,
    capture_attempt: usize,
    stable_frames: u8,
}

impl ViewCapture {
    pub(super) fn poll(
        &mut self, world: &mut World, record: &ScenePlacementRecord,
        directory: &Path, name: &'static str, proof: &mut Value,
    ) -> Result<bool, String> {
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(result) => {
                    let (passed, evidence) = result?;
                    if !passed {
                        proof[format!("{name}-attempt-{}", self.capture_attempt)] = evidence.clone();
                    }
                    proof[name] = evidence;
                    self.pending = None;
                    self.stable_frames = 0;
                    if passed {
                        self.capture_attempt = 0;
                    } else if self.capture_attempt >= 5 {
                        return Err(format!("实际 GPU 画面缺少普通立方体的投影：{name}"));
                    }
                    return Ok(passed);
                }
                Err(async_channel::TryRecvError::Empty) => return Ok(false),
                Err(async_channel::TryRecvError::Closed) => return Err("视口截图未返回 GPU 回读".into()),
            }
        }
        let solid = matches!(name, SOURCE_SAVED | SOURCE_REOPENED);
        let projection = if solid { author::cube_projection(world, record) }
            else { author::wireframe_capture(world, record) };
        let Some(capture) = projection.filter(|view| !solid || view.camera_current) else {
            self.stable_frames = 0;
            return Ok(false);
        };
        self.stable_frames = self.stable_frames.saturating_add(1);
        if self.stable_frames < 8 {
            return Ok(false);
        }
        self.capture_attempt += 1;
        let attempt = self.capture_attempt;
        let directory = directory.to_path_buf();
        let (sender, receiver) = async_channel::bounded(1);
        self.pending = Some(receiver);
        let probes = capture.edge_samples;
        let bounds = capture.bounds;
        let viewport = capture.viewport;
        let camera_current = capture.camera_current;
        let previous_viewport = (name == AFTER).then(|| {
            proof[BEFORE]["viewport_sha256"].as_str().map(str::to_owned)
        }).flatten();
        // 从实际主窗口而非离屏目标读回数据，主窗中的真实场景区域另算摘要，顶栏写盘状态的改变不算新视口。
        world.spawn(Screenshot::primary_window()).observe(move |event: On<ScreenshotCaptured>| {
            let image = event.image.clone();
            let (directory, probes, sender) = (directory.clone(), probes.clone(), sender.clone());
            let previous_viewport = previous_viewport.clone();
            IoTaskPool::get().spawn(async move {
                let result = (|| -> Result<(bool, Value), String> {
                    let pixels = image.data.as_ref().ok_or("实际截图缺少 GPU 数据")?;
                    let sha256 = Sha256::digest(pixels).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
                    let image = image.try_into_dynamic().map_err(|error| error.to_string())?.to_rgb8();
                    let viewport_sha256 = viewport_digest(image.as_raw(), image.width(), image.height(), viewport)?;
                    let fresh = camera_current && previous_viewport.as_ref().is_none_or(|previous| previous != &viewport_sha256);
                    let sample = |point: Vec2| {
                        let point = point.round().as_uvec2();
                        image.get_pixel_checked(point.x, point.y).map(|pixel| pixel.0)
                    };
                    let mut evidence = json!({"source":"Bevy ScreenshotCaptured",
                        "width":image.width(),"height":image.height(),"sha256":sha256,
                        "viewport":viewport,"viewport_sha256":viewport_sha256,"camera_current":camera_current,"fresh_viewport":fresh});
                    let rendered = if solid {
                        let (visible, samples) = solid_faces(bounds, sample)?;
                        evidence["solid"] = samples;
                        visible
                    } else {
                        let visible = visible_edges(&probes, sample);
                        evidence["visible_author_edge_samples"] = json!(visible);
                        evidence["author_edge_samples"] = json!(probes.len());
                        visible * 2 >= probes.len() && probes.len() == 36
                    };
                    let passed = fresh && rendered;
                    let filename = if passed { format!("{name}.png") } else { format!("{name}-attempt-{attempt}.png") };
                    let path = directory.join(filename);
                    image.save(&path).map_err(|error| error.to_string())?;
                    evidence["path"] = json!(path);
                    if solid {
                        evidence["png_sha256"] = json!(crate::build_artifacts::hash_file(&path, &Default::default())?.0);
                    }
                    Ok((passed, evidence))
                })();
                let _ = sender.try_send(result);
            }).detach();
        });
        Ok(false)
    }
}

#[derive(Debug, Default)]
enum TreeFocusPhase {
    #[default]
    SingleClick,
    SecondClick,
    AwaitDoubleFocus,
    RightClick,
    ChooseMenuFocus,
    AwaitMenuFocus,
    Done,
}

#[derive(Default)]
struct TreeFocusProbe {
    phase: TreeFocusPhase,
    click: Option<(Entity, bool)>,
    initial: Option<(Vec3, f32)>,
    focused: Option<(Vec3, f32)>,
}

impl TreeFocusProbe {
    fn advance(
        &mut self, world: &mut World, scene: &SceneId, record: &ScenePlacementRecord, proof: &mut Value,
    ) -> Result<bool, String> {
        let Some(view) = scene_format_validation::placement_tree_view(world, scene, &record.id)? else {
            return Ok(false);
        };
        let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else {
            return Ok(false);
        };
        let pose = (view.center, view.extent);
        let target = Vec3::from_array(record.translation);
        proof["phase"] = json!(format!("{:?}", self.phase));
        match self.phase {
            TreeFocusPhase::SingleClick => {
                if self.initial.is_none() {
                    if view.selected || view.center.distance_squared(target) < 1.0 {
                        return Err("树行首击验收应从未选择且偏离对象的相机开始".into());
                    }
                    self.initial = Some(pose);
                    proof["placement_id"] = json!(record.id);
                    proof["before_click"] = tree_pose(&view);
                }
                // 四次按松都进入窗口原消息，原拾取确认每一笔确实落在同一已布局树行。
                if click_entity(world, &mut self.click, window, Some(view.row), MouseButton::Left) {
                    self.phase = TreeFocusPhase::SecondClick;
                }
            }
            TreeFocusPhase::SecondClick => {
                if self.click.is_none() {
                    if !view.selected || self.initial != Some(pose) {
                        return Err("单击场景树应选中立方体并保留原相机".into());
                    }
                    proof["single_click"] = tree_pose(&view);
                }
                if click_entity(world, &mut self.click, window, Some(view.row), MouseButton::Left) {
                    self.phase = TreeFocusPhase::AwaitDoubleFocus;
                }
            }
            TreeFocusPhase::AwaitDoubleFocus => {
                if view.selected && view.center.distance_squared(target) < 0.0001 {
                    self.focused = Some(pose);
                    proof["double_click"] = tree_pose(&view);
                    // 从同一偏离姿态再次执行右键菜单，对照原取景的中心与量程。
                    author::frame_cube(world, record, false)?;
                    self.phase = TreeFocusPhase::RightClick;
                }
            }
            TreeFocusPhase::RightClick => {
                if click_entity(world, &mut self.click, window, Some(view.row), MouseButton::Right) {
                    self.phase = TreeFocusPhase::ChooseMenuFocus;
                }
            }
            TreeFocusPhase::ChooseMenuFocus => {
                let button = text_button(world, "聚焦到对象");
                if click_entity(world, &mut self.click, window, button, MouseButton::Left) {
                    self.phase = TreeFocusPhase::AwaitMenuFocus;
                }
            }
            TreeFocusPhase::AwaitMenuFocus => {
                if view.selected && view.center.distance_squared(target) < 0.0001 {
                    if self.focused != Some(pose) {
                        return Err("场景树双击与右键聚焦的取景结果不一致".into());
                    }
                    proof["right_click_focus"] = tree_pose(&view);
                    self.phase = TreeFocusPhase::Done;
                    return Ok(true);
                }
            }
            TreeFocusPhase::Done => return Ok(true),
        }
        Ok(false)
    }
}

fn tree_pose(view: &PlacementTreeView) -> Value {
    json!({"selected":view.selected, "center":view.center.to_array(), "extent":view.extent})
}

fn scene_display_ready(
    world: &mut World,
    scene: &SceneId,
    placement: &str,
    observed: &Observation,
    pulse: &mut Option<Entity>,
    proof: &mut Value,
) -> Result<bool, String> {
    if !observed.tree_visible {
        *pulse = click_text(world, "场景树");
        return Ok(false);
    }
    let Some(labels) = scene_format_validation::empty_terrain_placement_tree_labels(world, scene, placement)? else {
        return Ok(false);
    };
    let visible = |label: &str| labels.iter().any(|text| text == label);
    if visible("搜索") {
        return Err("场景树的摆放列表上方仍显示搜索框".into());
    }
    if !visible("场景配置") {
        return Ok(false);
    }
    if !visible("场景预览") {
        *pulse = click_text(world, "场景配置");
        return Ok(false);
    }
    // 展开树导航后只在右侧属性找到控件，随后与同一立方体的主窗口截图一起取证。
    let controls = ["平滑", "平直", "显示三角线", "显示碰撞"];
    if controls.into_iter().any(visible) {
        return Err("场景预览控件仍出现在左侧场景树".into());
    }
    let properties = scene_format_validation::scene_preview_property_labels(world)?;
    if properties.is_empty() {
        *pulse = click_text(world, "场景预览");
    }
    let ready = controls.into_iter().all(|control| properties.iter().any(|label| label == control));
    proof["scene_tree"] = json!({"scene_id": scene, "placement_id": placement,
        "terrain_count": 0, "display_controls_visible": ready,
        "visible_labels": labels, "preview_property_labels": properties});
    Ok(ready)
}

fn viewport_digest(bytes: &[u8], width: u32, height: u32, [left, top, right, bottom]: [u32; 4]) -> Result<String, String> {
    if !(left < right && right <= width && top < bottom && bottom <= height) {
        return Err("主窗口截图与场景视口布局不匹配".into());
    }
    let mut hasher = Sha256::new();
    for y in top as usize..bottom as usize {
        let row = y * width as usize;
        hasher.update(&bytes[(row + left as usize) * 3..(row + right as usize) * 3]);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 本夹具实拍侧面亮度约 36～45，网格背景约 110～164，顶面约 175。
/// 重开时模型可先出现全暗轮廓。每块取 5×5 像素，顶面和两侧背景都须明显亮于两个侧面。
fn solid_faces(bounds: Rect, sample: impl Fn(Vec2) -> Option<[u8; 3]>) -> Result<(bool, Value), String> {
    let y = bounds.min.y + bounds.height() * 0.62;
    let xs = [bounds.min.x - 4., bounds.min.x + bounds.width() / 3.,
        bounds.max.x - bounds.width() / 3., bounds.max.x + 4.];
    let top = Vec2::new(bounds.center().x, bounds.min.y + bounds.height() * 0.25);
    let mut levels = [0u16; 5];
    for (index, center) in xs.map(|x| Vec2::new(x, y)).into_iter().chain([top]).enumerate() {
        let mut patch = [0u16; 25];
        for (i, level) in patch.iter_mut().enumerate() {
            let point = center + Vec2::new((i % 5) as f32 - 2., (i / 5) as f32 - 2.);
            let [r, g, b] = sample(point).ok_or("立方体投影采样越出窗口")?;
            *level = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
        }
        patch.sort_unstable();
        levels[index] = patch[if matches!(index, 1 | 2) { 18 } else { 6 }];
    }
    let visible = levels[1].max(levels[2]) + 48 <= levels[0].min(levels[3]).min(levels[4]);
    Ok((visible, json!({"bounds":[bounds.min,bounds.max],"sample_x":xs,"sample_y":y,
        "sample_top":top,"top_p25":levels[4],
        "outside_p25":[levels[0],levels[3]],"faces_p75":[levels[1],levels[2]]})))
}

#[cfg(test)]
#[test]
fn solid_cube_rejects_empty_background_and_grid_without_faces() {
    let bounds = Rect::new(919., 571., 967., 627.);
    assert!(!solid_faces(bounds, |_| Some([163; 3])).unwrap().0);
    assert!(!solid_faces(bounds, |point| {
        let p = point.round().as_ivec2();
        Some(if p.x % 5 == 0 || p.y % 5 == 0 { [36; 3] } else { [163; 3] })
    }).unwrap().0);
}

#[cfg(test)]
#[test]
fn solid_cube_rejects_unshaded_silhouette() {
    let bounds = Rect::new(603., 332., 1245., 992.);
    assert!(!solid_faces(bounds, |point| {
        Some(if bounds.contains(point) { [43, 48, 46] } else { [163; 3] })
    }).unwrap().0);
}

fn visible_edges(probes: &[(Vec2, Vec2)], sample: impl Fn(Vec2) -> Option<[u8; 3]>) -> usize {
    let light = |[r, g, b]: [u8; 3]| (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    // 以每条边旁侧的实际像素作对照，忽略灰背景的绝对色与选中状态。
    probes.iter().filter(|&&(point, normal)| {
        let (Some(a), Some(b)) = (sample(point + normal), sample(point - normal)) else { return false; };
        let adjacent = light(a).min(light(b));
        (-1..=1).any(|y| (-1..=1).any(|x| {
            sample(point + Vec2::new(x as f32, y as f32)).is_some_and(|pixel| {
                let [r, g, b] = pixel;
                light(pixel) + 14 < adjacent
                    || (r > 135 && g >= 66 && r.saturating_sub(g) > 40 && g.saturating_sub(b) > 24)
            })
        }))
    }).count()
}
