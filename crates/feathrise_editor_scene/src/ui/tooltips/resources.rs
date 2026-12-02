//! 唯一悬停会话保存当前控件、计时和树行详情，不持有作者草稿。

use bevy::prelude::*;
use feathrise_scene_content::SceneId;

#[derive(Resource, Default)]
pub(super) struct EditorTooltipState {
    pub(super) target: Option<Entity>,
    pub(super) since: f64,
    pub(super) scene_id: Option<SceneId>,
    pub(super) title: Option<&'static str>,
    pub(super) reason: Option<&'static str>,
    /// 完整 GLB 名称和父路径只在提示初次显示或复用槽换绑时构建。
    pub(super) tree_details: Option<(Option<String>, String)>,
}
