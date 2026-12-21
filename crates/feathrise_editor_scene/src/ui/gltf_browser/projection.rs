//! 同一次行构建仅读取已发布的摆放结构与目录，文件夹本身仍归草稿所有。

use super::EditorGltfBrowserState;
use feathrise_editor_scene_model::tree::hierarchy::Hierarchy;
pub(super) use feathrise_editor_scene_model::tree::hierarchy::{RootProjection, RootToken};

impl EditorGltfBrowserState {
    pub(super) fn hierarchy(&self) -> Hierarchy<'_> {
        Hierarchy {
            signature: &self.signature,
            main_glb_path: self.main_glb_path.as_deref(),
            main_file: self.main_file.as_deref(),
            expanded_groups: &self.expanded_groups,
            placement_group_names: &self.placement_group_names,
            object_folders: &self.object_folders,
            placement_record_indices: &self.placement_record_indices,
            participates: crate::authoring::placement_participation::participates,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{GroupToggleSummary, PlacementSignature};
    use super::*;
    use crate::authoring::placement_folders::PlacementFolders;
    use std::sync::Arc;

    fn state(count: usize) -> EditorGltfBrowserState {
        EditorGltfBrowserState {
            placement_group_names: ["村口".into()].into(),
            signature: (0..count)
                .map(|index| PlacementSignature {
                    editor: Arc::new(feathrise_scene_content::ScenePlacementEditorMetadata {
                        name: format!("村口路灯{index}"),
                        group: "村口".into(),
                        ..Default::default()
                    }),
                    placement_id: format!("id-{index}"),
                    asset_path: "gltf/Tree.glb".into(),
                    asset_target: Default::default(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn folders_collapse_and_expand() {
        let mut state = state(3);
        let mut projection = RootProjection::default();
        assert!(projection.advance(&state.hierarchy()));
        assert!(projection.root(1).is_none());
        assert!(
            matches!(projection.root(0).unwrap(), RootToken::Group { name, collapsed: true, count: 3, first_member: Some(0), .. } if name == "村口")
        );
        state.expanded_groups.insert("村口".into());
        let mut projection = RootProjection::default();
        assert!(projection.advance(&state.hierarchy()));
        assert!(projection.root(3).is_some() && projection.root(4).is_none());
        assert!(matches!(
            projection.root(1).unwrap(),
            RootToken::Placement { index: 0, depth: 1 }
        ));
    }

    #[test]
    fn large_projection_is_bounded_and_has_no_partial_result() {
        let mut state = state(8192);
        state.expanded_groups.insert("村口".into());
        let mut projection = RootProjection::default();
        assert!(!projection.advance(&state.hierarchy()));
        assert_eq!(projection.captured_count(), 256);
        assert!(projection.root(0).is_none());
        assert!((0..100).any(|_| projection.advance(&state.hierarchy())));
        assert!(projection.root(8192).is_some() && projection.root(8193).is_none());
    }

    #[test]
    fn declared_empty_folder_stays_at_the_outer_root() {
        let mut folders = PlacementFolders::default();
        folders.insert("空的文件夹".into());
        let mut folders = Arc::new(folders);
        let mut state = EditorGltfBrowserState {
            main_glb_path: Some("scenes/test/scene.glb".into()),
            object_folders: std::sync::Arc::downgrade(&folders),
            ..Default::default()
        };
        let mut projection = RootProjection::default();
        assert!(projection.advance(&state.hierarchy()));
        assert_eq!(projection.main_glb_root_count(), 0);
        assert!(matches!(projection.root(0), Some(RootToken::Group {
            name, count: 0, first_member: None, expandable: false, ..
        }) if name == "空的文件夹"));

        let child = folders.prepare_move("新建子文件夹", Some("空的文件夹")).unwrap().unwrap();
        child.apply(&mut folders, false).unwrap();
        state.object_folders = Arc::downgrade(&folders);
        state.expanded_groups.insert("空的文件夹".into());
        let mut projection = RootProjection::default();
        assert!(projection.advance(&state.hierarchy()));
        assert!(matches!(projection.root(0), Some(RootToken::Group { count: 0, expandable: true, .. })));
        assert!(matches!(projection.root(1), Some(RootToken::Group { name, depth: 1, expandable: false, .. })
            if name == "新建子文件夹"));
    }

    #[test]
    fn nested_folders_keep_their_members_and_fold_as_a_branch() {
        let mut state = state(3);
        let first = Arc::make_mut(&mut state.signature[0].editor);
        first.hidden = true;
        first.locked = true;
        let mut folders = Arc::new(PlacementFolders::default());
        for (child, parent) in [("村口", "街区"), ("街区", "城镇")] {
            let edit = folders.prepare_move(child, Some(parent)).unwrap().unwrap();
            edit.apply(&mut folders, false).unwrap();
        }
        state.object_folders = Arc::downgrade(&folders);
        state.expanded_groups.extend(["城镇".to_owned(), "街区".to_owned()]);
        let mut projection = RootProjection::default();
        assert!(projection.advance(&state.hierarchy()));
        for (depth, expected) in ["城镇", "街区", "村口"].into_iter().enumerate() {
            assert!(matches!(projection.root(depth), Some(RootToken::Group {
                name, count: 3, first_member: Some(0), depth: actual,
                toggles: GroupToggleSummary { visible: 2, locked: 1, .. }, ..
            }) if name == expected && *actual == depth));
        }
        assert!(projection.root(3).is_none());
        state.expanded_groups.insert("村口".into());
        let mut projection = RootProjection::default();
        assert!(projection.advance(&state.hierarchy()));
        assert!(matches!(projection.root(3), Some(RootToken::Placement { index: 0, depth: 3 })));
        assert!(matches!(projection.root(5), Some(RootToken::Placement { index: 2, depth: 3 })));
    }
}
