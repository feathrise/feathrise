//! 两个侧栏只确定当前场景与页面，主文件读写和表单状态由工程规则插件管理。
use crate::{
    SceneEditorSystemSet,
    authoring::EditorAuthoringSession,
    components::SceneEditorPane,
    resources::SceneEditorState,
    types::EditorPane,
    ui::sidebars::{
        EditorLeftSidebarTab, SceneConfigPage, SceneEditorSidebarState, current_scene_config_id,
    },
};
use bevy::prelude::*;
pub(super) use feathrise_editor_documents_model::session::rules::RuleOpenRequest;
use feathrise_editor_documents_model::session::{
    DocumentState,
    rules::{
        RulesStage, ShowBoundRule, Tab as ProjectRulesSection, set_sidebar_project_rules_page,
    },
};

mod location;

pub(super) fn install(app: &mut App) {
    location::install(app);
    app.init_resource::<RuleOpenRequest>()
        .add_systems(
            Update,
            page.after(super::systems::handle_tabs)
                .in_set(RulesStage::Sidebar)
                .before(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            show_bound_rule
                .after(RulesStage::Bind)
                .in_set(SceneEditorSystemSet::Tasks)
                .run_if(on_message::<ShowBoundRule>),
        );
}

fn show_bound_rule(
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut pages: ResMut<super::GameplaySidebarState>,
) {
    sidebar.left = EditorLeftSidebarTab::Gameplay;
    sidebar.right = sidebar.left.work_page();
    pages.page = super::GameplaySidebarPage::Rules;
}

fn page(
    mut request: ResMut<RuleOpenRequest>,
    sidebar: Res<SceneEditorSidebarState>,
    pages: Res<super::GameplaySidebarState>,
    authoring: Option<Res<EditorAuthoringSession>>,
    panes: Query<(&SceneEditorPane, &Node)>,
    editor: Res<SceneEditorState>,
    mut documents: Option<ResMut<DocumentState>>,
) {
    let inspector = panes
        .iter()
        .any(|(pane, node)| pane.0 == EditorPane::Inspector && node.display != Display::None);
    let page = if !editor.open || editor.close_requested || !inspector {
        None
    } else if sidebar.tool_page_visible(EditorLeftSidebarTab::Gameplay) {
        pages.page.section().map(|tab| (tab, None))
    } else {
        let tab = match sidebar.scene_config_page() {
            Some(SceneConfigPage::Variables) => Some(ProjectRulesSection::Variables),
            Some(SceneConfigPage::Triggers) => Some(ProjectRulesSection::Rules),
            _ => None,
        };
        // 浏览选择不能成为写入身份，只有已采用的作者草稿才能打开当前场景规则。
        tab.and_then(|tab| {
            let scene = current_scene_config_id(&editor, authoring.as_deref()?)?;
            Some((tab, Some(scene)))
        })
    };
    if documents
        .as_mut()
        .is_some_and(|docs| set_sidebar_project_rules_page(docs, page))
        && page.is_some()
    {
        // 若先前的打开已取消但尚未回收，记住重回页面的意图，等旧任务退出再重试。
        request.0 = true;
    }
}
