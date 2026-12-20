//! 水域预设输入校验与正式描述符写入。预览与保存共用同一字段规则。

use feathrise_editor_water_model::fields::{WaterPresetField, range};
use feathrise_scene_content::WaterPresetDescriptor;

pub(super) fn commit_field(
    descriptor: &mut WaterPresetDescriptor,
    field: WaterPresetField,
    value: &str,
) -> Result<(), String> {
    if field == WaterPresetField::Label {
        if value.trim().is_empty() {
            return Err("显示名称不能为空".to_owned());
        }
        descriptor.label = value.trim().to_owned();
        return Ok(());
    }
    let number = value
        .parse::<f32>()
        .map_err(|error| format!("数值格式无效：{error}"))?;
    if !number.is_finite() {
        return Err("水体参数必须是有限数".to_owned());
    }
    let (min, max) = range(field);
    if !(min..=max).contains(&number) { return Err("数值超出该字段允许范围".to_owned()); }
    match field {
        WaterPresetField::BaseColor(component) => {
            *descriptor
                .base_color_srgba
                .get_mut(component)
                .ok_or_else(|| "水色通道索引无效".to_owned())? = number;
        }
        WaterPresetField::Roughness => {
            descriptor.perceptual_roughness = number;
        }
        WaterPresetField::Reflectance => {
            descriptor.reflectance = number;
        }
        WaterPresetField::TroughDarkening => {
            descriptor.trough_darkening = number;
        }
        WaterPresetField::ShoreWaveAttenuation => {
            descriptor.shore_wave_attenuation = number;
        }
        WaterPresetField::WaveDirection { wave, component } => {
            *descriptor
                .macro_waves
                .get_mut(wave)
                .and_then(|wave| wave.direction.get_mut(component))
                .ok_or_else(|| "宏观波方向索引无效".to_owned())? = number;
        }
        WaterPresetField::WaveAmplitude(wave) => {
            descriptor
                .macro_waves
                .get_mut(wave)
                .ok_or_else(|| "宏观波索引无效".to_owned())?
                .amplitude_meters = number;
        }
        WaterPresetField::WaveWavelength(wave) => {
            descriptor
                .macro_waves
                .get_mut(wave)
                .ok_or_else(|| "宏观波索引无效".to_owned())?
                .wavelength_meters = number;
        }
        WaterPresetField::WaveSpeed(wave) => {
            descriptor
                .macro_waves
                .get_mut(wave)
                .ok_or_else(|| "宏观波索引无效".to_owned())?
                .speed_meters_per_second = number;
        }
        WaterPresetField::WaveSteepness(wave) => {
            descriptor
                .macro_waves
                .get_mut(wave)
                .ok_or_else(|| "宏观波索引无效".to_owned())?
                .steepness = number;
        }
        WaterPresetField::NormalTile(layer) => {
            descriptor
                .micro_normals
                .get_mut(layer)
                .ok_or_else(|| "微法线索引无效".to_owned())?
                .tile_meters = number;
        }
        WaterPresetField::NormalVelocity { layer, component } => {
            *descriptor
                .micro_normals
                .get_mut(layer)
                .and_then(|normal| normal.velocity_meters_per_second.get_mut(component))
                .ok_or_else(|| "微法线速度索引无效".to_owned())? = number;
        }
        WaterPresetField::NormalStrength(layer) => {
            descriptor
                .micro_normals
                .get_mut(layer)
                .ok_or_else(|| "微法线索引无效".to_owned())?
                .strength = number;
        }
        WaterPresetField::Label => unreachable!(),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene_content::{WaterMacroWave, WaterMicroNormalLayer};

    fn descriptor() -> WaterPresetDescriptor {
        WaterPresetDescriptor {
            id: "lake".to_owned(),
            aliases: Vec::new(),
            label: "湖".to_owned(),
            base_color_srgba: [0.0; 4],
            perceptual_roughness: 0.1,
            reflectance: 0.5,
            trough_darkening: 0.1,
            shore_wave_attenuation: 1.0,
            macro_waves: [WaterMacroWave {
                direction: [1.0, 0.0],
                amplitude_meters: 0.1,
                wavelength_meters: 4.0,
                speed_meters_per_second: 1.0,
                steepness: 0.2,
            }; 4],
            micro_normals: std::array::from_fn(|_| WaterMicroNormalLayer {
                texture_path: None,
                tile_meters: 1.0,
                velocity_meters_per_second: [0.0, 0.0],
                strength: 0.0,
            }),
        }
    }

    #[test]
    fn edits_each_wave_without_conflating_flow_or_other_layers() {
        let mut value = descriptor();
        commit_field(&mut value, WaterPresetField::WaveAmplitude(2), "0.45").unwrap();
        assert_eq!(value.macro_waves[2].amplitude_meters, 0.45);
        assert_eq!(value.macro_waves[1].amplitude_meters, 0.1);
        assert!(commit_field(&mut value, WaterPresetField::WaveSteepness(0), "2").is_err());
    }}
