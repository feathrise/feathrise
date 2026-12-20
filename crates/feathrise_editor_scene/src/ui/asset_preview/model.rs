//! GLB/GLTF预览的专层隔离与固定预算范围扫描。

use bevy::camera::{primitives::Aabb, visibility::RenderLayers}; // 联合模型范围并隔离主画面。
use bevy::prelude::*; // ECS层级与测试数学类型。
use bevy::world_serialization::{WorldAsset, WorldAssetRoot, WorldInstanceReady}; // Scene0全部实体生成后的唯一成功门。
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER; // 全局唯一预览层。
use feathrise_editor_animation_model::types::EmbeddedNodeIndex;

use super::resources::AssetPreviewNavigation; // 首次完整取景也使用当前独立导航状态。
use super::types::*; // 扫描、模型阶段和专用marker。

const MODEL_DESCENDANTS_PER_FRAME: usize = 128; // 大Scene0隔离与Aabb联合保持固定主线程预算。

/// 普通模型的首次加载和根元数据换代共用隐藏 Scene0，等待新实例的完整就绪通知。
pub(super) fn spawn_scene0(
    commands: &mut Commands,
    path: &str,
    handle: Option<Handle<WorldAsset>>,
) -> Entity {
    let mut root = commands
        .spawn((
            Name::new(format!("资产预览_{path}")),
            AssetPreviewModelRoot,
            crate::components::SceneEditorOwnedEntity,
            Visibility::Hidden,
            RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER),
        ));
    // 等待根目录期间只保存隐藏宿主；没有真实场景句柄时不请求实例。
    if let Some(handle) = handle { root.insert(WorldAssetRoot(handle)); }
    root.id()
}

#[derive(Default)]
pub(super) struct RetiredPreviewStack(Vec<Entity>);

/// 已隐藏的完整根按固定预算从叶到根回收，避免一次递归删除大型模型。
pub(super) fn reclaim_external_preview_roots(world: &mut World, mut retired: Local<RetiredPreviewStack>) {
    if retired.0.is_empty() {
        if let Some(root) = world.query_filtered::<Entity, With<AssetPreviewRetiredRoot>>().iter(world).next() {
            retired.0.push(root);
        } else { return; }
    }
    for _ in 0..128 {
        let Some(&entity) = retired.0.last() else { break; };
        // Bevy 从尾部查找并移除 ChildOf；倒序处理宽层级避免逐次移动整组兄弟。
        if let Some(child) = world.get::<Children>(entity).and_then(|children| children.last()).copied() {
            retired.0.push(child);
        } else {
            world.despawn(entity);
            retired.0.pop();
        }
    }
}

/// 将一个局部Aabb八角经过完整世界仿射后加入联合范围。
pub(crate) fn include_transformed_aabb(
    minimum: &mut Vec3,
    maximum: &mut Vec3,
    transform: &GlobalTransform,
    aabb: &Aabb,
) {
    let center = Vec3::from(aabb.center);
    let half = Vec3::from(aabb.half_extents);
    let affine = transform.affine(); // 非均匀缩放和父级旋转都必须参与实际取景。
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                let corner = affine.transform_point3(center + half * Vec3::new(x, y, z));
                *minimum = minimum.min(corner);
                *maximum = maximum.max(corner);
            }
        }
    }
}

/// 返回文件标签后可能依次收到目录补载与 WorldAsset 重建通知。整模目标没有改变时
/// 只结束旧手势，新的包围盒仍交给公共相机更新，不能重复触发首次自动取景。
pub(super) fn begin_scene_refresh(state: &mut AssetPreviewState, navigation: &mut AssetPreviewNavigation) {
    // 目录失效可以晚于本帧的加载与可见性判定，不能再用旧代的渲染资格绘制隐藏的新根。
    state.render_visible = false;
    if state.selected_tab.is_some() && state.scene_animation_tab.is_none()
        && state.model.as_ref().is_some_and(|model| model.target == AssetPreviewModelTarget::Scene0)
    {
        *navigation = AssetPreviewNavigation { view: navigation.view, framed: navigation.framed, ..default() };
    } else {
        navigation.reset_for_model_target();
    }
}

/// Scene0首次生成或热更重建后立刻隐藏根，并启动新的固定预算后代扫描。
pub(super) fn observe_asset_preview_world_ready(
    ready: On<WorldInstanceReady>,
    mut commands: Commands, // 热更时精确回收当前最多一个primitive实体。
    mut roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>,
    mut state: ResMut<AssetPreviewState>,
    mut navigation: ResMut<AssetPreviewNavigation>,
) {
    if state.scene_root() != Some(ready.entity) {
        return; // 玩法场景、摆放实例和已经换掉的旧预览不属于本观察者。
    }
    let Ok(mut visibility) = roots.get_mut(ready.entity) else {
        return;
    };
    *visibility = Visibility::Hidden; // 热更的新后代默认层也不能闪入主画面。
    let Some(model) = state.model.as_ref() else {
        return; // 模型会话已经随换文件释放时忽略迟到通知。
    };
    let was_ready = model.scene_ready; // 同一根第二次Ready代表WorldAsset热更换代。
    let target = model.target; // 首次加载期间作者可能已经选择单体。
    if was_ready {
        let gltf = model.catalog.gltf.clone(); // 根元数据句柄保持同一热更身份。
        let primitive_root = model.primitive_root; // 旧单体绝不能跨Scene换代保留。
        if let Some(root) = primitive_root {
            commands.entity(root).try_despawn(); // 只回收当前会话唯一手工实体。
        }
        let generation = state.allocate_model_generation(); // 所有旧Mesh/材质结果失效。
        let mut replacement = AssetPreviewModelSession::new(generation, gltf); // 重建候选、页码和目标。
        replacement.scene_ready = true; // 当前通知已经证明新Scene0实体完整生成。
        begin_scene_refresh(&mut state, &mut navigation);
        state.model = Some(replacement); // 热更安全回到用户确认的默认Scene0。
    } else if let Some(model) = state.model.as_mut() {
        model.scene_ready = true; // 首次成功门只发布当前根可扫描身份。
        model.scene_bounds = None; // 防御旧缓存意外残留。
        model.scene_mesh_count = 0; // 完整计数等待新扫描。
        model.scene_nodes.clear(); // 索引只指向这次 WorldReady 的真实实体。
        model.local_bounds.clear(); // 局部primitive范围与本Scene代绑定。
    }
    let preview_scene = was_ready || target == AssetPreviewModelTarget::Scene0; // 热更总是回到Scene0；首次单体保持单体目标。
    if !preview_scene {
        return; // 首次Scene0迟到不能覆盖作者已经选择的primitive加载状态。
    }
    if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
        *phase = AssetPreviewPhase::Scanning; // Scene0后代按固定预算隔离并联合边界。
    }
    state.bounds_scan = Some(AssetPreviewBoundsScan::new(ready.entity)); // 当前新代唯一扫描队列。
    state.model_bounds = None; // 热更或首次加载都必须使用本代Scene0范围。
    state.status = "模型Scene0已加载，正在分帧隔离节点并计算自动取景".to_owned(); // 不声称包含其他Scene。
}

/// 完整根发布时才套用摆放变换。隐藏的加载/热更候选始终在源文件局部空间计算范围。
pub(super) fn position_scene_model(
    media: Res<super::AssetPreviewWorkspace>, state: Res<AssetPreviewState>,
    mut roots: Query<&mut Transform, With<AssetPreviewModelRoot>>,
) {
    let Some(target) = media.scene_animation.as_ref().filter(|target|
        target.model_tool && state.selected_tab == Some(target.id)) else { return; };
    let Some(mut root) = state.scene_root().and_then(|entity| roots.get_mut(entity).ok()) else { return; };
    let transform = if matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }) {
        Transform::from_matrix(target.world)
    } else { Transform::IDENTITY };
    if *root != transform { *root = transform; }
}

/// 上一帧范围和专层已完整采用，传播可见性前公开当前 Scene0 或单体。
pub(super) fn reveal_asset_preview(
    mut state: ResMut<AssetPreviewState>,
    mut model_roots: Query<
        &mut Visibility,
        Or<(With<AssetPreviewModelRoot>, With<AssetPreviewPrimitiveRoot>)>,
    >, // RevealPending只解除当前Scene0或单体之一。
) {
    let reveal_root = match &state.content {
        AssetPreviewContent::Model {
            phase: AssetPreviewPhase::RevealPending,
            ..
        } => state.current_model_root(), // 单体不能误解除隐藏Scene0根。
        _ => None,
    };
    if let Some(root) = reveal_root {
        let Ok(mut visibility) = model_roots.get_mut(root) else {
            state.bounds_scan = None;
            state.model_bounds = None;
            if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
                *phase = AssetPreviewPhase::Failed; // 保留文件与子列表，使作者仍可切回Scene0重试。
            }
            state.status = "当前模型预览实体已失效，请切回Scene0或重新选择资产".to_owned();
            return;
        };
        *visibility = Visibility::Inherited; // 上一帧全部后代RenderLayers已经落地，现在才安全显示。
        if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
            *phase = AssetPreviewPhase::Ready;
        }
    }
}

/// 原图元组的成员可能仍处在包装下。仅合并已发布节点的局部范围，避免计入隐藏候选。
pub(super) fn replace_node_bounds(state: &mut AssetPreviewState, index: usize, (minimum, maximum): (Vec3, Vec3)) {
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

fn refresh_node_bounds(state: &mut AssetPreviewState, transforms: &Query<&GlobalTransform>) {
    let root = state.scene_root();
    let Some(model) = state.model.as_mut() else { return; };
    let Some(mut scan) = model.bounds_refresh.take() else { return; };
    if root != Some(scan.root) || model.generation != scan.generation
        || state.displayed_document.as_ref().is_none_or(|displayed| !displayed.valid
            || displayed.root != scan.root || displayed.generation != scan.generation
            || scan.document.as_ptr() != std::sync::Arc::as_ptr(&displayed.document)) { return; }
    let mut nodes = model.scene_nodes.range(scan.next_node..);
    for (_, node) in nodes.by_ref().take(MODEL_DESCENDANTS_PER_FRAME) {
        let Some(local) = node.local_bounds else { continue; };
        let Ok(global) = transforms.get(node.entity) else { return; };
        include_transformed_aabb(&mut scan.bounds.minimum, &mut scan.bounds.maximum, global,
            &Aabb::from_min_max(local.minimum, local.maximum));
    }
    if let Some((&next, _)) = nodes.next() {
        scan.next_node = next;
        model.bounds_refresh = Some(scan);
        return;
    }
    if !scan.bounds.minimum.is_finite() || !scan.bounds.maximum.is_finite() { return; }
    model.scene_bounds = Some(scan.bounds);
    if model.target == AssetPreviewModelTarget::Scene0 { state.model_bounds = Some(scan.bounds); }
}

/// Scene0完成后每帧只访问固定数量后代；全部专层命令落地一帧后才解除根隐藏。
pub(super) fn advance_asset_preview_bounds(
    mut commands: Commands,
    mut state: ResMut<AssetPreviewState>,
    children: Query<&Children>,
    nodes: Query<&EmbeddedNodeIndex>,
    mesh_bounds: Query<(&GlobalTransform, &Aabb, &Mesh3d, Option<&ChildOf>, Option<&Transform>)>, // 联合世界范围时顺带缓存每个primitive的局部范围。
    mut embedded_cameras: Query<&mut Camera, Without<AssetPreviewCamera>>,
    transforms: Query<&GlobalTransform>,
) {
    if state.bounds_scan.is_none() {
        if state.model.as_ref().is_some_and(|model| model.bounds_refresh.is_some()) {
            refresh_node_bounds(&mut state, &transforms);
        }
        return; // 稳定预览帧不扫描层级或Aabb。
    }
    let mut scan = state
        .bounds_scan
        .take()
        .expect("刚确认存在的资产预览扫描状态必须可取出");
    if state.scene_root() != Some(scan.root)
        || state.model.as_ref().map(|model| model.target) != Some(AssetPreviewModelTarget::Scene0)
    {
        return; // 换选择后的迟到扫描直接丢弃。
    }
    let layer = state.scene_tool_layer;
    let Some(model) = state.model.as_mut() else { return; };
    scan_model_bounds(&mut commands, &mut scan, layer, model, &children, &nodes, &mesh_bounds, &mut embedded_cameras);

    if !scan.pending.is_empty() {
        state.status = format!(
            "正在准备模型预览 · 已检查{}个节点 · 扫描层级{}层",
            scan.visited_count,
            scan.pending.len()
        );
        state.bounds_scan = Some(scan);
        return;
    }
    if !scan.has_bounds() || scan.mesh_count == 0 {
        if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
            *phase = AssetPreviewPhase::Failed;
        }
        state.status = format!(
            "Scene0已检查{}个节点，但没有找到可显示的Mesh",
            scan.visited_count
        );
        return;
    }

    let bounds = AssetPreviewModelBounds {
        minimum: scan.minimum,
        maximum: scan.maximum,
    };
    let size = (bounds.maximum - bounds.minimum).abs();
    state.model_bounds = Some(bounds); // 完整范围交给公共视口取景，扫描不再绑定相机实例。
    if let Some(model) = state.model.as_mut() {
        model.bounds_refresh = None;
        model.scene_bounds = Some(bounds); // 同代切回Scene0只恢复相机，不重新遍历层级。
        model.scene_mesh_count = scan.mesh_count; // 状态栏恢复真实完整网格数。
    }
    if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
        *phase = AssetPreviewPhase::RevealPending; // 延迟一帧确保所有RenderLayers命令先完整采用。
    }
    state.status = format!(
        "Scene0完整预览 · {}个网格 · 尺寸 {:.2} × {:.2} × {:.2} m", // 不把多Scene文件误称全部场景。
        scan.mesh_count, size.x, size.y, size.z
    );
}

/// 当前预览和草稿隐藏候选复用同一分帧隔离与范围扫描，不按入口复制预览流程。
pub(super) fn scan_model_bounds(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructed_root_retires_after_post_update_animation_commands_have_landed() {
        #[derive(Resource)]
        struct Fixture { player: Entity, observed: bool }
        fn delayed_graph(mut commands: Commands, fixture: Res<Fixture>) {
            commands.entity(fixture.player).insert(AnimationGraphHandle(Handle::default()));
        }
        fn observe_graph(world: &mut World) {
            let player = world.resource::<Fixture>().player;
            assert!(world.get::<AnimationGraphHandle>(player).is_some());
            world.resource_mut::<Fixture>().observed = true;
        }
        let mut app = App::new();
        let root = app.world_mut().spawn((AssetPreviewRetiredRoot, Visibility::Hidden)).id();
        let player = app.world_mut().spawn((AnimationPlayer::default(), ChildOf(root))).id();
        app.insert_resource(Fixture { player, observed: false })
            .add_systems(PostUpdate, (delayed_graph, bevy::ecs::schedule::ApplyDeferred, observe_graph).chain())
            .add_systems(Last, reclaim_external_preview_roots);
        app.update();
        assert!(app.world().resource::<Fixture>().observed);
        assert!(app.world().get_entity(root).is_err());
        assert!(app.world().get_entity(player).is_err());
    }

    #[test]
    fn wide_roots_are_scanned_and_reclaimed_with_a_per_frame_cursor() {
        let mut app = App::new();
        let root = app.world_mut().spawn(AssetPreviewModelRoot).id();
        for _ in 0..512 {
            app.world_mut().spawn((ChildOf(root), Mesh3d(Handle::default()),
                GlobalTransform::IDENTITY, Transform::IDENTITY,
                Aabb::from_min_max(Vec3::NEG_ONE, Vec3::ONE)));
        }
        app.insert_resource(AssetPreviewState {
            content: AssetPreviewContent::Model { handle: Handle::default(), root, phase: AssetPreviewPhase::Scanning },
            model: Some(AssetPreviewModelSession::new(1, Handle::default())),
            bounds_scan: Some(AssetPreviewBoundsScan::new(root)),
            ..default()
        }).add_systems(Update, advance_asset_preview_bounds)
            .add_systems(Last, reclaim_external_preview_roots);
        app.update();
        let scan = app.world().resource::<AssetPreviewState>().bounds_scan.as_ref().unwrap();
        assert!(scan.visited_count < 128);
        assert!(scan.pending.len() <= 3, "宽层级不能一次入队所有子节点");
        for _ in 0..20 { app.update(); }
        assert_eq!(app.world().resource::<AssetPreviewState>().model.as_ref().unwrap().scene_mesh_count, 512);
        app.world_mut().entity_mut(root).insert(AssetPreviewRetiredRoot);
        app.update();
        assert_eq!(app.world().get::<Children>(root).unwrap().len(), 448);
        for _ in 0..10 { app.update(); }
        assert!(app.world().get_entity(root).is_err());
    }

    #[test]
    fn transformed_aabb_preserves_translation_and_non_uniform_scale() {
        let mut minimum = Vec3::splat(f32::INFINITY);
        let mut maximum = Vec3::splat(f32::NEG_INFINITY);
        let transform = GlobalTransform::from(
            Transform::from_xyz(5.0, 7.0, 9.0).with_scale(Vec3::new(2.0, 3.0, 4.0)),
        );
        let aabb = Aabb::from_min_max(Vec3::splat(-1.0), Vec3::splat(1.0));
        include_transformed_aabb(&mut minimum, &mut maximum, &transform, &aabb);
        assert_eq!(minimum, Vec3::new(3.0, 4.0, 5.0));
        assert_eq!(maximum, Vec3::new(7.0, 10.0, 13.0));
    }

    #[test]
    fn scan_publishes_real_bounds_without_a_private_preview_camera() {
        let mut app = App::new();
        let root = app.world_mut().spawn(AssetPreviewModelRoot).id();
        let node = app.world_mut().spawn((ChildOf(root), EmbeddedNodeIndex(7))).id();
        app.world_mut().spawn((
            ChildOf(node),
            Mesh3d(Handle::default()),
            GlobalTransform::from(Transform::from_xyz(5.0, 7.0, 9.0)),
            Transform::from_xyz(1.0, 2.0, 3.0),
            Aabb::from_min_max(Vec3::splat(-1.0), Vec3::splat(1.0)),
        ));
        app.insert_resource(AssetPreviewState {
            content: AssetPreviewContent::Model { handle: Handle::default(), root, phase: AssetPreviewPhase::Scanning },
            model: Some(AssetPreviewModelSession::new(1, Handle::default())),
            bounds_scan: Some(AssetPreviewBoundsScan::new(root)),
            ..default()
        }).add_systems(Update, advance_asset_preview_bounds);
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        let bounds = state.model_bounds.expect("真实范围不应等待私有相机");
        assert_eq!(bounds.minimum, Vec3::new(4.0, 6.0, 8.0));
        assert_eq!(bounds.maximum, Vec3::new(6.0, 8.0, 10.0));
        assert!(matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::RevealPending, .. }));
        assert_eq!(state.model.as_ref().unwrap().scene_mesh_count, 1);
        let indexed = state.model.as_ref().unwrap().scene_nodes.get(&7).unwrap();
        assert_eq!(indexed.entity, node);
        let local = indexed.local_bounds.unwrap();
        assert_eq!(local.minimum, Vec3::new(0.0, 1.0, 2.0));
        assert_eq!(local.maximum, Vec3::new(2.0, 3.0, 4.0));
        assert!(AssetPreviewModelSession::new(2, Handle::default()).scene_nodes.is_empty());
    }
}
