use feathrise_scene_content::is_generated_gltf_node_name;
use super::super::entries::{advance_visible_entries_build, request_visible_entries_rebuild};
use super::super::{EditorGltfBrowserEntryKind, PlacementSignature};
use super::*;

/// 测试内完整推进分帧任务；生产代码每次Update只调用一次advance。
fn finish_entries_build(state: &mut EditorGltfBrowserState) {
    request_visible_entries_rebuild(state);
    while state.entries_build.is_some() {
        advance_visible_entries_build(state);
    }
}

#[test]
fn primitive_label_only_accepts_bevy_mesh_primitive_format() {
    assert_eq!(
        mesh_index_from_primitive_label("Mesh12/Primitive3"),
        Some(12)
    ); // 标准多primitive标签恢复父网格。
    assert_eq!(mesh_index_from_primitive_label("Mesh0/Primitive0"), Some(0)); // 零索引同样有效。
    assert_eq!(mesh_index_from_primitive_label("Mesh12"), None); // GltfMesh资产标签不能冒充Mesh3d primitive。
    assert_eq!(mesh_index_from_primitive_label("MeshA/Primitive0"), None); // 非十进制索引必须拒绝。
    assert_eq!(
        mesh_index_from_primitive_label("Mesh1/Primitive0/Extra"),
        None
    ); // 任意尾部都不是稳定Bevy标签。
}

#[test]
fn only_loader_generated_node_names_are_rejected() {
    assert!(is_generated_gltf_node_name("GltfNode0")); // loader缺名节点的首个索引。
    assert!(is_generated_gltf_node_name("GltfNode2048")); // 任意十进制索引均属于生成名。
    assert!(!is_generated_gltf_node_name("GltfNode")); // 显式同名前缀但无索引不误判。
    assert!(!is_generated_gltf_node_name("桥_GltfNode1")); // Blender正常名称包含该字样仍有效。
    assert!(!is_generated_gltf_node_name("GltfNode河岸")); // 非数字后缀不是loader规则。
}

#[test]
fn stable_reference_requires_named_nodes_named_mesh_and_mesh_index() {
    let named_path = vec!["河道".to_owned(), "水面".to_owned()]; // 两层Blender节点路径。
    assert!(stable_mesh_reference(
        &named_path,
        "WaterSurface",
        Some(2),
        true
    )); // 四项完整即可稳定引用。
    assert!(!stable_mesh_reference(&named_path, "", Some(2), true)); // 缺GltfMeshName必须无效。
    assert!(!stable_mesh_reference(
        &["GltfNode7".to_owned()],
        "WaterSurface",
        Some(2),
        true,
    )); // loader生成节点名无法跨导出稳定。
    assert!(!stable_mesh_reference(
        &named_path,
        "WaterSurface",
        None,
        true
    )); // 缺子资产索引不能猜测。
}

#[test]
fn selection_identity_ignores_reexported_mesh_index() {
    let left = EditorGltfMeshSelection {
        placement_id: "river-1".to_owned(), // 同一摆放实例内比较稳定网格身份。
        node_path: vec!["河道".to_owned(), "水面".to_owned()], // 完整Blender对象路径。
        mesh_name: "WaterSurface".to_owned(), // 显式Mesh datablock名。
        mesh_index: Some(2),                // 旧导出的非权威诊断索引。
        node_index: None,
        valid: true,                        // 初始Scene0引用完整有效。
        empty_source_folder: false,      // 当前行来自真实网格。
    };
    let mut right = left.clone(); // 只改变重导出后可能漂移的索引。
    right.mesh_index = Some(17); // Blender重导出会因其他网格增删而改变数组位置。
    assert!(same_selection_identity(&left, &right)); // 稳定路径和名称不变时仍是同一作者目标。
}

#[test]
fn placement_roots_are_collapsed_without_scene_cache_by_default() {
    let mut state = EditorGltfBrowserState {
        initialized: true,
        draft_available: true,
        signature: vec![PlacementSignature {
            editor: Default::default(),
            placement_id: "river-1".to_owned(),
            asset_path: "gltf/river.glb".to_owned(),
            asset_target: Default::default(), // 折叠根沿用可展开Scene0语义。
        }],
        source_placement_count: 1,
        ..Default::default()
    };

    finish_entries_build(&mut state);

    assert_eq!(state.entries.len(), 1); // 默认只发布实例根，不需要Scene0占位子行。
    assert!(matches!(
        state.entries[0].kind,
        EditorGltfBrowserEntryKind::Placement {
            collapsed: true,
            ..
        }
    ));
    assert!(state.assets.is_empty()); // 默认折叠状态无需任何强Scene0句柄。
    assert_eq!(state.status, "场景对象1"); // 未展开时没有外部加载需求，不显示虚假的GLB 0/0门。
    assert!(!state.entries[0].display_name.contains("加载中")); // 未请求不能误报成后台加载。
}
