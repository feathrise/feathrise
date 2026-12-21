//! 管理弹窗的固定种类及短滚动会话身份；不保存作者数据或持久设置。

use crate::types::SceneFolderDialogMode;
use feathrise_scene_content::SceneId;

pub(crate) use feathrise_editor_scene_model::workbench::DialogKind;

#[derive(Default)]
pub(super) struct ScrollSessions {
    pub(super) deletion: Option<SceneId>,
    pub(super) folder: Option<(SceneFolderDialogMode, Option<String>)>,
    pub(super) terrain: Option<(SceneId, [u8; 32])>,
}
