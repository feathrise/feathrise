//! 作者动作读取已采用目录中的物理选择。右栏预览和仍打开的旧标签都不能冒充当前选中行。

use super::{EditorAssetCatalog, normalize_asset_reference};
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState},
    resources::SceneEditorState,
    ui::{
        asset_preview::{AnimationEditorState, weights::WeightEditor},
        file_manager::{FileWriteReservations, FixedFileSelection},
        project_browser::ProjectBrowserState,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_project_browser_model::file_operations::{FileSources, path_key};
use std::path::Path;

#[derive(SystemParam)]
pub struct SelectedProjectAsset<'w> {
    browser: Option<Res<'w, ProjectBrowserState>>,
    fixed: Option<Res<'w, FixedFileSelection>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    weights: Option<Res<'w, WeightEditor>>,
    mesh: Option<Res<'w, MeshEditState>>,
    scene: Option<Res<'w, EditorAuthoringSession>>,
    writes: Option<Res<'w, FileWriteReservations>>,
}

impl SelectedProjectAsset<'_> {
    /// 仅查询按钮按下时的行身份、现有作者会话和写入权。磁盘是否仍存在由消费文件的后台任务确认。
    pub fn saved_glb(
        &self,
        catalog: &EditorAssetCatalog,
        editor: &SceneEditorState,
    ) -> Result<String, String> {
        let select = "请在当前工程的资源目录中选择一个已保存的 GLB 文件";
        if self
            .browser
            .as_ref()
            .is_some_and(|browser| !browser.assets_visible())
            || catalog.is_loading()
            || catalog
                .feedback
                .as_ref()
                .is_some_and(|feedback| feedback.result.is_err())
            || catalog.adopted_folder.as_deref() != Some(catalog.current_folder.as_str())
        {
            return Err(select.into());
        }
        let root = match &catalog.hosted_source {
            Some((_, root)) => root.clone().ok_or(select)?,
            None => feathrise_editor_core::workspace_asset_root(),
        };
        let fixed = self.fixed.as_deref();
        if fixed.is_some_and(|f| {
            !f.asset_view
                || f.loading
                || f.directory != root.join(&catalog.current_folder)
                || f.selected.len() != 1
        }) {
            return Err(select.into());
        }
        // 右键可改选实际文件而不改侧栏。定位回执也有目录索引；两种来源都只查一行，不扫描目录。
        let entry = [fixed.and_then(|f| f.row), catalog.revealed_entry]
            .into_iter()
            .flatten()
            .filter(|(rev, _)| *rev == catalog.applied_revision)
            .filter_map(|(_, index)| catalog.entries.get(index))
            .find(|entry| {
                !entry.is_directory
                    && match fixed {
                        Some(f) => f.selected.contains(&root.join(&entry.asset_path)),
                        None => editor.selected_asset.as_deref() == Some(entry.asset_path.as_str()),
                    }
            })
            .ok_or(select)?;
        let path = normalize_asset_reference(&entry.asset_path)?;
        if path != entry.asset_path
            || !Path::new(&path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
        {
            return Err(select.into());
        }
        let source = root.join(&path);
        if let Some(reason) = self
            .writes
            .as_ref()
            .and_then(|writes| writes.write_blocker(&source))
        {
            return Err(reason.into());
        }
        let key = path_key(&source);
        if self.animation.as_ref().is_some_and(|state| {
            state.sessions.source_drafts(&source).next().is_some()
                || state.has_source_work(|p| path_key(p) == key)
        }) || self.weights.as_ref().is_some_and(|weights| {
            weights
                .protects_file_changes(&FileSources::single(source.clone(), entry.metadata.stamp))
        }) || self
            .mesh
            .as_ref()
            .and_then(|mesh| mesh.changing_file(self.scene.as_ref().and_then(|s| s.draft.as_ref())))
            .is_some_and(|p| path_key(&p) == key)
        {
            return Err("请先完成并保存当前 GLB 的模型、动画或蒙皮编辑，或取消修改".into());
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;
    use feathrise_editor_animation_model::{data::tests::test_document, resources::Session};
    use feathrise_editor_project_browser_model::EditorAssetEntry;
    use feathrise_scene_content::SceneAssetKind;

    #[test]
    fn selected_glb_requires_the_current_physical_row_and_a_saved_source() {
        let mut world = World::new();
        let root = std::path::PathBuf::from("fixture/assets");
        let path = "models/衣服.GLB";
        let mut catalog = EditorAssetCatalog {
            hosted_source: Some((7, Some(root.clone()))),
            current_folder: "models".into(),
            adopted_folder: Some("models".into()),
            requested_revision: 4,
            applied_revision: 4,
            entries: vec![EditorAssetEntry {
                asset_path: path.into(),
                display_name: "衣服.GLB".into(),
                is_directory: false,
                kind: SceneAssetKind::Scene,
                metadata: default(),
            }],
            ..default()
        };
        let mut editor = SceneEditorState {
            selected_asset: Some("models/旧预览.glb".into()),
            ..default()
        };
        let fixed = FixedFileSelection {
            asset_view: true,
            directory: root.join("models"),
            asset_folder: "models".into(),
            row: Some((4, 0)),
            selected: FileSources::single(root.join(path), default()),
            ..default()
        };
        world.insert_resource(fixed);
        let mut state = SystemState::<SelectedProjectAsset>::new(&mut world);
        let mut selected =
            |world: &mut World, catalog: &EditorAssetCatalog, editor: &SceneEditorState| {
                state.get_mut(world).unwrap().saved_glb(catalog, editor)
            };
        assert_eq!(selected(&mut world, &catalog, &editor).unwrap(), path);
        catalog.requested_revision = 5;
        assert!(selected(&mut world, &catalog, &editor).is_err());
        catalog.applied_revision = 5;
        assert!(selected(&mut world, &catalog, &editor).is_err());
        catalog.revealed_entry = Some((5, 0));
        assert_eq!(selected(&mut world, &catalog, &editor).unwrap(), path);
        editor.selected_asset = Some(path.into());
        world.resource_mut::<FixedFileSelection>().selected.clear();
        assert!(
            selected(&mut world, &catalog, &editor).is_err(),
            "清空选择后不能回退到预览"
        );
        world.remove_resource::<FixedFileSelection>();
        assert_eq!(selected(&mut world, &catalog, &editor).unwrap(), path);
        catalog.entries[0].asset_path = "models/file.png".into();
        editor.selected_asset = Some(catalog.entries[0].asset_path.clone());
        assert!(selected(&mut world, &catalog, &editor).is_err());
        catalog.entries[0].asset_path = path.into();
        editor.selected_asset = Some(path.into());
        let mut animation = AnimationEditorState::default();
        let mut draft = Session::new(test_document());
        draft.cursor += 1;
        animation.sessions.insert(root.join(path), draft);
        world.insert_resource(animation);
        assert!(
            selected(&mut world, &catalog, &editor)
                .unwrap_err()
                .contains("保存")
        );
    }
}
