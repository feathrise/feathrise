//! 从公共预览的离屏目标回读样面，核对正式材质层表和实际平地、陡坡像素。

use crate::ui::asset_preview::AssetPreviewState;
use bevy::{
    prelude::*,
    render::{
        storage::{ShaderBuffer, ShaderBufferData},
        view::screenshot::{Screenshot, ScreenshotCaptured},
    },
    tasks::IoTaskPool,
};
use feathrise_editor_animation_model::media::{AssetPreviewContent, AssetPreviewPhase};
use feathrise_editor_core::{PresetWorkspaceTab, WorkspacePreviewModel};
use feathrise_editor_surface_model::components::SurfaceSampleMaterial;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Mutex,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LayerValues {
    pub tile_meters: f32,
    pub projection: f32,
}

pub(super) fn live_layer(world: &World, tab: u64) -> Option<LayerValues> {
    let material = active_material(world, tab)?;
    material.sources.as_ref()?;
    read_layer(world, &material.layer_table, 0)
}

pub(super) fn sources_current(world: &World, tab: u64, sources: &[Option<String>; 3]) -> bool {
    active_material(world, tab).and_then(|material| material.sources.as_ref()) == Some(sources)
}

fn active_material(world: &World, tab: u64) -> Option<&SurfaceSampleMaterial> {
    let model = world.get_resource::<WorkspacePreviewModel>()?;
    if model.tab != PresetWorkspaceTab::Surface(tab) {
        return None;
    }
    world.get::<SurfaceSampleMaterial>(model.root)
}

fn read_layer(world: &World, table: &Handle<ShaderBuffer>, index: usize) -> Option<LayerValues> {
    let table = world.get_resource::<Assets<ShaderBuffer>>()?.get(table)?;
    let ShaderBufferData::Initialized { data, .. } = &table.data else {
        return None;
    };
    // 正式索引材质层使用三个 vec4。分别读取第二、第三项的 z，检查真正用于渲染的平铺和投影。
    let layer = data.get(index.checked_mul(48)?..)?.get(..48)?;
    Some(LayerValues {
        tile_meters: f32::from_le_bytes(layer[24..28].try_into().ok()?),
        projection: f32::from_le_bytes(layer[40..44].try_into().ok()?),
    })
}

#[derive(Default)]
pub(super) struct Capture {
    pending: Option<Mutex<Receiver<CaptureResult>>>,
    ready_frames: u8,
}

type CaptureResult = Result<Option<Readback>, String>;

pub(super) enum Candidate<'a> {
    Bound(&'a [Option<String>; 3], Option<&'a Readback>),
    WetSoil(Option<&'a [Option<String>; 3]>, Option<&'a Readback>),
}

#[derive(Clone)]
pub(super) struct Readback {
    pub(super) observed_at: Instant,
    filename: &'static str,
    size: [u32; 2],
    flat: Vec<[u8; 3]>,
    slope: Vec<[u8; 3]>,
}

impl Readback {
    pub(super) fn proof(&self) -> Value {
        json!({"screenshot": self.filename, "size": self.size,
            "flat_pixels": self.flat.len(), "slope_pixels": self.slope.len(),
            "flat_range": range(&self.flat), "slope_range": range(&self.slope),
            "flat_median_brightness": median_brightness(&self.flat),
            "slope_median_brightness": median_brightness(&self.slope)})
    }

    pub(super) fn difference(&self, other: &Self) -> [f32; 2] {
        [
            difference(&self.flat, &other.flat),
            difference(&self.slope, &other.slope),
        ]
    }

    /// 湿泥在平地和陡坡上的多数探针应呈暖棕色，避免中性贴图的光照起伏误过关。
    fn shows_wet_soil(&self) -> bool {
        [&self.flat, &self.slope].into_iter().all(|pixels| {
            pixels.iter().filter(|[red, _, blue]| red.saturating_sub(*blue) >= 8).count() * 2
                > pixels.len()
        })
    }
}

impl Capture {
    pub(super) fn drive(
        &mut self,
        world: &mut World,
        tab: u64,
        expected: LayerValues,
        candidate: Candidate<'_>,
        filename: &'static str,
    ) -> Result<Option<Readback>, String> {
        if let Some(receiver) = self.pending.as_mut() {
            let result = match receiver
                .get_mut()
                .map_err(|error| error.to_string())?
                .try_recv()
            {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => return Err("地表样面 GPU 截图回执已关闭".into()),
            };
            self.pending = None;
            self.ready_frames = 0;
            return result;
        }
        let (sources, changed_from, require_wet_soil) = match candidate {
            Candidate::Bound(sources, previous) => (Some(sources), previous, false),
            Candidate::WetSoil(sources, previous) => (sources, previous, true),
        };
        let Some((target, probes)) = frame(world, tab, expected, sources) else {
            self.ready_frames = 0;
            return Ok(None);
        };
        self.ready_frames += 1;
        if self.ready_frames < 3 {
            return Ok(None); // 留出主世界提取、材质采用和离屏绘制的帧。
        }
        let directory = PathBuf::from(
            std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR")
                .ok_or("地表样面截图缺少独占输出目录")?,
        );
        let previous = changed_from.cloned();
        // 读回画布自己的 GPU 图像，排除文件窗口、按钮高亮和鼠标位置对取证的影响。
        let (sender, receiver) = mpsc::sync_channel(1);
        world.spawn(Screenshot::image(target)).observe(move |event: On<ScreenshotCaptured>| {
            let observed_at = Instant::now(); // PNG 编码和落盘耗时不计入 GPU 回读时点。
            let capture = event.image.clone();
            let probes = probes.clone();
            let path = directory.join(filename);
            let previous = previous.clone();
            let sender = sender.clone();
            IoTaskPool::get().spawn(async move {
                let result = (|| {
                    let pixels = capture.try_into_dynamic().map_err(|error| error.to_string())?.to_rgb8();
                    let sample = |coords: &[Vec2]| coords.iter().map(|point| {
                        let (x, y) = (point.x.round() as u32, point.y.round() as u32);
                        (x < pixels.width() && y < pixels.height()).then(|| pixels.get_pixel(x, y).0)
                    }).collect::<Option<Vec<_>>>();
                    let flat = sample(&probes[0]).ok_or("地表样面平地探针超出 RTT")?;
                    let slope = sample(&probes[1]).ok_or("地表样面陡坡探针超出 RTT")?;
                    let result = Readback { observed_at, filename, size: [pixels.width(), pixels.height()], flat, slope };
                    // 像素量化仅差一档可能来自抖动，清屏或未绘制帧也不能作为证明。
                    if range(&result.flat) <= 1 || range(&result.slope) <= 1
                        // 湿泥陡坡应能辨认纹理，少量明亮网格或背景误入不能让近黑画面通过。
                        || median_brightness(&result.slope) * 3 <= median_brightness(&result.flat)
                        || (require_wet_soil && !result.shows_wet_soil())
                        || previous.as_ref().is_some_and(|before| before.difference(&result)[1] <= 1.0)
                    {
                        return Ok(None);
                    }
                    pixels.save(path).map_err(|error| error.to_string())?;
                    Ok(Some(result))
                })();
                let _ = sender.try_send(result);
            }).detach();
        });
        self.pending = Some(Mutex::new(receiver));
        Ok(None)
    }
}

fn frame(
    world: &World,
    tab: u64,
    expected: LayerValues,
    sources: Option<&[Option<String>; 3]>,
) -> Option<(Handle<Image>, [Vec<Vec2>; 2])> {
    let model = world.get_resource::<WorkspacePreviewModel>()?;
    let material = active_material(world, tab)?;
    if sources.is_some_and(|expected| material.sources.as_ref() != Some(expected))
        || read_layer(world, &material.layer_table, 0)? != expected
    {
        return None;
    }
    let preview = world.get_resource::<AssetPreviewState>()?;
    let image = preview.validation_render_target()?;
    if preview.embedded_root != Some(model.root)
        || preview.scene_root() != Some(model.root)
        || !preview.preview_rendering()
        || !matches!(
            preview.content,
            AssetPreviewContent::Model {
                phase: AssetPreviewPhase::Ready,
                ..
            }
        )
    {
        return None;
    }
    let camera_id = preview.validation_camera()?;
    let camera = world.get::<Camera>(camera_id)?;
    if !camera.is_active {
        return None;
    }
    let pose = world.get::<GlobalTransform>(camera_id)?;
    let root = world.get::<GlobalTransform>(model.root)?;
    let size = world
        .resource::<Assets<Image>>()
        .get(&image)?
        .size()
        .as_vec2();
    let logical = camera.logical_viewport_size()?;
    // 固定样面取中部，避开转折处、边沿和参考尺。用实际相机投影换算 RTT 像素。
    let probes = |slope: bool| {
        [-2.0, -1.0, 0.0, 1.0, 2.0]
            .into_iter()
            .flat_map(|x| {
                [-0.6, -0.3, 0.0, 0.3, 0.6].into_iter().map(move |offset| {
                    let point = if slope {
                        Vec3::new(x, 1.75 - 2.0 * offset, -1.125 + offset)
                    } else {
                        Vec3::new(x, 0.0, 1.7 + offset)
                    };
                    camera
                        .world_to_viewport(pose, root.transform_point(point))
                        .ok()
                        .map(|point| point * size / logical)
                        .filter(|point| point.cmpge(Vec2::ZERO).all() && point.cmplt(size).all())
                })
            })
            .collect::<Option<Vec<_>>>()
    };
    Some((image, [probes(false)?, probes(true)?]))
}

fn range(pixels: &[[u8; 3]]) -> u8 {
    (0..3)
        .map(|channel| {
            let values = pixels.iter().map(|pixel| pixel[channel]);
            values.clone().max().unwrap_or(0) - values.min().unwrap_or(0)
        })
        .max()
        .unwrap_or(0)
}

fn median_brightness(pixels: &[[u8; 3]]) -> u16 {
    let mut brightness: Vec<u16> = pixels
        .iter()
        .map(|[r, g, b]| (u16::from(*r) + u16::from(*g) + u16::from(*b)) / 3)
        .collect();
    brightness.sort_unstable();
    brightness[brightness.len() / 2]
}

fn difference(before: &[[u8; 3]], after: &[[u8; 3]]) -> f32 {
    let sum = before
        .iter()
        .zip(after)
        .flat_map(|(before, after)| {
            before
                .iter()
                .zip(after)
                .map(|(before, after)| u32::from(before.abs_diff(*after)))
        })
        .sum::<u32>();
    sum as f32 / (before.len() * 3) as f32
}
