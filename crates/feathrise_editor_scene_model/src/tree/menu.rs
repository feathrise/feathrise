//! 固定菜单、中文名称输入及各场景列表共享的已呈现行快照。

use super::{SceneMenuAction, SceneObjectTarget};
use bevy::prelude::*;
use feathrise_editor_ui::localization::EditorLocale;

#[derive(Component, Default, Clone, PartialEq, Eq)]
pub struct SceneObjectRow(pub Option<SceneObjectTarget>);

#[derive(Component)]
pub struct Backdrop;
#[derive(Component)]
pub struct Popup;
#[derive(Component, Default)]
pub struct SubmenuPopup {
    pub font: Handle<Font>,
    pub preset_rows: Option<(Option<u64>, EditorLocale, Entity)>,
}
#[derive(Component)]
pub struct MenuButton(pub SceneMenuAction);
#[derive(Component)]
pub enum SubmenuItem {
    GlbCreation,
    Socket(&'static str),
    VegetationPreset(Option<FillVegetationPreset>),
}
#[derive(Component)]
pub struct RenamePanel;
#[derive(Component)]
pub struct RenameLabel;
#[derive(Component)]
pub struct RenameInput;
#[derive(Component)]
pub struct RenameField;
#[derive(Component)]
pub struct RenameConfirm;
#[derive(Component)]
pub struct RenameCancel;

pub const CREATION_WIDTH: f32 = 86.;

/// 菜单项以植被库的规范 ID 绑定显示内容，换代后旧点击不能创建另一份预设。
#[derive(Clone, PartialEq, Eq)]
pub struct FillVegetationPreset {
    pub id: String,
    pub catalog_revision: u64,
}

impl FillVegetationPreset {
    pub fn current(&self, catalog: Option<&feathrise_scene_content::VegetationPresetRegistry>) -> bool {
        catalog.is_some_and(|catalog| catalog.revision == self.catalog_revision && catalog.resolve(&self.id).is_some())
    }
}
