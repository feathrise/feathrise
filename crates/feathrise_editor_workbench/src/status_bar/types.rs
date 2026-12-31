//! 底栏只读阶段、固定文本角色和详情动作，不定义新的作者命令。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusPhase {
    #[default]
    Ready,
    Working,
    Success,
    Warning,
    Error,
}

impl StatusPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "就绪",
            Self::Working => "处理中",
            Self::Success => "已完成",
            Self::Warning => "需处理",
            Self::Error => "失败",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusTextRole {
    #[default]
    Phase,
    Summary,
    Task,
    Context,
    Detail,
    Title,
    CopyResult,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusAction {
    #[default]
    Toggle,
    SaveList,
    Details,
    Copy,
    Dismiss,
    Close,
    CancelFileTask,
    EarlierReceipt,
    LaterReceipt,
    PreviousReceiptPage,
    NextReceiptPage,
}

impl StatusAction {
    pub fn navigates_receipt(self) -> bool {
        matches!(self, Self::EarlierReceipt | Self::LaterReceipt | Self::PreviousReceiptPage | Self::NextReceiptPage)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimePhase {
    Working,
    Ready,
    Disabled,
    Failed,
}

/// 固定五项运行时证据只借用诊断；旧场景身份不会进入当前底栏。
#[derive(Clone, Copy)]
pub struct RuntimeEntry<'a> {
    pub label: &'static str,
    pub phase: Option<RuntimePhase>,
    pub detail: &'a str,
}
