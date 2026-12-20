//! UV 小窗和展开视口共用一份布局、诊断与后台槽。任务只消费冻结快照，采用时核对来源、选区和拾取票据。

mod checks;
mod view;
#[cfg(test)]
mod tests;

pub(super) use checks::Inspection;
pub(super) use view::UvViewport;

use super::{MeshEditState, mesh_geometry::{WorldMesh, uv::Report}, native_source::NativeSource};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}, window::PrimaryWindow};
use feathrise_editor_mesh_model::{MeshOperations, surface::uv::{Frame, Layout, Request, Source}};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

#[cfg(test)]
use super::{material_nodes::Graph, selection::MeshSelection, types::UvMode};
#[cfg(test)]
use feathrise_editor_mesh_model::surface::uv::Projection;
#[cfg(test)]
use bevy::math::DVec2;

#[derive(Component)]
pub(crate) struct MeshUvPreview;

/// 输入回归从真实布局取三个面内点，避免把展开算法或固定屏幕位置写进夹具。
#[cfg(test)]
pub(super) fn face_centers(state: &MeshEditState) -> [Vec2; 3] {
    let mesh = state.surface_mesh().unwrap();
    let layout = feathrise_editor_mesh::test_support::load(state.surface_source().unwrap().node, mesh, state.surface_document().unwrap(),
        &AtomicBool::new(false)).unwrap();
    [0, 1, 2].map(|face| {
        let triangle = &mesh.face_sources(face).unwrap()[0];
        let [a, b, c] = layout.triangle(triangle, layout.fitted).unwrap();
        ((a + b + c) / 3.).as_vec2()
    })
}

#[derive(Default)]
pub(super) struct Cache {
    source: Weak<NativeSource>,
    mesh: Weak<WorldMesh>,
    request: Option<Request>,
    waiting_pick: Option<Request>,
    layout: Option<Arc<Layout>>,
    pending: Option<Task<Result<Frame, String>>>,
    cancel: Arc<AtomicBool>,
    image: Handle<Image>,
}

impl Cache {
    /// 先撤销发布资格，原任务直到真正返回才让出后台槽。切换检查或节点不改变几何选区。
    fn cancel_render(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.request = None;
        self.image = default();
    }

    fn bind(&mut self, view: &mut UvViewport, source: Weak<NativeSource>, mesh: Weak<WorldMesh>) {
        self.cancel_render();
        self.source = source;
        self.mesh = mesh;
        self.layout = None;
        self.waiting_pick = None;
        view.invalidate();
    }

    /// 切换检查或节点时取消旧图。选区变化仅撤回不再匹配的拾取，保留在途检查。
    fn prepare_input(&mut self, input: &Request) -> bool {
        if self.request.as_ref().is_some_and(|r| !r.same_content(input)) {
            self.cancel_render();
        }
        // 前一帧绘制还占用后台槽时，从首次排队起就绑定原选区。期间 A 全选等操作优先。
        let waiting = self.waiting_pick.take();
        if input.pick.is_none() { return true; }
        if waiting.is_some_and(|old| old.pick == input.pick && !old.same(input)) { return false; }
        if self.pending.is_some() { self.waiting_pick = Some(input.clone()); }
        true
    }

    fn adopt(&mut self, state: &mut MeshEditState, images: &mut Assets<Image>, input: &Request,
        done: Result<Frame, String>) {
        let Some(request) = self.request.as_ref() else { return; };
        // 诊断只依赖同源面角。即便选择在计算期间变化，仍复用完整检查结果。
        if request.checking && input.checking && state.uv_result().is_none() {
            let result = done.as_ref().map_err(Clone::clone)
                .and_then(|frame| frame.report.clone().ok_or_else(|| "没有 UV 检查结果".into()));
            state.surface.inspection.published = Some(checks::Published {
                source: self.source.clone(), mesh: self.mesh.clone(), result,
            });
        }
        if let Ok(Frame { layout: Some(layout), .. }) = &done {
            self.layout = Some(layout.clone());
        }
        let compatible = request.can_display(input);
        if request.pick.is_some() && request.pick == input.pick && (!compatible || done.is_err()) {
            state.surface.view.cancel_pick();
        }
        if !compatible { return; }
        let frame = match done {
            Ok(frame) => frame,
            Err(error) => {
                state.surface.view.problem = Some(format!("UV 视口更新失败，{error}"));
                self.image = default();
                return;
            }
        };
        if let Some(layout) = &frame.layout && !state.surface.view.ready() {
            state.surface.view.problem = None;
            state.surface.view.bind(layout.fitted, layout.count);
        }
        // 画面、三维选面和几何边同帧更新。其他来源或已换选区的旧票据没有写权限。
        if request.pick.is_some() {
            state.selected = frame.rendered.selected.clone();
            state.surface.view.edges = frame.rendered.edges.clone();
            state.pivot = None;
            // 后续命令经原输入入口再次核对文档，不能在绘图系统里直接写模型。
            if let Some(action) = state.surface.view.finish_pick() {
                state.request = Some(super::MeshEditAction::Surface(action));
            }
        }
        self.request = Some(frame.rendered);
        self.image = images.add(frame.image);
    }
}

pub(super) fn sync(operations: Res<MeshOperations>, mut state: ResMut<MeshEditState>, mut images: Option<ResMut<Assets<Image>>>,
    mut views: Query<(&mut ImageNode, &ComputedNode, &InheritedVisibility), With<MeshUvPreview>>,
    window: Query<&Window, With<PrimaryWindow>>, mut cache: Local<Cache>)
{
    let Some(images) = images.as_deref_mut() else { return; };
    // 后台全选和手势只占用输入，来源仍是同一份工作网格。重新绑定会清掉待核对的 UV 边集。
    let current = state.surface_source().filter(|_| state.surface_open() && !state.paint_open())
        .cloned().zip(state.surface_mesh().cloned()).zip(state.surface_document().cloned());
    let (source, mesh) = current.as_ref().map(|((s, m), _)| (Arc::downgrade(s), Arc::downgrade(m))).unwrap_or_default();
    if !cache.source.ptr_eq(&source) || !cache.mesh.ptr_eq(&mesh) {
        cache.bind(&mut state.surface.view, source, mesh);
    }
    // 上一笔仍在后台时允许继续按下和框选。新手势释放前保持其起始选区与票据，避免把后续
    // 框选的临时矩形混入前一笔画面，或在拖动中途更换选区。仍只有原先的一个后台任务。
    if state.surface.view.picking() && state.uv_dragging() { return; }
    let done = cache.pending.as_mut().and_then(check_ready);
    if done.is_some() { cache.pending = None; }
    if let Some(((source, mesh), document)) = current {
        let graph = state.nodes_open().then(|| Arc::downgrade(&state.surface.nodes.graph)).unwrap_or_default();
        if state.surface.view.pending().is_some_and(|p| p.mode != state.surface.view.mode || state.nodes_open() || state.moving()) {
            state.surface.view.cancel_pick();
        }
        // 最大边长由真实可见画布与窗口共同约束，隐藏的小窗不参与大视口分辨率计算。
        let (pixels, dpi) = views.iter().filter(|(_, node, visible)| visible.get() && node.size().min_element() > 0.)
            .map(|(_, node, _)| (node.size().min_element(), node.inverse_scale_factor()))
            .max_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((224., 1.));
        let limit = window.single().map_or(224., |w| w.physical_width().min(w.physical_height()) as f32);
        let size = pixels.min(limit).round().max(1.) as usize;
        let view = &state.surface.view;
        let mut input = Request { selected: state.selected.clone(), edges: view.edges.clone(), mode: view.mode,
            gesture: state.uv_dragging().then_some(view.ticket),
            camera: view.camera, offset: view.offset, marquee: view.marquee, pick: view.pending(),
            size, radius: 6. / f64::from((pixels * dpi).max(1.)), checking: state.checking_uv(), graph };
        if !cache.prepare_input(&input) {
            state.surface.view.cancel_pick();
            input.pick = None;
        }
        if let Some(done) = done {
            cache.adopt(&mut state, images, &input, done);
            input.selected = state.selected.clone();
            input.edges = state.surface.view.edges.clone();
            input.pick = state.surface.view.pending();
        }
        if cache.pending.is_none() && cache.request.as_ref().is_none_or(|r| !r.same(&input)) {
            cache.request = Some(input.clone());
            let layout = cache.layout.clone();
            let existing = state.uv_result().and_then(|report| report.as_ref().ok()).cloned();
            cache.cancel = Arc::new(AtomicBool::new(false));
            let cancel = cache.cancel.clone();
            let render = operations.surface.render;
            cache.pending = Some(AsyncComputeTaskPool::get().spawn(async move {
                render(input, Source {
                    node: source.node, primitives: &source.primitives, mesh: &mesh, document: &document,
                    layout, existing,
                }, &cancel)
            }));
        }
    }
    for (mut view, _, _) in &mut views {
        if view.image != cache.image {
            view.image = cache.image.clone();
            view.color = if cache.image == Handle::default() { Color::NONE } else { Color::WHITE };
        }
    }
}
