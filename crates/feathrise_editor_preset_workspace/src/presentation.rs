//! 标签增量刷新与正文换代独立。输入或拖动尚未提交时不拆除持焦点的正文。
use crate::PresetWorkspaceScenePage;
use bevy::{ecs::system::SystemParam, input_focus::InputFocus, prelude::*};
use feathrise_editor_core::{
    EditorTextInput, FONT_PATH, PresetWorkspaceDynamicRoot, PresetWorkspaceState,
    PresetWorkspaceTab, WorkspaceDomainState, editor_font,
};
use feathrise_editor_domain_api::mounts::{PresetWorkspaceEditorHost, PresetWorkspaceTabHost};
use feathrise_editor_thumbnails_model::PresetWorkspaceEditorPage;
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub,
    workspace_tabs::{TabList, TabWriter},
};

#[derive(Default)]
struct WorkspaceUiCache {
    revision: Option<(Entity, u64)>,
    tab_revision: Option<(Entity, u64, (u64, bool))>,
    tabs: TabList,
    active_tab: Option<PresetWorkspaceTab>,
}

/// 场景、各类预设、原生文件和应用作者都只使用这一组页面与挂载点。
#[derive(SystemParam)]
pub struct PresetWorkspace<'w, 's> {
    server: Res<'w, AssetServer>,
    workspace: Res<'w, PresetWorkspaceState>,
    domains: ResMut<'w, WorkspaceDomainState>,
    cache: Local<'s, WorkspaceUiCache>,
    focus: Res<'w, InputFocus>,
    parents: Query<'w, 's, &'static ChildOf>,
    text_inputs: Query<'w, 's, (), With<EditorTextInput>>,
    numeric: Option<Res<'w, ActiveNumericInput>>,
    scrub: Option<Res<'w, ActiveNumericInputScrub>>,
    scene_pages: Query<
        'w,
        's,
        &'static mut Node,
        (
            With<PresetWorkspaceScenePage>,
            Without<PresetWorkspaceEditorPage>,
        ),
    >,
    editor_pages: Query<
        'w,
        's,
        &'static mut Node,
        (
            With<PresetWorkspaceEditorPage>,
            Without<PresetWorkspaceScenePage>,
        ),
    >,
    tab_hosts: Query<'w, 's, Entity, With<PresetWorkspaceTabHost>>,
    editor_hosts: Query<'w, 's, Entity, With<PresetWorkspaceEditorHost>>,
    dynamic_roots: Query<'w, 's, Entity, With<PresetWorkspaceDynamicRoot>>,
}

impl PresetWorkspace<'_, '_> {
    /// 只有实际换页、宿主重建或修订到达才请求领域装配正文。先停放复用的预览面板，再释放旧表单。
    pub fn sync(
        &mut self,
        commands: &mut Commands,
        scene_ready: bool,
        editing_model: bool,
        water_revision: (u64, bool),
        write_tabs: impl FnOnce(&mut TabWriter, PresetWorkspaceTab),
        park: impl FnOnce(&mut Commands),
    ) -> Option<(PresetWorkspaceTab, Entity, Handle<Font>)> {
        let active = self.workspace.active_tab;
        let revision = self.workspace.ui_revision;
        let scene_active = active == PresetWorkspaceTab::Scene;
        let show_editor = !matches!(
            active,
            PresetWorkspaceTab::Scene
                | PresetWorkspaceTab::Document
                | PresetWorkspaceTab::AssetPreview
        );
        for mut node in &mut self.scene_pages {
            let display = if scene_active && scene_ready || editing_model {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
        }
        for mut node in &mut self.editor_pages {
            let display = if show_editor {
                Display::Flex
            } else {
                Display::None
            };
            if node.display != display {
                node.display = display;
            }
        }
        let tab_host = self.tab_hosts.single().ok()?;
        let host = self.editor_hosts.single().ok()?;
        let cache = &mut *self.cache;
        let tabs = (tab_host, revision, water_revision);
        if cache.tab_revision != Some(tabs) {
            cache.tab_revision = Some(tabs);
            let font = editor_font(&self.server, FONT_PATH);
            commands.entity(tab_host).with_children(|parent| {
                cache
                    .tabs
                    .sync(parent, (), &font, |tabs| write_tabs(tabs, active));
            });
        }
        if cache.revision == Some((host, revision)) {
            return None;
        }

        // 仅当前页的后代受输入保护，侧栏搜索和另一份文档的焦点不能冻结换页。
        let numeric_focus = self
            .numeric
            .as_ref()
            .and_then(|value| value.entity)
            .or_else(|| self.scrub.as_ref().and_then(|scrub| scrub.entity));
        if cache.active_tab == Some(active)
            && self
                .focus
                .get()
                .filter(|entity| self.text_inputs.contains(*entity))
                .into_iter()
                .chain(numeric_focus)
                .any(|entity| {
                    self.parents
                        .iter_ancestors(entity)
                        .any(|parent| parent == host)
                })
        {
            return None;
        }
        cache.active_tab = Some(active);
        cache.revision = Some((host, revision));
        self.domains.presented_revision = revision;
        park(commands);
        for root in &self.dynamic_roots {
            commands.entity(root).despawn();
        }
        Some((active, host, editor_font(&self.server, FONT_PATH)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_ui::workspace_tabs::TabKey;

    #[derive(Component)]
    struct Body;

    fn mount(mut commands: Commands, mut workspace: PresetWorkspace) {
        if let Some((_, host, _)) = workspace.sync(
            &mut commands,
            true,
            false,
            (0, false),
            |tabs, active| {
                tabs.tab(TabKey::Preset(active), "地表", false, true, false, || {
                    ((), ())
                })
            },
            |_| {},
        ) {
            commands.spawn((Body, ChildOf(host)));
        }
    }

    #[test]
    fn unchanged_revision_reuses_rows_until_the_workspace_is_remounted() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Font>()
            .init_resource::<PresetWorkspaceState>()
            .init_resource::<WorkspaceDomainState>()
            .init_resource::<InputFocus>()
            .add_systems(Update, mount);
        for _ in 0..2 {
            let strip = app.world_mut().spawn(PresetWorkspaceTabHost).id();
            let page = app.world_mut().spawn(PresetWorkspaceEditorHost).id();
            app.update();
            let first_row = app.world().get::<Children>(strip).unwrap()[0];
            let first_body = app.world().get::<Children>(page).unwrap()[0];
            app.update();
            let world = app.world_mut();
            assert_eq!(world.get::<Children>(strip).unwrap()[0], first_row);
            assert_eq!(
                world
                    .query_filtered::<Entity, With<Body>>()
                    .single(world)
                    .unwrap(),
                first_body
            );
            world.despawn(strip);
            world.despawn(page);
        }
    }
}
