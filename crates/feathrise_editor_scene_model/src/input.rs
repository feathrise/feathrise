//! 工作台输入身份、文档命令状态与原生焦点保护。各入口读取同一份 ECS 值。

use bevy::{input_focus::InputFocus, prelude::*, text::EditableText};

/// UI按钮的稳定动作，不通过实体名称分派逻辑。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorAction {
    Close,
    NewScene,
    /// 从当前目录行复制一张独立场景。
    CopySelectedScene,
    /// 提交复制名称；有作者修改时先保存已选定的源场景。
    ConfirmSceneCopy,
    /// 从落盘内容复制，保留源场景草稿。
    CopySavedScene,
    /// 在当前树选择所指目录中打开新建文件夹弹框。
    SceneFolderCreate,
    /// 为当前高亮文件夹打开重命名弹框。
    SceneFolderRename,
    /// 确认文件夹创建、重命名或空文件夹删除。
    ConfirmSceneFolderDialog,
    /// 取消尚未写盘的文件夹弹框操作。
    CancelSceneFolderDialog,
    /// 点击文件夹名称输入槽后启用中文IME。
    FocusSceneFolderName,
    /// 显式进入场景目录中当前选中的场景。
    EnterSelectedScene,
    /// 当前冻结场景成功保存后自动继续切换场景。
    SaveAndSwitchScene,
    /// 授权最终采用目标时放弃本次冻结修订的修改。
    DiscardAndSwitchScene,
    /// 取消切换场景；已经开始的保存事务仍正常收口。
    CancelSceneSwitch,
    /// 为场景目录中当前选中的编辑器场景打开删除方式确认框。
    DeleteScene,
    /// 确认把受保护规则校验通过的场景移入项目回收区。
    ConfirmDeleteScene,
    /// 明确确认永久删除；与回收共用身份、引用和卸载保护。
    ConfirmDeleteScenePermanently,
    /// 取消尚未开始的场景删除确认。
    CancelDeleteScene,
    /// 放弃未保存F12地形顶点并采用当前Blender GLB完整拓扑。
    AdoptBlenderTerrain,
    /// 只对当前检测到的外部GLB版本授权一次F12覆盖保存。
    OverwriteBlenderTerrain,
    /// 创建空场景，或保存既有场景资料与兼容主网格设置。
    ConfirmNewScene,
    CancelNewScene,
    FocusNewSceneName,
    RefreshAssets,
    AssetFolderUp,
    AssetPreviousPage,
    AssetNextPage,
    /// 把当前场景可见背景切换为原生大气与动态云。
    SkyModeDynamic,
    /// 把当前场景可见背景切换为已设置的主 Cube。
    SkyModeSkybox,
    Save,
    Undo,
    Redo,
    ViewPerspective,
    ViewTop,
    ViewFront,
    ViewSide,
    /// 独立切换投影，保留当前方向、观察中心和缩放。
    ToggleOrthographic,
    /// 切换当前场景视口的植被动画预览。
    ToggleWindPreview,
    /// 复用当前明确选择的完整范围，保持方向与投影。
    FocusSelected,
    /// 按当前观察轴与视口宽高比容纳完整场景。
    FrameScene,
    ToolRaise,
    ToolLower,
    ToolSmooth,
    ToolFlatten,
    ToolVolumeDig,
    ToolVolumeFill,
    ToolVolumeSmooth,
    ToolVolumeFlatten,
    RiverAdd,
    WaterfallAdd,
    WaterPointPrevious,
    WaterPointDelete,
    WaterSegmentKindToggle,
    WaterSourceNext,
    WaterTargetNext,
    WaterAddLayer,
    WaterDuplicateLayer,
    /// 把水域对象列表切到上一页，并直选该页第一项。
    WaterListPreviousPage,
    /// 把水域对象列表切到下一页，并直选该页第一项。
    WaterListNextPage,
    /// 删除水域对象列表当前高亮的静水体、河流或瀑布。
    WaterDeleteSelected,
    WaterLevelFromCursor,
    ToolPlaceAsset,
    ToolPortal,
    /// 删除当前场景列表中明确高亮的源传送点。
    PortalDeleteSelected,
    /// 聚焦当前所选传送点的中文名称输入框。
    PortalNameFocus,
    /// 把名称输入框内容提交到当前所选传送点。
    PortalNameApply,
    ToolSurface,
    ToolPuddles, // 地形页进入积水作者层的显式动作。
    VegetationPreviewNext,
    /// 把植被作者层列表切到前一页并直选该页第一层。
    VegetationListPreviousPage,
    /// 把植被作者层列表切到后一页并直选该页第一层。
    VegetationListNextPage,
    VegetationAddLayer,
    VegetationBeginPresetChange,
    VegetationConfirmPresetChange,
    VegetationCancelPresetChange,
    VegetationDuplicateLayer,
    /// 删除植被作者层列表当前高亮层。
    VegetationDeleteSelected,
    VegetationMoveUp,
    VegetationMoveDown,
    VegetationToggleEnabled,
    VegetationToggleLocked,
    VegetationNewGroup,
    VegetationNextGroup,
    VegetationCycleGroupMode,
    VegetationCycleMergeMode,
}

impl EditorAction {
    pub fn is_document_command(self) -> bool {
        matches!(self, Self::Save | Self::Undo | Self::Redo)
    }
}

/// 公共保存与历史按钮读取原文档状态，不建立第二份草稿或命令队列。
#[derive(Clone, Copy)]
pub struct UiDocumentCommandStatus {
    pub mesh_confirming: bool,
    pub source_changed: bool,
    pub dirty: bool,
    pub undo: bool,
    pub redo: bool,
    pub saving: bool,
    pub blocked: Option<&'static str>,
}

impl UiDocumentCommandStatus {
    pub fn reason(self, action: EditorAction) -> Option<&'static str> {
        self.blocked.or(match action {
            EditorAction::Undo if self.undo => None,
            EditorAction::Redo if self.redo => None,
            _ if self.source_changed => Some("GLB 源文件已变化，请先处理磁盘更新"),
            EditorAction::Save if self.saving => Some("文件任务进行中，请完成后再保存"),
            EditorAction::Save if !self.dirty && !self.mesh_confirming => Some("文档没有未保存改动"),
            EditorAction::Undo => Some("文档没有可撤销操作"),
            EditorAction::Redo => Some("文档没有可重做操作"),
            _ => None,
        })
    }
}

#[derive(Clone, Copy)]
pub struct WeightCommandStatus {
    pub ready: bool,
    pub busy: bool,
    pub stale: bool,
    pub conflict: bool,
    pub dirty: bool,
    pub undo: bool,
    pub redo: bool,
}

impl WeightCommandStatus {
    pub fn dirty(self) -> bool {
        self.dirty
    }

    pub fn reason(self, action: EditorAction) -> Option<&'static str> {
        if !action.is_document_command() {
            return None;
        }
        if self.stale {
            return Some("源 GLB 已更新，请重新打开权重");
        }
        if self.conflict { return Some("模型或权重草稿已变化，请先处理当前草稿"); }
        if self.busy {
            return Some("当前权重操作尚未完成");
        }
        if !self.ready {
            return Some("当前权重预览尚未就绪");
        }
        match action {
            EditorAction::Save if !self.dirty => Some("当前没有待保存的权重修改"),
            EditorAction::Undo if !self.undo => Some("当前没有可撤销的权重修改"),
            EditorAction::Redo if !self.redo => Some("当前没有可重做的权重修改"),
            _ => None,
        }
    }
}

/// Bevy 在分发 Esc 时先清除文本焦点。仅为这次按键保留原接收者，避免其他输入区认领它。
#[derive(Resource, Default, PartialEq)]
pub struct TextEscape(Option<Entity>);

impl TextEscape {
    pub fn install(app: &mut App) {
        app.init_resource::<Self>().add_systems(PreUpdate, Self::capture
            .after(bevy::input::InputSystems)
            .before(bevy::input_focus::InputFocusSystems::Dispatch));
    }

    fn capture(
        keys: Option<Res<ButtonInput<KeyCode>>>, focus: Option<Res<InputFocus>>,
        inputs: Query<&EditableText>, mut escape: ResMut<Self>,
    ) {
        let owner = keys.filter(|keys| keys.just_pressed(KeyCode::Escape))
            .and_then(|_| focus?.get())
            .filter(|&entity| inputs.get(entity).is_ok_and(|text| !text.is_composing()));
        escape.set_if_neq(Self(owner));
    }

    pub fn captured(&self) -> bool { self.0.is_some() }

    // 同帧焦点若已交给另一个控件，旧控件不能再靠这次 Esc 抢回焦点。
    pub fn owner(focus: &InputFocus, escape: Option<&Self>) -> Option<Entity> {
        let Some(original) = escape.and_then(|escape| escape.0) else { return focus.get(); };
        focus.get().is_none_or(|current| current == original).then_some(original)
    }
}
