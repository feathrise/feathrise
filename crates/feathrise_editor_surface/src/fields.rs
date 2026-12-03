//! 地表三个顶部分区的固定字段编排；不计算材质、不读取纹理或改写作者协议。

use bevy::prelude::*;
use feathrise_editor_ui::colors;
use feathrise_scene_content::SurfaceProjection;

use super::components::{SurfaceButtonKind, SurfaceNumericInput};
use super::types::{
    SurfacePresetAction, SurfacePresetEditorState, SurfacePresetField, SurfaceSection, SurfaceTab,
    SurfaceTextureField,
};
use super::widgets::{action_button, group, label_field, numeric_field, readonly, row, text_font, texture_row};

#[derive(Component)]
pub(super) struct TileSensitivityText;

pub(super) fn spawn_fields(
    parent: &mut ChildSpawnerCommands,
    face: &Handle<Font>,
    state: &SurfacePresetEditorState,
    tab: &SurfaceTab,
) {
    let descriptor = &tab.draft.descriptor;
    let number = |fields: &mut ChildSpawnerCommands, label: &str, field, value| {
        numeric_field(fields, face, SurfaceNumericInput(tab.id, field), label, value, state.busy());
    };
    match tab.section {
        SurfaceSection::Textures => {
            group(
                parent,
                face,
                "地表资料",
                "稳定 ID 不可在普通编辑中修改；场景继续按原引用识别此预设。",
                |body| {
                    row(body, |grid| {
                        label_field(grid, face, state, &descriptor.label);
                    });
                },
            );
            group(
                parent,
                face,
                "作者纹理",
                "点击对应通道的「选择图片」，在活动文件窗口选择 PNG/JPG/JPEG。确认后在此预览源图。",
                |body| {
                    texture_row(
                        body,
                        face,
                        "基础色 · sRGB",
                        descriptor.base_color_texture_path.as_deref(),
                        SurfaceTextureField::BaseColor,
                    );
                    texture_row(
                        body,
                        face,
                        "切线法线 · 线性",
                        descriptor.normal_texture_path.as_deref(),
                        SurfaceTextureField::Normal,
                    );
                    texture_row(
                        body,
                        face,
                        "ARM + 高度 · 线性",
                        descriptor.arm_height_texture_path.as_deref(),
                        SurfaceTextureField::ArmHeight,
                    );
                    readonly(
                        body,
                        face,
                        "ARM 通道：R＝遮蔽，G＝粗糙度，B＝金属度，A＝高度。空路径保留内部中性回退。",
                    );
                },
            );
        }
        SurfaceSection::Material => {
            group(
                parent,
                face,
                "基础色乘色",
                "四个分量均为 0—1 的 sRGBA；保留原纹理乘色规则。",
                |body| {
                    let labels = ["R · 红", "G · 绿", "B · 蓝", "A · 透明度"];
                    for channels in [0..2, 2..4] {
                        row(body, |grid| {
                            for channel in channels {
                                number(grid, labels[channel], SurfacePresetField::BaseColor(channel),
                                    descriptor.base_color_srgba[channel]);
                            }
                        });
                    }
                },
            );
            group(
                parent,
                face,
                "表面反射",
                "粗糙度与金属度继续使用原乘数和 0—1 范围。",
                |body| {
                    row(body, |grid| {
                        number(grid, "粗糙度乘数", SurfacePresetField::Roughness, descriptor.perceptual_roughness);
                        number(grid, "金属度乘数", SurfacePresetField::Metallic, descriptor.metallic);
                    });
                },
            );
            group(
                parent,
                face,
                "法线",
                "强度非负；仅按作者源的 DirectX/OpenGL 约定翻转 Y。",
                |body| {
                    row(body, |grid| {
                        number(grid, "法线强度", SurfacePresetField::NormalStrength, descriptor.normal_strength);
                    });
                    action_button(
                        body,
                        face,
                        if descriptor.normal_y_flip {
                            "法线 Y：反转（DX）"
                        } else {
                            "法线 Y：原样（GL）"
                        },
                        SurfacePresetAction::ToggleNormalY,
                        SurfaceButtonKind::Ordinary,
                        descriptor.normal_y_flip,
                    );
                },
            );
        }
        SurfaceSection::Mapping => {
            group(
                parent,
                face,
                "世界映射",
                "平铺尺寸是一张纹理覆盖的世界米数。通过顶栏保存后应用到引用该预设的地形。陡坡可切换三平面投影。",
                |body| {
                    row(body, |grid| {
                        number(grid, "平铺尺寸", SurfacePresetField::TileMeters, descriptor.tile_meters);
                    });
                    row(body, |hints| {
                        hints.spawn((
                            Text::new("左拖调节 · 单击输入 · 右拖调灵敏度"),
                            text_font(face, 11.0),
                            TextColor(colors::TEXT_MUTED),
                            TextLayout::new(Justify::Left, LineBreak::AnyCharacter),
                            Node {
                                flex_basis: Val::Px(200.0),
                                flex_grow: 1.0,
                                min_width: Val::Px(0.0),
                                max_width: Val::Percent(100.0),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        hints.spawn((
                            TileSensitivityText,
                            Text::default(),
                            text_font(face, 11.0),
                            TextColor(colors::TEXT_MUTED),
                            TextLayout::no_wrap(),
                            Pickable::IGNORE,
                        ));
                    });
                    readonly(body, face, "投影方式");
                    row(body, |projection| {
                        for (mode, label) in [
                            (SurfaceProjection::WorldXz, "世界 XZ"),
                            (SurfaceProjection::Triplanar, "三平面"),
                        ] {
                            action_button(
                                projection, face, label, SurfacePresetAction::SetProjection(mode),
                                SurfaceButtonKind::Ordinary, descriptor.projection == mode,
                            );
                        }
                    });
                },
            );
            group(
                parent,
                face,
                "高度混合",
                "使用 ARM 的 A 通道，强度非负。",
                |body| {
                    row(body, |grid| {
                        number(grid, "高度混合强度", SurfacePresetField::HeightBlendStrength,
                            descriptor.height_blend_strength);
                    });
                },
            );
            group(
                parent,
                face,
                "技能形变响应",
                "这不是 PBR 反射参数。0 不下沉，1 使用完整技能浅坑深度；硬表面可设为 0.1。",
                |body| {
                    row(body, |grid| {
                        number(grid, "浅坑响应", SurfacePresetField::CraterResponse, descriptor.crater_response);
                    });
                },
            );
        }
    }
}
