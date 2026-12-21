//! 场景选择入口与源文件插件之间的属性面板契约。控件只处理明确列出的节点属性。
use super::{SourceMeshHeight, SourceMeshProperties};
use bevy::prelude::*;
use feathrise_editor_ui::{NumericInputScrubConfig, NumericInputScrubMapping};
use feathrise_scene_content::MeshLodMode;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InspectorStage {
    Pose,
    Properties,
}

#[derive(Resource, Default, PartialEq)]
pub enum PosePreview {
    #[default]
    Restore,
    /// 手柄正在操纵同一节点，既不恢复也不叠加属性变换。
    Held,
    Apply { entity: Entity, index: usize, original: Transform, edited: Transform },
}

#[derive(Resource, Default)]
pub struct PropertyView {
    pub mesh_properties: Option<SourceMeshProperties>,
    pub enabled: bool,
    pub selection_changed: bool,
    pub geometry: Option<feathrise_editor_animation_model::data::MeshGeometry>,
    pub notice: String,
}

pub fn node_scale_scrub(mut config: NumericInputScrubConfig, shown: f32) -> NumericInputScrubConfig {
    // 保留常用正倍率的指数手感。超出普通范围时从实际值起拖，避免首帧跳变。
    config.maximum = config.maximum.max((2.0 * shown.abs()).min(f32::MAX));
    if shown > 0.0 {
        config.minimum = config.minimum.min(shown * 0.5);
    } else if let NumericInputScrubMapping::Exponential { exponent_per_pixel } = config.mapping {
        config.minimum = -config.maximum;
        config.mapping = NumericInputScrubMapping::Linear {
            units_per_pixel: exponent_per_pixel * shown.abs().max(1.0),
        };
    }
    config
}

#[derive(Component, Clone, Copy)]
pub enum Mode {
    Height(Height),
    Collision(Option<bool>),
    DisplayLod(Lod),
    CollisionLod(Lod),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Height {
    Inherit,
    FollowTerrain,
    FixedHeight,
}

impl Height {
    pub const ALL: [Self; 3] = [Self::Inherit, Self::FollowTerrain, Self::FixedHeight];

    fn from_source(height: Option<SourceMeshHeight>) -> Self {
        match height {
            None => Self::Inherit,
            // 旧吸附按相同场景地表和零偏移结算，读取时仍保留原节点数据。
            Some(SourceMeshHeight::FollowTerrain { .. } | SourceMeshHeight::SnapToGround) => {
                Self::FollowTerrain
            }
            Some(SourceMeshHeight::FixedHeight) => Self::FixedHeight,
        }
    }

    fn source(self) -> Option<SourceMeshHeight> {
        match self {
            Self::Inherit => None,
            Self::FollowTerrain => Some(SourceMeshHeight::FollowTerrain { offset: 0.0 }),
            Self::FixedHeight => Some(SourceMeshHeight::FixedHeight),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lod {
    Placement,
    Global,
    Original,
    Custom,
}

impl Lod {
    pub const ALL: [Self; 4] = [Self::Placement, Self::Global, Self::Original, Self::Custom];

    fn from_mode<T>(mode: Option<MeshLodMode<T>>) -> Self {
        match mode {
            None => Self::Placement,
            Some(MeshLodMode::Inherit) => Self::Global,
            Some(MeshLodMode::Disabled) => Self::Original,
            Some(MeshLodMode::Override(_)) => Self::Custom,
        }
    }

    fn mode<T: Default>(self) -> Option<MeshLodMode<T>> {
        match self {
            Self::Placement => None,
            Self::Global => Some(MeshLodMode::Inherit),
            Self::Original => Some(MeshLodMode::Disabled),
            Self::Custom => Some(MeshLodMode::Override(T::default())),
        }
    }
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Height(Height::Inherit) => "继承",
            Self::Height(Height::FollowTerrain) => "跟随地形",
            Self::Height(Height::FixedHeight) => "固定高度",
            Self::Collision(None)
            | Self::DisplayLod(Lod::Placement)
            | Self::CollisionLod(Lod::Placement) => "继承摆放",
            Self::Collision(Some(true)) => "开启",
            Self::Collision(Some(false)) => "关闭",
            Self::DisplayLod(Lod::Global) | Self::CollisionLod(Lod::Global) => "继承全局",
            Self::DisplayLod(Lod::Original) | Self::CollisionLod(Lod::Original) => "保持原始",
            Self::DisplayLod(Lod::Custom) | Self::CollisionLod(Lod::Custom) => "自定义",
        }
    }

    pub fn selected(self, properties: SourceMeshProperties) -> bool {
        match self {
            Self::Height(mode) => mode == Height::from_source(properties.height),
            Self::Collision(mode) => mode == properties.collision,
            Self::DisplayLod(mode) => mode == Lod::from_mode(properties.display_lod),
            Self::CollisionLod(mode) => mode == Lod::from_mode(properties.collision_lod),
        }
    }

    pub fn apply(self, properties: &mut SourceMeshProperties) {
        // 模式已选中时保留用户编辑的偏移或精度。继承摆放只清除当前一项覆盖。
        if self.selected(*properties) {
            return;
        }
        match self {
            Self::Height(mode) => properties.height = mode.source(),
            Self::Collision(mode) => properties.collision = mode,
            Self::DisplayLod(mode) => properties.display_lod = mode.mode(),
            Self::CollisionLod(mode) => properties.collision_lod = mode.mode(),
        }
    }
}

/// 各项的单位、精度和拖动配置由公共摆放属性面板提供。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Property {
    HeightOffset,
    LodScreenError,
    LodHysteresis,
    LodSafeNear,
    LodCollisionError,
}

#[derive(Component, Clone, Copy)]
pub struct ValueField {
    pub property: Property,
    pub decimals: u8,
}

impl ValueField {
    pub fn slot(self, properties: &mut SourceMeshProperties) -> Option<&mut f32> {
        if self.property == Property::HeightOffset && properties.height == Some(SourceMeshHeight::SnapToGround) {
            // 面板读取只操作副本。确认编辑旧吸附的偏移时才改写为标准跟随。
            properties.height = Height::FollowTerrain.source();
        }
        match (
            self.property,
            &mut properties.height,
            &mut properties.display_lod,
            &mut properties.collision_lod,
        ) {
            (Property::HeightOffset, Some(SourceMeshHeight::FollowTerrain { offset }), _, _) => {
                Some(offset)
            }
            (Property::LodScreenError, _, Some(MeshLodMode::Override(display)), _) => {
                Some(&mut display.max_error_pixels)
            }
            (Property::LodHysteresis, _, Some(MeshLodMode::Override(display)), _) => {
                Some(&mut display.hysteresis_ratio)
            }
            (Property::LodSafeNear, _, _, Some(MeshLodMode::Override(collision))) => {
                Some(&mut collision.safe_near_meters)
            }
            (Property::LodCollisionError, _, _, Some(MeshLodMode::Override(collision))) => {
                Some(&mut collision.max_error_meters)
            }
            _ => None,
        }
    }

    pub fn value(self, mut properties: SourceMeshProperties) -> Option<f32> {
        self.slot(&mut properties).copied()
    }
}

#[derive(Component, Clone, Copy)]
pub struct NumericSlot(pub ValueField);

#[derive(Component, Clone, Copy, Default)]
pub struct ReadStatus;

#[derive(Component, Clone, Copy, Default, PartialEq)]
pub struct GeometrySummary(pub Option<feathrise_editor_animation_model::data::MeshGeometry>);
