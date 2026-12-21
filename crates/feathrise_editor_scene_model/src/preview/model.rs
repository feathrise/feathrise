//! 展示根与隐藏草稿使用相同的逐帧扫描预算和图层。
use bevy::camera::{primitives::Aabb, visibility::RenderLayers}; // 联合模型范围并隔离主画面。
use bevy::prelude::*; // ECS层级与测试数学类型。
use bevy::world_serialization::{WorldAsset, WorldAssetRoot}; // Scene0全部实体生成后的唯一成功门。
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER; // 全局唯一预览层。
use feathrise_editor_animation_model::types::EmbeddedNodeIndex;
use feathrise_editor_animation_model::media::*;
pub use feathrise_editor_animation_model::view_math::include_transformed_aabb;

pub const MODEL_DESCENDANTS_PER_FRAME: usize = 128; // 大Scene0隔离与Aabb联合保持固定主线程预算。

/// 普通模型的首次加载和根元数据换代共用隐藏 Scene0，等待新实例的完整就绪通知。
pub fn spawn_scene0(
    commands: &mut Commands,
    path: &str,
    handle: Option<Handle<WorldAsset>>,
) -> Entity {
    let mut root = commands
        .spawn((
            Name::new(format!("资产预览_{path}")),
            AssetPreviewModelRoot,
            SceneEditorOwnedEntity,
            Visibility::Hidden,
            RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER),
        ));
    // 等待根目录期间只保存隐藏宿主；没有真实场景句柄时不请求实例。
    if let Some(handle) = handle { root.insert(WorldAssetRoot(handle)); }
    root.id()
}

/// 原图元组的成员可能仍处在包装下。仅合并已发布节点的局部范围，避免计入隐藏候选。
pub fn replace_node_bounds(state: &mut AssetPreviewState, index: usize, (minimum, maximum): (Vec3, Vec3)) {
    let Some(displayed) = state.displayed_document.as_ref() else { return; };
    let Some(model) = state.model.as_mut() else { return; };
    let Some(node) = model.scene_nodes.get_mut(&index) else { return; };
    node.local_bounds = Some(AssetPreviewModelBounds { minimum, maximum });
    // 连续移动或撤销直接取代未完成的游标。完成前保留上次完整范围，不逐帧改变取景。
    model.bounds_refresh = Some(AssetPreviewBoundsRefresh {
        root: displayed.root, generation: displayed.generation, document: std::sync::Arc::downgrade(&displayed.document),
        next_node: 0, bounds: AssetPreviewModelBounds {
            minimum: Vec3::splat(f32::INFINITY), maximum: Vec3::splat(f32::NEG_INFINITY),
        },
    });
}

/// 当前预览和草稿隐藏候选复用同一分帧隔离与范围扫描，不按入口复制预览流程。
pub fn scan_model_bounds(
    commands: &mut Commands,
    scan: &mut AssetPreviewBoundsScan,
    layer: Option<usize>,
    model: &mut AssetPreviewModelSession,
    children: &Query<&Children>,
    nodes: &Query<&EmbeddedNodeIndex>,
    mesh_bounds: &Query<(&GlobalTransform, &Aabb, &Mesh3d, Option<&ChildOf>, Option<&Transform>)>,
    embedded_cameras: &mut Query<&mut Camera, Without<AssetPreviewCamera>>,
) {
    for _ in 0..MODEL_DESCENDANTS_PER_FRAME {
        let Some(step) = scan.pending.pop_front() else {
            break;
        };
        let entity = match step {
            AssetPreviewScanStep::Visit(entity) => entity,
            AssetPreviewScanStep::Child(parent, index) => {
                if let Some(child) = children.get(parent).ok().and_then(|children| children.get(index)).copied() {
                    scan.pending.push_front(AssetPreviewScanStep::Child(parent, index + 1));
                    scan.pending.push_front(AssetPreviewScanStep::Visit(child));
                }
                continue;
            }
        };
        scan.visited_count = scan.visited_count.saturating_add(1);
        commands
            .entity(entity)
            .insert(RenderLayers::layer(layer.unwrap_or(SCENE_EDITOR_ASSET_PREVIEW_LAYER))); // 只进入当前宿主的相机。
        if let Ok(mut camera) = embedded_cameras.get_mut(entity) {
            camera.is_active = false; // 项目导出默认排除相机；防御性关闭外部GLB残留相机。
        }
        if let Ok(index) = nodes.get(entity) {
            model.scene_nodes.insert(index.0, AssetPreviewSceneNode { entity, local_bounds: None });
        }
        if let Ok((transform, aabb, mesh, parent, local)) = mesh_bounds.get(entity) {
            include_transformed_aabb(&mut scan.minimum, &mut scan.maximum, transform, aabb);
            scan.mesh_count = scan.mesh_count.saturating_add(1);
            {
                model.local_bounds.entry(mesh.id()).or_insert(*aabb); // 单体通常直接复用GLTF加载器的局部Aabb。
                if let Some((index, local)) = parent.and_then(|parent| nodes.get(parent.parent()).ok()).zip(local)
                    && let Some(node) = model.scene_nodes.get_mut(&index.0)
                {
                    // GLTF 图元是节点的直接子实体。扫描时合并其局部范围，之后按该节点的当前姿态取景。
                    let (mut min, mut max) = node.local_bounds.map_or(
                        (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                        |bounds| (bounds.minimum, bounds.maximum),
                    );
                    include_transformed_aabb(&mut min, &mut max, &GlobalTransform::from(*local), aabb);
                    node.local_bounds = Some(AssetPreviewModelBounds { minimum: min, maximum: max });
                }
            }
        }
        scan.pending.push_front(AssetPreviewScanStep::Child(entity, 0));
    }

}
