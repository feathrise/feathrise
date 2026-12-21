//! 搜索的工作台适配。采样真实模态、核验标签返回目标，并让定位沿用统一的文档打开入口。
use super::DocumentState;
use crate::{
    SceneEditorSystemSet,
    components::SceneEditorLeftPanelScroll,
    resources::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        asset_preview::{AssetPreviewWorkspace, AssetTabMenuState, workspace::MediaReturnTabs},
        input_ownership::EditorModals,
        sidebars::SceneEditorSidebarState,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::PresetWorkspaceState;
use feathrise_editor_documents_model::project_search::{SearchAccess, SearchIntent, SearchStage};

pub(crate) use feathrise_editor_documents_model::project_search::{
    OpenAssetReferences, ReplacementPanel as AssetReplaceState, SearchPanel as AssetSearchState,
};
#[cfg(feature = "validation")]
pub(crate) use feathrise_editor_documents_model::project_search::{
    ReferenceReport as ReferenceWorkspace, ReferenceTabAction, REFERENCES_TAB,
};
mod scene;
pub(crate) use scene::panel;

#[cfg(test)]
mod gpu_tests;
#[cfg(test)]
pub(super) use gpu_tests::gpu_assert_search;
#[cfg(test)]
mod references {
    mod gpu_tests;
    pub(in super::super) use gpu_tests::gpu_assert_references;
}
#[cfg(test)]
pub(super) use references::gpu_assert_references;
#[cfg(test)]
mod missing_assets {
    mod gpu_tests;
    pub(in super::super) use gpu_tests::gpu_assert_missing_assets;
}
#[cfg(test)]
pub(super) use missing_assets::gpu_assert_missing_assets;
#[cfg(test)]
pub(super) mod replacement {
    mod gpu_tests;
    pub(in super::super) use gpu_tests::{gpu_assert_cross_replacement, gpu_click_save_batch, gpu_prepare_save_batch};
}

pub(super) fn install(app: &mut App) {
    crate::ui::external_files::register_requests(app);
    // 搜索输入、文档动作和后台采用之间都可能打开模态，采用前重新采样当前所有者。
    app.add_systems(Update, sample
            .after(crate::ui::file_manager::browser::BrowserInput)
            .after(crate::scene_browser::handle_scene_browser_input)
            .after(super::super::AssetTabMenuInputSet)
            .before(SearchStage::Input)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, sample.after(super::DocumentStage::Actions).before(SearchStage::Replace)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, sample.before(super::DocumentStage::Drive).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, open
            .after(SearchStage::Input)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .before(crate::ui::systems::scroll_editor_side_panels)
            .in_set(SearchStage::Open)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, select_file.after(SearchStage::Replace)
            .before(crate::ui::systems::scroll_editor_side_panels)
            .in_set(SceneEditorSystemSet::Input));
}

#[derive(SystemParam)]
pub(super) struct SearchGate<'w> {
    guard: Res<'w, EditorTextInputGuard>,
    mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    modals: EditorModals<'w>,
    menu: Option<Res<'w, AssetTabMenuState>>,
}

impl SearchGate<'_> {
    fn modal(&self, editor: &SceneEditorState) -> bool {
        self.modals.blocks_background(editor) || self.menu.as_ref().is_some_and(|menu| menu.owns_mouse())
    }

    pub(super) fn blocked(&self, editor: &SceneEditorState) -> bool {
        self.modal(editor) || self.guard.block_shortcuts || self.mouse.blocked()
    }
}

fn sample(gate: SearchGate, editor: Res<SceneEditorState>, mut access: ResMut<SearchAccess>) {
    access.set_if_neq(SearchAccess { blocked: gate.modal(&editor) });
}

fn open(
    mut intent: ResMut<SearchIntent>, mut editor: ResMut<SceneEditorState>,
    mut documents: ResMut<DocumentState>, mut workspace: ResMut<PresetWorkspaceState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    media: Option<Res<AssetPreviewWorkspace>>, tabs: MediaReturnTabs,
    mut scrolls: Query<&mut ScrollPosition, With<SceneEditorLeftPanelScroll>>,
) {
    if intent.review_return {
        // 只在关闭引用页时核验返回目标，避免稳定帧遍历旧标签。
        workspace.active_tab = tabs.resolve(
            workspace.active_tab, documents.expanded.is_some(), media.as_ref().is_some_and(|media| media.expanded.is_some()),
        );
        intent.review_return = false;
    }
    if intent.reset_scroll {
        for mut scroll in &mut scrolls { scroll.y = 0.0; }
        intent.reset_scroll = false;
    }
    if intent.open.is_some() && let Some((path, center)) = intent.open.take() {
        let result = super::session::open_file(&mut documents, path.clone(), &mut workspace, &editor, Some(&mut sidebar));
        if result.is_ok() { editor.selected_asset = Some(path); }
        intent.opened = Some((center, result));
    }
}

fn select_file(mut intent: ResMut<SearchIntent>, mut editor: ResMut<SceneEditorState>) {
    if intent.selected_asset.is_some() {
        editor.selected_asset = intent.selected_asset.take();
    }
}
