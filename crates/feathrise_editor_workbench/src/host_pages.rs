//! 开始页覆盖原中央文档时临时挂起原页面，恢复前不复制任何作者状态。
use bevy::prelude::*;
use feathrise_editor_scene_model::workbench::{
    WorkbenchDocumentTabs, WorkbenchHostTabs, WorkbenchCentralPageHost, WorkbenchHostPageState,
    SceneEditorSettingsState,
};

#[derive(Component)]
struct SuspendedPage(Display);

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WorkbenchHostPageInput;

pub struct HostPagesPlugin;

impl Plugin for HostPagesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WorkbenchHostPageState>()
            .init_resource::<feathrise_editor_core::EditorTextInputGuard>()
            // 原表现系统先看到自己上一有效Display，再按真实文档更新；宿主页不保存第二份文档状态。
            .add_systems(PreUpdate, restore_native_pages)
            .add_systems(
                Update,
                native_tab_input
                    .in_set(WorkbenchHostPageInput)
                    .after(feathrise_editor_ui::update_editor_button_clicks),
            )
            .add_systems(
                PostUpdate,
                (sync_settings_state, suspend_native_pages)
                    .chain()
                    .before(bevy::ui::UiSystems::Prepare),
            );
    }
}

fn restore_native_pages(
    mut commands: Commands,
    mut pages: Query<(Entity, &mut Node, &SuspendedPage)>,
) {
    for (entity, mut node, previous) in &mut pages {
        node.display = previous.0;
        commands.entity(entity).remove::<SuspendedPage>();
    }
}

fn native_tab_input(
    clicks: Query<
        (Entity, &feathrise_editor_ui::EditorButtonClick),
        Changed<feathrise_editor_ui::EditorButtonClick>,
    >,
    parents: Query<&ChildOf>,
    tabs: Query<(), With<WorkbenchDocumentTabs>>,
    host_tabs: Query<(), With<WorkbenchHostTabs>>,
    mut state: ResMut<WorkbenchHostPageState>,
) {
    if !state.active {
        return;
    }
    for (entity, click) in &clicks {
        if !click.is_clicked() {
            continue;
        }
        let mut original = false;
        let mut host = false;
        for ancestor in parents.iter_ancestors(entity) {
            original |= tabs.contains(ancestor);
            host |= host_tabs.contains(ancestor);
        }
        if original && !host {
            state.active = false;
            state.native_tab_revision = state.native_tab_revision.wrapping_add(1);
            break;
        }
    }
}

fn sync_settings_state(
    settings: Res<SceneEditorSettingsState>,
    mut state: ResMut<WorkbenchHostPageState>,
) {
    state.settings_open = settings.open;
}

fn suspend_native_pages(
    mut commands: Commands,
    state: Res<WorkbenchHostPageState>,
    host: Query<(Entity, &ChildOf), With<WorkbenchCentralPageHost>>,
    tabs: Query<(), With<WorkbenchDocumentTabs>>,
    mut nodes: Query<(Entity, &ChildOf, &mut Node)>,
) {
    if !state.active {
        return;
    }
    for (host, parent) in &host {
        for (entity, owner, mut node) in &mut nodes {
            if owner.parent() != parent.parent() || entity == host || tabs.contains(entity) {
                continue;
            }
            if node.display != Display::None {
                commands.entity(entity).insert(SuspendedPage(node.display));
                node.display = Display::None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_page_keeps_the_original_document_entity_and_display() {
        let mut app = App::new();
        app.insert_resource(WorkbenchHostPageState {
            active: true,
            ..default()
        })
        .add_systems(PreUpdate, restore_native_pages)
        .add_systems(PostUpdate, suspend_native_pages);
        let parent = app.world_mut().spawn_empty().id();
        let original = app
            .world_mut()
            .spawn((Node::default(), ChildOf(parent)))
            .id();
        app.world_mut()
            .spawn((WorkbenchCentralPageHost, Node::default(), ChildOf(parent)));
        app.update();
        assert_eq!(
            app.world().get::<Node>(original).unwrap().display,
            Display::None
        );
        app.world_mut()
            .resource_mut::<WorkbenchHostPageState>()
            .active = false;
        app.update();
        assert_eq!(
            app.world().get::<Node>(original).unwrap().display,
            Display::Flex
        );
    }
}
