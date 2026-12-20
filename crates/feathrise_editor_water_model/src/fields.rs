//! 水体预设字段身份与表单、预览共用的取值范围。

/// 中央表单中的一个可编辑标量或名称。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterPresetField {
    Label,
    BaseColor(usize),
    Roughness,
    Reflectance,
    TroughDarkening,
    ShoreWaveAttenuation,
    WaveDirection { wave: usize, component: usize },
    WaveAmplitude(usize),
    WaveWavelength(usize),
    WaveSpeed(usize),
    WaveSteepness(usize),
    NormalTile(usize),
    NormalVelocity { layer: usize, component: usize },
    NormalStrength(usize),
}

impl WaterPresetField {
    pub const fn accepts_text(self) -> bool {
        matches!(self, Self::Label)
    }
}

/// 表单校验和公共拖动控件使用同一物理范围。方向分量与滚动速度允许负数。
pub fn range(field: WaterPresetField) -> (f32, f32) {
    use WaterPresetField::*;
    match field {
        BaseColor(_) | Roughness | Reflectance | TroughDarkening | WaveSteepness(_) => (0.0, 1.0),
        ShoreWaveAttenuation => (0.1, 8.0),
        WaveAmplitude(_) => (0.0, 10.0),
        WaveWavelength(_) => (0.1, 100_000.0),
        WaveSpeed(_) => (0.0, 1_000.0),
        NormalTile(_) => (0.01, 100_000.0),
        NormalStrength(_) => (0.0, 4.0),
        NormalVelocity { .. } | WaveDirection { .. } => (f32::MIN, f32::MAX),
        Label => unreachable!("名称由文字控件处理"),
    }
}
