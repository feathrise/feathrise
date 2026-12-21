//! 场景仅提供活动/停放文档的有界访问和属性写入目标，不持有碰撞编辑器的目录副本。
use crate::{
    SceneEditorSystemSet,
    authoring::EditorAuthoringSession,
    ui::{
        gltf_browser::EditorGltfBrowserState,
        placement_transform::{
            self, PlacementTransformAction, SceneEditorPlacementTransformActionButton,
        },
        scene_documents::SceneDocuments,
        terrain_objects::TerrainObjectsEditorState,
    },
};
use bevy::prelude::*;
use feathrise_editor_preset_workspace::{
    collision::{Choose, CollisionStage, CollisionWork, LayerTargets, Location},
    references::ReferenceDocuments,
};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId};

pub(crate) fn install(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_collision_layers::CollisionLayersPlugin>() {
        app.add_plugins(feathrise_editor_collision_layers::CollisionLayersPlugin);
    }
    app.init_resource::<CollisionWork>()
        .init_resource::<LayerTargets>()
        .add_systems(
            Update,
            sources
                .in_set(CollisionStage::Sources)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            choose_creation
                .after(CollisionStage::Input)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            targets
                .before(CollisionStage::Selector)
                .in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(
            Update,
            bind_inspector
                .after(CollisionStage::Selector)
                .in_set(SceneEditorSystemSet::Presentation),
        );
}

fn sources(
    session: Res<EditorAuthoringSession>,
    docs: Res<SceneDocuments>,
    mut work: ResMut<CollisionWork>,
) {
    let scene = session.draft.as_ref().map(|d| &d.scene_id);
    if work.source.revision != session.revision
        || work.source.active_scene.as_ref() != scene
        || !std::sync::Arc::ptr_eq(&work.source.parked, docs.revision())
    {
        work.source.active_scene = scene.cloned();
        work.source.revision = session.revision;
        work.source.parked = docs.revision().clone();
    }
    if work.scan.is_none() {
        return;
    }
    let CollisionWork { scan, source, .. } = &mut *work;
    if let Some(scan) = scan {
        scan.result = match scan.advance(&*session, &*docs, source) {
            Ok(false) => None,
            Ok(true) => Some(Ok(())),
            Err(error) => Some(Err(error)),
        };
    }
}

fn choose_creation(
    selection: feathrise_editor_preset_workspace::collision::LayerSelection,
    mut creation: ResMut<TerrainObjectsEditorState>,
    choices: Query<(&Choose, &EditorButtonClick), Changed<EditorButtonClick>>,
) {
    for (choice, click) in &choices {
        if click.is_clicked() && choice.0 == Location::Creation && selection.available(choice.1) {
            creation.creation_layer = choice.1;
        }
    }
}

fn bind_inspector(mut commands: Commands, choices: Query<(Entity, &Choose), Added<Choose>>) {
    for (entity, choice) in &choices {
        if choice.0 == Location::Inspector {
            commands
                .entity(entity)
                .insert(SceneEditorPlacementTransformActionButton(
                    PlacementTransformAction::ChooseCollisionLayer(choice.1),
                ));
        }
    }
}

fn targets(
    catalog: Res<CollisionCatalog>,
    mut creation: ResMut<TerrainObjectsEditorState>,
    session: Res<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    mut targets: ResMut<LayerTargets>,
) {
    if catalog.layer(creation.creation_layer).is_none() {
        creation.creation_layer = CollisionLayerId::WORLD;
    }
    let selected = placement_transform::selected_target(&browser, &session).and_then(|target| {
        session
            .draft
            .as_ref()?
            .placements
            .placements
            .get(target.record_index)
    });
    let creation = creation.cuboid_collision.then_some(creation.creation_layer);
    let inspector = selected
        .filter(|record| placement_transform::cuboid::collision_state(record) == Some(true))
        .map(|record| record.collision_layer);
    if targets.creation != creation || targets.inspector != inspector {
        *targets = LayerTargets {
            creation,
            inspector,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_collision_layers::testing::{Outcome, scan_disk};
    use feathrise_editor_preset_workspace::collision::{ReferenceScope, Scan, Snapshot};
    use feathrise_scene_content::{
        ContentAuthorLock, SCENE_SCHEMA_VERSION, SceneId, ScenePlacementRecord,
    };
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneCatalogEntry};
    use serde_json::json;
    use std::fs;
    use std::sync::Arc;

    #[test]
    fn deletion_checks_parked_history_and_rejects_a_replaced_tab_between_frames() {
        use crate::authoring::EditorCommand;
        use crate::ui::scene_documents::SceneDocumentSnapshot;
        use feathrise_editor_preset_workspace::references::CHECKS_PER_FRAME;

        let mut catalog = CollisionCatalog::default();
        let layer = catalog.add("历史专用").unwrap();
        let record: ScenePlacementRecord = serde_json::from_value(json!({
            "id": "parked-history", "collision_layer": layer, "translation": [0., 0., 0.],
            "yaw_degrees": 0., "scale": [1., 1., 1.]
        }))
        .unwrap();
        let active = EditorAuthoringSession::default();
        let mut parked = EditorAuthoringSession::default();
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let scene = draft.scene_id.clone();
        // 让首次检查耗尽真实帧预算，确保替换发生在检查完所有历史之前。
        for index in 0..CHECKS_PER_FRAME {
            let mut other = record.clone();
            other.id = format!("world-{index}");
            other.collision_layer = CollisionLayerId::WORLD;
            draft.placements.placements.push(other);
        }
        parked.draft = Some(draft);
        parked
            .redo
            .push(EditorCommand::PlacementAdded(record.clone()));
        let mut before = record;
        before.id = "parked-undo".into();
        parked.undo.push(EditorCommand::PlacementAdded(before));
        let mut docs = SceneDocuments::default();
        docs.parked.insert(
            scene.clone(),
            SceneDocumentSnapshot::with_test_session(parked),
        );
        let mut source = Snapshot {
            parked: docs.revision().clone(),
            ..default()
        };
        let mut old = Scan::new(layer, ReferenceScope::Current, true, &source);
        assert!(!old.advance(&active, &docs, &source).unwrap());
        let restored = docs.parked.remove(&scene).unwrap();
        docs.parked.insert(scene, restored);
        source.parked = docs.revision().clone();
        assert!(old.advance(&active, &docs, &source).is_err());

        let mut current = Scan::new(layer, ReferenceScope::Current, false, &source);
        assert!(current.advance(&active, &docs, &source).unwrap());
        assert!(current.rows.is_empty());
        let mut delete = Scan::new(layer, ReferenceScope::Current, true, &source);
        assert!(!delete.advance(&active, &docs, &source).unwrap());
        assert!(delete.advance(&active, &docs, &source).unwrap());
        assert_eq!(delete.rows.len(), 2);
        assert!(delete.rows.iter().all(|row| row.source == "撤销历史"));
    }

    #[test]
    fn collision_reference_scope_limits_reads_but_deletion_checks_every_scene() {
        let root =
            std::env::temp_dir().join(format!("feathrise-collision-scope-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut catalog = CollisionCatalog::default();
        let layer = catalog.add("验收层").unwrap();
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let placement: ScenePlacementRecord = serde_json::from_value(json!({
            "id": "active-draft", "collision_layer": layer, "translation": [0., 0., 0.],
            "yaw_degrees": 0., "scale": [1., 1., 1.]
        }))
        .unwrap();
        let mut session = EditorAuthoringSession::default();
        let mut scenes = SceneCatalogAsset::default();
        let specs = [
            (draft.scene_id.clone(), "当前地图", "active-disk"),
            (
                SceneId::parse("MAP-collision-other").unwrap(),
                "其他地图",
                "other-disk",
            ),
        ];
        for (id, label, object) in specs {
            let entry: SceneCatalogEntry = serde_json::from_value(json!({
                "id": id, "display_name": label, "folder": format!("scenes/{id}")
            }))
            .unwrap();
            fs::create_dir_all(root.join(&entry.folder)).unwrap();
            let mut record = placement.clone();
            record.id = object.into();
            let asset = json!({"schema_version": SCENE_SCHEMA_VERSION, "scene_id": id, "placements": [record]});
            fs::write(root.join(entry.placements_path()), asset.to_string()).unwrap();
            scenes.scenes.push(entry);
        }
        fs::write(
            root.join(SCENE_CATALOG_ASSET_PATH),
            serde_json::to_vec(&scenes).unwrap(),
        )
        .unwrap();
        draft.placements.placements.push(placement);
        session.draft = Some(draft);
        let docs = SceneDocuments::default();
        let read = |scope, delete| {
            let source = Snapshot {
                active_scene: session.draft.as_ref().map(|draft| draft.scene_id.clone()),
                revision: session.revision,
                parked: docs.revision().clone(),
            };
            let mut scan = Scan::new(layer, scope, delete, &source);
            assert!(scan.advance(&session, &docs, &source).unwrap());
            scan_disk(&root, catalog.clone(), scan)
        };

        let expect_rows = |result| match result {
            Ok(Outcome::References(refs)) => refs.rows,
            _ => panic!("应返回完整引用列表"),
        };
        let held = ContentAuthorLock::acquire(&root).unwrap();
        let current = expect_rows(read(ReferenceScope::Current, false));
        let all = expect_rows(read(ReferenceScope::All, false));
        assert!(read(ReferenceScope::Current, true).is_err());
        drop(held);
        let deletion = expect_rows(read(ReferenceScope::Current, true));
        assert_eq!(current.len(), 2);
        assert!(current.iter().any(|row| {
            row.object_id.as_deref() == Some("active-draft") && row.source == "打开的草稿"
        }));
        assert!(current.iter().any(|row| {
            row.object_id.as_deref() == Some("active-disk")
                && row.source == "已保存"
                && row.scene == "当前地图"
        }));
        assert_eq!(all.len(), 3);
        assert!(all.iter().any(|row| {
            row.object_id.as_deref() == Some("other-disk") && row.scene == "其他地图"
        }));
        assert_eq!(deletion, all);

        // 只回收本测试创建的已知文件与空目录，绝不递归清理外部路径。
        for entry in &scenes.scenes {
            fs::remove_file(root.join(entry.placements_path())).unwrap();
            fs::remove_dir(root.join(&entry.folder)).unwrap();
        }
        fs::remove_file(root.join(SCENE_CATALOG_ASSET_PATH)).unwrap();
        fs::remove_dir(root.join("scenes")).unwrap();
        fs::remove_file(
            feathrise_scene_content::authoring_io::content_author_lock_path(&root).unwrap(),
        )
        .unwrap();
        fs::remove_dir(root).unwrap();
    }
}
