//! 小窗和写入使用相同的线性空间求值器。只为连接的 PBR 通道分配像素，整图仅在后台生成。

use super::{AtomicBool, Graph, NodeKind, check_cancel};
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use feathrise_editor_animation_model::data::MeshSurfaceEdit;
use image::{ImageEncoder, codecs::png::PngEncoder};

struct Pixels {
    base: Vec<u8>,
    factors: Option<Vec<u8>>,
    emissive: Option<Vec<u8>>,
}

impl Graph {
    pub(in super::super) fn preview(&self, cancel: &AtomicBool) -> Result<Image, String> {
        const SIDE: u32 = 144;
        let pixels = self.render(SIDE, true, cancel)?;
        Ok(Image::new(
            Extent3d {
                width: SIDE,
                height: SIDE,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            pixels.base,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        ))
    }

    pub(in super::super) fn bake(&self, cancel: &AtomicBool) -> Result<MeshSurfaceEdit, String> {
        // 作者配方是分辨率无关的；当前工作台生成 512 方图，GLB 里的旧图片不参与缩放。
        const SIDE: u32 = 512;
        let png = |bytes: Vec<u8>| -> Result<Vec<u8>, String> {
            check_cancel(cancel)?;
            let mut out = Vec::new();
            PngEncoder::new(&mut out)
                .write_image(&bytes, SIDE, SIDE, image::ExtendedColorType::Rgba8)
                .map_err(|e| format!("无法编码节点贴图，{e}"))?;
            check_cancel(cancel)?;
            Ok(out)
        };
        let pixels = self.render(SIDE, false, cancel)?;
        Ok(MeshSurfaceEdit::Nodes {
            recipe: serde_json::to_value(self).map_err(|e| e.to_string())?,
            base: png(pixels.base)?,
            factors: pixels.factors.map(png).transpose()?,
            emissive: pixels.emissive.map(png).transpose()?,
        })
    }

    fn render(&self, side: u32, preview: bool, cancel: &AtomicBool) -> Result<Pixels, String> {
        check_cancel(cancel)?;
        let [rough, metal, glow] = self.maps;
        let allocate = || Vec::with_capacity((side * side * 4) as usize);
        let mut pixels = Pixels {
            base: allocate(),
            factors: (!preview && (rough.is_some() || metal.is_some())).then(allocate),
            emissive: (!preview && glow.is_some()).then(allocate),
        };
        // 从输出回溯一次，仅计算真正参与本次贴图的节点。共用的上游每像素只求值一次。
        let mut used = vec![false; self.nodes.len()];
        used[self.base] = true;
        if !preview {
            for &slot in self.maps.iter().flatten() {
                used[slot] = true;
            }
        }
        let mut values = vec![Vec3::ZERO; used.len()];
        let mut steps = Vec::new();
        for (i, node) in self.nodes.iter().enumerate().rev() {
            check_cancel(cancel)?;
            if !used[i] {
                continue;
            }
            if node.kind == NodeKind::Color {
                let [r, g, b] = node.color;
                let [r, g, b, _] = Color::srgb_u8(r, g, b).to_linear().to_f32_array();
                values[i] = Vec3::new(r, g, b);
            } else {
                for input in node.inputs {
                    used[input] = true;
                }
                steps.push((i, node));
            }
        }
        steps.reverse();
        for y in 0..side {
            check_cancel(cancel)?;
            for x in 0..side {
                let uv = (Vec2::new(x as f32, y as f32) + Vec2::splat(0.5)) / side as f32;
                // 单像素也可能依赖长节点链，按与网格属性读取相同的步长检查取消。
                for (step, &(i, node)) in steps.iter().enumerate() {
                    if step % 4096 == 0 { check_cancel(cancel)?; }
                    let [a, b] = node.inputs.map(|id| values[id]);
                    let amount = node.amount as f32;
                    let pos = uv * amount;
                    values[i] = match node.kind {
                        NodeKind::Checker => {
                            if pos.floor().element_sum() % 2. < 1. {
                                a
                            } else {
                                b
                            }
                        }
                        NodeKind::Gradient => a.lerp(b, pos.x.fract()),
                        NodeKind::Noise => a.lerp(b, noise(pos, node.amount)),
                        NodeKind::Mix => a.lerp(b, amount * 0.01),
                        NodeKind::Multiply => a.lerp(a * b, amount * 0.01),
                        NodeKind::Color => unreachable!(),
                    };
                }
                pixels.base.extend_from_slice(&srgb(values[self.base]));
                if let Some(bytes) = &mut pixels.factors {
                    let luminance = |id: usize| values[id].dot(Vec3::new(0.2126, 0.7152, 0.0722));
                    let byte = |v: f32| (255. * v).round() as u8;
                    bytes.extend_from_slice(&[
                        255,
                        byte(rough.map_or(0.75, luminance)),
                        byte(metal.map_or(0., luminance)),
                        255,
                    ]);
                }
                if let (Some(bytes), Some(id)) = (&mut pixels.emissive, glow) {
                    bytes.extend_from_slice(&srgb(values[id]));
                }
            }
        }
        check_cancel(cancel)?;
        Ok(pixels)
    }
}

fn srgb(rgb: Vec3) -> [u8; 4] {
    Srgba::from(LinearRgba::rgb(rgb.x, rgb.y, rgb.z)).to_u8_array()
}

/// 周期格点两两共用随机值，平铺时单位 UV 两侧连续。
fn noise(pos: Vec2, period: u32) -> f32 {
    let x = pos.x.floor() as u32;
    let y = pos.y.floor() as u32;
    let t = pos.fract();
    let s = t * t * (Vec2::splat(3.) - 2. * t);
    let corner = |x, y| {
        let seed = UVec2::new(x % period, y % period);
        let mut v = seed.x.wrapping_mul(0x9e3779b1) ^ seed.y.wrapping_mul(0x85ebca77);
        v = (v ^ (v >> 16)).wrapping_mul(0x7feb352d);
        v = (v ^ (v >> 15)).wrapping_mul(0x846ca68b);
        (v ^ (v >> 16)) as f32 / u32::MAX as f32
    };
    let row = |y| corner(x, y).lerp(corner(x.wrapping_add(1), y), s.x);
    row(y).lerp(row(y.wrapping_add(1)), s.y)
}
