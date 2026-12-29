//! 由两个作者入口装配同一份场景文件事务。后台任务不访问 ECS，结果由场景核验。
mod create;
mod delete;
mod global;
mod load;
mod main_glb;
mod preflight;
mod private_roots;
mod publish;
mod rollback;
mod save;
mod scene_copy;

use bevy::prelude::*;
use feathrise_editor_scene_model::io::SceneIo;

pub struct SceneIoPlugin;

pub const SCENE_IO: SceneIo = SceneIo {
    create: create::create_scene,
    load: |request| Box::pin(load::load_scene(request)),
    read_main_scene_glb: |path, relative| Box::pin(main_glb::read_main_scene_glb(path, relative)),
    check_references: save::check_references,
    prepare_water: preflight::prepare_water_files,
    commit: save::commit,
    save_global_environment: global::save_global_environment,
    publish: publish::ASSETS,
    rollback_water: rollback::select_rollback_water_inputs,
    copy: |root, id, name, cancelled, progress| {
        scene_copy::copy_scene(root, id, name, cancelled, progress)
    },
    delete: delete::delete_scene_at,
};

impl Plugin for SceneIoPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(SCENE_IO);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    pub use crate::preflight::prepare_water_files;
    pub use crate::{
        delete::{delete_scene_at, delete_scene_with_cleanup},
        scene_copy::copy_scene,
    };
}
