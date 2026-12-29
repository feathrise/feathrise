//! 有工程的两个作者入口共用这份装配顺序。无工程首页只注册自己的展示插件。
use bevy::{app::PluginGroupBuilder, prelude::*};

pub use feathrise_editor_scene::authoring_default_plugins;

/// 无工程时保留打开工程所需的文件服务与静态布局，不启动当前场景、保存队列或文档 IO。
pub struct EmptyWorkbenchPlugins;

impl PluginGroup for EmptyWorkbenchPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(feathrise_editor_documents::DocumentsEditorPlugin)
            .add(feathrise_editor_weights::WeightPanelPlugin)
            .add(feathrise_editor_rigging::RigPanelPlugin)
            .add(feathrise_editor_project_browser::ProjectBrowserPlugin)
            .add(feathrise_editor_file_manager::FileManagerPlugin)
            .add(feathrise_editor_scene_browser::SceneBrowserLayoutPlugin)
            .add(feathrise_editor_scene::workbench::EmptyWorkbenchPlugin)
    }
}

pub struct EditorAuthoringPlugins;

impl PluginGroup for EditorAuthoringPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(feathrise_editor_mesh::MeshEditorPlugin)
            .add(feathrise_editor_mesh_projection::MeshProjectionPlugin)
            .add(feathrise_editor_viewport::ViewportPlugin)
            .add(feathrise_editor_viewport_session::ViewportSessionPlugin)
            .add(feathrise_editor_selection::SelectionPlugin)
            .add(feathrise_editor_scene_tree::SceneTreePlugin)
            .add(feathrise_editor_asset_preview::AssetPreviewPlugin)
            .add(feathrise_editor_source_glb::SourceGlbPlugin)
            .add(feathrise_editor_mesh_session::MeshSessionPlugin)
            .add(feathrise_editor_rigging::RiggingPlugin)
            .add(feathrise_editor_blender::BlenderPlugin)
            .add(feathrise_editor_scene_motion::SceneMotionPlugin)
            // 让两个作者入口在场景打开前共用同一套地形、体积和植被操作。
            .add(feathrise_editor_terrain::TerrainEditorPlugin)
            .add(feathrise_editor_volume_sculpt::VolumeSculptPlugin)
            .add(feathrise_editor_vegetation::VegetationEditorPlugin)
            .add(feathrise_editor_water::WaterEditorPlugin)
            .add(feathrise_editor_building::BuildingEditorPlugin)
            .add(feathrise_editor_external_files::ExternalFilesPlugin)
            .add(feathrise_editor_audio::AudioPreviewPlugin)
            .add(feathrise_editor_thumbnails::EditorThumbnailsPlugin)
            .add(feathrise_editor_monitor::EditorMonitorPlugin)
            .add(feathrise_editor_scene_browser::SceneBrowserPlugin)
            .add(feathrise_editor_scene_io::SceneIoPlugin)
            .add(feathrise_editor_scene_history::SceneHistoryPlugin)
            .add(feathrise_editor_placement::PlacementPlugin)
            .add(feathrise_editor_subscenes::SubscenesPlugin)
            .add(feathrise_editor_boundary::BoundaryPlugin)
            .add(feathrise_editor_portals::PortalsPlugin)
            .add(feathrise_editor_environment::EnvironmentPlugin)
            .add(feathrise_editor_scene::SceneEditorPlugin)
            .add(feathrise_editor_animation::AnimationEditorPlugin)
            .add(feathrise_editor_project_save::ProjectSavePlugin)
            .add(feathrise_editor_project_browser::ProjectBrowserPlugin)
            .add(feathrise_editor_file_manager::FileManagerPlugin)
            .add(feathrise_editor_surface::SurfaceEditorPlugin)
            .add(feathrise_editor_documents::DocumentsEditorPlugin)
            .add(feathrise_editor_document_session::DocumentSessionPlugin)
            .add(feathrise_editor_project_search::ProjectSearchPlugin)
            .add(feathrise_editor_project_rules::ProjectRulesPlugin)
            .add(feathrise_editor_cinematic::CinematicPlugin)
            .add(feathrise_editor_animation_controller::AnimationControllerPlugin)
            .add(feathrise_editor_collision_layers::CollisionLayersPlugin)
            .add(feathrise_editor_weights::WeightPanelPlugin)
            .add(feathrise_editor_rigging::RigPanelPlugin)
            .add(feathrise_editor_weights::WeightEditorPlugin)
            .add(feathrise_editor_glb::GlbEditorPlugin)
    }
}

impl EditorAuthoringPlugins {
    /// 游戏作者在目录服务就绪后注册自己的挂载点，后续预设插件仍沿用同一条初始化顺序。
    pub fn with_domain(self, domain: impl Plugin) -> PluginGroupBuilder {
        self.build().add_after::<feathrise_editor_project_browser::ProjectBrowserPlugin>(domain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_project_browser::ProjectBrowserPlugin;
    use feathrise_editor_project_save::ProjectSavePlugin;
    use feathrise_editor_scene::SceneEditorPlugin;
    use feathrise_editor_surface::SurfaceEditorPlugin;

    struct DomainProbe;

    impl Plugin for DomainProbe {
        fn build(&self, app: &mut App) {
            assert!(app.is_plugin_added::<SceneEditorPlugin>());
            assert!(app.is_plugin_added::<ProjectSavePlugin>());
            assert!(app.is_plugin_added::<ProjectBrowserPlugin>());
            assert!(!app.is_plugin_added::<SurfaceEditorPlugin>());
        }
    }

    #[test]
    fn scene_plugin_can_precede_terrain_editor_plugin() {
        use feathrise_editor_terrain::TerrainEditorPlugin;

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.add_plugins(EditorAuthoringPlugins.build().disable::<TerrainEditorPlugin>());
        assert!(app.is_plugin_added::<SceneEditorPlugin>());
        assert!(!app.is_plugin_added::<TerrainEditorPlugin>());
        app.add_plugins(TerrainEditorPlugin);
        assert!(app.is_plugin_added::<TerrainEditorPlugin>());
    }

    #[test]
    fn both_hosts_use_the_same_schedule_with_an_optional_domain_after_project_services() {
        assert!(!authoring_default_plugins().enabled::<bevy::ui_widgets::MenuPlugin>());
        for with_domain in [false, true] {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, AssetPlugin::default()));
            let plugins = if with_domain {
                EditorAuthoringPlugins.with_domain(DomainProbe)
            } else {
                EditorAuthoringPlugins.build()
            };
            app.add_plugins(plugins);
            assert_eq!(app.is_plugin_added::<DomainProbe>(), with_domain);
            assert!(app.is_plugin_added::<ProjectSavePlugin>());
            assert!(app.is_plugin_added::<SurfaceEditorPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_water::WaterEditorPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_building::BuildingEditorPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_scene_browser::SceneBrowserPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_file_manager::FileManagerPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_document_session::DocumentSessionPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_viewport_session::ViewportSessionPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_selection::SelectionPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_scene_tree::SceneTreePlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_asset_preview::AssetPreviewPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_source_glb::SourceGlbPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_mesh_session::MeshSessionPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_rigging::RiggingPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_blender::BlenderPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_scene_motion::SceneMotionPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_project_search::ProjectSearchPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_project_rules::ProjectRulesPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_cinematic::CinematicPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_animation_controller::AnimationControllerPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_collision_layers::CollisionLayersPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_scene_io::SceneIoPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_scene_history::SceneHistoryPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_placement::PlacementPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_subscenes::SubscenesPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_boundary::BoundaryPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_portals::PortalsPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_environment::EnvironmentPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_terrain::TerrainEditorPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_volume_sculpt::VolumeSculptPlugin>());
            assert!(app.is_plugin_added::<feathrise_editor_vegetation::VegetationEditorPlugin>());
            // 只初始化真实系统图，避免无窗口夹具运行磁盘任务。
            app.world_mut().schedule_scope(Update, |world, schedule| {
                schedule.initialize(world).expect("插件装配后作者系统应能按依赖排序");
            });
            app.world_mut().schedule_scope(PostUpdate, |world, schedule| {
                schedule.initialize(world).expect("资产收口、画面采用与可见性传播之间不能成环");
            });
        }
    }
}
