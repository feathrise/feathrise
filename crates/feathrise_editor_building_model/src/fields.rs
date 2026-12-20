//! 建筑预设字段身份与表单、写入校验共用的局部空间上限。

/// 中央表单可精确输入的文字或数值字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildingPresetField {
    Label,                 // 中文显示名称。
    ConnectionId(usize),   // 连接点在预设内的稳定技术ID。
    ConnectionKind(usize), // 完全相同才兼容的显式类型。
    ConnectionX(usize),    // 地基平面局部X位置。
    ConnectionZ(usize),    // 地基平面局部Z位置。
    ConnectionYaw(usize),  // 局部朝外九十度档位。
    FootprintCenterX,      // 占地局部中心 X。
    FootprintCenterZ,      // 占地局部中心 Z。
    FootprintHalfX,        // 占地半宽。
    FootprintHalfZ,        // 占地半深。
    EntranceX,             // 门槛局部 X。
    EntranceY,             // 门槛局部 Y。
    EntranceZ,             // 门槛局部 Z。
    EntranceYaw,           // 门口相对局部 +Z 的朝外角。
    EntranceHalfWidth,     // 门前净空横向半尺寸。
    EntranceHalfDepth,     // 门前净空纵向半尺寸。
    FoundationBaseY,       // 模型地基基准 Y。
    FoundationMaxDelta,    // 五点地形最大允许坡差。
    VegetationCenterX,     // 植被净空中心 X。
    VegetationCenterZ,     // 植被净空中心 Z。
    VegetationHalfX,       // 植被净空半宽。
    VegetationHalfZ,       // 植被净空半深。
}

impl BuildingPresetField {
    /// 返回字段是否交给官方可编辑文字组件；数值仍使用有界ASCII缓冲。
    pub const fn accepts_text(self) -> bool {
        matches!(
            self,
            Self::Label | Self::ConnectionId(_) | Self::ConnectionKind(_)
        ) // 其余字段使用有限浮点语法。
    }

    /// 只有面向作者的中文显示名称启用输入法；技术ID保持ASCII。
    pub const fn accepts_ime(self) -> bool {
        matches!(self, Self::Label) // 连接点ID和类型使用跨场景稳定技术字符集。
    }
}

pub const MAX_LOCAL_DISTANCE: f32 = 100_000.0; // 与公共建筑目录校验的局部距离上限保持一致。
