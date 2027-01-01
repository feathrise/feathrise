//! 子资产目录和单体边界纯内存回归；不启动窗口、渲染器或系统剪贴板。

use super::*;
use bevy::mesh::VertexAttributeValues; // 直接验证生产枚举预算与边界游标。
use bevy::asset::AssetPlugin; // 真实夹具使用正式异步AssetServer。
use bevy::asset::RenderAssetUsages; // 测试Mesh同时保留主世界位置数据。
use bevy::asset::uuid::Uuid; // 构造不依赖AssetServer注册的稳定测试句柄。
use bevy::gltf::{GltfMaterial, GltfPlugin, GltfPrimitive}; // 构造元数据并安装正式GLTF加载器。
use bevy::mesh::PrimitiveTopology; // 最小三角网格类型。
use bevy::world_serialization::WorldAsset; // 正式GLTF插件发布的Scene子资产类型。
use std::collections::HashSet; // 与生产会话字段保持相同的标准库集合类型。
use std::time::{Duration, Instant}; // 真实异步夹具只用有界测试截止时间。

/// 创建不含隐式候选的最小真实Gltf根。
fn gltf() -> Gltf {
    Gltf {
        scenes: Vec::new(),          // 测试不实例化WorldAsset。
        named_scenes: default(),     // 不按名称猜Scene编号。
        meshes: Vec::new(),          // 用例显式注入网格。
        named_meshes: default(),     // 作者名不决定路径。
        materials: Vec::new(),       // 用例显式注入材质。
        named_materials: default(),  // 不按名称匹配材质。
        nodes: Vec::new(),           // 单体候选不依赖节点树。
        named_nodes: default(),      // 无命名节点。
        skins: Vec::new(),           // 不涉及蒙皮。
        named_skins: default(),      // 无命名蒙皮。
        default_scene: None,         // Scene0数量由scenes真实长度决定。
        animations: Vec::new(),      // 测试模型没有动画。
        named_animations: default(), // 无动画名称。
        source: None,                // 不复制原始JSON文档。
    }
}

#[test] // 多primitive跨预算完整枚举，并保留各自真实材质关联。
fn catalog_enumeration_is_bounded_and_preserves_materials() {
    let mut material_assets = Assets::<GltfMaterial>::default(); // 只生成稳定类型句柄。
    let material = material_assets.add(GltfMaterial::default()); // Material0真实身份。
    let mut primitive_mesh_assets = Assets::<Mesh>::default(); // 目录分类读取真实Mesh资产。
    let primitive_mesh = primitive_mesh_assets.add(Mesh::new(
        // 所有候选复用同一个静态顶点布局即可。
        PrimitiveTopology::TriangleList, // 静态测试网格不声明骨骼属性。
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD, // 与正式GLTF Mesh保留策略一致。
    )); // 句柄由Assets分配稳定测试身份。
    let count = CATALOG_WORK_PER_FRAME + 3; // 材质项占一个预算后必然跨帧。
    let primitives = (0..count)
        .map(|index| GltfPrimitive {
            index: index + 4,                  // 刻意不从零开始，防止用Vec下标冒充标签。
            parent_mesh_index: 7,              // 根数组位置也不等于真实Mesh编号。
            name: format!("Primitive{index}"), // 名称只作显示辅助。
            mesh: primitive_mesh.clone(),      // 每项只查询同一静态布局的属性表。
            material: (index % 2 == 0).then(|| material.clone()), // 偶数项显式Material0，奇数项默认材质。
            extras: None,                                         // 无primitive扩展。
            material_extras: None,                                // 无材质扩展。
        })
        .collect::<Vec<_>>(); // 测试同步创建固定小型夹具。
    let mut mesh_assets = Assets::<GltfMesh>::default(); // 真实元数据容器。
    let mesh = mesh_assets.add(GltfMesh {
        index: 7,                    // 真实Mesh编号。
        name: "多部件树".to_owned(), // 中文作者名称不影响选择身份。
        primitives,                  // 超过一帧预算的真实数组。
        extras: None,                // 无网格扩展。
    });
    let mut root = gltf(); // 最小根。
    root.materials.push(material); // 建立Material0根索引。
    root.meshes.push(mesh); // 根数组只有一个真实Mesh7。
    let mut catalog = AssetPreviewModelCatalog::new(Handle::default()); // 不需要AssetServer。
    catalog.phase = AssetPreviewCatalogPhase::Collecting; // 直接测试枚举阶段。
    assert!(!collect_catalog(&mut catalog, &root, &mesh_assets, &primitive_mesh_assets).unwrap()); // 首帧预算耗尽不能声称完成。
    assert!(catalog.choices.len() < count); // 部分结果仍只在内部草稿。
    while !collect_catalog(&mut catalog, &root, &mesh_assets, &primitive_mesh_assets).unwrap() {} // 测试夹具同步推进到完整结果。
    assert_eq!(catalog.choices.len(), count); // 固定帧预算不是产品总量上限。
    assert_eq!(
        catalog.choices[0],
        AssetPreviewPrimitiveChoice {
            id: AssetPreviewPrimitiveId {
                mesh: 7,      // 使用真实父网格编号。
                primitive: 4, // 使用真实primitive编号。
            },
            material: Some(0),        // 显式关联Material0。
            requires_skinning: false, // 静态顶点布局允许直接预览和摆放。
        }
    );
    assert_eq!(catalog.choices[1].material, None); // 省略材质保持DefaultMaterial语义。
}

fn skinned_mesh() -> Mesh {
    let mut skinned_mesh = Mesh::new(
        // 创建不需要GPU的最小蒙皮顶点布局。
        PrimitiveTopology::TriangleList, // 拓扑不参与蒙皮分类。
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD, // 保留属性供目录读取。
    ); // 初始网格尚未声明任何骨骼输入。
    skinned_mesh.insert_attribute(
        // 加入Bevy正式关节索引属性。
        Mesh::ATTRIBUTE_JOINT_INDEX, // 此属性单独不足，必须与权重联合识别。
        VertexAttributeValues::Uint16x4(vec![[0_u16, 0_u16, 0_u16, 0_u16]]), // 显式匹配Bevy关节索引格式。
    ); // 不扫描数组内容，只查询属性表。
    skinned_mesh.insert_attribute(
        // 加入Bevy正式关节权重属性。
        Mesh::ATTRIBUTE_JOINT_WEIGHT, // 与关节索引齐全时PBR选择skinned_mesh_layout。
        VertexAttributeValues::Float32x4(vec![[1.0_f32, 0.0_f32, 0.0_f32, 0.0_f32]]), // 显式匹配Bevy权重格式。
    ); // 完成截图资产同类的JOINTS与WEIGHTS组合。
    skinned_mesh
}

#[test] // 目录必须从真实顶点布局识别蒙皮primitive，供UI在生成实体前阻止选择。
fn catalog_marks_joint_weight_mesh_as_requiring_skinning() {
    let mut primitive_mesh_assets = Assets::<Mesh>::default();
    let skinned_handle = primitive_mesh_assets.add(skinned_mesh());
    let mut gltf_mesh_assets = Assets::<GltfMesh>::default(); // 建立GLTF网格元数据容器。
    let gltf_mesh = gltf_mesh_assets.add(GltfMesh {
        // Mesh0只包含当前蒙皮primitive。
        index: 0,                      // 使用正式根数组编号。
        name: "MixamoBody".to_owned(), // 作者名只用于UI识别。
        primitives: vec![GltfPrimitive {
            // 目录枚举一个真实子资产。
            index: 0,                // Primitive0正式编号。
            parent_mesh_index: 0,    // 父网格为Mesh0。
            name: "Body".to_owned(), // 名称不参与安全判定。
            mesh: skinned_handle.clone(), // 指向含关节和权重属性的真实Mesh。
            material: None,          // 默认材质不影响蒙皮能力。
            extras: None,            // 不需要GLTF扩展数据。
            material_extras: None,   // 不需要材质扩展数据。
        }], // 当前网格只有一个primitive。
        extras: None,                  // 不需要网格扩展数据。
    }); // 完成根可枚举元数据。
    let mut root = gltf(); // 建立最小GLTF根。
    root.meshes.push(gltf_mesh); // Mesh0进入正式根顺序。
    let mut catalog = AssetPreviewModelCatalog::new(Handle::default()); // 不需要磁盘AssetServer。
    catalog.phase = AssetPreviewCatalogPhase::Collecting; // 直接进入固定预算枚举阶段。

    assert!(
        // 单个primitive应在一个生产预算内完整发布。
        collect_catalog(
            // 使用与正式系统完全相同的属性分类入口。
            &mut catalog,           // 写入唯一目录草稿。
            &root,                  // 读取GLTF根顺序。
            &gltf_mesh_assets,      // 读取当前GltfMesh元数据。
            &primitive_mesh_assets, // 读取对应Mesh属性表。
        ) // 返回值只在完整枚举后为true。
        .expect("蒙皮目录枚举不应失败") // 资产均已同步放入测试容器。
    ); // 完成一次原子目录构建。
    assert_eq!(catalog.choices.len(), 1); // 仍保留蒙皮行供作者理解文件结构。
    assert!(catalog.choices[0].requires_skinning); // 关键结果：该行不能生成裸Mesh3d。

    // 同一网格移交 GPU 后，不能把无法核对布局误报为确认蒙皮。
    primitive_mesh_assets.get_mut(&skinned_handle).unwrap().take_gpu_data().unwrap();
    let mut unreadable = AssetPreviewModelCatalog::new(Handle::default());
    let error = collect_catalog(&mut unreadable, &root, &gltf_mesh_assets, &primitive_mesh_assets).unwrap_err();
    assert!(error.contains("顶点属性无法读取"));
    assert!(unreadable.choices.is_empty());
} // 测试没有实例化Scene或启动渲染器。

fn primitive_preview_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>();
    install_primitive_checks(&mut app);
    app.finish();
    app.cleanup();
    app
}

fn waiting_primitive(path: &str, load: AssetPreviewPrimitiveLoad) -> AssetPreviewState {
    let choice = load.choice;
    let mut model = AssetPreviewModelSession::new(2, Handle::default());
    model.catalog.phase = AssetPreviewCatalogPhase::Ready;
    model.catalog.choices.push(choice);
    model.target = AssetPreviewModelTarget::Primitive(choice.id);
    model.selected_primitive = Some(choice);
    model.primitive_load = Some(load);
    AssetPreviewState {
        selected_path: Some(path.into()),
        content: AssetPreviewContent::Model {
            root: Entity::PLACEHOLDER, handle: default(), phase: AssetPreviewPhase::Loading,
        },
        model: Some(model),
        ..default()
    }
}

fn static_triangle() -> Mesh {
    Mesh::new(PrimitiveTopology::TriangleList, Default::default()).with_inserted_attribute(
        Mesh::ATTRIBUTE_POSITION, vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
    )
}

#[test]
fn selected_primitive_preserves_mesh_primitive_and_material_indices() {
    use feathrise_scene_content::ScenePlacementAssetTarget;

    let mut app = primitive_preview_app();
    let path = "gltf/plant.glb";
    let choice = AssetPreviewPrimitiveChoice {
        id: AssetPreviewPrimitiveId { mesh: 6, primitive: 2 },
        material: Some(4),
        requires_skinning: false,
    };
    let server = app.world().resource::<AssetServer>();
    let mesh = server.add(static_triangle());
    let broken = server.add(Mesh::new(PrimitiveTopology::TriangleList, Default::default()));
    let material = server.add(StandardMaterial::default());
    let failed_mesh = server.add_async::<Mesh, _>(async { Err(std::io::Error::other("网格加载故障")) });
    let failed_material = server.add_async::<StandardMaterial, _>(async { Err(std::io::Error::other("材质加载故障")) });
    let request = |mesh, material| waiting_primitive(path, AssetPreviewPrimitiveLoad {
        generation: 2, choice, mesh, material, bounds: default(),
    });
    // 分别让网格和材质停在等待态，或让实网格在计算边界时失败。都不能写回旧编号。
    for (source, original, expected) in [
        (Handle::default(), material.clone(), AssetPreviewPhase::Loading),
        (mesh.clone(), Handle::default(), AssetPreviewPhase::Loading),
        (broken, material.clone(), AssetPreviewPhase::Failed),
    ] {
        app.insert_resource(request(source, original));
        assert!(app.world().resource::<AssetPreviewState>().placement_target_for(path).is_err());
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        assert!(matches!(state.content, AssetPreviewContent::Model { phase, .. } if phase == expected));
        assert!(state.placement_target_for(path).is_err());
        assert_eq!(state.placement_target_for("gltf/other.glb").unwrap(), ScenePlacementAssetTarget::Scene0);
    }
    // 由 AssetServer 发布真实异步失败。即使加载请求已释放，也不能恢复旧目录的摆放资格。
    for (source, original, failure) in [
        (failed_mesh, material.clone(), "网格加载失败"),
        (mesh.clone(), failed_material, "关联材质加载失败"),
    ] {
        app.insert_resource(request(source, original));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            let state = app.world().resource::<AssetPreviewState>();
            let reason = state.placement_target_for(path).unwrap_err();
            if state.model.as_ref().unwrap().primitive_load.is_none() {
                assert!(reason.contains(failure), "{reason}");
                break;
            }
            assert!(Instant::now() < deadline, "{failure}未回执");
            std::thread::yield_now();
        }
    }
    app.insert_resource(request(mesh.clone(), material.clone()));
    app.update();
    let state = app.world().resource::<AssetPreviewState>();
    let root = state.model.as_ref().unwrap().primitive_root.unwrap();
    assert_eq!(app.world().get::<Mesh3d>(root).unwrap().0, mesh);
    assert_eq!(app.world().get::<MeshMaterial3d<StandardMaterial>>(root).unwrap().0, material);
    assert_eq!(state.placement_target_for(path).unwrap(), ScenePlacementAssetTarget::Primitive {
        mesh: 6, primitive: 2, material: Some(4), collision: false,
    });
}

#[test]
fn in_flight_bounds_restart_on_shorter_or_same_length_mesh_replacement() {
    let mut app = primitive_preview_app();
    let path = "gltf/changing.glb";
    let count = PRIMITIVE_VERTICES_PER_FRAME + 2;
    let large = |offset: f32| {
        let mut positions = vec![[offset, 1., 2.]; count];
        positions[0] = [offset - 1., 0., 0.];
        Mesh::new(PrimitiveTopology::TriangleList, Default::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    };
    for shorter in [true, false] {
        let server = app.world().resource::<AssetServer>();
        let mesh = server.add(large(-100.));
        let other = server.add(static_triangle());
        let request = AssetPreviewPrimitiveLoad {
            generation: 2, mesh: mesh.clone(), material: server.add(StandardMaterial::default()),
            choice: AssetPreviewPrimitiveChoice {
                id: AssetPreviewPrimitiveId { mesh: 0, primitive: 1 }, material: None, requires_skinning: false,
            },
            bounds: default(),
        };
        app.insert_resource(waiting_primitive(path, request));
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        let load = state.model.as_ref().unwrap().primitive_load.as_ref().unwrap();
        assert_eq!(load.bounds.cursor, PRIMITIVE_VERTICES_PER_FRAME);
        assert_eq!(load.bounds.minimum.x, -101.);
        assert!(state.placement_target_for(path).is_err());

        // 仅替换同一 Mesh。既不重建 GLTF 目录，也不由测试主动重置扫描。
        *app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap() =
            if shorter { static_triangle() } else { large(10.) };
        app.update();
        if !shorter {
            let state = app.world().resource::<AssetPreviewState>();
            let load = state.model.as_ref().unwrap().primitive_load.as_ref().unwrap();
            assert_eq!(load.bounds.cursor, PRIMITIVE_VERTICES_PER_FRAME);
            assert_eq!(load.bounds.minimum.x, 9.);
            assert!(state.placement_target_for(path).is_err());
            // 无关网格写入和本句柄的依赖通知不能使分片反复从零开始。
            *app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&other).unwrap() = static_triangle();
            app.world_mut().write_message(AssetEvent::<Mesh>::LoadedWithDependencies { id: mesh.id() });
            app.update();
        }
        let state = app.world().resource::<AssetPreviewState>();
        let bounds = state.model_bounds.unwrap();
        let expected = if shorter { (Vec3::ZERO, Vec3::new(1., 1., 0.)) }
            else { (Vec3::new(9., 0., 0.), Vec3::new(10., 1., 2.)) };
        assert_eq!((bounds.minimum, bounds.maximum), expected);
        let root = state.model.as_ref().unwrap().primitive_root.unwrap();
        assert_eq!(aabb_extents(app.world().get::<Aabb>(root).unwrap()), expected);
        assert!(state.placement_target_for(path).is_ok());
        app.update();
        assert!(app.world().resource::<MeshAssetVersions>().content_pair(mesh.id(), mesh.id()).is_none());
    }
}

#[test]
fn mesh_change_during_material_wait_discards_only_its_cached_scene_bounds() {
    let mut app = primitive_preview_app();
    let server = app.world().resource::<AssetServer>();
    let mesh = server.add(static_triangle());
    let other = server.add(static_triangle());
    let material = server.add(StandardMaterial::default());
    app.insert_resource(waiting_primitive("gltf/cached.glb", AssetPreviewPrimitiveLoad {
        generation: 2, mesh: mesh.clone(), material: default(), bounds: default(),
        choice: AssetPreviewPrimitiveChoice {
            id: AssetPreviewPrimitiveId { mesh: 0, primitive: 0 }, material: None, requires_skinning: false,
        },
    }));
    app.update();
    let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
    let model = state.model.as_mut().unwrap();
    let old = Aabb::from_min_max(Vec3::splat(-10.), Vec3::splat(10.));
    model.local_bounds.extend([(mesh.id(), old), (other.id(), old)]);
    *app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap() = static_triangle();
    app.update();
    let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
    let model = state.model.as_mut().unwrap();
    assert!(!model.local_bounds.contains_key(&mesh.id()));
    assert!(model.local_bounds.contains_key(&other.id()));
    model.primitive_load.as_mut().unwrap().material = material;
    app.update();
    let bounds = app.world().resource::<AssetPreviewState>().model_bounds.unwrap();
    assert_eq!((bounds.minimum, bounds.maximum), (Vec3::ZERO, Vec3::new(1., 1., 0.)));
}

#[test]
fn material_sphere_return_rechecks_the_parked_mesh_after_its_asset_event() {
    for failure in ["蒙皮", "已移除"] {
        let mut app = primitive_preview_app();
        let path = "gltf/return.glb";
        let server = app.world().resource::<AssetServer>();
        let original = server.add(static_triangle());
        let temporary = server.add(static_triangle());
        let material = server.add(StandardMaterial::default());
        let choice = AssetPreviewPrimitiveChoice {
            id: AssetPreviewPrimitiveId { mesh: 0, primitive: 0 }, material: None, requires_skinning: false,
        };
        app.insert_resource(waiting_primitive(path, AssetPreviewPrimitiveLoad {
            generation: 2, choice, mesh: original.clone(), material, bounds: default(),
        }));
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        let root = state.current_model_root().unwrap();
        assert!(state.placement_target_for(path).is_ok());

        // 模拟展示球临时借用单体。只更改原 Mesh，不触发整个 GLB 目录换代。
        app.world_mut().entity_mut(root).insert(Mesh3d(temporary.clone()));
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        if failure == "蒙皮" {
            *meshes.get_mut(&original).unwrap() = skinned_mesh();
        } else {
            meshes.remove(original.id()).unwrap();
        }
        app.update();
        app.update();
        assert_eq!(app.world().get::<Mesh3d>(root).unwrap().0, temporary);

        // 等资产通知消费完再经 Update 装回原句柄。本帧没有新的网格写入供事件系统触发复验。
        app.add_systems(Update, move |mut commands: Commands| {
            commands.entity(root).insert(Mesh3d(original.clone()));
        });
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        assert!(state.placement_target_for(path).unwrap_err().contains(failure));
        assert!(state.current_model_root().is_none() && app.world().get_entity(root).is_err());
    }
}

#[test]
fn adopted_primitive_loses_placement_only_when_its_mesh_becomes_invalid() {
    let mut app = primitive_preview_app();
    let path = "gltf/current.glb";
    #[derive(Resource, Default)]
    struct Probe {
        can_place_in_update: bool,
        replace_after_input: Option<Handle<Mesh>>,
    }
    // 在真实摆放所在的 Update 阶段读取资格，并允许模拟同一帧后续系统的网格写入。
    app.init_resource::<Probe>().add_systems(Update, move |
        state: Res<AssetPreviewState>, mut probe: ResMut<Probe>, mut meshes: ResMut<Assets<Mesh>>,
    | {
        probe.can_place_in_update = state.placement_target_for(path).is_ok();
        if let Some(handle) = probe.replace_after_input.take() {
            *meshes.get_mut(&handle).unwrap() = skinned_mesh();
        }
    });
    let choice = AssetPreviewPrimitiveChoice {
        id: AssetPreviewPrimitiveId { mesh: 3, primitive: 1 }, material: None, requires_skinning: false,
    };
    for failure in ["蒙皮", "无法读取", "已移除"] {
        let server = app.world().resource::<AssetServer>();
        let mesh = server.add(static_triangle());
        let other = server.add(static_triangle());
        let material = server.add(StandardMaterial::default());
        let request = AssetPreviewPrimitiveLoad {
            generation: 2, choice, mesh: mesh.clone(), material: material.clone(),
            bounds: default(),
        };
        app.insert_resource(waiting_primitive(path, request));
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        let root = state.model.as_ref().unwrap().primitive_root.unwrap();
        let target = state.placement_target_for(path).unwrap();

        // 无关网格变成蒙皮，当前网格仍是静态，既有选择和实体要保持原样。
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        *meshes.get_mut(&other).unwrap() = skinned_mesh();
        *meshes.get_mut(&mesh).unwrap() = static_triangle();
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        assert_eq!(state.model.as_ref().unwrap().primitive_root, Some(root));
        assert_eq!(state.placement_target_for(path).unwrap(), target);
        assert!(app.world().resource::<Probe>().can_place_in_update);

        // 只写真实 Mesh 表，不发送 Gltf 或 GltfMesh 消息。
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        match failure {
            "蒙皮" => *meshes.get_mut(&mesh).unwrap() = skinned_mesh(),
            "无法读取" => { meshes.get_mut(&mesh).unwrap().take_gpu_data().unwrap(); }
            _ => { meshes.remove(mesh.id()).unwrap(); }
        }
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        assert!(!app.world().resource::<Probe>().can_place_in_update);
        assert!(state.placement_target_for(path).unwrap_err().contains(failure));
        assert!(state.model.as_ref().unwrap().primitive_root.is_none());
        assert!(state.model_bounds.is_none() && app.world().get_entity(root).is_err());
        assert_eq!(state.model.as_ref().unwrap().catalog.primitive(choice.id).unwrap().requires_skinning, failure == "蒙皮");
        if failure != "蒙皮" { continue; }

        *app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap() = static_triangle();
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        assert_eq!(state.model.as_ref().unwrap().catalog.primitive(choice.id), Some(choice));
        assert!(state.placement_target_for(path).is_err(), "恢复可选状态不等于恢复摆放资格");
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.model.as_mut().unwrap().primitive_load = Some(AssetPreviewPrimitiveLoad {
            generation: 2, choice, mesh: mesh.clone(), material, bounds: default(),
        });
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        assert_eq!(state.placement_target_for(path).unwrap(), target);
        assert_ne!(state.model.as_ref().unwrap().primitive_root, Some(root));

        // 输入之后才换代，且本帧有大量无关事件，仍应在渲染提取前撤销旧根。
        for _ in 0..=HOT_RELOAD_EVENTS_PER_FRAME {
            app.world_mut().write_message(AssetEvent::<Mesh>::Modified { id: other.id() });
        }
        app.world_mut().resource_mut::<Probe>().replace_after_input = Some(mesh.clone());
        app.update();
        assert!(app.world().resource::<Probe>().can_place_in_update);
        assert!(app.world().resource::<AssetPreviewState>().placement_target_for(path).is_err());

        // 切换到同一文件的其他静态图元后，旧图元的恢复不能覆盖新选择，也不能永久禁用旧行。
        let server = app.world().resource::<AssetServer>();
        let sibling = AssetPreviewPrimitiveChoice { id: AssetPreviewPrimitiveId { mesh: 4, primitive: 0 }, ..choice };
        let load = AssetPreviewPrimitiveLoad {
            generation: 2, choice: sibling, mesh: server.add(static_triangle()),
            material: server.add(StandardMaterial::default()), bounds: default(),
        };
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        let model = state.model.as_mut().unwrap();
        model.catalog.choices.push(sibling);
        model.target = AssetPreviewModelTarget::Primitive(sibling.id);
        model.selected_primitive = Some(sibling);
        model.primitive_load = Some(load);
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        let sibling_target = state.placement_target_for(path).unwrap();
        assert_ne!(sibling_target, target);
        *app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap() = static_triangle();
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        assert_eq!(state.placement_target_for(path).unwrap(), sibling_target);
        assert_eq!(state.model.as_ref().unwrap().catalog.primitive(choice.id), Some(choice));
    }
}

#[test]
fn late_primitive_skinning_check_revokes_only_the_current_static_placement() {
    let mut app = primitive_preview_app();
    let path = "gltf/character.glb";
    let choice = AssetPreviewPrimitiveChoice {
        id: AssetPreviewPrimitiveId { mesh: 7, primitive: 4 },
        material: Some(3),
        requires_skinning: false,
    };
    let sibling = AssetPreviewPrimitiveChoice { id: AssetPreviewPrimitiveId { mesh: 7, primitive: 1 }, ..choice };
    for (extracted, with_material) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut source = skinned_mesh();
        if extracted { source.take_gpu_data().unwrap(); }
        let server = app.world().resource::<AssetServer>();
        let mesh = server.add(source);
        // 材质始终在途时，也要立即撤销实网格已否定的静态选择。
        let material = if with_material { server.add(StandardMaterial::default()) } else { Handle::default() };
        let load = |generation| AssetPreviewPrimitiveLoad {
            generation, choice, mesh: mesh.clone(), material: material.clone(), bounds: default(),
        };
        let mut state = waiting_primitive(path, load(1));
        state.model.as_mut().unwrap().catalog.choices.insert(0, sibling);
        app.insert_resource(state);
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        let current = state.model.as_ref().unwrap();
        assert_eq!(current.selected_primitive, Some(choice));
        assert_eq!(current.catalog.primitive(choice.id), Some(choice));
        assert!(state.placement_target_for(path).is_err(), "旧代回执不能授权当前图元摆放");

        // 只有同一代实际采用的网格可以撤销目录曾经允许的静态摆放。
        app.world_mut().resource_mut::<AssetPreviewState>().model.as_mut().unwrap().primitive_load = Some(load(2));
        app.update();
        let state = app.world().resource::<AssetPreviewState>();
        let current = state.model.as_ref().unwrap();
        assert!(matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }));
        assert!(current.primitive_root.is_none() && current.primitive_load.is_none());
        assert_eq!(current.catalog.primitive(sibling.id), Some(sibling));
        let reason = state.placement_target_for(path).unwrap_err();
        if extracted {
            assert_eq!(current.selected_primitive, Some(choice));
            assert_eq!(current.catalog.primitive(choice.id), Some(choice));
            assert!(state.status.contains("顶点属性无法读取") && reason.contains("顶点属性无法读取"));
        } else {
            let skinned = AssetPreviewPrimitiveChoice { requires_skinning: true, ..choice };
            assert_eq!(current.selected_primitive, Some(skinned));
            assert_eq!(current.catalog.primitive(choice.id), Some(skinned));
            assert!(state.status.contains("蒙皮网格") && reason.contains("蒙皮"));
        }
    }
}

#[test] // 官方加载器端到端证明真实Mesh与Material索引能形成完整目录。
fn real_gltf_loader_catalog_preserves_mesh_and_material_indices() {
    let mut app = App::new(); // 无窗口、无GPU的资产加载测试应用。
    app.add_plugins((
        MinimalPlugins, // 只提供异步任务和时间等最小运行基础。
        AssetPlugin {
            file_path: concat!(
                env!("CARGO_MANIFEST_DIR"),        // 从当前crate稳定定位测试夹具。
                "/../../tests/fixtures/asset_reference"  // 不读取作者现场assets目录。
            )
            .to_owned(), // AssetPlugin需要拥有根路径字符串。
            ..default() // 沿用正式异步IO与缓存策略。
        },
        GltfPlugin::default(), // 使用项目当前Bevy版本的官方GLTF解析器与标签规则。
    ))
    .init_asset::<WorldAsset>() // Scene子资产登记与正式插件环境一致。
    .init_asset::<Mesh>() // primitive依赖类型必须可由加载器发布。
    .init_asset::<Image>() // 材质纹理依赖类型即使夹具为空也保持正式契约。
    .init_asset::<StandardMaterial>() // `/std`派生材质进入主世界Assets。
    .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>() // GLTF蒙皮依赖类型登记。
    .add_systems(Update, advance_model_catalog); // 直接推进生产固定预算目录系统。
    let root = app
        .world()
        .resource::<AssetServer>()
        .load::<Gltf>("reference.gltf"); // 夹具包含两个网格及两个各自关联材质。
    app.insert_resource(AssetPreviewState {
        model: Some(AssetPreviewModelSession::new(1, root)), // 默认Scene0会话并行建立目录。
        ..default() // 本测试不生成WorldAsset实例、相机或UI。
    });
    app.finish(); // GltfPlugin在finish阶段登记真实加载器。
    app.cleanup(); // 完成与正式App相同的插件生命周期。
    let deadline = Instant::now() + Duration::from_secs(10); // 损坏夹具应快速失败而非挂住测试。
    loop {
        app.update(); // 推进真实AssetServer与生产目录状态机一帧。
        let model = app
            .world()
            .resource::<AssetPreviewState>()
            .model
            .as_ref()
            .expect("测试模型会话必须保持存在"); // 只读当前完整阶段。
        if matches!(
            model.catalog.phase,
            AssetPreviewCatalogPhase::Ready | AssetPreviewCatalogPhase::Failed
        ) {
            break; // 只在成功或确定失败时结束真实异步轮询。
        }
        assert!(
            Instant::now() < deadline,
            "实际GLTF目录加载未完成：{}",
            model.catalog.status
        ); // 截止时保留生产诊断。
        std::thread::sleep(Duration::from_millis(1)); // 仅测试让出CPU，不进入生产帧路径。
    }
    let state = app.world().resource::<AssetPreviewState>(); // 检查一次原子发布结果。
    let catalog = &state.model.as_ref().unwrap().catalog; // 当前唯一模型目录。
    assert_eq!(
        catalog.phase,
        AssetPreviewCatalogPhase::Ready,
        "{}",
        catalog.status
    ); // 真实加载失败直接显示生产诊断。
    assert_eq!(catalog.scene_count, 1); // 夹具明确只有Scene0。
    assert_eq!(
        catalog.choices,
        vec![
            AssetPreviewPrimitiveChoice {
                id: AssetPreviewPrimitiveId {
                    mesh: 0,      // 第一真实Mesh编号。
                    primitive: 0, // 第一网格唯一primitive。
                },
                material: Some(0),        // 真实关联Material0。
                requires_skinning: false, // 夹具第一网格不包含蒙皮属性。
            },
            AssetPreviewPrimitiveChoice {
                id: AssetPreviewPrimitiveId {
                    mesh: 1,      // 第二真实Mesh编号。
                    primitive: 0, // 第二网格唯一primitive。
                },
                material: Some(1),        // 真实关联Material1，不能沿用前一项。
                requires_skinning: false, // 夹具第二网格同样是静态primitive。
            },
        ]
    ); // 候选顺序、数字标签和逐primitive材质全部来自官方加载结果。
}

#[test] // Scene0外孤立primitive按固定顶点切片完成，不在首帧遍历全部位置。
fn primitive_bounds_progresses_with_a_fixed_vertex_budget() {
    let count = PRIMITIVE_VERTICES_PER_FRAME + 3; // 强制至少两个生产预算帧。
    let positions = (0..count)
        .map(|index| [index as f32, -(index as f32), 2.0]) // 可精确断言的有限范围。
        .collect::<Vec<_>>(); // 测试内存输入。
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList, // 拓扑不影响位置边界。
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD, // 保留CPU属性供分帧读取。
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions); // 正式Float32x3位置格式。
    let choice = AssetPreviewPrimitiveChoice {
        id: AssetPreviewPrimitiveId {
            mesh: 2,      // 任意真实编号。
            primitive: 1, // 任意真实编号。
        },
        material: None,           // 边界计算与材质无关。
        requires_skinning: false, // 本用例只验证静态单体的分帧取景。
    };
    let mut load = AssetPreviewPrimitiveLoad {
        generation: 1,                                      // 有效测试代。
        choice,                                             // 完整数字身份。
        mesh: Handle::default(),                            // 纯函数不读取句柄。
        material: Handle::default(),                        // 纯函数不读取材质。
        bounds: AssetPreviewPrimitiveBoundsScan::default(), // 从首顶点开始。
    };
    assert!(
        advance_primitive_bounds(&mut load.bounds, &mesh)
            .unwrap()
            .is_none()
    ); // 第一预算不能完成超量网格。
    assert_eq!(load.bounds.cursor, PRIMITIVE_VERTICES_PER_FRAME); // 严格停在固定上限。
    let (minimum, maximum) = advance_primitive_bounds(&mut load.bounds, &mesh)
        .unwrap()
        .expect("第二预算必须完成剩余三个顶点");
    assert_eq!(minimum, Vec3::new(0.0, -((count - 1) as f32), 2.0)); // 累计下界覆盖两帧。
    assert_eq!(maximum, Vec3::new((count - 1) as f32, 0.0, 2.0)); // 累计上界覆盖两帧。
}

#[test] // 无关GltfMesh事件不能重置当前文件，相关网格换代则安全回到Scene0并保留可重扫根。
fn mesh_hot_reload_is_scoped_to_the_current_catalog() {
    let mut app = App::new(); // 纯ECS消息测试。
    app.add_message::<AssetEvent<Gltf>>() // 根事件读者所需正式消息资源。
        .add_message::<AssetEvent<GltfMesh>>() // 网格事件读者所需正式消息资源。
        .init_resource::<AssetPreviewNavigation>() // 换代重置观察状态。
        .add_systems(Update, invalidate_model_hot_reload); // 生产热更新系统。
    let scene_root = app
        .world_mut()
        .spawn((AssetPreviewModelRoot, Visibility::Inherited))
        .id(); // 已完整生成的Scene0根。
    let primitive_root = app.world_mut().spawn(AssetPreviewPrimitiveRoot).id(); // 当前显示单体。
    let root_handle = Handle::<Gltf>::from(Uuid::from_u128(1)); // 当前GLTF根稳定身份。
    let current_mesh_id = AssetId::<GltfMesh>::Uuid {
        uuid: Uuid::from_u128(2), // 当前根真实网格身份。
    };
    let unrelated_mesh_id = AssetId::<GltfMesh>::Uuid {
        uuid: Uuid::from_u128(3), // 另一GLTF的网格身份。
    };
    let choice = AssetPreviewPrimitiveChoice {
        id: AssetPreviewPrimitiveId {
            mesh: 0,      // 当前单体网格编号。
            primitive: 0, // 当前单体primitive编号。
        },
        material: None,           // 默认材质不影响热更新身份。
        requires_skinning: false, // 热更新用例保持正常静态单体语义。
    };
    let mut model = AssetPreviewModelSession::new(1, root_handle); // 当前模型会话。
    model.hot_reload_armed = true; // 本用例直接从已经完成首次加载的稳定会话开始。
    model.catalog.phase = AssetPreviewCatalogPhase::Ready; // 旧候选已公开。
    model.catalog.mesh_ids = HashSet::from([current_mesh_id]); // 只登记本根网格。
    model.target = AssetPreviewModelTarget::Primitive(choice.id); // 当前显示单体。
    model.selected_primitive = Some(choice); // 材质身份已冻结。
    model.primitive_root = Some(primitive_root); // 唯一单体实体。
    model.scene_ready = true; // Scene根仍存在，可在依赖换代后重新扫描。
    app.insert_resource(AssetPreviewState {
        selected_path: Some("models/tree.glb".to_owned()), // 当前文件路径。
        selected_tab: Some(1),
        content: AssetPreviewContent::Model {
            handle: Handle::default(),       // 本测试不读取WorldAsset。
            root: scene_root,                // 真实测试Scene根。
            phase: AssetPreviewPhase::Ready, // 单体当前可见。
        },
        model: Some(model), // 发布完整会话。
        ..default()         // 相机与RTT无关。
    });
    app.world_mut()
        .write_message(AssetEvent::<GltfMesh>::Modified {
            id: unrelated_mesh_id, // 另一文件热更。
        });
    app.update(); // 消费无关事件。
    assert_eq!(
        app.world()
            .resource::<AssetPreviewState>()
            .model
            .as_ref()
            .unwrap()
            .target,
        AssetPreviewModelTarget::Primitive(choice.id)
    ); // 当前选择不能被无关文件重置。
    assert!(app.world().get_entity(primitive_root).is_ok()); // 单体仍存在。
    app.world_mut().resource_mut::<AssetPreviewNavigation>().framed = true;
    app.world_mut()
        .write_message(AssetEvent::<GltfMesh>::Modified {
            id: current_mesh_id, // 当前文件真实网格换代。
        });
    app.update(); // 执行整代失效并应用Commands。
    let state = app.world().resource::<AssetPreviewState>(); // 检查新安全代。
    let model = state.model.as_ref().unwrap(); // 当前模型会话继续存在。
    assert_eq!(model.target, AssetPreviewModelTarget::Scene0); // 热更默认回到完整Scene0。
    assert!(!app.world().resource::<AssetPreviewNavigation>().framed, "整模不能沿用旧单体的取景");
    assert!(model.primitive_root.is_none()); // 旧单体身份已释放。
    assert!(model.scene_ready); // 纯网格换代不等待不会发生的WorldReady。
    assert_eq!(model.catalog.phase, AssetPreviewCatalogPhase::Loading); // 子资产编号重新验证。
    assert!(state.bounds_scan.is_some()); // 现有Scene实体按固定节点预算重新取景。
    assert!(matches!(
        state.content,
        AssetPreviewContent::Model {
            phase: AssetPreviewPhase::Scanning,
            ..
        }
    )); // 根保持隐藏到新边界完整采用。
    assert!(app.world().get_entity(primitive_root).is_err()); // 旧单体实体精确回收。
    assert_eq!(
        app.world().entity(scene_root).get::<Visibility>(),
        Some(&Visibility::Hidden)
    ); // 新Aabb扫描完成前Scene0不闪现。
}

#[test] // 同源GLB已被运行时预载部分标签时，首次补载Modified不得清掉刚完成的Scene0。
fn initial_modified_events_are_drained_before_hot_reload_is_armed() {
    let mut app = App::new(); // 纯ECS消息测试，不启动窗口、GPU或磁盘加载。
    app.add_message::<AssetEvent<Gltf>>() // 根初始化Modified与真实热更共用正式消息类型。
        .add_message::<AssetEvent<GltfMesh>>() // 网格标签补载也必须先建立基线。
        .init_resource::<AssetPreviewNavigation>() // 真正热更仍需验证观察状态重置。
        .add_systems(Update, invalidate_model_hot_reload); // 直接执行生产失效门。
    let scene_root = app
        .world_mut()
        .spawn((AssetPreviewModelRoot, Visibility::Inherited))
        .id(); // 模拟本帧刚收到WorldInstanceReady的完整Scene0根。
    let root_handle = Handle::<Gltf>::from(Uuid::from_u128(11)); // 当前GLTF根稳定身份。
    let current_mesh_id = AssetId::<GltfMesh>::Uuid {
        uuid: Uuid::from_u128(12), // 当前根已枚举的真实网格身份。
    };
    let choice = AssetPreviewPrimitiveChoice {
        id: AssetPreviewPrimitiveId {
            mesh: 7,      // 使用非零编号证明选择身份原样保留。
            primitive: 0, // 当前网格首primitive。
        },
        material: Some(1),        // 保留原材质身份，初始化事件不能重置选择。
        requires_skinning: false, // 本用例只验证初始化消息，不触发蒙皮限制。
    };
    let mut model = AssetPreviewModelSession::new(5, root_handle.clone()); // 首次会话尚未启用热更新。
    model.catalog.phase = AssetPreviewCatalogPhase::Ready; // 子资产目录已经原子完成。
    model.catalog.mesh_ids = HashSet::from([current_mesh_id]); // 当前文件真实网格集合。
    model.catalog.choices.push(choice); // 已公开候选不得被初始化Modified清空。
    model.target = AssetPreviewModelTarget::Primitive(choice.id); // 模拟作者已切到单体。
    model.selected_primitive = Some(choice); // 单体材质身份已经冻结。
    model.scene_ready = true; // Scene0也在同一帧刚完成实例化。
    app.insert_resource(AssetPreviewState {
        selected_path: Some("gltf/项目自有植被/灌木/开封自有灌木高模.glb".to_owned()), // 复现自有灌木同源预载资产语义。
        content: AssetPreviewContent::Model {
            handle: Handle::default(),       // 消息门不读取WorldAsset内容。
            root: scene_root,                // 当前唯一Scene0根。
            phase: AssetPreviewPhase::Ready, // 当前完整结果已经可用。
        },
        model: Some(model),       // 发布尚未建立热更新基线的首次会话。
        next_model_generation: 6, // 后续真实热更新必须得到下一代身份。
        ..default()               // 相机、灯光与RTT不参与消息时序。
    });
    app.world_mut().write_message(AssetEvent::<Gltf>::Modified {
        id: root_handle.id(), // AssetServer补齐Scene0或根标签时可能覆盖同源槽位。
    });
    app.world_mut()
        .write_message(AssetEvent::<GltfMesh>::Modified {
            id: current_mesh_id, // 已预载primitive对应元数据也可能收到初始化Modified。
        });
    app.update(); // 首帧只排空消息并原子建立后续热更新基线。
    {
        let state = app.world().resource::<AssetPreviewState>(); // 检查刚完成的Scene0没有被倒退。
        let model = state.model.as_ref().unwrap(); // 当前会话仍是原始第五代。
        assert_eq!(model.generation, 5); // 初始化事件不能伪造新代。
        assert!(model.hot_reload_armed); // 消息排空后从下一帧起监听真正修改。
        assert!(model.scene_ready); // 关键回归：不得重新等待不会再发送的Ready。
        assert_eq!(model.target, AssetPreviewModelTarget::Primitive(choice.id)); // 作者目标保持不变。
        assert_eq!(model.catalog.choices, vec![choice]); // 已完整目录保持原子可用。
    }
    app.world_mut()
        .write_message(AssetEvent::<GltfMesh>::Modified {
            id: current_mesh_id, // 基线后的同一消息是真正热更新。
        });
    app.update(); // 第二帧必须沿用正式失效重建行为。
    let state = app.world().resource::<AssetPreviewState>(); // 核对真正热更新没有被永久忽略。
    let model = state.model.as_ref().unwrap(); // 当前已采用第六代会话。
    assert_eq!(model.generation, 6); // 真正修改仍推进代号。
    assert_eq!(model.target, AssetPreviewModelTarget::Scene0); // 安全回到完整场景。
    assert!(model.scene_ready); // 纯网格换代复用现有World实例。
    assert_eq!(model.catalog.phase, AssetPreviewCatalogPhase::Loading); // 新目录重新验证编号。
}

const LIBRARY_PATH: &str = "embedded://tiles#1.glb";

// 纯资源库沿用正式 GLB 挂载、目录发布和预览轮询，不为测试虚构 Scene0。
fn load_library(app: &mut App, bytes: Vec<u8>) {
    use bevy::asset::io::embedded::EmbeddedAssetRegistry;
    use feathrise_editor_mesh_projection::test_glb;

    app.add_plugins((MinimalPlugins, AssetPlugin::default()));
    test_glb::install_model_assets(app, false);
    let path = std::path::Path::new("tiles#1.glb");
    app.world().resource::<EmbeddedAssetRegistry>().insert_asset(path.to_owned(), path, bytes);
    app.init_resource::<AssetPreviewNavigation>()
        .insert_resource(AssetPreviewState { selected_path: Some(LIBRARY_PATH.into()), ..default() })
        .add_systems(Startup, |mut commands: Commands, server: Res<AssetServer>, mut state: ResMut<AssetPreviewState>| {
            crate::mount::start(&mut commands, &server, &mut state, None, None);
        })
        .add_systems(Update, (invalidate_model_hot_reload, advance_model_catalog,
            super::super::loading::poll_asset_preview_loading).chain());
    app.finish();
    app.cleanup();

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        let preview = app.world().resource::<AssetPreviewState>();
        if preview.model.as_ref().unwrap().hot_reload_armed { break; }
        assert!(Instant::now() < deadline, "资源库目录未完成：{}", preview.status);
        std::thread::yield_now();
    }
}

fn assert_stable_library(app: &mut App) {
    use bevy::world_serialization::WorldAssetRoot;

    let world = app.world();
    let preview = world.resource_ref::<AssetPreviewState>();
    let model = preview.model.as_ref().unwrap();
    let catalog = &model.catalog;
    assert_eq!(catalog.phase, AssetPreviewCatalogPhase::Ready, "{}", catalog.status);
    let gltf = world.resource::<Assets<Gltf>>().get(&catalog.gltf).unwrap();
    assert!(gltf.scenes.is_empty() && gltf.meshes.is_empty() && catalog.choices.is_empty());
    assert!(matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }), "{}", preview.status);
    assert!(!model.scene_ready && world.get::<WorldAssetRoot>(preview.scene_root().unwrap()).is_none());

    // 热更新基线建立后，轮询同一资源库不应每帧标脏预览资源。
    let tick = preview.last_changed();
    app.update();
    assert_eq!(app.world().resource_ref::<AssetPreviewState>().last_changed(), tick);
}

#[test]
fn material_only_glb_publishes_a_stable_catalog_without_a_scene() {
    use feathrise_editor_mesh_projection::test_glb;

    let mut app = App::new();
    let bytes = test_glb::glb(r#"{"asset":{"version":"2.0"},"materials":[{"name":"青瓦"}]}"#.parse().unwrap());
    load_library(&mut app, bytes);
    let world = app.world();
    let catalog = &world.resource::<AssetPreviewState>().model.as_ref().unwrap().catalog;
    let gltf = world.resource::<Assets<Gltf>>().get(&catalog.gltf).unwrap();
    assert_eq!(catalog.material_indices.get(&gltf.materials[0].id()), Some(&0));
    assert!(world.resource::<Assets<GltfMaterial>>().contains(gltf.materials[0].id()));
    assert_stable_library(&mut app);
}

#[test]
fn texture_only_glb_needs_the_matching_document_before_publishing_a_stable_preview() {
    use feathrise_editor_animation_model::{
        data::AnimationDocument, host::AnimationHost, resources::{AnimationEditorState, Session},
    };
    use feathrise_editor_mesh_projection::test_glb;

    let bytes = test_glb::glb(r#"{
        "asset":{"version":"2.0"}, "textures":[{"source":0}],
        "images":[{"uri":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}]
    }"#.parse().unwrap());
    let host = AnimationHost { asset_root: "assets".into(), ..default() };
    let target = host.asset_root().join(LIBRARY_PATH);
    let other = host.asset_root().join("embedded://archive/tiles#1.glb");
    let mut editor = AnimationEditorState::default();
    // 同名同内容的两个文件只有路径不同。切签时不能用旧作者会话替新目录宣告纹理就绪。
    for path in [&other, &target] {
        let document = AnimationDocument::from_glb_bytes(path, bytes.clone()).unwrap();
        editor.sessions.insert(path.clone(), Session::new(document));
    }
    editor.active = Some(other);
    let mut app = App::new();
    app.insert_resource(host).insert_resource(editor);
    load_library(&mut app, bytes);
    let preview = app.world().resource::<AssetPreviewState>();
    let catalog = &preview.model.as_ref().unwrap().catalog;
    assert_eq!(catalog.phase, AssetPreviewCatalogPhase::Ready, "{}", catalog.status);
    assert!(app.world().resource::<Assets<Gltf>>().get(&catalog.gltf).unwrap().materials.is_empty());
    assert!(matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }));
    assert!(preview.status.contains("没有 Scene0"), "{}", preview.status);
    let root = preview.scene_root().unwrap();

    // 作者快照稍后就绪，复用已加载的根恢复，不重建场景或重复发布 Ready。
    app.world_mut().resource_mut::<AnimationEditorState>().active = Some(target);
    app.update();
    let preview = app.world().resource::<AssetPreviewState>();
    assert_eq!(preview.scene_root(), Some(root));
    assert!(preview.status.contains("纹理库"), "{}", preview.status);
    assert_stable_library(&mut app);
}

#[test]
fn reloaded_gltf_without_scene0_cannot_reuse_the_still_live_world() {
    use bevy::world_serialization::WorldAssetRoot;
    let (mut app, asset, _) = feathrise_editor_mesh_projection::test_glb::loaded();
    let gltf = asset.gltf().unwrap().clone();
    let original = asset.scene(app.world()).unwrap().unwrap();
    let root = app.world_mut().spawn((AssetPreviewModelRoot, Visibility::Hidden)).id();
    app.init_resource::<AssetPreviewNavigation>()
        .insert_resource(AssetPreviewState {
            selected_path: Some(gltf.path().unwrap().to_string()),
            content: AssetPreviewContent::Model { root, handle: default(), phase: AssetPreviewPhase::Loading },
            model: Some(AssetPreviewModelSession::new(1, gltf.clone())), ..default()
        })
        .add_systems(Update, (invalidate_model_hot_reload, advance_model_catalog,
            super::super::loading::poll_asset_preview_loading).chain());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.world().resource::<AssetPreviewState>().model.as_ref().unwrap().hot_reload_armed {
        app.update();
        assert!(Instant::now() < deadline, "初载目录未完成");
    }
    assert_eq!(app.world().get::<WorldAssetRoot>(root).unwrap().0, original);
    // 真实修改目录，保留原 World 的强句柄，重现文件不再列出 Scene0 时的旧实例风险。
    app.world_mut().resource_mut::<Assets<Gltf>>().get_mut(&gltf).unwrap().scenes.clear();
    app.update();
    app.update();
    let preview = app.world().resource::<AssetPreviewState>();
    assert_ne!(preview.scene_root(), Some(root));
    assert!(app.world().resource::<Assets<WorldAsset>>().contains(original.id()));
    assert!(app.world().get::<WorldAssetRoot>(preview.scene_root().unwrap()).is_none());
    assert!(matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }));
    assert!(preview.status.contains("没有 Scene0"), "{}", preview.status);
}

#[test]
fn late_gltf_metadata_event_gets_a_fresh_scene_ready_without_a_world_asset_change() {
    use bevy::world_serialization::{WorldAssetRoot, WorldSerializationPlugin};

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), WorldSerializationPlugin))
        .add_message::<AssetEvent<Gltf>>()
        .add_message::<AssetEvent<GltfMesh>>()
        .init_resource::<AssetPreviewNavigation>()
        .add_systems(Update, invalidate_model_hot_reload)
        .add_observer(super::super::model::observe_asset_preview_world_ready);
    app.finish();
    app.cleanup();

    let scene = app
        .world_mut()
        .resource_mut::<Assets<WorldAsset>>()
        .add(WorldAsset::new(World::new()));
    let old_root = app
        .world_mut()
        .spawn((
            AssetPreviewModelRoot,
            WorldAssetRoot(scene.clone()),
            Visibility::Hidden,
        ))
        .id();
    let gltf = Handle::<Gltf>::from(Uuid::from_u128(21));
    let mut model = AssetPreviewModelSession::new(1, gltf.clone());
    model.catalog.phase = AssetPreviewCatalogPhase::Ready;
    app.insert_resource(AssetPreviewState {
        selected_path: Some("models/humanoid.glb".to_owned()),
        selected_tab: Some(7),
        content: AssetPreviewContent::Model {
            handle: scene.clone(),
            root: old_root,
            phase: AssetPreviewPhase::Loading,
        },
        model: Some(model),
        next_model_generation: 2,
        ..default()
    });
    app.update();
    assert!(app.world().resource::<AssetPreviewState>().model.as_ref().unwrap().scene_ready);

    // 模拟切回已取景的文件标签，补载可能迟于首次 Ready 和视角恢复。
    app.world_mut().resource_mut::<AssetPreviewState>().render_visible = true;
    let mut navigation = app.world_mut().resource_mut::<AssetPreviewNavigation>();
    navigation.view.yaw = 1.4;
    navigation.view.pitch = 0.37;
    navigation.view.center = Vec3::new(-0.2, 1.5, 11.6);
    navigation.view.extent = 8.5;
    navigation.framed = true;
    let before = *navigation;

    // 只发布 GLTF 根元数据事件，保留 Scene0 资产原字节和句柄，不伪造第二个 Ready。
    app.world_mut().write_message(AssetEvent::<Gltf>::Modified { id: gltf.id() });
    app.update();

    let world = app.world();
    let state = world.resource::<AssetPreviewState>();
    let fresh_root = state.scene_root().unwrap();
    let model = state.model.as_ref().unwrap();
    assert_ne!(fresh_root, old_root);
    assert!(world.get_entity(old_root).is_err());
    assert_eq!(world.get::<WorldAssetRoot>(fresh_root).unwrap().id(), scene.id());
    assert_eq!(world.get::<Visibility>(fresh_root), Some(&Visibility::Hidden));
    assert!(!state.render_visible);
    assert_eq!(model.generation, 2);
    assert!(model.scene_ready);
    assert_eq!(state.bounds_scan.as_ref().map(|scan| scan.root), Some(fresh_root));
    assert_eq!(*world.resource::<AssetPreviewNavigation>(), before);

    // 等 Bevy 对 Added 后紧随的 Modified 的去重窗口结束，让同根真实重建再次发出 Ready。
    for _ in 0..4 { app.update(); }
    app.world_mut().write_message(AssetEvent::<WorldAsset>::Modified { id: scene.id() });
    app.update();
    let world = app.world();
    assert!(world.resource::<AssetPreviewState>().model.as_ref().unwrap().generation > 2);
    assert_eq!(*world.resource::<AssetPreviewNavigation>(), before);
}
