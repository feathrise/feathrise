//! 实际场景会话与独立预览插件的跨库回归。算法单测随实现留在预览库。
mod author;
mod numeric_cancel;
mod placement;
mod snapshot;
mod vegetation;

use crate::authoring::{EditorAuthoringSession, terrain_documents::TerrainDocumentIdentity};
use bevy::prelude::*;
use feathrise_scene_content::*;
use std::sync::Arc;

/// 草木与高度共用正式的双地形批次，第一块为逻辑作者画布，第二块只能通过实例表读取。
fn terrain_instances(
    app: &mut App,
    map: &SceneId,
    with_instances: bool,
) -> (Vec<SceneTerrainObject>, Vec<Entity>) {
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let draft = session.draft.as_mut().unwrap();
    let template = draft.manifest.terrain_objects_for_edit()[0].clone();
    let objects: Vec<_> = ["preview-a", "preview-b"]
        .map(|id| {
            let mut object = template.clone();
            object.id = TerrainId::parse(id).unwrap();
            object.world_min = [-4.; 2];
            object.world_max = [4.; 2];
            object.terrain.kind = SceneTerrainKind::SparseClipmap;
            object.terrain.glb_path.clear();
            object.terrain.height_path = Some(format!(
                "{}/height_tiles.scene_height_manifest.json",
                object.private_folder(map)
            ));
            object.terrain.resolution = [17; 2];
            object.terrain.base_height = -8.;
            object.terrain.height_scale = 16.;
            object.terrain.collision_lods =
                default_collision_lods_for_resolution(object.terrain.resolution);
            object
        })
        .into();
    draft.manifest.terrain = SceneTerrainDescriptor::empty();
    draft.manifest.terrains = Some(objects.clone().into());
    draft.terrain_documents.active = Some(TerrainDocumentIdentity {
        manifest: objects[0].source_manifest(&draft.manifest),
        folder: objects[0].private_folder(map),
        definition: Arc::new(objects[0].clone()),
    });
    let parents = feathrise_scene::runtime_test_support::install_active_terrain_instances(
        app.world_mut(),
        map,
        if with_instances { &objects } else { &[] },
    );
    (objects, parents)
}
