//! 资产浏览器静态分区与只读选择信息；预览仍使用原唯一画布及加载链。

mod components;
#[path = "../asset_property_details.rs"]
mod details;
mod scene;
mod systems;
mod types;

pub(crate) use scene::{asset_properties_page, assets_page};
pub(in crate::ui) use scene::source_collision_lod;
pub(super) use details::install as install_details;
pub(super) use systems::standalone_model_tab;
#[cfg(feature = "validation")]
pub(in crate::ui::asset_preview) use components::{GlbInspectorGroup, GlbInspectorToggle};
pub(super) use systems::open_tree_clip;
#[cfg(feature = "validation")]
pub(crate) use details::validation_text as validation_details_text;
#[cfg(feature = "validation")]
pub(crate) use systems::{validation_glb_more_toggle, validation_item_fields, validation_object_info_toggle};

#[cfg(test)]
pub(crate) fn install_snapshot_presentation(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    app.add_systems(bevy::prelude::Update, (systems::sync_sidebar, systems::sync_local_transform).chain()
        .after(crate::ui::rows::sync_asset_rows).after(crate::ui::rows::sync_dynamic_list_layouts));
}

/// 只追加选择说明和显式复制；不改变目录、模型、文档的任务或渲染阶段。
pub(super) fn install(app: &mut bevy::prelude::App) {
    crate::ui::project_browser::install(app);
    use crate::SceneEditorSystemSet;
    use bevy::prelude::*;
    app.add_systems(
        Update,
        systems::copy_selected_path
            .after(
                crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
            )
            .in_set(SceneEditorSystemSet::Input),
    )
    .add_systems(
        Update,
        (systems::mount_item_summary, (
            systems::sync_sidebar,
            systems::sync_glb_inspector.after(crate::ui::scene_source_glb::AdoptNodeSnapshot),
            systems::sync_local_transform
                .after(crate::ui::scene_inspector::sync_scene_inspector)
                .after(crate::ui::placement_transform::sync_placement_transform_panel)
                .after(crate::ui::scene_source_glb::AdoptNodeSnapshot),
        ).chain())
            .after(crate::ui::rows::sync_asset_rows)
            .after(crate::ui::rows::sync_dynamic_list_layouts)
            .in_set(SceneEditorSystemSet::Presentation),
    );
}

#[cfg(test)]
mod tests;
