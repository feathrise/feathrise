//! 子场景引用编辑。父场景拥有历史，插件提供引用变更、坐标索引和属性与列表回显。
use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::subscenes::{
    SceneReferenceCoordinates, SubsceneOperations, SubscenePanel, SubscenePanelPrepared,
};

mod coordinates;
mod fields;
mod panel;
mod systems;

const OPERATIONS: SubsceneOperations = SubsceneOperations {
    add: systems::add,
    rename: systems::rename,
    numeric: systems::numeric,
    freeze: coordinates::freeze,
};

#[cfg(feature = "test-support")]
pub fn operations_for_test() -> SubsceneOperations { OPERATIONS }

pub struct SubscenesPlugin;

impl Plugin for SubscenesPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(OPERATIONS)
            .init_resource::<SceneReferenceCoordinates>()
            .init_resource::<SubscenePanel>()
            .add_observer(coordinates::index_reference)
            .add_observer(coordinates::unindex_reference)
            .add_systems(Update, (fields::setup, panel::sync).chain()
                .after(SubscenePanelPrepared)
                .in_set(SceneEditorSystemSet::Presentation));
    }
}
