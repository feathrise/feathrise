//! 场景与文件工具共用的 GLB 源文档事务。宿主保留场景历史、文件占用与回执验证。
mod edit;
mod instance_batch;
mod pose;
mod properties;
#[cfg(any(test, feature = "test-support"))]
pub use properties::sync as sync_properties;
mod deletion;

#[cfg(any(test, feature = "test-support"))]
pub use deletion::backend as deletion_backend;

use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_scene_model::source_glbs::*;

pub struct SourceGlbPlugin;

impl Plugin for SourceGlbPlugin {
    fn build(&self, app: &mut App) {
        use feathrise_editor_core::SceneEditorSystemSet::Presentation;
        use inspector::{InspectorStage, PosePreview, PropertyView};

        app.add_systems(Update, (
            pose::preview.after(InspectorStage::Pose).run_if(resource_exists::<PosePreview>),
            properties::sync.after(InspectorStage::Properties).run_if(resource_exists::<PropertyView>),
        ).in_set(Presentation));
        app.insert_resource(instance::SourceInstanceBackend(instance_batch::advance));
        app.insert_resource(deletion::backend());
        app.insert_resource(SourceGlbBackend(|root, before, source, operation| {
            IoTaskPool::get().spawn(async move { edit::edit_async(&root, &before, source, operation).await })
        }));
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn edit(root: &std::path::Path, before: &SourceGlbEdits, source: SourceGlbTarget, operation: SourceGlbOperation)
    -> Result<Option<(SourceGlbEdits, usize)>, String>
{
    bevy::tasks::block_on(edit::edit_async(root, before, source, operation))
}
