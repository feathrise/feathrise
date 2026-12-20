//! 草稿表单、资产赋值和结构更新共用的类型化字段路径。

/// 活动预设标签内部的编辑分区。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresetEditorSection {
    /// 稳定身份摘要、名称、画布、散布、缩放和可选自由备注。
    #[default]
    Basics,
    /// Blade 当前所选候选窗口的完整参数。
    BladeLod,
    /// Blade 外观向量、包围、纹理与超远预算。
    BladeAppearance,
    /// Blade 屏幕空间 LOD 和常驻范围。
    BladeView,
    /// Blade 世界风或水流参数。
    BladeMotion,
    /// Mesh 当前距离 LOD 的完整范围与结构动作。
    MeshLod,
    /// Mesh 当前部件的资产、变换、材质、风和派生网格。
    MeshPart,
    /// Mesh 贴地与近场碰撞参数。
    MeshCollision,
}

/// 草本标签当前查看的内容，仅存于编辑会话。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BladeLodPreview {
    #[default]
    Model,
    Coverage,
}

/// Blade 单档作者字段；运行时级别只由档位结构事务维护，不提供手工编辑。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BladeLodField {
    Name,
    MeshPath,
    GridSide,
    Spacing,
    InnerRadius,
    OuterRadius,
    InnerFade,
    OuterFade,
    Seed,
    SnapCells,
}

/// Blade 包围规格字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BladeBoundsField {
    MaxHeight,
    HorizontalSweep,
    ReferenceHeight,
    RootPenetration,
}

/// Blade 八组四维外观参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BladeAppearanceGroup {
    Geometry,
    WidthFlexibility,
    Bending,
    AtlasUv,
    RootColor,
    TipColor,
    CoolTint,
    WarmTint,
}

/// Blade 视图 LOD 参数组；`component` 由字段路径选择组内分量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BladeViewGroup {
    PixelThresholds(usize), // 相邻细档的真实下标，覆盖全部七段并支持减少档数。
    CameraFadeDistances,
    ReferenceGrassHeight,
    FinestGridSpacing,
    ResidencyRadii,
    ResidencyMargin,
    ResidencyTransitionWidths,
}

/// 随风与水流各自可编辑的预设标量。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BladeMotionField {
    SwingSpeed,
    MaxTipDisplacementCm,
    DirectionX,
    DirectionZ,
    Speed,
    TipStrength,
    SpatialScale,
}

/// Mesh 单档距离字段；稳定级别属于内部身份，沿用原值及新档分配规则。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshLodField {
    StartBegin,
    StartFull,
    EndBegin,
    EndHidden,
}

/// Mesh 单部件的直接字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshPartField {
    PartId,
    MeshPath,
    MaterialPath,
    TranslationX,
    TranslationY,
    TranslationZ,
    YawDegrees,
    ScaleX,
    ScaleY,
    ScaleZ,
    DerivationBudget,
    AlphaCutoff,
    WindRootHeight,
    WindTipHeight,
    WindStrength,
    WindFrequency,
}

/// 当前 Mesh 碰撞策略可见的数值字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionField {
    CylinderRadius,
    CylinderHeight,
    CylinderCenterY,
    CuboidSizeX,
    CuboidSizeY,
    CuboidSizeZ,
    CuboidCenterX,
    CuboidCenterY,
    CuboidCenterZ,
    EnterDistance,
    ExitDistance,
}

/// 中央详细表单当前可接收键盘输入的强类型字段路径。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetField {
    Label,
    Notes, // 备注是自由多行文本，不再把仅追踪用途的作者来源展示成模型配置。
    ResolutionX,
    ResolutionY,
    Spacing,
    ScaleMin,
    ScaleMax,
    Seed,
    BladeBaseColorPath,
    BladeDensityGain,
    BladeUltraSweep,
    BladeBounds(BladeBoundsField),
    BladeLod {
        lod: usize,
        field: BladeLodField,
    },
    BladeAppearance {
        group: BladeAppearanceGroup,
        component: usize,
    },
    BladeView {
        group: BladeViewGroup,
        component: usize,
    },
    BladeMotion(BladeMotionField),
    MeshGroundEmbed,
    MeshLod {
        lod: usize,
        field: MeshLodField,
    },
    MeshPart {
        lod: usize,
        part: usize,
        field: MeshPartField,
    },
    Collision(CollisionField),
}

impl Default for PresetField {
    fn default() -> Self {
        Self::Label // 仅供组件默认构造；真实字段始终由工作区显式写入。
    }
}

impl PresetField {
    /// 路径、名称和备注继续由官方文字控件编辑。
    pub fn accepts_text(self) -> bool {
        match self {
            // 固定旧版 SDK 时借用官方单行输入，仍允许完整的 64 位十进制值往返。
            Self::Seed | Self::MeshPart { field: MeshPartField::DerivationBudget, .. } => {
                feathrise_editor_ui::wide_unsigned_input(0, u64::MAX).is_none()
            }
            Self::Label
                | Self::Notes // 备注和名称同样使用项目中文字体与IME通道。
                | Self::BladeBaseColorPath
                | Self::BladeLod {
                    field: BladeLodField::Name | BladeLodField::MeshPath,
                    ..
                }
                | Self::MeshPart {
                    field: MeshPartField::MeshPath | MeshPartField::MaterialPath,
                    ..
                } => true,
            _ => false,
        }
    }
}
