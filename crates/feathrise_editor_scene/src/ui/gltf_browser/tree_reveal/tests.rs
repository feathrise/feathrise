//! 场景视口跟随与树查找在两个同源摆放之间保留各自的文件行和折叠状态。

use crate::ui::gltf_browser::mounted::MountedRow;
use super::*;
use super::super::{CachedGltfAsset, EditorGltfBrowserEntry, PlacementSignature};

#[test]
fn mounted_reveal_keeps_instance_folds_and_viewport_mesh_identity() {
    let path = "gltf/角色.glb";
    let mut browser = EditorGltfBrowserState::default();
    browser.assets.insert(path.into(), CachedGltfAsset::test_file(path, serde_json::json!({
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "角色", "mesh": 0, "children": [1]}, {"name": "手腕", "mesh": 0}],
        "meshes": [{"name": "饰件", "primitives": [{}]}],
        "skins": [{"joints": [1]}]
    })));
    let file = browser.mounted_file(path).unwrap().clone();
    let object = file.index.node_row(0).unwrap();
    let joint = file.index.node_row(1).unwrap();
    let joint_mesh = file.index.scene_mesh_row(1).unwrap();
    for (slot, id) in ["甲", "乙"].into_iter().enumerate() {
        browser.placement_record_indices.insert(id.into(), slot);
        browser.placement_asset_paths.insert(id.into(), path.into());
        browser.signature.push(PlacementSignature {
            placement_id: id.into(), asset_path: path.into(), asset_target: Default::default(),
            editor: Default::default(),
        });
        let row = FileRow::at(&file, Some(id.into()), joint_mesh, &browser);
        assert!(browser.set_file_branch(&row, object, true));
        assert!(browser.set_file_branch(&row, joint, true));
        browser.entries.push(EditorGltfBrowserEntry {
            kind: EditorGltfBrowserEntryKind::FileContent(row), display_name: "饰件".into(), depth: 0, selection: None,
        });
    }
    // 两个节点挂载同一 Mesh。普通对象跟随到可写 Node，骨骼跟随到它自己的只读 Mesh 行。
    for (node, expected, writable) in [(0, object, Some(0)), (1, joint_mesh, None)] {
        let mesh = FileRow::at(&file, Some("乙".into()), file.index.scene_mesh_row(node).unwrap(), &browser);
        let picked = placement_file_row(&browser, "乙", mesh.mesh_selection(false).as_ref()).unwrap();
        assert_eq!((picked.instance.as_deref(), picked.raw, picked.author_node()), (Some("乙"), expected, writable));
    }
    let mut reveal = TreeReveal::default();
    reveal.find(None, TreeTarget::Mounted(FileRow::at(&file, Some("乙".into()), joint_mesh, &browser)));
    let request = reveal.pending.as_mut().unwrap();
    assert!(open_ancestors(&mut browser, request));
    assert!(request.ancestors.is_none());
    for (slot, id) in ["甲", "乙"].into_iter().enumerate() {
        let found = id == "乙";
        assert_eq!(browser.expanded_placements.contains(id), found);
        for raw in [object, joint] {
            assert_eq!(FileRow::at(&file, Some(id.into()), raw, &browser).collapsed, Some(!found));
        }
        // 两个行池槽位都绑定同一份 Index 的同一个行号，只有所属实例能接收定位或查找点击。
        let binding = SceneEditorGltfBrowserRow {
            slot, entry_index: Some(slot), entries_revision: browser.published_entries_revision, main_glb: None,
        };
        assert_eq!(matches_binding(&request.target, None, None, None, Some(&binding), &browser), found);
    }
}
