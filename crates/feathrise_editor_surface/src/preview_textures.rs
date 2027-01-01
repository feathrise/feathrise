//! 样块贴图单飞准备、分帧上传和整组采用。不会写入预设目录或场景。

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use bevy::{
    prelude::*,
    render::{
        Render, RenderApp, RenderSystems,
        extract_resource::{ExtractResource, ExtractResourcePlugin},
        render_asset::RenderAssets,
        render_resource::{TextureDimension, TextureFormat, TextureViewDimension},
        renderer::RenderDevice,
        texture::GpuImage,
    },
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};

use super::{
    helpers::{safe_asset_path, workspace_asset_root},
    persistence::bake_receipt::preview_slice_matches,
    preview_sample::prepare_sample_textures,
};

pub(super) type SourcePaths = [Option<String>; 3];
type FileStamps = [Option<(u64, SystemTime)>; 3];

#[derive(PartialEq, Eq)]
pub(super) struct TextureSource {
    pub root: Entity,
    pub paths: SourcePaths,
    pub resolution: [u32; 2],
    pub saved: Option<SavedSource>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SavedSource {
    pub preset: String,
    pub arrays: [String; 3],
    pub slice: u32,
}

pub(super) struct TextureBinding {
    pub handles: [Handle<Image>; 3],
    pub sources: Option<SourcePaths>,
    pub slice: u32,
}

struct SavedTextures {
    handles: [Handle<Image>; 3],
    slice: u32,
    verified: bool,
    shown: bool,
}

struct CheckedTextures {
    stamps: FileStamps,
    textures: Option<PreparedTextures>,
}

enum PreparedTextures {
    VerifiedSaved,
    Draft(Result<[Option<Image>; 3], String>),
}

struct PendingUpload {
    images: [Option<Image>; 3],
    handles: [Handle<Image>; 3],
}

#[derive(Clone)]
struct Upload {
    images: [AssetId<Image>; 3],
    saved_layout: Option<([u32; 2], u32)>,
    ready: Arc<AtomicBool>,
}

#[derive(Resource, Default, Clone, ExtractResource)]
#[extract_app(RenderApp)]
pub(super) struct UploadProbe(Option<Upload>);

pub(super) fn register(app: &mut App) {
    app.init_resource::<UploadProbe>()
        .add_plugins(ExtractResourcePlugin::<UploadProbe>::default());
    app.sub_app_mut(RenderApp)
        .add_systems(Render, confirm_upload.after(RenderSystems::PrepareAssets));
}

fn confirm_upload(probe: Option<Res<UploadProbe>>, images: Res<RenderAssets<GpuImage>>) {
    let formats = [TextureFormat::Rgba8UnormSrgb, TextureFormat::Rgba8Unorm, TextureFormat::Rgba8Unorm];
    if let Some(upload) = probe.as_ref().and_then(|probe| probe.0.as_ref())
        && !upload.ready.load(Ordering::Relaxed)
        && upload.images.iter().zip(formats)
            .all(|(id, format)| images.get(*id).is_some_and(|image| {
                upload.saved_layout.is_none_or(|([width, height], slice)| {
                    let descriptor = &image.texture_descriptor;
                    descriptor.dimension == TextureDimension::D2
                        && descriptor.format == format
                        && descriptor.size.width == width
                        && descriptor.size.height == height
                        && descriptor.size.depth_or_array_layers > slice
                        && image.texture_view_descriptor.as_ref().and_then(|view| view.dimension)
                            == Some(TextureViewDimension::D2Array)
                })
            }))
    {
        upload.ready.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct SampleTextures {
    source: Option<TextureSource>,
    generation: u64,
    stamps: Option<FileStamps>,
    job: Option<(u64, Task<CheckedTextures>)>,
    pending: Option<PendingUpload>,
    saved: Option<SavedTextures>,
    next_check: Option<Instant>,
    diagnostic: Option<String>,
    ready: bool,
}

impl SampleTextures {
    pub fn advance(
        &mut self,
        source: Option<TextureSource>,
        fallbacks: &[Handle<Image>; 3],
        device: &RenderDevice,
        asset_server: &AssetServer,
        images: &mut ResMut<Assets<Image>>,
        probe: &mut ResMut<UploadProbe>,
    ) -> Option<TextureBinding> {
        let now = Instant::now();
        if self.source != source {
            self.source = source;
            self.generation = self.generation.wrapping_add(1);
            self.stamps = None;
            self.next_check = Some(now);
            self.diagnostic = None;
            self.pending = None;
            self.saved = None;
            self.ready = false;
            probe.0 = None;
            if let Some(source) = &self.source {
                if source.paths.iter().all(Option::is_none) {
                    self.ready = true;
                    return Some(TextureBinding {
                        handles: fallbacks.clone(),
                        sources: Some(source.paths.clone()),
                        slice: 0,
                    });
                }
                // 按当前 GPU 的实际限制在后台解码前拦截无效尺寸，避免上传等待永远无回执。
                let limit = device.limits().max_texture_dimension_2d;
                let [width, height] = source.resolution;
                if width > limit || height > limit {
                    self.next_check = None;
                    self.diagnostic = Some(format!(
                        "样块贴图 {width} × {height} 超过显卡每边 {limit} 像素的限制",
                    ));
                } else if let Some(saved) = &source.saved
                    && let [Some(base), Some(normal), Some(arm)] = saved.arrays.each_ref()
                        .map(|path| asset_server.get_handle::<Image>(bevy::asset::AssetPath::from_path(path.as_ref())))
                {
                    // 借用场景已登记的数组。空地图仍按源图准备，只加载单份所需切片。
                    let handles = [base, normal, arm];
                    probe.0 = Some(Upload {
                        images: handles.each_ref().map(Handle::id),
                        saved_layout: Some((source.resolution, saved.slice)),
                        ready: Arc::default(),
                    });
                    self.saved = Some(SavedTextures {
                        handles,
                        slice: saved.slice,
                        verified: false,
                        shown: false,
                    });
                }
            }
        }
        // 换标签只推进代次，在途任务直到真正完成才让出工作槽。
        if let Some((generation, job)) = self.job.as_mut()
            && let Some(result) = check_ready(job)
        {
            let current = *generation == self.generation;
            self.job = None;
            if current {
                self.stamps = Some(result.stamps);
                match result.textures {
                    Some(PreparedTextures::VerifiedSaved) => {
                        if let Some(saved) = self.saved.as_mut()
                            && probe.0.as_ref().is_some_and(|upload| upload.ready.load(Ordering::Relaxed))
                        {
                            saved.verified = true;
                            self.diagnostic = None;
                        } else {
                            // 回执确认时数组仍不可用，直接准备草稿，避免等待失败的 GPU 绑定。
                            self.saved = None;
                            probe.0 = None;
                            self.stamps = None;
                            self.next_check = Some(now);
                        }
                    }
                    Some(PreparedTextures::Draft(Ok(images))) => {
                        self.diagnostic = None;
                        self.ready = false;
                        self.saved = None;
                        probe.0 = None;
                        self.pending = Some(PendingUpload {
                            images,
                            handles: fallbacks.clone(),
                        });
                    }
                    Some(PreparedTextures::Draft(Err(error))) => self.diagnostic = Some(error),
                    None => {}
                }
            }
        }
        let source = self.source.as_ref()?;
        if let Some(pending) = self.pending.as_mut() {
            // 每帧只登记一路。RenderApp 确认完整绑定可用前，样块继续使用上一组。
            if let Some(slot) = pending.images.iter().position(Option::is_some) {
                pending.handles[slot] = images.add(pending.images[slot].take().unwrap());
                return None;
            }
            if let Some(upload) = &probe.0 {
                if upload.ready.load(Ordering::Relaxed) {
                    let pending = self.pending.take().unwrap();
                    probe.0 = None;
                    self.ready = true;
                    return Some(TextureBinding {
                        handles: pending.handles,
                        sources: Some(source.paths.clone()),
                        slice: 0,
                    });
                }
            } else {
                probe.0 = Some(Upload {
                    images: pending.handles.each_ref().map(Handle::id),
                    saved_layout: None,
                    ready: Arc::default(),
                });
            }
            return None;
        }

        if let Some(saved) = self.saved.as_mut()
            && (!saved.shown || (saved.verified && !self.ready))
            && probe.0.as_ref().is_some_and(|upload| upload.ready.load(Ordering::Relaxed))
        {
            // 回执未核对前只显示已保存的材质，不能为可能过期的源图登记就绪。
            saved.shown = true;
            self.ready = saved.verified;
            return Some(TextureBinding {
                handles: saved.handles.clone(),
                sources: self.ready.then(|| source.paths.clone()),
                slice: saved.slice,
            });
        }
        if source.paths.iter().any(Option::is_some)
            && self.job.is_none()
            && self.next_check.is_some_and(|deadline| now >= deadline)
        {
            // 活动样块才查同路径源文件的更改。重采样和 Mip 构建仍只因来源变化启动。
            self.next_check = Some(now + Duration::from_secs(1));
            let root = workspace_asset_root();
            let paths = source.paths.clone();
            let resolution = source.resolution;
            let previous = self.stamps;
            let saved = self.saved.as_ref().and(source.saved.as_ref()).cloned();
            self.job = Some((
                self.generation,
                AsyncComputeTaskPool::get().spawn(async move {
                    let stamps = file_stamps(&root, &paths);
                    let textures = (Some(stamps) != previous)
                        .then(|| {
                            if saved.as_ref().is_some_and(|saved| preview_slice_matches(
                                &root, resolution, saved.slice, &saved.preset, &paths, &saved.arrays,
                            )) {
                                PreparedTextures::VerifiedSaved
                            } else {
                                PreparedTextures::Draft(prepare_sample_textures(&root, &paths, resolution))
                            }
                        });
                    CheckedTextures { stamps, textures }
                }),
            ));
        }
        None
    }

    pub fn phase(&self) -> &str {
        self.diagnostic.as_deref().unwrap_or(if self.ready {
            "三路材质已就绪"
        } else if self.saved.as_ref().is_some_and(|saved| saved.shown) {
            "正在核对源图 · 显示已保存材质"
        } else {
            "正在准备贴图"
        })
    }
}

fn file_stamps(root: &Path, paths: &SourcePaths) -> FileStamps {
    paths.each_ref().map(|path| {
        let path = safe_asset_path(root, path.as_deref()?).ok()?;
        let meta = path.metadata().ok()?;
        Some((meta.len(), meta.modified().ok()?))
    })
}
