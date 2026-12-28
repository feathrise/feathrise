//! 名称预览只接收本次面板发出的明确命令，虚拟输入行使用表内位置。
use bevy::prelude::Message;

#[derive(Message)]
pub(crate) enum RenameAction {
    Edit { ticket: u64, row: usize, name: String },
    Affix { ticket: u64, prefix: String, suffix: String },
    Check { ticket: u64 },
    Apply { ticket: u64 },
    Cancel { ticket: u64 },
}

impl RenameAction {
    pub(super) fn ticket(&self) -> u64 {
        match self {
            Self::Edit { ticket, .. } | Self::Affix { ticket, .. } | Self::Check { ticket }
            | Self::Apply { ticket } | Self::Cancel { ticket } => *ticket,
        }
    }
}
