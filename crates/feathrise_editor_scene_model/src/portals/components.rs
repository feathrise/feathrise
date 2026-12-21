//! 传送列表、选中徽标和预览根的公共 ECS 身份。
use bevy::prelude::*;
use feathrise_scene_content::ScenePortalTarget;

/// 中央视口左上角当前传送点身份徽标；仅在传送工具存在有效当前源点时显示。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSelectedPortalBadge;

/// 当前传送点徽标内的增量文字节点。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSelectedPortalBadgeText;

/// 当前新传送点目标的可见文本。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorPortalTargetText;

/// 玩法页只在传送点工具激活时显示的双列表面板根。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorPortalSelectionPanel;

/// 当前已进入场景的传送点列表标题。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorCurrentPortalListTitle;

/// 当前场景全部传送点行的纵向容器。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorCurrentPortalList;

/// 当前场景传送点操作行；存在源点时保留删除入口。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorCurrentPortalActions;

/// 当前场景所选传送点的可点击名称输入框。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorPortalNameInput;

/// 传送点名称输入框内的已提交文字、IME预编辑和光标回显。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorPortalNameInputText;

/// 当前场景传送点行；点击后只检查已有源点，不改变新点目标。
#[derive(Component)]
pub struct SceneEditorCurrentPortalRow {
    pub slot: usize,               // 全量列表扁平索引与作者数组顺序一致。
    pub portal_id: Option<String>, // Presentation只绑定当前草稿中仍有效的稳定ID。
}

/// 当前场景传送点行的子文本实体。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorCurrentPortalRowText;

/// 场景树当前高亮目标场景的可用落点列表标题。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorTargetPortalListTitle;

/// 目标场景全部落点行的纵向容器；首项是原点自动贴地落点。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorTargetPortalList;

/// 目标场景落点行；`portal_id == None`明确代表原点自动贴地落点。
#[derive(Component)]
pub struct SceneEditorTargetPortalRow {
    pub slot: usize, // 全量列表扁平索引，零固定对应默认出生点。
    pub target: Option<ScenePortalTarget>, // 空槽不持有旧场景或旧传送点身份。
}

/// 目标场景落点行的子文本实体。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorTargetPortalRowText;

/// 编辑器传送点位置预览；正式保存后由JSON热加载生成玩法实体。
#[derive(Component, Clone, Copy, Default)]
pub struct EditorPortalPreview;
