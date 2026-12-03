//! 在本轮独占工程中测量真实地表工作台的宽窄排版，并等待交换链截图写入。

use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::IoTaskPool,
    window::PrimaryWindow,
};
use feathrise_editor_surface::SurfaceTexturePreview;
use feathrise_editor_surface_model::components::SurfaceEditorForm;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub(super) const ENABLED: &str = "FEATHRISE_SURFACE_WORKBENCH_LAYOUT_VALIDATION";

#[derive(Clone, Debug, Serialize)]
pub(super) struct LayoutProof {
    mode: &'static str,
    window: [u32; 2],
    form_bounds: [f32; 4],
    preview_bounds: [f32; 4],
    preview_repeats: f32,
    screenshot: &'static str,
}

pub(super) struct LayoutCapture {
    directory: PathBuf,
    wide_size: Option<Vec2>,
    stable_frames: u8,
    pending: Option<(async_channel::Receiver<Result<(), String>>, LayoutProof)>,
}

pub(super) fn owned_output_directory(project: &Path) -> Result<PathBuf, String> {
    let project = project.canonicalize().map_err(|error| error.to_string())?;
    let fixture = project.parent().ok_or("地表验收缺少独占根")?;
    let name = fixture.file_name().and_then(|name| name.to_str()).ok_or("地表验收缺少归属名")?;
    let directory = std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR")
        .and_then(|path| std::fs::canonicalize(path).ok())
        .ok_or("地表验收缺少自有截图目录")?;
    let owner = std::fs::read_to_string(fixture.join(".ccc-surface-authoring-owner"))
        .map_err(|error| format!("读取地表夹具归属失败：{error}"))?;
    if owner.trim() != name || !directory.starts_with(fixture) || directory.starts_with(&project) {
        return Err("地表验收需要本轮独占工程与独立截图目录".into());
    }
    Ok(directory)
}

impl LayoutCapture {
    pub(super) fn from_env(project: &Path) -> Result<Self, String> {
        Ok(Self {
            directory: owned_output_directory(project)?,
            wide_size: None,
            stable_frames: 0,
            pending: None,
        })
    }

    pub(super) fn drive(
        &mut self,
        world: &mut World,
        proofs: &mut Vec<LayoutProof>,
    ) -> Result<bool, String> {
        let window = world
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .single(world)
            .map_err(|_| "地表布局验收缺少唯一主窗口")?;
        if self.pending.is_some() {
            if !self.receive(proofs)? {
                return Ok(false);
            }
            self.stable_frames = 0;
            let mut window = world
                .get_mut::<Window>(window)
                .ok_or("地表布局验收主窗口被关闭")?;
            if proofs.len() == 1 {
                let wide = window.resolution.size();
                self.wide_size = Some(wide);
                window.set_maximized(false);
                window.resolution.set(900.0, wide.y);
            } else {
                let wide = self.wide_size.ok_or("地表布局验收缺少原窗口尺寸")?;
                window.resolution.set(wide.x, wide.y);
            }
            return Ok(false);
        }
        let Some((form, preview, repeats)) = layout(world) else {
            return Ok(false);
        };
        let narrow = proofs.len() == 1;
        // UI 排版和合法基础色连续就绪后才读交换链，避免截图赶上尺寸或纹理的上一帧。
        let stacked =
            preview.min.y >= form.max.y - 1.0 && (preview.min.x - form.min.x).abs() <= 1.0;
        let side_by_side =
            preview.min.x >= form.max.x - 1.0 && (preview.min.y - form.min.y).abs() <= 1.0;
        if !(if narrow { stacked } else { side_by_side }) {
            self.stable_frames = 0;
            return Ok(false);
        }
        self.stable_frames += 1;
        if self.stable_frames < 3 {
            return Ok(false);
        }
        if proofs.len() == 2 {
            return Ok(true);
        }
        let window = world
            .get::<Window>(window)
            .ok_or("地表布局验收主窗口被关闭")?;
        let physical = [window.physical_width(), window.physical_height()];
        let screenshot = if narrow {
            "surface-workbench-narrow.png"
        } else {
            "surface-workbench-wide.png"
        };
        self.request(
            world,
            if narrow { "stacked" } else { "side_by_side" },
            physical,
            (form, preview, repeats),
            screenshot,
        );
        Ok(false)
    }

    pub(super) fn capture_enlarged(
        &mut self,
        world: &mut World,
        proofs: &mut Vec<LayoutProof>,
        expected_repeats: f32,
    ) -> Result<bool, String> {
        if self.pending.is_some() {
            return self.receive(proofs);
        }
        let Some((form, preview, repeats)) = layout(world) else {
            return Ok(false);
        };
        if (repeats - expected_repeats).abs() >= 0.006 {
            return Ok(false);
        }
        let window = world
            .query_filtered::<&Window, With<PrimaryWindow>>()
            .single(world)
            .map_err(|_| "地表放大验收缺少唯一主窗口")?;
        let physical = [window.physical_width(), window.physical_height()];
        // 恢复原窗口尺寸后复拍，放大前后可以对照同一块显示区域。
        self.request(
            world,
            "enlarged",
            physical,
            (form, preview, repeats),
            "surface-workbench-enlarged.png",
        );
        Ok(false)
    }

    fn receive(&mut self, proofs: &mut Vec<LayoutProof>) -> Result<bool, String> {
        let (receiver, proof) = self.pending.as_ref().ok_or("地表布局缺少截图请求")?;
        match receiver.try_recv() {
            Ok(result) => result?,
            Err(async_channel::TryRecvError::Empty) => return Ok(false),
            Err(async_channel::TryRecvError::Closed) => {
                return Err("地表布局截图回执提前关闭".into());
            }
        }
        proofs.push(proof.clone());
        self.pending = None;
        Ok(true)
    }

    fn request(
        &mut self,
        world: &mut World,
        mode: &'static str,
        physical: [u32; 2],
        (form, preview, repeats): (Rect, Rect, f32),
        screenshot: &'static str,
    ) {
        let bounds = |rect: Rect| [rect.min.x, rect.min.y, rect.max.x, rect.max.y];
        let proof = LayoutProof {
            mode,
            window: physical,
            form_bounds: bounds(form),
            preview_bounds: bounds(preview),
            preview_repeats: repeats,
            screenshot,
        };
        let path = self.directory.join(screenshot);
        let (sender, receiver) = async_channel::bounded(1);
        world
            .spawn(Screenshot::primary_window())
            .observe(move |event: On<ScreenshotCaptured>| {
                let image = event.image.clone();
                let path = path.clone();
                let sender = sender.clone();
                IoTaskPool::get()
                    .spawn(async move {
                        let result = (|| {
                            let image = image
                                .try_into_dynamic()
                                .map_err(|error| error.to_string())?
                                .to_rgb8();
                            if [image.width(), image.height()] != physical {
                                return Err(format!(
                                    "截图尺寸 {:?} 与原窗口 {physical:?} 不符",
                                    image.dimensions()
                                ));
                            }
                            image.save(path).map_err(|error| error.to_string())
                        })();
                        let _ = sender.try_send(result);
                    })
                    .detach();
            });
        self.pending = Some((receiver, proof));
    }
}

fn layout(world: &mut World) -> Option<(Rect, Rect, f32)> {
    let mut forms = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform, &ChildOf), With<SurfaceEditorForm>>();
    let mut previews = world.query_filtered::<(Entity, &ComputedNode, &UiGlobalTransform, &ChildOf), With<SurfaceTexturePreview>>();
    let (form_node, form_transform, body) = forms.single(world).ok()?;
    let (preview, preview_node, preview_transform, preview_body) = previews.single(world).ok()?;
    if body.parent() != preview_body.parent() || form_node.is_empty() || preview_node.is_empty() {
        return None;
    }
    let form = Rect::from_center_size(form_transform.translation, form_node.size());
    let preview_bounds = Rect::from_center_size(preview_transform.translation, preview_node.size());
    Some((form, preview_bounds, preview_repeats(world, preview)?))
}

pub(super) fn active_preview_repeats(world: &mut World) -> Option<f32> {
    let preview = world.query_filtered::<Entity, With<SurfaceTexturePreview>>().single(world).ok()?;
    preview_repeats(world, preview)
}

fn preview_repeats(world: &mut World, preview: Entity) -> Option<f32> {
    world
        .query::<&Children>()
        .query(world)
        .iter_descendants(preview)
        .find_map(|child| {
            let (caption, state) = world.get::<Text>(child)?.as_str().split_once('\n')?;
            (state == "基础色纹理")
                .then(|| caption.strip_prefix("8 m × 8 m · 每边 ")?.strip_suffix(" 次")?.parse().ok())
                .flatten()
        })
}
