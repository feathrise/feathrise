//! 水预设向公共 3D 窗口提供河面与河床，初次近景取样，之后由作者自由取景。
use bevy::{camera::{primitives::Aabb, visibility::{NoFrustumCulling, RenderLayers}}, light::NotShadowCaster, mesh::MeshBuilder, prelude::*};
use feathrise_editor_core::{WorkspacePreviewModel, constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER, viewport::ViewportView};
use feathrise_scene::DynamicWaterMaterial;
use super::{PREVIEW_LENGTH_METERS, PREVIEW_WIDTH_METERS, WaterPresetLivePreviewRuntime, WaterPresetLivePreviewSurface,
    VegetationPresetEditorState, WaterPresetEditorState, SceneEditorState};
use crate::{components::SceneEditorOwnedEntity, ui::asset_preview::EmbeddedPreviewView};

/// 构造固定米制细分水面；顶点色是正式水Shader的波谷与岸带输入契约。
pub(super) fn build_preview_water_mesh() -> Mesh {
    let mut mesh = Plane3d::default()
        .mesh()
        .size(PREVIEW_WIDTH_METERS, PREVIEW_LENGTH_METERS)
        .subdivisions_x(100) // 保持约零点一米的横向细分，避免放大后GPU波浪形成粗折面。
        .subdivisions_z(500) // 保持约零点一米的纵向细分，使五十米长轴仍连续起伏。
        .build();
    // 和正式水面一样，用顶点 alpha 表示岸带权重。距两侧河岸一米内逐渐恢复完整波幅。
    let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else { unreachable!("平面网格必须提供三维顶点坐标") };
    let colors: Vec<_> = positions.iter().map(|p| {
        let shore_weight = (PREVIEW_WIDTH_METERS * 0.5 - p[0].abs()).clamp(0.0, 1.0);
        [1.0, 1.0, 1.0, shore_weight]
    }).collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh
}

/// 只有活动水体标签借用公共模型实例。折叠保留来源身份，由公共窗口按可见区域停渲。
pub(in crate::ui::water_preset_editor) fn setup_live_preview_scene(
    mut commands: Commands,
    editor: Res<SceneEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    state: Res<WaterPresetEditorState>,
    model: Option<Res<WorkspacePreviewModel>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut standard_materials: ResMut<Assets<StandardMaterial>>,
    mut water_materials: ResMut<Assets<DynamicWaterMaterial>>,
    mut building: Local<Option<bevy::tasks::Task<Mesh>>>,
    mut runtime: ResMut<WaterPresetLivePreviewRuntime>,
) {
    let active = workspace.active_tab;
    let visible = editor.open && !editor.close_requested && editor.pending_scene_transition.is_none()
        && state.active_water_tab(active).is_some();
    if let Some(root) = runtime.root {
        if visible && model.as_ref().is_none_or(|source| source.root != root || source.tab != active) {
            commands.insert_resource(WorkspacePreviewModel { tab: active, root });
        } else if !visible && model.as_ref().is_some_and(|source| source.root == root) {
            WorkspacePreviewModel::release(&mut commands, root);
        }
        return;
    }
    if !visible { return; }

    // 五万余顶点只构建一次；切页时允许后台任务完成，下一次挂载复用同一结果。
    let task = building.get_or_insert_with(|| bevy::tasks::AsyncComputeTaskPool::get().spawn(async { build_preview_water_mesh() }));
    let Some(water_mesh) = bevy::tasks::futures::check_ready(task) else { return; };
    *building = None;

    let render_layer = RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER);
    let root = commands.spawn((Name::new("水体预设样品"), Transform::IDENTITY, Visibility::Hidden,
        SceneEditorOwnedEntity, render_layer.clone(), EmbeddedPreviewView {
            initial: ViewportView { extent: 6.0, yaw: 0.28, pitch: 0.46, ..default() },
            height: 190.0, scene_lighting: true,
        })).id();
    let material = water_materials.add(DynamicWaterMaterial::default()); // 首份完整草稿采用前保持稳定占位句柄。
    commands.spawn((
        Name::new("水体预设样品河面"), // 调试检查器中的明确实体名。
        ChildOf(root),
        WaterPresetLivePreviewSurface,    // 首份完整正式材质采用前继续隐藏。
        SceneEditorOwnedEntity,             // 纳入F12实体生命周期审计。
        // 固定样品的范围在创建时已知，公共取景首帧即可采用，无需再枚举细分顶点。
        Aabb::from_min_max(Vec3::new(-PREVIEW_WIDTH_METERS * 0.5, 0.0, -PREVIEW_LENGTH_METERS * 0.5),
            Vec3::new(PREVIEW_WIDTH_METERS * 0.5, 0.0, PREVIEW_LENGTH_METERS * 0.5)),
        Mesh3d(meshes.add(water_mesh)), // 固定十米乘五十米细分河面。
        MeshMaterial3d(material.clone()), // 后续只原位替换同一个正式水材质资产。
        Transform::IDENTITY,              // 样品世界以原点为河面中心。
        Visibility::Hidden,               // 等活动编辑标签与完整材质共同放行。
        render_layer.clone(),             // 水面只绘制到公共资产视口。
        NoFrustumCulling,                 // GPU顶点波峰可能超出静态平面Aabb。
        NotShadowCaster,                  // 透明水面不向观察河床投下整块平面阴影。
    ));

    let bed_material = standard_materials.add(StandardMaterial {
        base_color: Color::srgb(0.12, 0.095, 0.065), // 深褐河床帮助观察水色与透明度。
        metallic: 0.0,                               // 泥沙河床不使用金属响应。
        perceptual_roughness: 0.94,                  // 高粗糙度避免河床镜面抢过水面反射。
        ..default()                                  // 其余PBR参数沿用安全默认值。
    });
    commands.spawn((
        Name::new("水体预设样品河床"), // 调试检查器中的明确实体名。
        ChildOf(root),
        SceneEditorOwnedEntity,             // 纳入F12实体生命周期审计。
        Aabb::from_min_max(Vec3::new(-6.75, 0.0, -26.75), Vec3::new(6.75, 0.0, 26.75)),
        Mesh3d(meshes.add(Plane3d::default().mesh().size(13.5, 53.5).build())), // 河床覆盖水面和水平波位移余量。
        MeshMaterial3d(bed_material), // 使用固定观察材质而非场景地表资产。
        Transform::from_xyz(0.0, -0.32, 0.0), // 保留浅水深度以辨识透明度与波谷压暗。
        Visibility::Inherited,        // 跟随公共内容根进入和退出视口。
        render_layer.clone(),         // 河床与河面使用同一个公共资产层。
        NotShadowCaster,              // 单平面河床无需向自身或水面投射阴影。
    ));

    runtime.root = Some(root);
    runtime.material = Some(material);
    commands.insert_resource(WorkspacePreviewModel { tab: active, root });
}
