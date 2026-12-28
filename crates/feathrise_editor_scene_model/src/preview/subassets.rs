//! 单图元、完整场景和组合预览共享目标选择、子资源引用及顶点游标。
pub use feathrise_editor_mesh_projection_model::subassets::asset_ready;
use bevy::{camera::primitives::{Aabb, MeshAabb}, mesh::VertexAttributeValues, prelude::*};
use bevy::camera::visibility::{NoAutoAabb, RenderLayers};
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER;
use feathrise_editor_animation_model::media::*;
pub const PRIMITIVE_VERTICES_PER_FRAME: usize = 16_384; // Scene0外孤立primitive也不会单帧遍历任意大网格。
pub const HOT_RELOAD_EVENTS_PER_FRAME: usize = 128; // 超出事件预算时保守整代失效，不延迟重放旧编号。

/// Scene0也是明确的Bevy标签；多Scene文件不能把它描述成“全部场景”。
pub fn scene_reference(source: &str) -> String {
    format!("{source}#Scene0") // 只生成当前默认预览的第零个Scene引用。
}

/// primitive主引用严格使用Bevy 0.19正式标签格式。
pub fn primitive_reference(source: &str, id: AssetPreviewPrimitiveId) -> String {
    format!("{source}#Mesh{}/Primitive{}", id.mesh, id.primitive) // 编号来自GltfPrimitive事实。
}

/// 原关联材质使用PBR扩展发布的StandardMaterial派生标签。
pub fn material_reference(source: &str, material: Option<usize>) -> String {
    match material {
        Some(index) => format!("{source}#Material{index}/std"), // 显式GLTF材质。
        None => format!("{source}#DefaultMaterial/std"), // primitive省略材质时使用加载器默认材质。
    }
}

/// 将局部Aabb转换为自动取景使用的最小/最大值。
pub fn aabb_extents(aabb: &Aabb) -> (Vec3, Vec3) {
    let center = Vec3::from(aabb.center); // Aabb内部使用Vec3A，先转为普通Vec3。
    let half = Vec3::from(aabb.half_extents); // 半尺寸保持模型局部坐标。
    (center - half, center + half) // 单体Transform为单位矩阵，无需额外世界变换。
}

/// 按固定顶点切片推进单体边界；Some只在完整范围可原子采用时返回。
pub fn advance_primitive_bounds(
    bounds: &mut AssetPreviewPrimitiveBoundsScan, // 跨帧保留下一个顶点游标和累计范围。
    mesh: &Mesh,                          // 当前精确primitive的只读网格。
) -> Result<Option<(Vec3, Vec3)>, String> {
    if mesh.final_aabb.is_some() {
        let aabb = mesh
            .get_aabb() // RenderWorld已提取顶点时复用预计算结果，为常数成本。
            .ok_or_else(|| "primitive预计算边界不可用".to_owned())?;
        return Ok(Some(aabb_extents(&aabb))); // 不再访问顶点数组。
    }
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.try_attribute(Mesh::ATTRIBUTE_POSITION).ok()
    else {
        return Err("primitive缺少Float32x3位置属性，无法安全计算预览范围".to_owned()); // 不伪造单位方盒。
    };
    if positions.is_empty() {
        return Err("primitive没有位置顶点，无法显示".to_owned()); // 空网格不会生成无意义实体。
    }
    let end = bounds
        .cursor
        .saturating_add(PRIMITIVE_VERTICES_PER_FRAME)
        .min(positions.len()); // 单帧工作量有明确上限。
    let slice = positions.get(bounds.cursor..end).ok_or("图元网格已变化，原顶点扫描范围失效")?;
    for position in slice {
        let position = Vec3::from(*position); // 一个顶点只做常数次比较。
        if !position.is_finite() {
            return Err("primitive包含NaN或无穷位置，无法自动取景".to_owned()); // 坏数据不能污染相机矩阵。
        }
        bounds.minimum = bounds.minimum.min(position); // 累计局部下界。
        bounds.maximum = bounds.maximum.max(position); // 累计局部上界。
    }
    bounds.cursor = end; // 下一帧从未处理位置继续。
    Ok((end == positions.len()).then_some((bounds.minimum, bounds.maximum))) // 完整顶点完成后才发布。
}

/// 图元与展示球共用唯一单体实体、预览层、固定边界和下一次 Reveal，不接入场景摆放。
pub fn single_preview(id: Option<AssetPreviewPrimitiveId>, mesh: Handle<Mesh>, material: Handle<StandardMaterial>, bounds: Aabb) -> impl Bundle {
    let name = id.map_or_else(|| Name::new("材质球"),
        |id| Name::new(format!("子资产预览_Mesh{}_Primitive{}", id.mesh, id.primitive)));
    (
        name, AssetPreviewPrimitiveRoot, SceneEditorOwnedEntity,
        Mesh3d(mesh), MeshMaterial3d(material), Transform::IDENTITY,
        bounds, NoAutoAabb, Visibility::Hidden, RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER),
    )
}

/// 单体离开画布时共用一处回收。球体可能被其他工具接管，须在延迟命令真正执行时复核。
pub fn retire_single_preview(commands: &mut Commands, state: &AssetPreviewState) {
    let Some(model) = state.model.as_ref() else { return; };
    let Some(root) = model.primitive_root else { return; };
    if model.material_return.is_none() && !matches!(model.target, AssetPreviewModelTarget::Material(_)) {
        commands.entity(root).try_despawn(); // 普通图元仍沿用原来的互斥生命周期。
        return;
    }
    let Some(previous) = state.mounted_material() else { return; };
    let installed = previous.installed;
    commands.queue(move |world: &mut World| {
        if let Ok(entity) = world.get_entity(root)
            && entity.contains::<AssetPreviewPrimitiveRoot>() && !entity.contains::<ChildOf>()
            && entity.get::<Mesh3d>().is_some_and(|mesh| mesh.0.id() == installed.0)
            && entity.get::<MeshMaterial3d<StandardMaterial>>().is_some_and(|material| material.0.id() == installed.1)
        {
            world.despawn(root);
        }
    });
}

/// 切回Scene0时优先复用同代缓存范围，否则从已经Ready的根重新有界扫描。
pub fn show_scene0(
    commands: &mut Commands,                 // 回收最多一个单体实体。
    state: &mut AssetPreviewState,           // 当前互斥模型目标和阶段。
    navigation: &mut AssetPreviewNavigation, // 新目标不继承单体平移或缩放。
    scene_roots: &mut Query<&mut Visibility, With<AssetPreviewModelRoot>>, // 只操作当前Scene0根。
) -> Result<(), String> {
    let scene_root = state
        .scene_root() // Scene0根由文件选择生命周期创建。
        .ok_or_else(|| "当前模型Scene0根已失效，请重新选择文件".to_owned())?;
    let (scene_ready, scene_bounds, mesh_count) = {
        let model = state
            .model
            .as_ref()
            .ok_or_else(|| "当前没有GLTF模型会话".to_owned())?;
        (
            model.scene_ready,      // 尚未收到WorldReady时不能扫描空层级。
            model.scene_bounds,     // 同代Scene0切回时无需重复遍历。
            model.scene_mesh_count, // 状态栏恢复原完整网格数。
        )
    };
    let mut visibility = scene_roots
        .get_mut(scene_root) // 先验证恢复目标，失败时继续保留当前单体完整预览。
        .map_err(|_| "模型Scene0实体尚未就绪，请稍后重试".to_owned())?;
    retire_single_preview(commands, state);
    let model = state.model.as_mut().expect("上方已确认模型会话存在");
    model.target = AssetPreviewModelTarget::Scene0; // 发布当前唯一显示目标。
    model.material_return = None; // 显式选择真实目标后，材质行不能再恢复旧图元。
    model.selected_primitive = None; // Scene0没有单一关联材质。
    model.primitive_load = None; // 迟到Mesh或材质结果失去采用入口。
    model.primitive_root = None; // 后续Reveal只可能命中Scene0根。
    state.bounds_scan = None; // 未完成单体或旧Scene扫描都不跨目标继续。
    state.model_bounds = scene_bounds; // 有缓存时立即恢复，否则保持None等待扫描。
    navigation.reset_for_model_target(); // 完整取景不清除当前文件的网格与吸附偏好。
    if !scene_ready {
        *visibility = Visibility::Hidden; // WorldReady前不显示半生成场景。
        if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
            *phase = AssetPreviewPhase::Loading; // observer到达后自动开始扫描。
        }
        state.status = "正在异步加载模型Scene0".to_owned(); // 明确等待真实成功门。
        return Ok(()); // 不遍历尚不存在的Children。
    }
    if let Some(bounds) = scene_bounds {
        *visibility = Visibility::Inherited; // 同代RenderLayers与范围此前已完整采用。
        if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
            *phase = AssetPreviewPhase::Ready; // 立即恢复唯一有效Scene0画面。
        }
        let size = bounds.maximum - bounds.minimum; // 只读缓存，不重扫Scene0。
        state.status = format!(
            "Scene0完整预览 · {mesh_count}个网格 · 尺寸 {:.2} × {:.2} × {:.2} m",
            size.x, size.y, size.z
        ); // 不声称包含其他Scene。
    } else {
        *visibility = Visibility::Hidden; // 全部后代重新写入专层前保持隐藏。
        state.bounds_scan = Some(AssetPreviewBoundsScan::new(scene_root)); // 从当前根按128节点/帧推进。
        if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
            *phase = AssetPreviewPhase::Scanning; // 导航和相机暂不接受输入。
        }
        state.status = "正在分帧准备Scene0完整预览".to_owned(); // 明确当前不是加载全部Scene。
    }
    Ok(()) // 切换只影响预览会话。
}

/// 树与标签恢复共用真实图元身份；加载请求绑定当前源文件代次。
pub fn show_primitive(
    id: AssetPreviewPrimitiveId,
    commands: &mut Commands,                 // 回收上一个单体实体。
    server: &AssetServer,                    // 只登记精确Mesh与StandardMaterial异步句柄。
    state: &mut AssetPreviewState,           // 当前目录、页码和显示阶段。
    navigation: &mut AssetPreviewNavigation, // 每个新单体自动居中取景。
    scene_roots: &mut Query<&mut Visibility, With<AssetPreviewModelRoot>>, // 单体模式立即隐藏完整Scene0。
) -> Result<(), String> {
    // 子图元和材质必须来自当前完整根的真实 GLTF 句柄；草稿版本可能使用临时来源。
    let source = state.model.as_ref().and_then(|model| model.catalog.gltf.path())
        .map(ToString::to_string).or_else(|| state.selected_path.clone())
        .ok_or_else(|| "当前没有选中的GLB/GLTF文件".to_owned())?;
    let (choice, generation) = {
        let model = state
            .model
            .as_ref()
            .ok_or_else(|| "当前没有GLTF模型会话".to_owned())?;
        if model.catalog.phase != AssetPreviewCatalogPhase::Ready {
            return Err("GLTF子资产仍在加载或枚举，请稍候".to_owned()); // 半套候选不可选。
        }
        let choice = model.catalog.primitive(id)
            .ok_or_else(|| "所选图元已从当前源文件移除".to_owned())?;
        (choice, model.generation) // 所有在途结果冻结同一代。
    };
    if choice.requires_skinning {
        // 目录已用真实Mesh顶点布局把蒙皮单体标成仅完整场景。
        return Err(format!(
            // 作者动作失败但当前Scene0和相机状态保持原样。
            "Mesh{}/Primitive{}是蒙皮网格，必须选择完整场景Scene0预览和摆放", // 明确说明限制与恢复入口。
            choice.id.mesh,
            choice.id.primitive, // 精确回显作者刚点击的正式GLTF编号。
        )); // 在隐藏Scene0或登记裸Mesh3d之前结束，避免RenderApp绑定组不兼容。
    } // 静态primitive继续进入原有互斥预览流程。
    if state.model.as_ref().is_some_and(|model| {
        model.selected_primitive == Some(choice) // 当前已是同一精确primitive。
            && matches!(
                state.content,
                AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Ready,
                    ..
                }
            )
    }) {
        return Ok(()); // 重复点击不重建实体或丢失当前观察角度。
    }
    if let Some(scene_root) = state.scene_root()
        && let Ok(mut visibility) = scene_roots.get_mut(scene_root)
    {
        *visibility = Visibility::Hidden; // 选择单体的同一帧先隐藏完整Scene0。
    }
    retire_single_preview(commands, state);
    let mesh_path = primitive_reference(&source, choice.id); // 精确Bevy Mesh标签。
    let material_path = material_reference(&source, choice.material); // 原关联/std标签。
    let load = AssetPreviewPrimitiveLoad {
        generation,                                   // 文件或热更代不匹配时零副作用丢弃。
        choice,                                       // 目标与材质数字身份一起冻结。
        mesh: server.load::<Mesh>(mesh_path), // 复用根加载缓存，不复制网格。
        material: server.load::<StandardMaterial>(material_path), // 不使用统一白材质替代。
        bounds: AssetPreviewPrimitiveBoundsScan::default(), // Scene0外网格从首顶点有界计算。
    };
    let model = state.model.as_mut().expect("上方已确认模型会话存在");
    model.target = AssetPreviewModelTarget::Primitive(choice.id); // 当前唯一显示目标切为单体。
    model.material_return = None;
    model.selected_primitive = Some(choice); // UI和材质复制都保持O(1)。
    model.primitive_load = Some(load); // 同时只有一个在途Mesh/材质组合。
    model.primitive_root = None; // RevealPending必须等待新实体完整创建。
    state.bounds_scan = None; // Scene0扫描不能在隐藏后继续占帧预算。
    state.model_bounds = None; // 新单体不得暂用Scene0范围。
    navigation.reset_for_model_target(); // 新对象从自动居中视角开始。
    if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
        *phase = AssetPreviewPhase::Loading; // 完整Mesh、材质和范围全部成功后再显示。
    }
    // 草稿的 embedded:// 地址属于临时加载器，详情只显示左树中的真实编号。
    state.status = format!("正在加载网格 {} 的图元 {}", choice.id.mesh, choice.id.primitive);
    Ok(()) // 不修改场景、预设或撤销历史。
}
