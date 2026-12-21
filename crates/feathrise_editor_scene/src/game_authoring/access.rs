//! 作者插件按需借用当前工作台。原始对话框、布局和目录任务只由场景管理。

use crate::{
    asset_catalog::{EditorAssetCatalog, SelectedProjectAsset, request_asset_reveal},
    authoring::TerrainExternalChangeState,
    resources::{
        SceneBrowserDragState, SceneBrowserState, SceneEditorLayoutState, SceneEditorState,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_scene_model::sidebars::SceneEditorSidebarState;

/// 操作进行中也要能检查阻塞并取消原手势，不能用调度条件直接跳过取消逻辑。
#[derive(SystemParam)]
pub struct SceneInputBlockers<'w> {
    browser: Option<Res<'w, SceneBrowserState>>,
    drag: Option<Res<'w, SceneBrowserDragState>>,
    conflict: Option<Res<'w, TerrainExternalChangeState>>,
}

impl SceneInputBlockers<'_> {
    pub fn blocked(&self) -> bool {
        self.browser
            .as_deref()
            .is_some_and(SceneBrowserState::modal_open)
            || self
                .drag
                .as_deref()
                .is_some_and(SceneBrowserDragState::blocks_other_mouse)
            || self
                .conflict
                .as_deref()
                .is_some_and(TerrainExternalChangeState::modal_open)
    }
}

#[derive(SystemParam)]
pub struct InspectorVisibility<'w>(Option<Res<'w, SceneEditorLayoutState>>);

impl InspectorVisibility<'_> {
    pub fn shown(&self) -> bool {
        self.0
            .as_deref()
            .is_none_or(SceneEditorLayoutState::inspector_shown)
    }
}

/// 只在请求定位时取得可变引用。查询已保存文件或读取作者表单不能把目录标成已变化。
#[derive(SystemParam)]
pub struct AuthorAssetCatalog<'w>(ResMut<'w, EditorAssetCatalog>);

impl AuthorAssetCatalog<'_> {
    pub fn reveal(
        &mut self,
        editor: &mut SceneEditorState,
        sidebar: &mut SceneEditorSidebarState,
        path: &str,
    ) -> Result<(), String> {
        request_asset_reveal(&mut self.0, editor, sidebar, path)
    }

    pub fn saved_glb(
        &self,
        selection: &SelectedProjectAsset,
        editor: &SceneEditorState,
    ) -> Result<String, String> {
        selection.saved_glb(&self.0, editor)
    }
}

#[cfg(test)]
#[test]
fn author_input_and_inspector_follow_live_dialog_drag_conflict_and_layout() {
    use crate::types::{SceneFolderDialogMode, SceneFolderDialogState};
    use bevy::ecs::system::SystemState;
    use feathrise_scene_content::SceneId;

    let mut world = World::new();
    let mut params = SystemState::<(SceneInputBlockers, InspectorVisibility)>::new(&mut world);
    let mut read = |world: &World| {
        let (input, inspector) = params.get(world).unwrap();
        (input.blocked(), inspector.shown())
    };
    assert_eq!(read(&world), (false, true));

    world.insert_resource(SceneBrowserState {
        dialog: Some(SceneFolderDialogState {
            mode: SceneFolderDialogMode::Create,
            target_folder_id: None,
            name: String::new(),
        }),
        ..default()
    });
    assert!(read(&world).0);
    world.resource_mut::<SceneBrowserState>().dialog = None;
    world.insert_resource(SceneBrowserDragState {
        blocked: true,
        ..default()
    });
    assert!(read(&world).0);
    world.resource_mut::<SceneBrowserDragState>().blocked = false;
    world.insert_resource(SceneEditorLayoutState {
        inspector_fits: false,
        ..default()
    });
    assert_eq!(read(&world), (false, false));
    world.init_resource::<TerrainExternalChangeState>();
    world
        .resource_mut::<TerrainExternalChangeState>()
        .register_save_conflict(SceneId::parse("SCENE-access").unwrap(), [7; 32]);
    assert!(read(&world).0);
}
