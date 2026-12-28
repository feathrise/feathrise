//! 原动画控件和真实模型预览的有限桥；只投递既有输入契约，不改文档、相机或Assets。

#[cfg(feature = "validation")]
pub mod contact;
mod types;
pub use types::*;

use super::{components::*, data::AnimationDocument, resources::AnimationEditorState};
use feathrise_editor_animation_model::{host::{AnimationHost, SceneEditorNumericScrubMouseGuard}, media::{AssetPreviewCanvas, AssetPreviewContent, AssetPreviewPhase, AssetPreviewState}};
use feathrise_editor_core::EditorTextInputGuard;
use bevy::{mesh::VertexAttributeValues, prelude::*};
use feathrise_editor_ui::{viewport_tools::ToolRail, EditorButtonClick};
use feathrise_editor_ui::animation_timeline::panel::{self, Action, Host, PanelInput, PanelState, RowId};
use serde_json::{Value, json};
use std::path::Path;

#[cfg(feature = "validation")]
pub mod multi_source;

/// 从实际落盘文档取片段姿态；验收复用与视口发布相同的采样、层级和静置值规则。
#[cfg(feature = "validation")]
pub fn pose_world_at(document: &AnimationDocument, clip: usize, time: f32) -> Option<Vec<Mat4>> {
    Some(clip_world(document, document.clips.get(clip)?, time))
}

#[cfg(feature = "validation")]
fn clip_world(document: &AnimationDocument, clip: &super::data::Clip, time: f32) -> Vec<Mat4> {
    let local = super::preview::sampled_local(&document.nodes, &clip.channels, time);
    super::preview::world_matrices(&document.nodes, &local)
}

/// 独占的 1 秒 Walk 朝 +Z，每半秒前进 0.5 米。取左右支撑段内部四个整帧，
/// 补回原地循环的行进距离，比较脚在地面坐标中的位移。复用正式姿势采样，不重算 IK。
#[cfg(feature = "validation")]
pub fn foot_lock_probe(document: &AnimationDocument) -> Result<Value, String> {
    let [walk] = document.clips.as_slice() else { return Err("自动锁脚夹具只能有一个片段".into()); };
    if walk.name != "Walk" || (walk.duration() - 1.).abs() > 1e-5 { return Err("行走片段名称或周期发生变化".into()); }
    let mut feet = Vec::new();
    for (foot, offset) in [(11_usize, 0.), (14, 0.5)] {
        let mut positions = Vec::new();
        let mut drift = 0_f32;
        for frame in [3, 6, 9, 12] {
            let t = offset + frame as f32 / 30.;
            let local = pose_world_at(document, 0, t).and_then(|pose| pose.get(foot).copied())
                .ok_or("缺少行走动作的脚部姿势")?;
            let point = local.transform_point3(Vec3::ZERO) + Vec3::Z * t;
            if !point.is_finite() { return Err("行走动作有无效脚部位置".into()); }
            for &before in &positions { drift = drift.max(point.distance(before)); }
            positions.push(point);
        }
        // 以微米整数跨进程比较，避免 JSON 浮点往返末位差异。
        let points = positions.iter().map(|p| (*p * 1e6).round().as_ivec3().to_array()).collect::<Vec<_>>();
        feet.push(json!({"joint":foot,"drift_um":(drift * 1e6).round() as u32,"positions_um":points}));
    }
    Ok(Value::Array(feet))
}

fn enabled() -> bool {
    #[cfg(feature = "validation")]
    if std::env::var_os("FEATHRISE_ANIMATION_WORKSPACES_PROBE_DIR").is_some()
        || (std::env::var_os("FEATHRISE_PROJECT_BROWSER_VALIDATION").is_some()
            && std::env::var_os("FEATHRISE_CHARACTER_AUTHOR_VALIDATION").is_some()) {
        // 真实工作区验收已在宿主冻结自有工程，只复用原通道选择与操作契约。
        return true;
    }
    std::env::var("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS").as_deref() == Ok("1")
        && std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").is_some()
        && std::env::var("NEW_EDITOR_NATIVE_SMOKE_SAVE").as_deref() == Ok("1")
}

#[cfg(feature = "validation")]
pub fn composition_button(world: &mut World, action: &str) -> Option<Entity> {
    enabled().then(|| super::composition::original_button(world,action)).flatten()
}

/// 只读取正式确认按钮使用的试播判据，避免验收把后台已备好的曲线当成已显示画面。
#[cfg(feature = "validation")]
pub fn clip_import_preview_published(world: &World) -> bool {
    super::preview::check_clip_import_preview(
        world.resource::<AnimationEditorState>(), world.resource::<AssetPreviewState>(),
        world.get_resource::<super::preview::PreviewRuntime>(), world.get_resource::<super::resources::BindingState>(),
    ).is_ok()
}

#[cfg(feature = "validation")]
pub fn composition_drag_origin(world: &World) -> Option<&Path> {
    world.get_resource::<super::composition::CompositionPanel>()?.drag_origin()
}

pub fn timeline_ruler(world: &mut World) -> Option<(Entity, f32)> {
    let state = world.get_resource::<AnimationEditorState>()?;
    if !state.visible() || state.busy() {
        return None;
    }
    let session = state.current()?;
    let fps = state.fps as f32;
    let midpoint = ((session.window_start + session.window_span * 0.5) * fps).round() / fps;
    // 返回真实可见帧尺。验收随后仍通过窗口事件定位并读取已发布姿态。
    world
        .query::<(Entity, &Host, &panel::Lane, &ComputedNode, &InheritedVisibility)>()
        .iter(world)
        .find_map(|(entity, host, track, node, visibility)| {
            (*host == Host::Animation && track.0.is_none()
                && node.size().min_element() > 1.0
                && visibility.get())
                .then_some((entity, midpoint))
        })
}

/// 读取已载入的文档，供时间轴关闭时验证初始只读状态。
pub fn animation_document_probe(
    world: &World,
    source: &Path,
    identity: Option<KeyIdentity>,
) -> Result<Option<AnimationProbe>, String> {
    animation_probe_inner(world, source, identity, false)
}

pub fn animation_probe(
    world: &World,
    source: &Path,
    identity: Option<KeyIdentity>,
) -> Result<Option<AnimationProbe>, String> {
    animation_probe_inner(world, source, identity, true)
}

fn animation_probe_inner(
    world: &World,
    source: &Path,
    identity: Option<KeyIdentity>,
    require_visible: bool,
) -> Result<Option<AnimationProbe>, String> {
    let state = world.resource::<AnimationEditorState>();
    if state.failed.as_deref() == Some(source) && state.work.is_none() {
        return Err(format!("原动画加载失败：{}", state.status));
    }
    // 文档读取与面板可见性是不同条件；控件验收仍要求时间轴已显示。
    if state.source() != Some(source) || require_visible && !state.visible() || state.busy() {
        return Ok(None);
    }
    let Some(session) = state.current() else {
        return Ok(None);
    };
    let identity = match identity {
        Some(identity) => identity,
        None => {
            let channel = session
                .document
                .clips
                .first()
                .and_then(|clip| {
                    clip.channels.iter().position(|channel| {
                        channel.path == "translation" && !channel.keys.is_empty()
                    })
                })
                .ok_or("本工程待机动画没有可编辑平移关键帧")?;
            KeyIdentity {
                clip: 0,
                channel,
                key: 0,
            }
        }
    };
    let channel = session
        .document
        .clips
        .get(identity.clip)
        .and_then(|clip| clip.channels.get(identity.channel))
        .ok_or("动画验收通道身份已变化")?;
    let key = channel
        .keys
        .get(identity.key)
        .ok_or("动画验收关键帧已变化")?;
    Ok(Some(AnimationProbe {
        key_identity: identity,
        key: KeyProof {
            time: key.time,
            value: key.value.clone(),
            in_tangent: key.in_tangent.clone(),
            out_tangent: key.out_tangent.clone(),
        },
        revision: state.revision,
        cursor: session.cursor,
        saved_cursor: session.saved_cursor,
        history_len: session.history.len(),
        dirty: session.dirty(),
        pose_bones: session.pose.as_ref().map_or(0, |draft| draft.len()),
        node: channel.node,
        node_name: channel.node_name.clone(),
        property: channel.path.clone(),
        actual_clip: session.clip,
        actual_channel: session.channel,
        actual_key: session.key,
        position: session.position,
        channel_selected: session.clip == identity.clip
            && session.channel == Some(identity.channel),
        key_selected: session.key == Some(identity.key) && session.position == key.time,
        save_receipt: state
            .project_save_receipt
            .as_ref()
            .filter(|(path, _)| path == source)
            .map(|(_, result)| result.clone()),
    }))
}

/// 仅观测作者草稿，不替代手柄或原数值输入。
pub fn draft_bone_count(world: &World) -> usize {
    world.get_resource::<AnimationEditorState>()
        .and_then(AnimationEditorState::current)
        .and_then(|session| session.pose.as_ref())
        .map_or(0, |draft| draft.len())
}

pub fn select_channel(world: &mut World, key: KeyIdentity) -> Result<(), String> {
    if !enabled() { return Err("动画有限验收未启用".into()); }
    let session = world.resource::<AnimationEditorState>().current().ok_or("动作未加载")?;
    if key.clip != session.clip || key.channel >= session.document.clips[session.clip].channels.len() {
        return Err("通道不属于当前片段".into());
    }
    let identity = world.query::<(&Host, &PanelState)>().iter(world)
        .find_map(|(host, state)| (*host == Host::Animation && state.can_start).then_some(state.identity).flatten())
        .ok_or("GLB 时间轴尚未接收输入")?;
    world.write_message(PanelInput { host: Host::Animation, identity,
        command: panel::Command::SelectRow { row: RowId::Track(key.channel), disclosure: false, additive: false } });
    Ok(())
}

enum Control { Glb(AnimationAction), Timeline(Action) }

fn animation_action(command: AnimationCommand) -> Control {
    use Control::{Glb, Timeline};
    match command {
        AnimationCommand::ToggleEditing => Glb(AnimationAction::ToggleEditing),
        AnimationCommand::CloseTimeline => Glb(AnimationAction::CloseTimeline),
        AnimationCommand::NextClip => Glb(AnimationAction::NextClip),
        AnimationCommand::TogglePlayback => Timeline(Action::Play),
        AnimationCommand::SelectPose => Glb(AnimationAction::SelectPose),
        AnimationCommand::MovePose => Glb(AnimationAction::MovePose),
        AnimationCommand::RotatePose => Glb(AnimationAction::RotatePose),
        AnimationCommand::ScalePose => Glb(AnimationAction::ScalePose),
        AnimationCommand::TransformPose => Glb(AnimationAction::TransformPose),
        AnimationCommand::ToggleIk => Glb(AnimationAction::ToggleIk),
        AnimationCommand::ToggleSkeletonTools => Glb(AnimationAction::ToggleSkeletonTools),
        AnimationCommand::LockFoot => Glb(AnimationAction::LockFoot),
        AnimationCommand::AutoFootLock => Glb(AnimationAction::AutoFootLock),
        AnimationCommand::MirrorPose => Glb(AnimationAction::MirrorPose),
        AnimationCommand::TogglePoseLibrary => Glb(AnimationAction::TogglePoseLibrary),
        AnimationCommand::ToggleMotionPath => Glb(AnimationAction::ToggleMotionPath),
        AnimationCommand::ToggleOnion => Glb(AnimationAction::ToggleOnion),
        AnimationCommand::ToggleJointLimit => Glb(AnimationAction::ToggleJointLimit),
        AnimationCommand::Rig(action) => Glb(AnimationAction::Rig(action)),
        AnimationCommand::HingeX => Glb(AnimationAction::Hinge(0)),
        AnimationCommand::KeyJointLimit => Glb(AnimationAction::KeyJointLimit),
        AnimationCommand::CopyPose => Glb(AnimationAction::Library(LibraryAction::Copy)),
        AnimationCommand::PastePose => Glb(AnimationAction::Library(LibraryAction::Paste)),
        AnimationCommand::SavePose => Glb(AnimationAction::Library(LibraryAction::Save)),
        AnimationCommand::RefreshPoses => Glb(AnimationAction::Library(LibraryAction::Refresh)),
        AnimationCommand::ApplyPose => Glb(AnimationAction::Library(LibraryAction::Apply)),
        AnimationCommand::ResetPose => Glb(AnimationAction::ResetPose),
        AnimationCommand::CreateClip => Glb(AnimationAction::CreateClip),
        AnimationCommand::ToggleAutoKey => Glb(AnimationAction::ToggleAutoKey),
        AnimationCommand::CycleInterpolation => Glb(AnimationAction::CycleInterpolation),
        AnimationCommand::InsertPose => Glb(AnimationAction::InsertPose),
        AnimationCommand::InsertKey => Timeline(Action::InsertKey),
        AnimationCommand::FirstFrame => Timeline(Action::First),
        AnimationCommand::LastFrame => Timeline(Action::Last),
        AnimationCommand::NextFrame => Timeline(Action::NextFrame),
        AnimationCommand::PreviousKey => Timeline(Action::PreviousKey),
        AnimationCommand::NextKey => Timeline(Action::NextKey),
        AnimationCommand::CollapseAll => Timeline(Action::CollapseAll),
        AnimationCommand::ExpandAll => Timeline(Action::ExpandAll),
    }
}

/// 返回实际曲线按钮或选中键的出切线手柄，调用方从窗口投递鼠标事件。
#[cfg(feature = "validation")]
pub fn curve_control(world: &mut World, grip: bool) -> Option<Entity> {
    enabled().then(|| super::curve_editor::visible_control(world, grip)).flatten()
}

/// 返回曲线工具的实际可见控件。命令仍须经窗口点击或拖动后进入原文档事务。
#[cfg(feature = "validation")]
pub fn curve_tool(world: &mut World, action: &str) -> Option<Entity> {
    enabled().then(|| super::curve_editor::visible_tool(world, action)).flatten()
}

/// 只有公共曲线区实际排版并发布了可见曲线时，编辑态验收才可截取图像。
#[cfg(feature = "validation")]
pub fn curve_graph(world: &mut World) -> Option<Entity> {
    enabled().then(|| super::curve_editor::visible_graph(world)).flatten()
}

/// 通过当前绑定和真实布局找到原按钮，允许窗口驱动复用鼠标事件。
#[cfg(feature = "validation")]
pub fn original_button(world: &mut World, command: AnimationCommand) -> Option<Entity> {
    let (entity, enabled) = original_button_state(world, command)?;
    enabled.then_some(entity)
}

/// 先打开管理菜单，再经窗口鼠标路径点击其实际可见的片段命令。
#[cfg(feature = "validation")]
pub fn original_manage_button(world: &mut World) -> Option<Entity> {
    super::clip_management::original_button(world, true)
}

#[cfg(feature = "validation")]
pub fn original_duplicate_button(world: &mut World) -> Option<Entity> {
    super::clip_management::original_button(world, false)
}

#[cfg(feature = "validation")]
pub fn pose_name_input(world: &mut World) -> Option<Entity> {
    name_input(world, super::clip_management::Field::PoseName)
}

#[cfg(feature = "validation")]
pub fn controller_name_input(world: &mut World) -> Option<Entity> {
    name_input(world, super::clip_management::Field::ControllerName)
}

#[cfg(feature = "validation")]
fn name_input(world: &mut World, kind: super::clip_management::Field) -> Option<Entity> {
    world.query::<(Entity, &super::clip_management::Field, &ComputedNode, &InheritedVisibility)>()
        .iter(world).find_map(|(entity, field, layout, visible)| {
            (*field == kind && visible.get() && !layout.is_empty()).then_some(entity)
        })
}

#[cfg(feature = "validation")]
pub fn pose_library_entry(world: &World) -> Option<(u64, &str)> {
    world.get_resource::<super::pose_library::PoseLibrary>()?.confirmed_entry()
}

#[cfg(feature = "validation")]
pub fn copied_pose(world: &World) -> Option<(u64, usize)> {
    world.get_resource::<super::pose_library::PoseLibrary>()?.copied_pose()
}

/// 返回实际显示的前、后帧洋葱皮线带顶点数。当前渲染层没有重影时为 None。
#[cfg(feature = "validation")]
pub fn onion_skin(world: &World) -> Option<[usize; 2]> {
    super::skeleton::onion_skin(world)
}

/// 核对原相机实际看得到的线带首尾和点数，不能用后台算好的临时点冒充显示结果。
#[cfg(feature = "validation")]
pub fn motion_path(world: &World, node: usize) -> Option<(Vec3, Vec3, usize)> {
    let session = world.resource::<AnimationEditorState>().current()?;
    super::skeleton::visible_lines::<super::motion_path::MotionPath>(world).find_map(|(path, asset)| {
        // 根运动试播跟随目标根，普通轨迹仍须与原开关和选骨一致。两者均核对当前相机看见的实体。
        if path.node != node || !path.root_motion && (!session.show_motion_path || session.selected_node != Some(node)) {
            return None;
        }
        let lines = asset.buffer().buffer();
        let points = lines.strip_positions.iter().copied().filter(|point| point.is_finite());
        Some((points.clone().next()?, points.clone().next_back()?, points.count()))
    })
}

/// 返回原控件及其可用性。只读检查同时服务于动画和工程目录的真窗口验收。
#[cfg(feature = "validation")]
pub fn original_button_state(world: &mut World, command: AnimationCommand) -> Option<(Entity, bool)> {
    let binding = world.resource::<AnimationEditorState>().revision;
    let action = match animation_action(command) {
        Control::Glb(action) => action,
        Control::Timeline(common) => {
            return world.query::<(Entity, &Host, &panel::Button, &Node, &ComputedNode, &InheritedVisibility, Has<bevy::ui::InteractionDisabled>)>()
                .iter(world).find_map(|(entity, host, button, node, layout, visible, disabled)| {
                    (*host == Host::Animation && button.0 == common && node.display != Display::None
                        && layout.size().min_element() > 1.0 && visible.get()).then_some((entity, !disabled))
                });
        }
    };
    world
        .query::<(Entity, &AnimationButton, &Node, &ComputedNode, &InheritedVisibility, Has<bevy::ui::InteractionDisabled>)>()
        .iter(world)
        .find_map(|(entity, button, node, layout, visibility, disabled)| {
            if action.pose_tool().is_some() {
                let parent = world.get::<ChildOf>(entity)?.parent();
                world.get::<ToolRail>(parent)?.pose?;
            }
            (button.binding == binding
                && button.action == action
                && node.display != Display::None
                && layout.size().min_element() > 1.0
                && visibility.get())
            .then_some((entity, !disabled))
        })
}

/// 姿势编辑只借用公共对象竖栏。非编辑状态仍显示普通工具，但不持有动画写权限。
pub fn pose_toolbar_visible(world: &mut World) -> Result<bool, String> {
    let (node, parent, rail) = world.query::<(&Node, &ChildOf, &ToolRail)>()
        .single(world).map_err(|error| format!("工作台工具栏身份不唯一：{error}"))?;
    if rail.pose.is_none() { return Ok(false); }
    if world.get::<AssetPreviewCanvas>(parent.parent()).is_none() {
        return Err("姿势工具没有绑定当前三维画布".into());
    }
    Ok(node.display != Display::None)
}

pub fn command(world: &mut World, command: AnimationCommand) -> Result<Option<Entity>, String> {
    if !enabled() {
        return Err("动画有限验收未启用".into());
    }
    let binding = world.resource::<AnimationEditorState>().revision;
    let action = match animation_action(command) {
        Control::Glb(action) => action,
        Control::Timeline(common) => {
            let entity = world.query::<(Entity, &Host, &panel::Button)>().iter(world)
                .find_map(|(id, host, button)| (*host == Host::Animation && button.0 == common).then_some(id))
                .ok_or("GLB 公共时间轴按钮尚未生成")?;
            world.entity_mut(entity).insert(EditorButtonClick::triggered());
            return Ok(None);
        }
    };
    Ok(Some(world
        .spawn((
            AnimationButton { action, binding },
            EditorButtonClick::triggered(),
        ))
        .id()))
}

/// 仅后台IO任务调用；复用原GLB解析器核对真实落盘关键帧，不用当前内存草稿代替保存。
pub fn read_saved(source: &Path, identity: KeyIdentity) -> Result<Value, String> {
    let document = AnimationDocument::load(source)?;
    let channel = document
        .clips
        .get(identity.clip)
        .and_then(|clip| clip.channels.get(identity.channel))
        .ok_or("保存动画缺少原通道")?;
    let key = channel
        .keys
        .get(identity.key)
        .ok_or("保存动画缺少原关键帧")?;
    Ok(
        json!({"time":key.time,"value":key.value,"in_tangent":key.in_tangent,"out_tangent":key.out_tangent}),
    )
}

/// 只检查自有四顶点probe的真实预览后代；固定32节点预算，不扫描场景或改造加载产物。
pub fn model_probe(world: &World, path: &str) -> Result<Option<ModelProbe>, String> {
    let state = world.resource::<AssetPreviewState>();
    if state.selected_path.as_deref() != Some(path) {
        return Ok(None);
    }
    if matches!(
        state.content,
        AssetPreviewContent::Model {
            phase: AssetPreviewPhase::Failed,
            ..
        }
    ) {
        return Err(format!("原模型预览失败：{}", state.status));
    }
    if !matches!(
        state.content,
        AssetPreviewContent::Model {
            phase: AssetPreviewPhase::Ready,
            ..
        }
    ) {
        return Ok(None);
    }
    let Some(model) = state.model.as_ref().filter(|model| model.hot_reload_armed) else {
        return Ok(None);
    };
    let Some(root) = state.current_model_root() else {
        return Ok(None);
    };
    let mut stack = vec![root];
    let mut found = None;
    for _ in 0..32 {
        let Some(entity) = stack.pop() else {
            break;
        };
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter());
        }
        if let (Some(mesh), Some(material)) = (
            world.get::<Mesh3d>(entity),
            world.get::<MeshMaterial3d<StandardMaterial>>(entity),
        ) {
            if found.replace((entity, mesh, material)).is_some() {
                return Err("热更probe意外含多个网格，拒绝猜测目标".into());
            }
        }
    }
    if !stack.is_empty() {
        return Err("热更probe超出32节点有限范围".into());
    }
    let Some((entity, mesh_handle, material_handle)) = found else {
        return Ok(None);
    };
    let meshes = world.resource::<Assets<Mesh>>();
    let materials = world.resource::<Assets<StandardMaterial>>();
    let images = world.resource::<Assets<Image>>();
    let Some(mesh) = meshes.get(&mesh_handle.0) else {
        return Ok(None);
    };
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return Err("热更probe缺少Float32x3顶点".into());
    };
    if positions.len() != 4 {
        return Err("热更probe必须仍为原四顶点网格".into());
    }
    let Some(material) = materials.get(&material_handle.0) else {
        return Ok(None);
    };
    let Some(image_handle) = material.base_color_texture.as_ref() else {
        return Err("热更probe原材质贴图引用丢失".into());
    };
    let Some(image) = images.get(image_handle) else {
        return Ok(None);
    };
    let Some(data) = image.data.as_ref().filter(|data| data.len() >= 4) else {
        return Err("热更probe贴图没有可核对的真实CPU像素".into());
    };
    let color = material.base_color.to_linear();
    Ok(Some(ModelProbe {
        generation: model.generation,
        root: format!("{root:?}"),
        mesh_entity: format!("{entity:?}"),
        mesh_id: format!("{:?}", mesh_handle.0.id()),
        material_id: format!("{:?}", material_handle.0.id()),
        image_id: format!("{:?}", image_handle.id()),
        positions: positions.clone(),
        base_color_linear: [color.red, color.green, color.blue, color.alpha],
        roughness: material.perceptual_roughness,
        image_size: [image.width(), image.height()],
        first_pixel: data[..4].to_vec(),
    }))
}

pub fn diagnostic(world: &mut World) -> String {
    diagnostic_value(world).to_string()
}

/// 读取原输入所有者；前一按钮受理后的释放门也属于忙碌，不把下一动作投进必被丢弃的一帧。
pub fn input_ready(world: &World) -> bool {
    let animation = world.resource::<AnimationEditorState>();
    // 零动作模型仍有新建按钮。纯材质库和纹理库没有动画节点，但目录箭头和标签仍可接收窗口输入。
    (animation.visible() || animation.can_create_clip()
        || animation.current().is_some_and(|s| !s.source_changed && (s.document.material_count() > 0
            || s.document.content_count(crate::data::ContentKind::Texture) > 0)))
        && !animation.busy()
        && !world
            .get_resource::<SceneEditorNumericScrubMouseGuard>()
            .is_some_and(|guard| guard.blocked())
        && !world
            .get_resource::<feathrise_editor_ui::ActiveNumericInput>()
            .is_some_and(|state| state.entity.is_some())
        && !world
            .get_resource::<feathrise_editor_ui::ActiveNumericInputScrub>()
            .is_some_and(|state| state.entity.is_some())
        && !world
            .get_resource::<AnimationHost>()
            .is_some_and(|state| state.scene_dragging)
        && !world
            .get_resource::<EditorTextInputGuard>()
            .is_some_and(|guard| guard.block_shortcuts)
}

/// 保存真实选择和输入门；脉冲前后由夹具记录，失败日志不能只剩“已载入动画”。
pub fn diagnostic_value(world: &mut World) -> Value {
    let windows = world
        .query_filtered::<(Entity, &Window), With<bevy::window::PrimaryWindow>>()
        .iter(world)
        .take(2)
        .map(|(entity, window)| json!({"entity":format!("{entity:?}"),"focused":window.focused}))
        .collect::<Vec<_>>();
    let animation = world.resource::<AnimationEditorState>();
    let preview = world.resource::<AssetPreviewState>();
    let session = animation.current();
    let focus = world
        .get_resource::<bevy::input_focus::InputFocus>()
        .and_then(|focus| focus.get());
    json!({
        "source":animation.source(),"visible":animation.visible(),"busy":animation.busy(),"revision":animation.revision,
        "pose_tool":format!("{:?}", animation.pose_tool),
        "status":animation.status,"clip":session.map(|session|session.clip),"channel":session.and_then(|session|session.channel),
        "key":session.and_then(|session|session.key),"position":session.map(|session|session.position),"cursor":session.map(|session|session.cursor),
        "pending":animation.pending.is_some(),"work":animation.work.as_ref().map(|work|json!({"path":work.path,"saving":animation.saving_source().is_some()})),
        "mouse_owned":animation.owns_mouse(),"numeric_mouse_blocked":world.get_resource::<SceneEditorNumericScrubMouseGuard>().is_some_and(|guard|guard.blocked()),
        "active_numeric":world.get_resource::<feathrise_editor_ui::ActiveNumericInput>().and_then(|state|state.entity).map(|entity|format!("{entity:?}")),
        "active_scrub":world.get_resource::<feathrise_editor_ui::ActiveNumericInputScrub>().and_then(|state|state.entity).map(|entity|format!("{entity:?}")),
        "text_guard":world.get_resource::<EditorTextInputGuard>().is_some_and(|guard|guard.block_shortcuts),
        "focus":focus.map(|entity|format!("{entity:?}")),"focus_is_text":focus.is_some_and(|entity|world.get::<bevy::text::EditableText>(entity).is_some()),
        "preview_selected":preview.selected_path,"preview_status":preview.status,"input_ready":input_ready(world),"primary_windows":windows
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::Session;
    use std::path::PathBuf;

    #[test]
    fn loaded_document_can_be_inspected_with_timeline_closed() {
        let path = PathBuf::from("fixture.glb");
        let mut state = AnimationEditorState { active: Some(path.clone()), visible: false, ..default() };
        let mut session = Session::new(crate::data::tests::test_document());
        session.timeline_open = false;
        state.sessions.insert(path.clone(), session);
        let mut world = World::new();
        world.insert_resource(state);

        assert!(animation_probe(&world, &path, None).unwrap().is_none());
        let document = animation_document_probe(&world, &path, None).unwrap()
            .expect("关闭时间轴不应阻止读取已载入的动画文档");
        assert_eq!(document.key.value.len(), 3);
        assert!(!document.dirty);
        assert!(animation_document_probe(&world, Path::new("other.glb"), None).unwrap().is_none());

        let mut state = world.resource_mut::<AnimationEditorState>();
        state.visible = true;
        state.sessions.get_mut(&path).unwrap().timeline_open = true;
        drop(state);
        assert_eq!(animation_probe(&world, &path, None).unwrap().unwrap().key, document.key);
    }
}
