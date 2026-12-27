//! 显式Scene0网格与直接primitive摆放在中央视口中的稳定命中和选择发布。
//!
//! 【功能设计】Scene0通过Blender节点路径与网格名精确高亮、定位。
//! 直接primitive通过可视标记恢复所属placement根，支持整条记录的变换、复制和删除。

use bevy::{asset::AssetPath, ecs::system::SystemParam, world_serialization::WorldAssetRoot};
use feathrise_editor_animation_model::{surface::SurfaceIdentity, types::EmbeddedPrimitive};
use bevy::gltf::GltfMeshName; // Scene0网格最终身份使用Blender导出的Mesh datablock名称。
use bevy::prelude::*; // Entity、Query、层级组件和资产句柄。
use feathrise_scene_content::SceneId;
#[cfg(test)]
use feathrise_scene_content::ScenePlacementAssetTarget;
use feathrise_scene::{ScenePlacementGateEpoch, ScenePlacementInstance, ScenePlacementPrimitiveVisual};
use feathrise_editor_scene_queries::layer_query::{PlacementHit, PlacementStamp};

use crate::authoring::source_glbs::SourceGlbEdits;
use crate::resources::{EditorViewportSelectionState, SceneEditorState}; // 选择摆放时撤销植被单选并发布底栏状态。
use crate::ui::gltf_browser::{
    EditorGltfBrowserState, EditorGltfMeshSelection, mesh_index_from_primitive_label,
    stable_mesh_reference,
}; // Scene0命中沿用右栏唯一稳定引用格式，primitive只发布整项选择。
use crate::ui::placement_instances::{PlacementInstanceIndex, PlacementRoots};
use crate::ui::sidebars::SceneEditorSidebarState; // 命中后显式发布右侧对象属性意图。
use crate::viewport::SelectedPlacementViewportState; // 视口选择会撤回上一目标的待定位请求。

pub(super) use feathrise_editor_scene_model::selection::query::PlacementViewportHit;

/// 请求采用、候选确认均按点击时的实体直接复核，禁止按稳定 ID 重新寻找替代根。
#[derive(SystemParam)]
pub(crate) struct PickPlacements<'w, 's> {
    roots: PlacementRoots<'w, 's>,
    index: Option<Res<'w, PlacementInstanceIndex>>,
    gate: Option<Res<'w, ScenePlacementGateEpoch>>,
}

impl PickPlacements<'_, '_> {
    pub(super) fn stamp(&self) -> PlacementStamp {
        PlacementStamp {
            membership: self.index.as_ref().map(|index| index.membership_revision()),
            gate: self.gate.as_ref().map(|gate| gate.ticket()),
        }
    }

    pub(super) fn capture(&self, root: Entity, hit: PlacementViewportHit) -> Option<PlacementHit> {
        let revision = self.index.as_ref()?.root_revision(root)?;
        Some(PlacementHit { root, revision, hit })
    }

    pub(super) fn current(&self, scene: &SceneId, id: &str, hit: Option<&PlacementHit>) -> bool {
        let Some(hit) = hit else { return false; };
        self.index.as_ref().and_then(|index| index.root_revision(hit.root)) == Some(hit.revision)
            && self.roots.is_active(hit.root, scene, id)
    }
}

fn selection_label(selection: &EditorGltfMeshSelection) -> String {
    if selection.mesh_name.is_empty() && let Some(index) = selection.mesh_index {
        return format!("网格 {index}");
    }
    selection.mesh_name.clone()
}

/// 同实例的多个网格和primitive在统一列表只占一项，保留最近精确网格身份。
pub(super) fn append_placement_candidate(
    hit: PlacementHit,
    distance: f32,
    candidates: &mut Vec<super::layers::LayerCandidate>,
    hits: &mut std::collections::HashMap<String, PlacementHit>,
) -> bool {
    let (id, detail) = match &hit.hit {
        PlacementViewportHit::SceneMesh(selection) => {
            (&selection.placement_id, selection_label(selection))
        } // 真实Blender网格名称便于识别。
        PlacementViewportHit::Primitive {
            placement_id,
            target,
        } => (placement_id, target.label()), // 子资产回显实际数字目标。
    };
    if hits.contains_key(id) {
        return false; // 射线命中已按距离排序，首个命中就是该实例最近网格。
    }
    candidates.push(super::layers::LayerCandidate {
        author_index: None, // 实例不用作者图层数组下标。
        target: super::layers::LayerTarget::Placement(id.clone()), // 只按稳定实例身份轮选。
        label: format!("资产 · {id} · {detail}"), // 同源多个摆放仍能区分。
        rank: 0,            // 真实表面与水体、角色共同按距离排序。
        distance,           // 保留射线真实距离。
    });
    hits.insert(id.clone(), hit); // 场景树同步和悬停共享同次命中的精确身份。
    true
}

/// 只沿命中实体的父链寻找当前场景活动摆放根。
fn active_placement_root<'a>(
    entity: Entity, // 射线候选primitive或其后代。
    scene_id: &SceneId, // 当前草稿场景身份。
    placements: &'a PickPlacements,
    scene_primitives: &ScenePrimitives,
) -> Option<(Entity, &'a ScenePlacementInstance)> {
    std::iter::successors(Some(entity), |&child| scene_primitives.identities.parent(child))
        .find_map(|current| placements.roots.get(current).ok())
        .filter(|(root, instance)| placements.roots.is_active(*root, scene_id, instance.id()))
}

/// 文件视口和场景点击共用同一个表面身份解析器。候选只提供可见几何，不提供作者身份。
#[derive(SystemParam)]
pub(super) struct ScenePrimitives<'w, 's> {
    pub(super) identities: SurfaceIdentity<'w, 's>,
    nodes: Query<'w, 's, (&'static Name, &'static ChildOf)>,
    worlds: Query<'w, 's, &'static WorldAssetRoot>,
    meshes: Query<'w, 's, (
        Option<&'static GltfMeshName>, &'static Mesh3d, Option<&'static feathrise_scene::StaticMeshLodOriginal>,
        Has<EmbeddedPrimitive>, Has<ScenePlacementPrimitiveVisual>,
    )>,
}

impl ScenePrimitives<'_, '_> {
    fn source(&self, entity: Entity, root: Entity, scene: bool) -> Option<(Entity, Entity)> {
        let (node, original) = self.identities.original_surface(entity)?;
        if entity != original && !self.meshes.contains(entity) { return None; }
        let (name, _, _, embedded, direct) = self.meshes.get(original).ok()?;
        let allowed = if scene {
            // 无名图元须有正式来源标记。旧版有名 Scene0 也能通过同一套父级核对。
            embedded || name.is_some()
        } else {
            // 直接子网格的候选属于摆放根，不能拿另一个节点的可视标记授予选择权。
            direct && (original == entity || node == root)
        };
        allowed.then_some((node, original))
    }
}

/// 判断一个可绘制Mesh是否属于当前场景允许射线命中的显式摆放形态。
pub(super) fn is_placement_mesh_candidate(
    entity: Entity, // MeshRayCast正在过滤的可绘制实体。
    scene_id: &SceneId, // 只允许当前草稿场景的活动根。
    placements: &PickPlacements,
    scene_primitives: &ScenePrimitives,
) -> bool {
    let Some((root, instance)) = active_placement_root(entity, scene_id, placements, scene_primitives) else {
        return false; // 非placement、跨场景、隐藏候选和退役实体都不能进入几何求交。
    };
    scene_primitives.source(entity, root, instance.asset_target().is_scene0()).is_some()
}

/// 把命中Scene0 primitive恢复成与右侧场景树相同的稳定网格选择。
fn scene_mesh_selection_from_hit(
    (mut current, source): (Entity, Entity), // 真实对象和原图元，临时组不进入作者路径。
    root: Entity,               // 已复核属于当前场景的活动placement根。
    browser: &EditorGltfBrowserState,
    edits: &SourceGlbEdits,
    instance: &ScenePlacementInstance,
    scene_primitives: &ScenePrimitives,
) -> Option<EditorGltfMeshSelection> {
    let (mesh_name, mesh, original, ..) = scene_primitives.meshes.get(source).ok()?;
    let node_index = scene_primitives.identities.node_index(current);
    let mut reversed = Vec::new(); // 父链先得到对象到场景根的逆序路径。
    let mut path_names_valid = true;
    while current != root {
        let Ok((name, parent)) = scene_primitives.nodes.get(current) else {
            path_names_valid = false; // 缺少显式Name的节点不能成为可持久引用。
            break;
        };
        let parent_entity = parent.parent(); // 每次父链推进只消费一个有界节点。
        if parent_entity == root {
            // Bevy Scene0 壳的生成名不进入作者路径。
            break;
        }
        reversed.push(name.as_str().to_owned());
        current = parent_entity; // 下一次继续向Scene0壳恢复。
    }
    reversed.reverse(); // 与浏览器Scene0 DFS发布的根到对象顺序一致。
    let mesh_name = mesh_name.map_or_else(String::new, |name| name.0.to_string());
    // 真实原图元和 LOD 先取 GLB 子资产标签。草稿句柄可能没有路径，也可能只有文件路径。
    let mesh_path = original.map_or(&mesh.0, |source| &source.mesh).path();
    let mesh_index = match mesh_path.and_then(|path| path.label()) {
        Some(label) => mesh_index_from_primitive_label(label),
        None if path_names_valid => node_index.and_then(|node| {
            // 纯内存网格没有路径。有路径时核对实际加载的 World，冻结副本的路径可以不同于作者路径。
            if let Some(path) = mesh_path {
                let same_file = match scene_primitives.worlds.get(root).ok().and_then(|world| world.0.path()) {
                    Some(world) => &world.without_label() == path,
                    None => AssetPath::try_parse(instance.asset_path()).is_ok_and(|source| &source == path),
                };
                if !same_file { return None; }
            }
            browser.mounted_mesh_index(edits, instance.asset_path(), node, &reversed, &mesh_name)
        }),
        None => None,
    };
    let valid = stable_mesh_reference(&reversed, &mesh_name, mesh_index, path_names_valid); // 与右栏行发布使用唯一校验口径。
    Some(EditorGltfMeshSelection {
        placement_id: instance.id().to_owned(), // 活动根私有稳定ID是整实例选择权威。
        node_path: reversed, // 精确覆盖使用完整Blender对象路径。
        mesh_name,                     // 同对象多primitive共享该稳定Mesh名。
        mesh_index,                    // 仅供当前导出诊断，不参与最终运行时匹配。
        node_index,                    // 与场景树一致，源动画指向此父节点而不是 primitive 句柄。
        valid,                         // 无效引用仍允许选中整实例并显示明确诊断。
        empty_source_folder: false,
    })
}

/// 把最近几何命中映射成Scene0精确网格或直接primitive整项选择。
pub(super) fn placement_hit_from_entity(
    entity: Entity,             // MeshRayCast返回的最近可选实体。
    scene_id: &SceneId,             // 当前草稿场景身份。
    browser: &EditorGltfBrowserState,
    edits: &SourceGlbEdits,
    placements: &PickPlacements,
    scene_primitives: &ScenePrimitives,
) -> Option<PlacementHit> {
    let (root, instance) = active_placement_root(entity, scene_id, placements, scene_primitives)?;
    let target = instance.asset_target();
    let source = scene_primitives.source(entity, root, target.is_scene0())?;
    let hit = if target.is_scene0() {
        PlacementViewportHit::SceneMesh(scene_mesh_selection_from_hit(
            source, root, browser, edits, instance, scene_primitives,
        )?)
    } else {
        PlacementViewportHit::Primitive { placement_id: instance.id().to_owned(), target }
    };
    placements.capture(root, hit)
}

/// 选中视口命中的显式摆放；Scene0保留网格能力，primitive只发布完整记录身份。
pub(super) fn select_placement_hit(
    hit: PlacementViewportHit, // 已通过活动根和目标形态双重校验的命中。
    editor: &mut SceneEditorState,
    browser: &mut EditorGltfBrowserState,
    selected_viewport: &mut SelectedPlacementViewportState,
    viewport_selection: &mut EditorViewportSelectionState,
    sidebars: &mut SceneEditorSidebarState,
) {
    selected_viewport.clear_click_sequence(); // 视口选中接管当前目标，使旧的列表定位取消。
    viewport_selection.clear_vegetation_selection(); // 场景对象选择立即撤销“查看”模式整层密度覆盖。
    sidebars.reveal_scene_properties(); // 作者无需再手动切回右侧场景页核对选择。
    match hit {
        PlacementViewportHit::Primitive {
            placement_id,
            target,
        } => {
            let valid = browser.select_primitive_placement_from_viewport(placement_id.clone()); // 同帧发布整条记录并清除旧部件选择。
            editor.status = if valid {
                format!(
                    "已从视口选中子资产：{} / {}；可变换、复制或删除",
                    placement_id,
                    target.label(),
                ) // 明确说明本次只选择完整placement根。
            } else {
                format!("子资产摆放“{placement_id}”的ID重复，不能稳定编辑") // 重复ID绝不任选一条作者记录。
            };
        }
        PlacementViewportHit::SceneMesh(selection) => {
            let valid = browser.select_mesh_from_viewport(selection); // 同帧发布整实例和精确网格身份，保留树的展开状态。
            let Some(selection) = browser.selection.as_ref() else {
                return; // 上方方法保证存在，防御后续重构中的提前清理。
            };
            if !valid && browser.unnamed_mesh(selection).is_none() {
                editor.status = format!(
                    "已从视口选中摆放“{}”，但命中网格缺少可持久稳定身份",
                    selection.placement_id,
        ); // 整实例属性仍可用，精确覆盖失败关闭。
                return;
            }
            editor.status = format!(
                "已从视口选中对象：{} / {} / {}",
                selection.placement_id,
                selection.node_path.join("/"),
                selection_label(selection),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use feathrise_editor_animation_model::surface::{CandidateSource, NodeSurfaceCandidate};
    use bevy::asset::AssetPlugin;
    use bevy::ecs::system::SystemState; // 直接以生产Query组合验证父链和专用标记。
    use feathrise_scene_content::{ScenePlacementHeightMode, ScenePlacementRecord}; // 构造完整primitive作者记录。

    use super::*; // 回归锁定直接primitive不会依赖GltfMeshName或Scene0节点路径。

    #[test]
    fn wrapped_and_recovered_surfaces_pick_the_original_scene_node() {
        use feathrise_editor_animation_model::types::EmbeddedNodeIndex;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::world_serialization::WorldSerializationPlugin))
            .init_asset::<Mesh>()
            .init_resource::<PlacementInstanceIndex>()
            .add_observer(crate::ui::placement_instances::observe_placement_world_inserted)
            .add_observer(crate::ui::placement_instances::register_placement_instance_root);
        let scene = SceneId::parse("MAP-wrapped").unwrap();
        let record = crate::viewport::placement_move::interaction_tests::record();
        let root = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record)).id();
        let shell = app.world_mut().spawn((Name::new("Scene0"), ChildOf(root))).id();
        let node = app.world_mut().spawn((Name::new("叶片"), EmbeddedNodeIndex(0), ChildOf(shell))).id();
        let mesh = app.world().resource::<AssetServer>().load::<Mesh>("gltf/test.glb#Mesh1/Primitive0");
        let original = app.world_mut().spawn((GltfMeshName("叶片网格".into()), Mesh3d(mesh),
            EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(node))).id();
        let mut surfaces = crate::ui::mesh_projection::NodeSurfaces::begin(app.world_mut(), node).unwrap();
        assert!(surfaces.wrap_step(app.world_mut()).unwrap());
        assert_ne!(app.world().get::<ChildOf>(original).unwrap().parent(), node);
        let preview = app.world_mut().spawn((NodeSurfaceCandidate { node }, ChildOf(node))).id();
        let copy = app.world_mut().spawn((Mesh3d::default(), ChildOf(preview),
            CandidateSource { group: preview, original })).id();
        let mut browser = EditorGltfBrowserState::default();
        browser.load_test_file(std::path::Path::new(""), &record.asset_path, serde_json::json!({
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "叶片", "mesh": 1}],
            "meshes": [{"name": "其他", "primitives": [{}]}, {"name": "叶片网格", "primitives": [{}]}]
        }));
        let mut queries = SystemState::<(PickPlacements, ScenePrimitives)>::new(app.world_mut());
        let mut pick = |world: &World, entity| {
            let (roots, meshes) = queries.get(world).unwrap();
            let allowed = is_placement_mesh_candidate(entity, &scene, &roots, &meshes);
            let hit = placement_hit_from_entity(entity, &scene, &browser, &SourceGlbEdits::default(), &roots, &meshes);
            assert_eq!(allowed, hit.is_some());
            let PlacementViewportHit::SceneMesh(selection) = hit?.hit else { panic!() };
            Some(selection)
        };
        let selected = pick(app.world(), original).unwrap();
        assert_eq!(selected.node_path, ["叶片"]);
        assert_eq!(selected.node_index, Some(0));
        assert_eq!(selected.mesh_index, Some(1));
        assert!(selected.valid);
        assert_eq!(pick(app.world(), copy).as_ref(), Some(&selected));
        // 同源草稿交接会把无标签网格写回原图元。复用目录中的已核实编号，不能猜一个编号。
        app.world_mut().entity_mut(original).insert(Mesh3d::default());
        assert_eq!(pick(app.world(), copy).as_ref(), Some(&selected));
        let bare = app.world().resource::<AssetServer>().load::<Mesh>(record.asset_path.clone());
        app.world_mut().entity_mut(original).insert(Mesh3d(bare));
        assert_eq!(pick(app.world(), copy).as_ref(), Some(&selected));
        // 同名节点不能借用另一个文件的裸句柄。绑定此冻结副本后沿原作者路径查目录。
        let server = app.world().resource::<AssetServer>();
        let replacement = server.load::<Mesh>("gltf/frozen.glb");
        let world = WorldAssetRoot(server.load("gltf/frozen.glb#Scene0"));
        app.world_mut().entity_mut(original).insert(Mesh3d(replacement));
        assert!(pick(app.world(), copy).unwrap().mesh_index.is_none());
        app.world_mut().entity_mut(root).insert(world);
        assert_eq!(pick(app.world(), copy).as_ref(), Some(&selected));
        app.world_mut().entity_mut(node).insert(Name::new("其他对象"));
        assert!(pick(app.world(), copy).unwrap().mesh_index.is_none());
        app.world_mut().entity_mut(node).insert(Name::new("叶片"));
        app.world_mut().entity_mut(preview).insert(ChildOf(shell));
        assert!(pick(app.world(), copy).is_none());
        while !surfaces.unwrap_step(app.world_mut()) {}
        assert_eq!(app.world().get::<ChildOf>(original).unwrap().parent(), node);
        let recovered = pick(app.world(), original).unwrap();
        assert_eq!(recovered, selected);
        assert!(browser.select_mesh_from_viewport(recovered));
        assert_eq!(browser.transform_source_node(), Some(&selected));
    }

    #[test]
    fn overlapping_instances_keep_nearest_mesh_per_stable_id() {
        let captured = |hit| PlacementHit { root: Entity::PLACEHOLDER, revision: 1, hit };
        let scene_hit = |id: &str, name: &str| {
            captured(PlacementViewportHit::SceneMesh(EditorGltfMeshSelection {
                placement_id: id.to_owned(),      // 同源资产的不同摆放使用不同稳定ID。
                node_path: vec![name.to_owned()], // 两个真实网格提供可区别的命中身份。
                mesh_name: name.to_owned(),       // 最靠近相机的网格必须留给场景树。
                mesh_index: Some(0),              // 测试不依赖运行时资产加载。
                node_index: None,
                valid: true,                      // 明确合法稳定引用。
                empty_source_folder: false,
            }))
        };
        let mut candidates = Vec::new(); // 与生产点击收集使用相同容器。
        let mut hits = std::collections::HashMap::new(); // 精确网格按实例索引。
        append_placement_candidate(
            scene_hit("tree-1", "leaves"),
            1.0,
            &mut candidates,
            &mut hits,
        ); // 最近primitive先到。
        append_placement_candidate(
            scene_hit("tree-1", "trunk"),
            2.0,
            &mut candidates,
            &mut hits,
        ); // 同根第二网格不能新增一项。
        append_placement_candidate(
            scene_hit("tree-2", "leaves"),
            3.0,
            &mut candidates,
            &mut hits,
        ); // 后方不同实例也必须保留。
        assert_eq!(candidates.len(), 2); // 重叠两实例不退化为只选最近对象。
        assert_eq!(
            candidates[0].target,
            super::super::layers::LayerTarget::Placement("tree-1".to_owned())
        ); // 列表以实例身份选择。
        assert_eq!(candidates[1].distance, 3.0); // 统一排序保留第二实例真实距离。
        let mut state = super::super::layers::LayerCandidateState::default(); // 验证显示侧借用同份网格引用。
        state.placement_hits = hits; // 与完整结果一同发布。
        assert_eq!(
            state.placement_mesh_selection("tree-1").unwrap().mesh_name,
            "leaves"
        ); // 去重必须保留最近网格。
        state.placement_hits.insert(
            "part".to_owned(),
            captured(PlacementViewportHit::Primitive {
                placement_id: "part".to_owned(), // 独立子资产仍是可选实例。
                target: ScenePlacementAssetTarget::Primitive {
                    mesh: 0,
                    primitive: 0,
                    material: None,
                    collision: false,
                }, // 不具备Scene0稳定节点。
            }),
        );
        assert!(state.placement_mesh_selection("part").is_none()); // 子资产不得伪造部件身份。
    }

    #[test]
    fn direct_primitive_hit_selects_complete_placement_root_without_scene_identity() {
        let mut app = App::new(); // 独立ECS世界足以复现作者预览与正式根形态。
        app.init_resource::<PlacementInstanceIndex>()
            .init_resource::<ScenePlacementGateEpoch>()
            .add_observer(crate::ui::placement_instances::register_placement_instance_root);
        let scene_id = SceneId::parse("MAP-direct-primitive-hit").expect("测试场景ID合法"); // 稳定场景身份。
        let record = ScenePlacementRecord {
            collision_layer: Default::default(), mesh_lod: None,
            terrain_binding: None,
            editor: Default::default(),
            terrain_patch: None,
            id: "plant-part-1".to_owned(), // 视口最终必须恢复该完整记录ID。
            asset_path: "gltf/plant.glb".to_owned(), // 来源路径不参与直接命中判定。
            asset_target: ScenePlacementAssetTarget::Primitive {
                mesh: 6,           // 与截图中的独立Mesh目标一致。
                primitive: 0,      // 当前GLB每个Mesh只有第零primitive。
                material: Some(2),
                collision: false,
            },
            building_preset_id: None, // 直接 primitive 选择夹具是普通资产。
            courtyard: None,          // 独立摆放记录不属于任何院落副本。
            translation: [0.0, 0.0, 0.0], // 本测试不检查空间变换。
            height_mode: ScenePlacementHeightMode::FixedHeight, // 保持完整合法作者记录。
            terrain_offset: 0.0,      // 固定高度忽略离地偏移。
            yaw_degrees: 0.0,         // 本测试不检查旋转。
            scale: [1.0, 1.0, 1.0],   // 使用单位缩放。
        };
        let root = app
            .world_mut()
            .spawn(ScenePlacementInstance::new(&scene_id, &record))
            .id(); // 作者预览根立即处于可选择活动态。
        let child = app
            .world_mut()
            .spawn((
                ScenePlacementPrimitiveVisual, // 生产侧唯一直接子资产命中身份。
                Mesh3d::default(),           // MeshRayCast候选形态必须真实携带Mesh3d。
                ChildOf(root),               // 稳定记录身份只从祖先根读取。
            ))
            .id();
        let group = app.world_mut().spawn((NodeSurfaceCandidate { node: root }, ChildOf(root))).id();
        let copy = app.world_mut().spawn((Mesh3d::default(), CandidateSource { group, original: child }, ChildOf(group))).id();
        let mut query_state = SystemState::<(PickPlacements, ScenePrimitives)>::new(app.world_mut());
        let world = app.world();
        let (roots, meshes) = query_state.get(world).unwrap();
        for entity in [child, copy] {
            assert!(is_placement_mesh_candidate(entity, &scene_id, &roots, &meshes));
            let hit = placement_hit_from_entity(
                entity, &scene_id, &EditorGltfBrowserState::default(), &SourceGlbEdits::default(), &roots, &meshes,
            ).expect("活动直接图元及其可见替身都应恢复整条摆放记录");
            assert_eq!(hit.root, root);
            assert!(roots.current(&scene_id, &record.id, Some(&hit)));
            assert!(matches!(hit.hit, PlacementViewportHit::Primitive { placement_id, target }
                if placement_id == record.id && target == record.asset_target));
        }
        app.world_mut().entity_mut(child).remove::<ScenePlacementPrimitiveVisual>();
        let (roots, meshes) = query_state.get(app.world()).unwrap();
        assert!(!is_placement_mesh_candidate(copy, &scene_id, &roots, &meshes));
    }
}
