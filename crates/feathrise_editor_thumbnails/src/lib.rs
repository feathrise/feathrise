//! 资产静态缩略图。固定栏、浮窗、地表纹理和植被档位共享串行相机与退役预算，分镜复用视图回执。

use bevy::{camera::visibility::VisibilitySystems, prelude::*};
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_thumbnails_model::{
    SharedDemandSet, SharedThumbnailDemand, ThumbnailCache, ThumbnailLodOwner,
    ThumbnailPresentationSet, ThumbnailWindow,
};

mod components;
mod constants;
mod demand;
mod io;
mod jobs;
mod mesh_lods;
mod presentation;
mod render;
mod resources;
mod types;

pub struct EditorThumbnailsPlugin;

impl Plugin for EditorThumbnailsPlugin {
    fn build(&self, app: &mut App) {
        install_resources(app);
        install_presentation(app);
        install_pipeline(app);
        #[cfg(feature = "validation")]
        app.insert_resource(feathrise_editor_thumbnails_model::LodProgress(mesh_lods::validation_lod_progress));
        app.init_resource::<ThumbnailLodOwner>()
            .add_systems(Update, demand::sync_demand
                .before(jobs::poll_reloaded_assets)
                .in_set(SharedDemandSet).in_set(SceneEditorSystemSet::Tasks))
            // 档位页完成文字布局和裁剪后，再给可见卡片绑定本轮完整快照。
            .add_systems(PostUpdate, mesh_lods::sync_cards
                .after(bevy::ui::UiSystems::PostLayout));
    }
}

/// 真实离屏回归只替换需求源和读回目标，使用同一相机、GPU 回执与退役调度。
fn install_pipeline(app: &mut App) {
    app.add_systems(Update, (jobs::poll_reloaded_assets, jobs::drive_jobs, jobs::retire_nodes)
            .chain().in_set(SharedDemandSet).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, jobs::advance_scene
            .after(TransformSystems::Propagate)
            .before(VisibilitySystems::VisibilityPropagate))
        .add_observer(jobs::world_ready);
    render::install(app);
}

fn install_resources(app: &mut App) {
    app.add_observer(demand::source_changed)
        .init_resource::<resources::ThumbnailState>()
        .init_resource::<ThumbnailCache>()
        .init_resource::<ThumbnailWindow>()
        .init_resource::<SharedThumbnailDemand>();
}

fn install_presentation(app: &mut App) {
    app.add_systems(Update, presentation::sync_presentation
            .in_set(ThumbnailPresentationSet).in_set(SceneEditorSystemSet::Presentation));
}

#[cfg(any(test, feature = "test-support"))]
mod fixtures;
#[cfg(test)]
mod tests;

#[cfg(feature = "test-support")]
pub mod test_support;
