//! 静水样品提供作者草稿、网格和材质。场景、GLB 与水面共用同一个三维工作区和交互。
use crate::ui::theme as colors;
use bevy::asset::LoadState; // 两层微法线必须完整Ready后才原子替换样品材质。
use bevy::prelude::*; // Resource、Component、Handle与BSN场景类型。
use feathrise_scene_content::{
    WATER_MICRO_NORMAL_COUNT, WaterPresetDescriptor, WaterPresetRegistry, load_water_micro_normal,
}; // 草稿描述、正式句柄缓存与唯一线性Repeat加载入口。
use feathrise_scene::{
    DynamicWaterMaterial, WaterSurfaceDescriptor, WaterSurfaceKind, advance_water_surface_material,
    create_water_surface_material,
}; // 样品继续使用正式透明PBR水Shader，不复制假材质。

use super::fields::commit_field; // 当前合法数值字符直接投影到临时外观而不提交草稿。
use super::types::{WaterPresetAction, WaterPresetButton, WaterPresetEditorState, WaterTab};
use super::components::WaterButtonKind;
use super::widgets::{action_button, row, text_font};
use crate::resources::SceneEditorState;
use crate::ui::vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState}; // 共享中央标签身份。

mod environment;
mod scene;
pub(super) use environment::sync_live_preview_lighting;
pub(super) use scene::setup_live_preview_scene;

const PREVIEW_WIDTH_METERS: f32 = 10.0; // 扩大后的样品河面使用十米真实横向宽度。
const PREVIEW_LENGTH_METERS: f32 = 50.0; // 扩大后的样品河面使用五十米真实纵向长度。
const PREVIEW_FLOW_DIRECTION: Vec2 = Vec2::Y; // Vec2的Y对应世界Z，沿五十米长轴观察流动。
const PREVIEW_FLOW_SPEED: f32 = 0.8; // 固定温和流速只帮助辨识纹理，不覆盖预设四组风浪速度。

/// 当前活动编辑标签派生出的完整、可原子采用的样品外观。
#[derive(Clone, Debug, PartialEq)]
struct WaterPresetLivePreviewSnapshot {
    target_preset_id: String, // 切换到另一编辑标签即使视觉相同也形成明确身份边沿。
    descriptor: WaterPresetDescriptor, // 已去除纯元数据差异的完整视觉参数。
    image_handles: [Option<Handle<Image>>; WATER_MICRO_NORMAL_COUNT], // 两张微法线强句柄与参数同代持有。
}

/// 当前样品预览的最新完整期望值；不再参与场景级水网修订。
#[derive(Resource, Default)]
pub(super) struct WaterPresetLivePreview {
    revision: u64, // 完整视觉快照真实变化时递增，稳定帧不重复准备材质。
    snapshot: Option<WaterPresetLivePreviewSnapshot>, // None表示当前没有活动水体标签。
}

impl WaterPresetLivePreview {
    pub(super) fn color(&self, id: &str) -> Option<[f32; 4]> {
        self.snapshot.as_ref().filter(|sample| sample.target_preset_id == id)
            .map(|sample| sample.descriptor.base_color_srgba)
    }

    /// 只有完整快照真实变化时推进修订，连续稳定帧保持零工作唤醒。
    fn replace(&mut self, snapshot: Option<WaterPresetLivePreviewSnapshot>) {
        if self.snapshot == snapshot {
            return;
        }
        self.snapshot = snapshot;
        self.revision = self.revision.wrapping_add(1).max(1);
    }
}

/// 借给公共窗口的样品根、材质与采用身份。
#[derive(Resource, Default)]
pub(super) struct WaterPresetLivePreviewRuntime {
    root: Option<Entity>, // 提交给公共视口的河床与水面层级。
    material: Option<Handle<DynamicWaterMaterial>>, // 稳定句柄原位替换，连续输入不会泄漏材质资产。
    pub(super) phase: f32, // 暂停时只对齐一次精确相位，后续改参数沿用这帧水纹。
    applied_revision: u64,         // 当前画面已经原子采用的完整样品修订。
}

/// 中央文档页头与分区之间的样品区。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct WaterPresetLivePreviewPanel;

/// 水体文档中公共 3D 窗口的挂载点。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct WaterPresetLivePreviewViewport(pub(super) u64);

#[derive(Component)]
pub(super) struct SampleControl(&'static str);

/// 水面需要在首份完整材质采用后才显示，避免默认白材质闪现。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct WaterPresetLivePreviewSurface;

/// 加载、采用与失败状态的固定文本节点。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(super) struct WaterPresetLivePreviewStatus;

/// 表单重建只替换挂载点，原画布与输入实体由公共工作区迁移。
pub(super) fn spawn_sample(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, tab: &WaterTab) {
    parent.spawn((WaterPresetLivePreviewPanel, Node {
        width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column,
        row_gap: px(4), flex_shrink: 0.0, ..default()
    })).with_children(|sample| {
        row(sample, |bar| {
            let fold = action_button(bar, font, fold_label(tab), WaterPresetAction::TogglePreview, WaterButtonKind::Ordinary, false);
            bar.commands().entity(fold).insert(SampleControl(fold_label(tab)));
            bar.spawn((Text::new("10 m × 50 m"), text_font(font, 10.5), TextColor(colors::TEXT_MUTED)));
            bar.spawn((WaterPresetLivePreviewStatus, Text::default(), text_font(font, 10.5),
                TextColor(colors::TEXT_VALUE), Node { flex_grow: 1.0, min_width: px(0), ..default() }));
            let clock = action_button(bar, font, playback_label(tab), WaterPresetAction::TogglePlayback, WaterButtonKind::Ordinary, false);
            bar.commands().entity(clock).insert(SampleControl(playback_label(tab)));
        });
        // 公共画布由现有挂载系统迁入；水体正文仅提供折叠位置。
        sample.spawn((WaterPresetLivePreviewViewport(tab.id), crate::ui::asset_preview::EmbeddedPreviewHost,
            Node { display: if tab.preview_collapsed { Display::None } else { Display::Flex },
                width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, ..default() }));
    });
}

fn fold_label(tab: &WaterTab) -> &'static str {
    if tab.preview_collapsed { "展开实时预览" } else { "收起实时预览" }
}

fn playback_label(tab: &WaterTab) -> &'static str {
    if tab.paused_at.is_some() { "播放" } else { "暂停" }
}

/// 去除不影响GPU水面的身份和显示名，使文字编辑不会替换材质。
fn visual_descriptor(mut descriptor: WaterPresetDescriptor) -> WaterPresetDescriptor {
    descriptor.id.clear();
    descriptor.aliases.clear();
    descriptor.label.clear();
    descriptor
}

/// 从活动编辑标签投影当前可用草稿；合法的未提交数值只进入预览副本。
fn active_edit_candidate(
    state: &WaterPresetEditorState,
    active_tab: PresetWorkspaceTab,
    previous: Option<&WaterPresetLivePreviewSnapshot>,
) -> Option<(String, WaterPresetDescriptor)> {
    let draft = state.active_draft(active_tab)?;
    let mut descriptor = draft.descriptor.clone();
    if let Some(field) = state.active_field.filter(|field| !field.accepts_text())
        && commit_field(&mut descriptor, field, state.input_buffer.trim()).is_err()
        && let Some(previous) = previous.filter(|old| old.target_preset_id == draft.descriptor.id)
    {
        // 半个指数、空串或越界值保留刚看到的有效样品，包括尚未按 Enter 的值。
        descriptor = previous.descriptor.clone();
    }
    Some((draft.descriptor.id.clone(), descriptor))
}

/// 为草稿两层微法线取得强句柄；相同路径优先复用上一样品或正式目录缓存。
fn preview_image_handles(
    asset_server: &AssetServer,
    target_preset_id: &str,
    descriptor: &WaterPresetDescriptor,
    formal: Option<&WaterPresetDescriptor>,
    formal_handles: Option<&[Option<Handle<Image>>; WATER_MICRO_NORMAL_COUNT]>,
    previous: Option<&WaterPresetLivePreviewSnapshot>,
) -> [Option<Handle<Image>>; WATER_MICRO_NORMAL_COUNT] {
    std::array::from_fn(|index| {
        let path = descriptor.micro_normals[index].texture_path.as_ref()?;
        if let Some(previous) = previous.filter(|value| {
            value.target_preset_id == target_preset_id
                && value.descriptor.micro_normals[index].texture_path.as_ref() == Some(path)
        }) {
            return previous.image_handles[index].clone();
        }
        if formal
            .is_some_and(|value| value.micro_normals[index].texture_path.as_ref() == Some(path))
            && let Some(handle) = formal_handles.and_then(|handles| handles[index].clone())
        {
            return Some(handle);
        }
        Some(load_water_micro_normal(asset_server, path.clone()))
    })
}

/// 在本帧全部输入之后发布最新完整样品快照；场景水网不读取此资源。
pub(super) fn sync_live_preview_draft(
    editor: Res<SceneEditorState>,
    state: Res<WaterPresetEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    registry: Option<Res<WaterPresetRegistry>>,
    asset_server: Res<AssetServer>,
    mut preview: ResMut<WaterPresetLivePreview>,
    mut last: Local<Option<(bool, PresetWorkspaceTab, u64, u64)>>,
) {
    let open = editor.open && !editor.close_requested && editor.pending_scene_transition.is_none();
    let key = (open, workspace.active_tab, state.ui_revision, registry.as_ref().map_or(0, |r| r.revision));
    if *last == Some(key) { return; }
    *last = Some(key);
    let next = if open {
        active_edit_candidate(&state, workspace.active_tab, preview.snapshot.as_ref()).map(|(original_id, descriptor)| {
            let formal = registry
                .as_deref()
                .and_then(|registry| registry.resolve(&original_id));
            let target_preset_id = formal.map_or(original_id.as_str(), |value| value.id.as_str());
            let descriptor = visual_descriptor(descriptor);
            let image_handles = preview_image_handles(
                &asset_server,
                target_preset_id,
                &descriptor,
                formal,
                registry
                    .as_deref()
                    .and_then(|registry| registry.image_handles(target_preset_id)),
                preview.snapshot.as_ref(),
            );
            WaterPresetLivePreviewSnapshot {
                target_preset_id: target_preset_id.to_owned(),
                descriptor,
                image_handles,
            }
        })
    } else {
        None
    };
    preview.replace(next);
}

/// 把预设视觉参数转换成固定样品水面描述，不赋予场景身份或互动能力。
fn sample_surface_descriptor(snapshot: &WaterPresetLivePreviewSnapshot) -> WaterSurfaceDescriptor {
    WaterSurfaceDescriptor {
        id: "water_preset_sample".to_owned(),
        kind: WaterSurfaceKind::Still,
        base_color_srgba: snapshot.descriptor.base_color_srgba,
        perceptual_roughness: snapshot.descriptor.perceptual_roughness,
        reflectance: snapshot.descriptor.reflectance,
        trough_darkening: snapshot.descriptor.trough_darkening,
        shore_wave_attenuation: snapshot.descriptor.shore_wave_attenuation,
        macro_waves: snapshot.descriptor.macro_waves,
        micro_normals: snapshot.descriptor.micro_normals.clone(),
        micro_normal_textures: snapshot.image_handles.clone(),
        flow_direction: PREVIEW_FLOW_DIRECTION,
        flow_speed: PREVIEW_FLOW_SPEED,
        translation_y: 0.0,
        rest_water_level: 0.0,
        interaction_enabled: false,
    }
}

/// 只在文字真实变化时更新固定状态节点。
fn set_status(texts: &mut Query<&mut Text, With<WaterPresetLivePreviewStatus>>, next: &str) {
    let Ok(mut text) = texts.single_mut() else {
        return;
    };
    if text.0 != next {
        text.0 = next.to_owned();
    }
}

/// 完整微法线Ready后原位替换稳定材质句柄，并在画布可见时推进正式水Shader时间。
pub(super) fn sync_live_preview_material(
    time: Res<Time<Real>>,
    asset_server: Res<AssetServer>,
    state: Res<WaterPresetEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    preview: Res<WaterPresetLivePreview>,
    mut runtime: ResMut<WaterPresetLivePreviewRuntime>,
    mut materials: ResMut<Assets<DynamicWaterMaterial>>,
    mut status_texts: Query<&mut Text, With<WaterPresetLivePreviewStatus>>,
) {
    let Some(snapshot) = preview.snapshot.as_ref() else {
        set_status(&mut status_texts, "等待水体预设编辑标签");
        return;
    };
    let Some(material_handle) = runtime.material.clone() else {
        set_status(&mut status_texts, "正在初始化独立样品场景…");
        return;
    };

    let Some(tab) = state.active_water_tab(workspace.active_tab) else { return; };
    if tab.preview_collapsed { return; }
    let phase = tab.sample_time(time.elapsed_secs());
    if runtime.applied_revision != preview.revision {
        let failed = snapshot
            .image_handles
            .iter()
            .flatten()
            .any(|handle| matches!(asset_server.load_state(handle.id()), LoadState::Failed(_)));
        if failed {
            set_status(
                &mut status_texts,
                "微法线加载失败，继续保留上一份完整样品画面",
            );
            return;
        }
        let loading = snapshot
            .image_handles
            .iter()
            .flatten()
            .any(|handle| !asset_server.is_loaded_with_dependencies(handle.id()));
        if loading {
            set_status(
                &mut status_texts,
                "正在加载微法线，继续保留上一份完整样品画面…",
            );
            return;
        }

        let descriptor = sample_surface_descriptor(snapshot);
        materials
            .insert(
                material_handle.id(),
                create_water_surface_material(&descriptor, phase),
            )
            .expect("F12样品水材质使用本模块创建的有效资产句柄");
        runtime.applied_revision = preview.revision;
        runtime.phase = phase;
    }
    set_status(&mut status_texts, "");

    if runtime.phase != phase && let Some(mut material) = materials.get_mut(&material_handle) {
        runtime.phase = phase;
        advance_water_surface_material(
            &mut material,
            phase,
            PREVIEW_FLOW_DIRECTION,
            PREVIEW_FLOW_SPEED,
        );
    }
}

/// 只管理正文挂载点和水面子节点；相机启停及屏幕裁剪由公共视口管理。
pub(super) fn sync_live_preview_visibility(
    editor: Res<SceneEditorState>,
    state: Res<WaterPresetEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    runtime: Res<WaterPresetLivePreviewRuntime>,
    mut viewports: Query<(&WaterPresetLivePreviewViewport, &mut Node), Without<SampleControl>>,
    mut buttons: Query<(&WaterPresetButton, &Children, &mut Node, &mut SampleControl)>,
    mut labels: Query<(&mut Text, &mut feathrise_editor_ui::localization::LocalizedText)>,
    mut surfaces: Query<&mut Visibility, With<WaterPresetLivePreviewSurface>>,
) {
    let tab = state.active_water_tab(workspace.active_tab);
    let mut render = false;
    if tab.is_none() && let Ok((_, mut node)) = viewports.single_mut() { node.display = Display::None; }
    if let Some(tab) = tab && let Ok((canvas, mut node)) = viewports.single_mut() {
        render = canvas.0 == tab.id && editor.open && !editor.close_requested
            && editor.pending_scene_transition.is_none() && !tab.preview_collapsed;
        let display = if render { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        for (action, children, mut node, mut control) in &mut buttons {
            let label = if action.0 == WaterPresetAction::TogglePlayback {
                if node.display != display { node.display = display; }
                playback_label(tab)
            } else { fold_label(tab) };
            if control.0 != label && let Some(child) = children.first()
                && let Ok((mut text, mut binding)) = labels.get_mut(*child) {
                control.0 = label;
                (*text, *binding) = feathrise_editor_ui::localization::editor_label(label);
            }
        }
    }
    // 公共视口独占相机与内容根显隐，水面子节点等待完整材质再公开。
    for mut visibility in &mut surfaces {
        let visible = render && runtime.applied_revision > 0;
        let next = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != next {
            *visibility = next;
        }
    }
}

#[cfg(test)]
mod tests; // 数值投影、样品尺寸与文档状态。
