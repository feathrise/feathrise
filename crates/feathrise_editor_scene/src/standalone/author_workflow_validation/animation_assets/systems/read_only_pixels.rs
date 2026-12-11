//! 在只读动画标签保持不变时，从真实窗口连续采样夹具三角形与对应相机状态。

use super::capture_window;
use crate::ui::asset_preview::{AssetPreviewState, AssetPreviewWorkspace};
use bevy::{
    camera::{RenderTarget, primitives::Aabb, visibility::{RenderLayers, VisibleEntities}},
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::UiGlobalTransform,
};
use feathrise_editor_animation_model::{
    media::AssetPreviewCanvas, preview::PreviewRuntime, resources::BindingState,
};
use serde_json::{Value, json};
use std::{any::TypeId, collections::VecDeque, path::PathBuf,
    sync::{Mutex, mpsc::{self, Receiver, TryRecvError}}, time::{Duration, Instant}};

const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Owner { tab: u64, root: Entity, generation: u64 }

#[derive(Clone, Copy, Debug, PartialEq)]
struct View { camera: Entity, root: Entity, target: Option<AssetId<Image>>, region: URect }

struct Snapshot { owner: Owner, view: View, culled_in: bool, details: Value }

struct Frame { image: image::RgbImage, pixels: usize, row_run: usize }

struct Pending {
    requested: Snapshot,
    image: Mutex<Receiver<Image>>,
    readback: Option<Task<Result<Frame, String>>>,
}

#[derive(Resource, Default)]
struct Capture {
    start: Option<Instant>,
    pending: Option<Pending>,
    last: Option<Frame>,
    first: Option<Value>,
    recent: VecDeque<Value>,
    samples: usize,
    positive: Option<(Owner, View)>,
    save: Option<Task<Result<Value, String>>>,
}

pub(super) fn advance(world: &mut World, path: &str) -> Result<Option<Value>, String> {
    world.init_resource::<Capture>();
    let result = world.resource_scope(|world, mut capture: Mut<Capture>| capture.poll(world, path));
    if !matches!(&result, Ok(None)) { world.remove_resource::<Capture>(); }
    result
}

impl Capture {
    fn poll(&mut self, world: &mut World, path: &str) -> Result<Option<Value>, String> {
        if let Some(save) = self.save.as_mut() { return check_ready(save).transpose(); }
        let elapsed = self.start.get_or_insert_with(Instant::now).elapsed();
        let current = snapshot(world, path);
        let result = if let Some(pending) = self.pending.as_mut() {
            if pending.readback.is_none() {
                match pending.image.get_mut().map_err(|_| "只读截图接收器已失效")?.try_recv() {
                    Ok(image) => {
                        let region = pending.requested.view.region;
                        pending.readback = Some(IoTaskPool::get().spawn(async move {
                            let image = image.try_into_dynamic().map_err(|error| error.to_string())?.into_rgb8();
                            let (pixels, row_run) = triangle_pixels(&image, region);
                            Ok(Frame { image, pixels, row_run })
                        }));
                    }
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => return self.finish(Some("只读截图在回读前失效".into())),
                }
            }
            pending.readback.as_mut().and_then(check_ready)
        } else { None };
        if let Some(result) = result {
            let requested = self.pending.take().ok_or("只读画面已丢失截图请求身份")?.requested;
            let frame = result?;
            let same_view = current.as_ref().is_some_and(|after| after.owner == requested.owner && after.view == requested.view);
            // 三角形应是一块蓝灰面。参考线即使有零星同色像素，也达不到面内部的一段连续宽度。
            let positive = same_view && requested.culled_in && current.as_ref().is_some_and(|after| after.culled_in)
                && frame.pixels >= 64 && frame.row_run >= 9;
            // 初始化可能更换完整根；旧样本只记失败，必须连续两次验证同一新根及相机。
            let identity = (requested.owner, requested.view);
            let settled = positive && self.positive == Some(identity);
            self.positive = positive.then_some(identity);
            self.samples += 1;
            let sample = json!({"sample":self.samples,"elapsed_ms":elapsed.as_millis() as u64,
                "pixels":frame.pixels,"longest_blue_run":frame.row_run,"same_view":same_view,"positive":positive,
                "requested":requested.details,"received":current.as_ref().map(|after| &after.details)});
            if self.first.is_none() { self.first = Some(sample.clone()); }
            if self.recent.len() == 8 { self.recent.pop_front(); }
            self.recent.push_back(sample);
            self.last = Some(frame);
            if settled { return self.finish(None); }
        }
        if elapsed >= TIMEOUT { return self.finish(Some("同代模型未连续两次绘出可见三角形".into())); }
        if self.pending.is_none() && let Some(current) = current {
            // Bevy 负责异步截图实体的生命周期；取消时只丢弃接收端，迟到回执不能污染下一次验收。
            let (sender, image) = mpsc::sync_channel(1);
            capture_window(world, move |image, _| { let _ = sender.try_send(image); });
            self.pending = Some(Pending { requested: current, image: Mutex::new(image), readback: None });
        }
        Ok(None)
    }

    fn finish(&mut self, failure: Option<String>) -> Result<Option<Value>, String> {
        self.pending.take();
        let output = PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("动画截图缺少自有目录")?);
        let filename = if failure.is_some() { "animation-read-only-failed.png" } else { "animation-read-only.png" };
        let frame = self.last.take();
        let report_name = "animation-read-only-visibility.json";
        let proof = json!({"passed":failure.is_none(), "reason":failure, "readbacks":self.samples,
            "screenshot":frame.as_ref().map(|_| filename), "first":self.first,"recent":self.recent});
        self.save = Some(IoTaskPool::get().spawn(async move {
            if let Some(frame) = frame { frame.image.save(output.join(filename)).map_err(|error| error.to_string())?; }
            let report = output.join(report_name);
            let bytes = serde_json::to_vec_pretty(&proof).map_err(|error| error.to_string())?;
            std::fs::write(&report, bytes).map_err(|error| error.to_string())?;
            match failure {
                Some(reason) => Err(format!("{reason}，见 {}", report.display())),
                None => Ok(json!({"screenshot":filename,"visibility_report":report_name,"readbacks":proof["readbacks"]})),
            }
        }));
        Ok(None)
    }
}

fn snapshot(world: &mut World, path: &str) -> Option<Snapshot> {
    let media = world.resource::<AssetPreviewWorkspace>();
    let tab = media.expanded.as_ref().filter(|tab| media.central_active && tab.path == path)?.id;
    let preview = world.resource::<AssetPreviewState>();
    if preview.selected_path.as_deref() != Some(path) || preview.selected_tab != Some(tab) { return None; }
    let owner = Owner { tab, root: preview.scene_root()?, generation: preview.model.as_ref()?.generation };
    let camera = preview.validation_camera()?;
    let runtime = world.resource::<PreviewRuntime>();
    let binding = world.resource::<BindingState>();
    let bound = runtime.weight_frame_root(binding, path);
    let animation = json!({"original_hidden_by_animation":runtime.in_place_hidden_scene == Some(owner.root),
        "active":binding.active,"ready":binding.ready(),"binding_revision":binding.revision,
        "runtime_revision":runtime.binding_revision,"embedded":binding.embedded(),
        "identity":binding.identity.as_ref().map(|identity| json!({"model":identity.model,"source":identity.source,
            "request":identity.request,"revision":identity.revision,"embedded_generation":identity.embedded_generation})),
        "bound_root":bound.map(|root| format!("{root:?}"))});
    let target = match world.get::<RenderTarget>(camera) {
        Some(RenderTarget::Image(target)) => Some(target.handle.id()),
        _ => None,
    };
    let status = preview.status.clone();
    let rendering = preview.render_visible;
    let region = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .single(world).ok().map(|(node, transform)| {
            let center = transform.translation;
            let half = node.size() * Vec2::new(0.24, 0.39);
            URect::from_corners((center - half).as_uvec2(), (center + half).as_uvec2())
        }).unwrap_or_default();
    let view = View { camera, root: bound.unwrap_or(owner.root), target, region };
    let (native, native_visible) = root_details(world, owner.root, camera);
    let bound_details = bound.map(|root| root_details(world, root, camera));
    let camera_component = world.get::<Camera>(camera);
    let culled_in = rendering && camera_component.is_some_and(|camera| camera.is_active) && target.is_some()
        && bound_details.as_ref().map_or(native_visible, |(_, visible)| *visible);
    let details = json!({"asset":path,"tab":tab,"generation":owner.generation,"status":status,
        "render_visible":rendering,"original":native,"animation":animation,
        "bound":bound_details.map(|(details, _)| details),"region":format!("{region:?}"),
        "camera":{"entity":format!("{camera:?}"),"active":camera_component.map(|camera| camera.is_active),
            "viewport_size":camera_component.and_then(Camera::physical_viewport_size).map(|size| size.to_array()),
            "projection":format!("{:?}",world.get::<Projection>(camera)),
            "pose":world.get::<GlobalTransform>(camera).map(|pose| pose.to_matrix().to_cols_array()),
            "target":format!("{:?}",world.get::<RenderTarget>(camera)),
            "layers":format!("{:?}",world.get::<RenderLayers>(camera))}});
    Some(Snapshot { owner, view, culled_in, details })
}

fn root_details(world: &mut World, root: Entity, camera: Entity) -> (Value, bool) {
    let mut hierarchy = world.query::<&Children>();
    let visible = world.get::<VisibleEntities>(camera).map(|entities| entities.get(TypeId::of::<Mesh3d>()));
    let mut matched = false;
    let meshes = hierarchy.query(world).iter_descendants(root).filter(|&entity| world.get::<Mesh3d>(entity).is_some())
        .take(8).map(|entity| {
            let in_camera = visible.is_some_and(|entities| entities.contains(&entity));
            matched |= in_camera;
            let mut details = visibility(world, entity);
            details["in_camera_visible_set"] = json!(in_camera);
            details["view_visible"] = json!(world.get::<ViewVisibility>(entity).map(|value| value.get()));
            details["aabb"] = json!(world.get::<Aabb>(entity).map(|bounds| format!("{bounds:?}")));
            details["world_matrix"] = json!(world.get::<GlobalTransform>(entity).map(|pose| pose.to_matrix().to_cols_array()));
            details
        }).collect::<Vec<_>>();
    (json!({"root":visibility(world, root),"meshes":meshes,"camera_mesh_count":visible.map(|entities| entities.len())}), matched)
}

fn visibility(world: &World, entity: Entity) -> Value {
    json!({"entity":format!("{entity:?}"),"visibility":format!("{:?}",world.get::<Visibility>(entity)),
        "inherited_visibility":world.get::<InheritedVisibility>(entity).map(|value| value.get()),
        "layers":format!("{:?}",world.get::<RenderLayers>(entity))})
}

fn triangle_pixels(image: &image::RgbImage, region: URect) -> (usize, usize) {
    let mut pixels = 0;
    let mut longest = 0;
    let max = region.max.min(UVec2::new(image.width(), image.height()));
    for y in (region.min.y..max.y).step_by(3) {
        let mut row_run = 0;
        for x in (region.min.x..max.x).step_by(3) {
            let [r, g, b] = image.get_pixel(x, y).0;
            if (42..=110).contains(&b) && b.saturating_sub(g) >= 5 && g.saturating_sub(r) >= 8 {
                pixels += 1;
                row_run += 1;
                longest = longest.max(row_run);
            } else { row_run = 0; }
        }
    }
    (pixels, longest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_grid_line_does_not_fill_a_row_of_the_model() {
        let mut image = image::RgbImage::from_pixel(240, 240, image::Rgb([184, 166, 138]));
        let region = URect::from_corners(UVec2::ZERO, UVec2::splat(240));
        let model = image::Rgb([36, 47, 53]);
        for i in 0..240 { image.put_pixel(i, i, model); }
        assert_eq!(triangle_pixels(&image, region), (80, 1));
        for y in 60..180 {
            for x in y / 2..240 - y / 2 { image.put_pixel(x, y, model); }
        }
        let (pixels, run) = triangle_pixels(&image, region);
        assert!(pixels >= 64 && run >= 9);
    }
}
