//! 后台读取原始 UV 面角，按输入进行一次拾取、诊断和绘制。结果由原文档任务决定是否采用。

mod analysis;
pub(super) mod draw;
mod heatmap;
pub(super) mod layout;
pub(super) mod pick;

use bevy::{math::DVec2, prelude::{Image, Vec2}};
use feathrise_editor_mesh_model::{
    check_cancel, geometry::WorldMesh, selection::MeshSelection,
    surface::uv::{Frame, Layout, Pick, Projection, Report, Request, Source}, tools::UvMode,
};
use std::sync::{Arc, Weak, atomic::AtomicBool};

pub(super) fn render(mut input: Request, source: Source, cancel: &AtomicBool) -> Result<Frame, String> {
    let Source { node, primitives, mesh, document, layout, existing } = source;
    check_cancel(cancel)?;
    if !input.graph.ptr_eq(&Weak::new()) {
        let graph = input.graph.upgrade().ok_or("材质节点已切换")?;
        return Ok(Frame { image: super::bake::preview(&graph, cancel)?, layout: None, report: None, rendered: input });
    }
    let layout = match layout {
        Some(data) => data,
        None => Arc::new(layout::load(node, mesh, document, cancel)?),
    };
    let projection = input.camera.unwrap_or(layout.fitted);
    if let Some(pick) = input.pick.take() {
        let selected = pick::select(&layout, mesh, projection, &input, pick, cancel)?;
        if pick.mode == UvMode::Edge { input.edges = selected; } else { input.selected = selected; }
    }
    let report = match (input.checking, existing) {
        (false, _) => None,
        (true, Some(report)) => Some(report),
        (true, None) => Some(Arc::new(analysis::analyze(mesh, primitives, &layout.uv, cancel)?)),
    };
    let image = draw::draw(&layout, mesh, projection, &input, report.as_deref(), cancel)?;
    Ok(Frame { image, layout: Some(layout), report, rendered: input })
}
