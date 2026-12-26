//! GLB/GLTF子资产目录与单primitive预览加载；所有规模化工作都使用固定帧预算。

use bevy::camera::primitives::Aabb; // 单体复用预计算边界或固定预算累计范围。
use bevy::camera::visibility::{NoAutoAabb, RenderLayers}; // 禁止同步重扫顶点并隔离F12预览相机。
use bevy::gltf::{Gltf, GltfMesh}; // 根与网格元数据提供真实primitive及材质关联。
use bevy::prelude::*; // ECS、Assets、Mesh3d与StandardMaterial。
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER; // 与Scene0共用唯一隔离层。
use feathrise_scene_content::mesh::has_complete_skinning_attributes;
use feathrise_scene_core::mesh_asset_versions::{self, MeshAssetVersions, MeshVersions};

use feathrise_editor_animation_model::media::*;
pub use feathrise_editor_scene_model::preview::subassets::*;

const CATALOG_WORK_PER_FRAME: usize = 64; // 材质索引、空网格和primitive共享同一元数据预算。
/// 在一个固定预算内继续建立材质O(1)索引并枚举全部真实primitive。
fn collect_catalog(
    catalog: &mut AssetPreviewModelCatalog, // 当前文件唯一未完成目录。
    gltf: &Gltf,                            // 已完整加载的根元数据。
    meshes: &Assets<GltfMesh>,              // 每次只读取当前一个GltfMesh。
    primitive_meshes: &Assets<Mesh>,        // 只做常数次顶点属性存在性查询，不扫描primitive顶点。
) -> Result<bool, String> {
    for _ in 0..CATALOG_WORK_PER_FRAME {
        if let Some(material) = gltf.materials.get(catalog.cursor.material) {
            catalog // 材质句柄与MaterialN索引只建立一次。
                .material_indices // 后续每个primitive保持O(1)关联查找。
                .insert(material.id(), catalog.cursor.material); // 编号等于GLTF根正式数组下标。
            catalog.cursor.material += 1; // 下一预算单元继续下一材质。
            continue; // 材质与primitive不会在同一个预算单元里叠加。
        }
        let Some(mesh_handle) = gltf.meshes.get(catalog.cursor.mesh) else {
            return Ok(true); // 全部网格完成后才允许原子公开候选。
        };
        catalog.mesh_ids.insert(mesh_handle.id()); // 热更只失效属于当前根的真实GltfMesh。
        let mesh = meshes
            .get(mesh_handle) // 根依赖已Ready时当前GltfMesh必须存在。
            .ok_or_else(|| "GLTF网格元数据在枚举期间失效，请等待热更新重试".to_owned())?;
        if let Some(primitive) = mesh.primitives.get(catalog.cursor.primitive) {
            let Some(primitive_mesh) = primitive_meshes.get(&primitive.mesh) else {
                // Loaded与主世界Assets采用之间允许短暂窗口。
                return Ok(false); // 不发布缺少蒙皮分类的半套候选，下帧从同一游标继续。
            }; // 根依赖完整后这里只会短暂等待，不同步读取或复制网格。
            let material = primitive
                .material // None保持默认材质语义。
                .as_ref() // 不克隆材质资产。
                .map(|handle| {
                    catalog // 显式材质必须来自刚建立的根索引。
                        .material_indices
                        .get(&handle.id())
                        .copied()
                        .ok_or_else(|| "primitive关联了不属于当前GLTF根的材质".to_owned())
                })
                .transpose()?; // 坏关联使整份候选失败关闭，不猜Material0。
            catalog.choices.push(AssetPreviewPrimitiveChoice {
                id: AssetPreviewPrimitiveId {
                    mesh: primitive.parent_mesh_index, // 使用真实父网格编号。
                    primitive: primitive.index,        // 使用真实网格内primitive编号。
                },
                material, // 保留这个primitive自己的原材质。
                requires_skinning: has_complete_skinning_attributes(primitive_mesh).map_err(|_| format!(
                    "Mesh{}/Primitive{}顶点属性无法读取", primitive.parent_mesh_index, primitive.index
                ))?,
            }); // 候选只保存POD身份，不复制Mesh或名称。
            catalog.cursor.primitive += 1; // 下一帧预算从下一primitive继续。
        } else {
            catalog.cursor.mesh += 1; // 空网格也消耗一个预算单元。
            catalog.cursor.primitive = 0; // 新网格从首primitive开始。
        }
    }
    Ok(false) // 预算耗尽时保留游标，稳定帧绝不重头扫描。
}

/// 根元数据加载后按固定预算建立完整子资产目录，Ready前不展示部分结果。
pub fn advance_model_catalog(
    server: Res<AssetServer>,             // 仅非阻塞检查已有异步任务。
    gltfs: Res<Assets<Gltf>>,             // 当前根完整数据。
    meshes: Res<Assets<GltfMesh>>,        // primitive真实编号和材质关联。
    primitive_meshes: Res<Assets<Mesh>>,  // 根依赖采用后常数次读取每个primitive的顶点布局。
    mut state: ResMut<AssetPreviewState>, // 只有推进时才修改当前模型会话。
) {
    if state.external_constructed || state.embedded_model.is_some() || state.embedded_root.is_some() {
        return;
    } // 应用组合根的完整依赖已由来源后台验证，不重复枚举GLB子资产。
    let Some((phase, handle)) = state
        .model // 图片和数据文件没有子资产目录。
        .as_ref()
        .map(|model| (model.catalog.phase, model.catalog.gltf.clone()))
    else {
        return; // 当前不是模型预览。
    };
    if matches!(
        phase,
        AssetPreviewCatalogPhase::Ready | AssetPreviewCatalogPhase::Failed
    ) {
        return; // 稳定帧不再访问根、网格或候选Vec。
    }
    if phase == AssetPreviewCatalogPhase::Loading {
        match asset_ready(&server, handle.id().untyped(), "GLTF子资产目录") {
            Err(error) => {
                let model = state.model.as_mut().expect("已确认存在模型会话"); // 同帧身份未改变。
                model.catalog.phase = AssetPreviewCatalogPhase::Failed; // 不公开半套候选。
                model.catalog.status = error; // Scene0画布拥有独立状态，可继续报告自身结果。
                return; // 失败等待真实热更事件重新建代。
            }
            Ok(false) => return, // AssetServer仍在工作，本帧立刻让出。
            Ok(true) => {}       // 完整根已可读取。
        }
        let Some(gltf) = gltfs.get(&handle) else {
            return; // Loaded与主世界Assets采用之间允许短暂窗口。
        };
        let model = state.model.as_mut().expect("已确认存在模型会话"); // 当前文件仍是同一根句柄。
        model.catalog.scene_count = gltf.scenes.len(); // 一次发布真实Scene总数。
        model.catalog.phase = AssetPreviewCatalogPhase::Collecting; // 后续帧从材质零号开始。
        model.catalog.status = "正在分帧枚举GLTF材质与primitive".to_owned(); // 不声称候选已经完整。
    }
    let Some(gltf) = gltfs.get(&handle) else {
        return; // 热更替换窗口中保留当前游标，不读取失效引用。
    };
    let model = state.model.as_mut().expect("已确认存在模型会话"); // 上方只处理当前唯一模型。
    match collect_catalog(&mut model.catalog, gltf, &meshes, &primitive_meshes) {
        // 同一固定预算内同时冻结蒙皮安全分类。
        Ok(false) => {
            model.catalog.status = format!(
                "正在枚举子资产 · 已完成{}个primitive",
                model.catalog.choices.len()
            ); // 进度只读已完成计数，不扫描候选内容。
        }
        Ok(true) => {
            model.catalog.phase = AssetPreviewCatalogPhase::Ready; // 完整列表一次对UI可见。
            model.catalog.status = format!(
                "Scene共{}个 · 默认预览Scene0 · primitive共{}个",
                model.catalog.scene_count,
                model.catalog.choices.len()
            ); // 多Scene文件明确说明当前不是全部Scene。
        }
        Err(error) => {
            model.catalog.phase = AssetPreviewCatalogPhase::Failed; // 旧半成品候选不可点击。
            model.catalog.status = format!("子资产枚举失败：{error}"); // 保留可操作诊断。
        }
    }
}

/// 当前GLTF根或任一GltfMesh换代时，整份数字候选和单体预览共同失效。
pub fn invalidate_model_hot_reload(
    mut commands: Commands, // 精确回收当前最多一个手工primitive实体。
    mut roots: feathrise_scene_core::residency::ResidentAssetEventReader<Gltf>, // 根换代可能重排Scene、Mesh和Material编号。
    mut meshes: MessageReader<AssetEvent<GltfMesh>>, // 局部网格换代同样可能重排primitive。
    mut state: ResMut<AssetPreviewState>,            // 当前文件会话与画布阶段。
    mut navigation: ResMut<AssetPreviewNavigation>,
    mut scene_roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>, // 换代过程禁止显示混合内容。
) {
    if state.external_constructed || state.embedded_model.is_some() || state.embedded_root.is_some() {
        roots.clear();
        meshes.clear();
        return;
    } // 应用组合根热更新由其完整Ready回执重新启动联合扫描。
    let Some((root_id, phase, hot_reload_armed)) = state
        .model // 非模型选择仍要清空自己的消息游标。
        .as_ref()
        .map(|model| {
            (
                model.catalog.gltf.id(), // 只匹配当前GLTF根。
                model.catalog.phase,     // 首次目录完整前只排空初始化事件。
                model.hot_reload_armed,  // 基线建立前的Modified可能只是同源标签补载。
            )
        })
    else {
        roots.clear(); // 不把历史事件积累到下一次模型选择。
        meshes.clear(); // Mesh事件同样只作用于当帧当前会话。
        return;
    };
    if !hot_reload_armed {
        roots.clear(); // 首次请求同源Gltf、Scene与primitive时，AssetServer可能用Modified补齐既有缓存。
        meshes.clear(); // 这些消息描述当前首次完整结果，不能清除刚收到的WorldInstanceReady。
        if phase != AssetPreviewCatalogPhase::Loading {
            state
                .model
                .as_mut()
                .expect("已确认存在模型会话")
                .hot_reload_armed = true; // 目录开始枚举或已失败都说明初载已结算；下一帧识别真实修改并允许失败恢复。
        }
        return;
    }
    let root_overflow = roots.len() > HOT_RELOAD_EVENTS_PER_FRAME; // 根事件超量时不能证明当前Scene仍是同一代。
    let mesh_overflow = meshes.len() > HOT_RELOAD_EVENTS_PER_FRAME; // 网格事件超量时保守重建当前候选但可复用Scene实体。
    let root_changed = roots
        .read()
        .take(HOT_RELOAD_EVENTS_PER_FRAME)
        .any(|event| match event {
            AssetEvent::Modified { id } | AssetEvent::Removed { id } => *id == root_id, // 只匹配当前根。
            _ => false, // Added、Unused与LoadedWithDependencies不会使已公开编号过期。
        });
    let mesh_changed = {
        let model = state.model.as_ref().expect("已确认存在模型会话"); // 候选增量持有已见网格身份。
        meshes
            .read()
            .take(HOT_RELOAD_EVENTS_PER_FRAME)
            .any(|event| match event {
                AssetEvent::Modified { id } | AssetEvent::Removed { id } => {
                    model.catalog.mesh_ids.contains(id) // 不让无关GLTF热更重置当前预览。
                }
                _ => false, // Added、Unused与LoadedWithDependencies不改变已公开网格内容。
            })
    };
    roots.clear(); // 剩余消息不跨帧重复触发同一次失效。
    meshes.clear(); // 超预算已经由overflow转换为一次整代重建。
    if !root_overflow && !mesh_overflow && !root_changed && !mesh_changed {
        return; // 当前模型身份没有变化。
    }
    let scene_root = state.scene_root(); // 在可变借用模型会话前冻结固定实体身份。
    let (gltf, primitive_root, scene_was_ready) = {
        let model = state.model.as_ref().expect("已确认存在模型会话"); // 当前模型仍在本系统内。
        (
            model.catalog.gltf.clone(), // 句柄沿用AssetServer热更身份。
            model.primitive_root,       // 旧单体立即退出。
            model.scene_ready,          // 仅网格依赖换代时现有Scene实体仍可重新扫描。
        )
    };
    if let Some(root) = primitive_root {
        commands.entity(root).try_despawn(); // 旧Mesh或材质不能继续出现在离屏画面。
    }
    if let Some(mut root) = scene_root.and_then(|root| scene_roots.get_mut(root).ok()) {
        *root = Visibility::Hidden; // 新Scene0后代重新隔离前绝不解除隐藏。
    }
    let rebuild_scene = root_overflow || root_changed;
    if rebuild_scene && scene_root.is_some() {
        let path = state.selected_path.clone().unwrap_or_default();
        if let AssetPreviewContent::Model { handle, root, .. } = &mut state.content {
            // 文件换代后旧强句柄仍可能存活，必须让加载系统从新目录重新认领 Scene0。
            // 无文件路径的内存模型由调用方显式提供 World，仍用原句柄等待新实例 Ready。
            if gltf.path().is_some() { *handle = Handle::default(); }
            commands.entity(*root).try_despawn();
            *root = super::model::spawn_scene0(&mut commands, &path,
                (*handle != Handle::default()).then(|| handle.clone()));
        }
    }
    let generation = state.allocate_model_generation(); // 所有旧单体扫描立即成为迟到结果。
    let rescan_root = scene_root.filter(|_| scene_was_ready && !rebuild_scene); // 纯GltfMesh换代继续复用现有Scene0。
    let mut replacement = AssetPreviewModelSession::new(generation, gltf); // 清空候选、页码、边界和目标。
    replacement.scene_ready = rescan_root.is_some(); // 根换代必须等待新实例，网格换代可重扫现有层级。
    super::model::begin_scene_refresh(&mut state, &mut navigation);
    state.model = Some(replacement); // 原位采用同一路径新会话。
    state.bounds_scan = rescan_root.map(AssetPreviewBoundsScan::new);
    state.model_bounds = None; // 旧几何范围不能用于新代取景。
    if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
        *phase = if rescan_root.is_some() {
            AssetPreviewPhase::Scanning // Mesh依赖更新后按固定节点预算重新取景。
        } else {
            AssetPreviewPhase::Loading // 根更新等待新的WorldInstanceReady成功门。
        };
    }
    state.status = if state.embedded_primitive.is_some() {
        "模型资源已热更新，正在重新加载所选档位图元".to_owned()
    } else if rescan_root.is_some() {
        "模型网格已热更新，正在重新验证子资产并计算Scene0取景".to_owned() // 不等待不会重建的WorldAsset根。
    } else {
        "模型资源已热更新，正在重新验证子资产并加载Scene0".to_owned() // 根换代保持隐藏直到Ready。
    };
}

fn verify_primitive_layout(state: &mut ResMut<AssetPreviewState>, id: AssetId<Mesh>, mesh: &Mesh) -> Result<(), String> {
    match has_complete_skinning_attributes(mesh) {
        Ok(false) => Ok(()),
        Ok(true) => {
            let model = state.model.as_mut().expect("当前模型仍存在");
            if let Some(choice) = &mut model.selected_primitive {
                choice.requires_skinning = true;
                model.catalog.rejected_skin = Some((choice.id, id));
            }
            Err("该primitive是蒙皮网格，必须选择完整场景Scene0预览".into())
        }
        // 无法读取不代表确认蒙皮，保留目录身份供重试。
        Err(_) => Err("当前图元顶点属性无法读取，请重试或选择完整场景Scene0".into()),
    }
}

fn fail_primitive(state: &mut AssetPreviewState, error: String) {
    if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
        *phase = AssetPreviewPhase::Failed;
    }
    state.model_bounds = None;
    state.status = error;
}

/// 资源到达后先于本帧作者输入复验。帧内又有变动时，在渲染提取前沿用同一检查。
pub(super) fn install_primitive_checks(app: &mut App) {
    use feathrise_editor_scene_model::preview::PreviewStage;

    mesh_asset_versions::install(app);
    app.add_systems(PreUpdate, revalidate_primitive_mesh
        .after(bevy::asset::AssetTrackingSystems).run_if(resource_changed::<Assets<Mesh>>))
        .add_systems(PostUpdate, revalidate_primitive_mesh
            .after(bevy::asset::AssetEventSystems).run_if(on_message::<AssetEvent<Mesh>>))
        // 分片前必须先收到当前帧的 Mesh 写入。新根在下一帧相机取景后才可见。
        .add_systems(PostUpdate, advance_primitive_preview.in_set(PreviewStage::Primitive)
            .after(mesh_asset_versions::collect).after(PreviewStage::Reveal).after(revalidate_primitive_mesh));
}

/// 同句柄替换 Mesh 不一定引发 GltfMesh 事件。只复验当前单体，目录纠正另保留一个可重试的弱身份。
fn revalidate_primitive_mesh(
    mut commands: Commands,
    meshes: Res<Assets<Mesh>>,
    roots: Query<&Mesh3d, With<AssetPreviewPrimitiveRoot>>,
    mut state: ResMut<AssetPreviewState>,
) {
    let Some(model) = state.model.as_ref() else { return; };
    let root = model.primitive_root;
    // 恢复为静态只允许重试。若已切换到其他单体，只纠正目录，不干扰正在显示的对象。
    if let Some((blocked, mesh)) = model.catalog.rejected_skin
        && meshes.get(mesh).is_some_and(|mesh| matches!(has_complete_skinning_attributes(mesh), Ok(false)))
    {
        let model = state.model.as_mut().unwrap();
        model.catalog.rejected_skin = None;
        if let Some(choice) = &mut model.selected_primitive && choice.id == blocked {
            choice.requires_skinning = false;
            state.status = "图元已恢复为静态网格，请重新选择后摆放".into();
        }
    }
    let Some(root) = root else { return; };
    let Ok(mesh) = roots.get(root) else { return; };
    let id = mesh.0.id();
    let result = match meshes.get(id) {
        Some(mesh) => verify_primitive_layout(&mut state, id, mesh),
        None => Err("当前图元网格已移除，请重新选择图元或完整场景Scene0".into()),
    };
    if let Err(error) = result {
        let model = state.model.as_mut().unwrap();
        model.primitive_root = None;
        model.local_bounds.remove(&id);
        commands.entity(root).try_despawn();
        fail_primitive(&mut state, error);
    }
}

// 本代的网格一旦可用就复核布局。等待关联材质或材质加载失败都不应延长错误的静态摆放资格。
fn ready_primitive_mesh<'a>(
    load: &AssetPreviewPrimitiveLoad,
    state: &mut ResMut<AssetPreviewState>,
    server: &AssetServer,
    meshes: &'a Assets<Mesh>,
    materials: &Assets<StandardMaterial>,
) -> Result<Option<&'a Mesh>, String> {
    if !asset_ready(server, load.mesh.id().untyped(), "primitive网格")? {
        return Ok(None);
    }
    let Some(mesh) = meshes.get(&load.mesh) else { return Ok(None); };
    verify_primitive_layout(state, load.mesh.id(), mesh)?;
    let ready = asset_ready(server, load.material.id().untyped(), "primitive关联材质")?
        && materials.contains(load.material.id());
    Ok(ready.then_some(mesh))
}

// Scene0 的局部边界来自加载器，只能跨帧复用没有换代的条目。事件超预算时放弃缓存，
// 后续按需分片计算当前图元，不遍历网格表，也不清空整个模型会话。
fn invalidate_cached_bounds(events: &mut MessageReader<AssetEvent<Mesh>>, state: &mut ResMut<AssetPreviewState>) {
    if state.model.as_ref().is_none_or(|model| model.local_bounds.is_empty()) {
        events.clear();
    } else if events.len() > HOT_RELOAD_EVENTS_PER_FRAME {
        state.model.as_mut().unwrap().local_bounds = default();
        events.clear();
    } else {
        for event in events.read() {
            if let AssetEvent::Modified { id } | AssetEvent::Removed { id } | AssetEvent::Added { id } = event
                && state.model.as_ref().unwrap().local_bounds.contains_key(id)
            {
                state.model.as_mut().unwrap().local_bounds.remove(id);
            }
        }
    }
}

/// 非阻塞加载并显示当前唯一primitive，原材质和完整边界同时就绪后才生成实体。
pub fn advance_primitive_preview(
    mut commands: Commands,                   // 最终完整采用时只生成一个预览实体。
    server: Res<AssetServer>,                 // Mesh与StandardMaterial加载状态。
    meshes: Res<Assets<Mesh>>,                // 固定预算读取位置数组。
    materials: Res<Assets<StandardMaterial>>, // 确认/std真实存在再渲染。
    mut state: ResMut<AssetPreviewState>,     // 当前目标、代号和画布阶段。
    mut versions: ResMut<MeshAssetVersions>,
    mut scan: Local<Option<(AssetId<Mesh>, MeshVersions)>>,
    mut events: MessageReader<AssetEvent<Mesh>>,
) {
    invalidate_cached_bounds(&mut events, &mut state);
    let pending = state.model.as_ref().and_then(|model| model.primitive_load.as_ref());
    // 只监听实际跨帧的单个网格。切换文件、取消或完成后释放，不持有强句柄。
    if let Some((id, _)) = *scan && pending.is_none_or(|load| load.mesh.id() != id || load.bounds.cursor == 0) {
        versions.unwatch(id);
        *scan = None;
    }
    if pending.is_none() || !versions.caught_up(meshes.last_changed()) {
        return;
    }
    let Some(mut load) = state
        .model // 图片、Scene0模式和稳定单体帧立即退出。
        .as_mut()
        .and_then(|model| model.primitive_load.take())
    else {
        return;
    };
    let current = state.model.as_ref().is_some_and(|model| {
        model.generation == load.generation // 必须仍是请求时文件代。
            && model.selected_primitive == Some(load.choice) // 必须仍是作者明确选择项。
            && model.target == AssetPreviewModelTarget::Primitive(load.choice.id) // 展示目标不能已经切回Scene0。
    });
    if !current {
        return; // 迟到句柄或扫描直接释放，不产生实体或状态副作用。
    }
    // 同句柄甚至同顶点数也可能换了内容。依赖就绪通知不改变内容代次。
    if let Some((id, version)) = *scan && versions.content_pair(id, id) != Some(version) {
        load.bounds = default();
        state.model.as_mut().unwrap().local_bounds.remove(&id);
    }
    let mesh = match ready_primitive_mesh(&load, &mut state, &server, &meshes, &materials) {
        Ok(Some(mesh)) => mesh,
        Ok(None) => {
            state.model.as_mut().unwrap().primitive_load = Some(load);
            return; // 主世界资产和关联材质均就绪后才能创建实体。
        }
        Err(error) => return fail_primitive(&mut state, error),
    };
    let cached = state
        .model
        .as_ref()
        .and_then(|model| model.local_bounds.get(&load.mesh.id()))
        .map(aabb_extents); // Scene0已经分帧见过的primitive直接复用加载器Aabb。
    let bounds = match cached {
        Some(bounds) => Some(bounds), // 常见Scene0成员无需再次读取顶点。
        None => match advance_primitive_bounds(&mut load.bounds, mesh) {
            Ok(bounds) => bounds, // Scene0外孤立primitive按固定切片推进。
            Err(error) => return fail_primitive(&mut state, error),
        },
    };
    let Some((minimum, maximum)) = bounds else {
        let id = load.mesh.id();
        if scan.is_none() {
            versions.watch_caught_up(id, meshes.last_changed()).expect("本次扫描已确认网格事件收口");
        }
        *scan = Some((id, versions.content_pair(id, id).expect("分片扫描已监听当前网格")));
        let cursor = load.bounds.cursor; // 移回状态前读取小型进度值。
        state.model.as_mut().expect("当前模型仍存在").primitive_load = Some(load); // 跨帧继续同一Mesh。
        state.status = format!("正在分帧计算primitive取景范围 · 已检查{cursor}个顶点"); // 不扫描总目录。
        return; // 固定预算耗尽立即让出主线程。
    };
    if !minimum.is_finite() || !maximum.is_finite() || minimum.cmpgt(maximum).any() {
        return fail_primitive(&mut state, "primitive边界无效，无法自动取景".into());
    }
    let aabb = Aabb::from_min_max(minimum, maximum); // 已完整计算的局部范围一次采用。
    let root = commands
        .spawn((
            Name::new(format!(
                "子资产预览_Mesh{}_Primitive{}",
                load.choice.id.mesh, load.choice.id.primitive
            )), // 可在ECS诊断中识别真实编号。
            AssetPreviewPrimitiveRoot, // 与Scene0根互斥显示的唯一单体marker。
            SceneEditorOwnedEntity,      // F12统一生命周期审计。
            Mesh3d(load.mesh),         // 精确primitive Mesh句柄，不创建顶点副本。
            MeshMaterial3d(load.material), // 精确原关联StandardMaterial。
            Transform::IDENTITY,       // 单体使用网格局部坐标并由相机居中，不继承Scene节点变换。
            aabb,                      // 固定预算得到的完整局部边界。
            NoAutoAabb,                // 热更由本状态机换代，禁止Bevy同步重扫全部顶点。
            Visibility::Hidden,        // 相机和实体命令完整落地一帧后才显示。
            RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER), // 不进入场景或玩法相机。
        ))
        .id(); // 同时最多保留一个手工单体实体。
    let size = maximum - minimum; // 状态栏只读取已采用范围。
    let model = state.model.as_mut().expect("当前模型仍存在"); // 同一代成功采用。
    if let Some(old_root) = model.primitive_root.replace(root) {
        commands.entity(old_root).try_despawn(); // 防御重复选择同帧，只保留最后一个实体。
    }
    model.primitive_load = None; // 句柄已移交实体组件持有。
    state.model_bounds = Some(AssetPreviewModelBounds { minimum, maximum }); // 导航从新单体中心重新取景。
    if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
        *phase = AssetPreviewPhase::RevealPending; // PostUpdate下一次只解除当前root隐藏。
    }
    state.status = format!(
        "单体预览 · Mesh{}/Primitive{} · 尺寸 {:.2} × {:.2} × {:.2} m",
        load.choice.id.mesh, load.choice.id.primitive, size.x, size.y, size.z
    ); // 不把单体冒充Scene0完整网格数。
}

#[cfg(test)] // 纯引用、预算枚举与材质关联不启动窗口或GPU。
#[path = "subassets_tests.rs"] // 大型夹具与生产系统职责分离。
mod tests; // 覆盖真实编号、分页基础与固定顶点游标。
