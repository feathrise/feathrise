//! 共享小窗和展开视口的归一化投影，GLB、贴图和指针均以左上角为原点。

use super::{DVec2, MeshSelection, Rect, UvMode, Vec2};
use super::super::{MeshSurfaceAction, selection_geometry::PickSequence};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Projection {
    pub center: DVec2,
    pub scale: f64,
}

impl Projection {
    pub fn project(self, uv: Vec2) -> DVec2 {
        (uv.as_dvec2() - self.center) * self.scale + DVec2::splat(0.5)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Pick {
    pub start: Vec2,
    pub end: Vec2,
    pub extend: bool,
    pub mode: UvMode,
    ticket: u64,
}

#[derive(Default)]
pub(in crate::authoring::mesh_edit) struct UvViewport {
    pub mode: UvMode,
    pub edges: MeshSelection,
    pub offset: Vec2,
    pub marquee: Option<Rect>,
    pub(super) camera: Option<Projection>,
    picks: PickSequence<Pick>,
    pub after_pick: Option<MeshSurfaceAction>,
    pub(super) problem: Option<String>,
    fitted: Option<Projection>,
    islands: usize,
    pub(super) ticket: u64,
}

impl UvViewport {
    pub fn ready(&self) -> bool { self.fitted.is_some() && self.problem.is_none() }
    pub fn error(&self) -> Option<&str> { self.problem.as_deref() }
    pub fn cancel_pick(&mut self) {
        self.picks = PickSequence::default();
        self.after_pick = None;
    }

    pub(super) fn pending(&self) -> Option<Pick> { self.picks.current() }
    pub fn picking(&self) -> bool { self.pending().is_some() }

    pub(super) fn finish_pick(&mut self) -> Option<MeshSurfaceAction> {
        if self.picks.advance().is_some() { return None; }
        self.after_pick.take()
    }
    pub fn island_count(&self) -> usize { self.islands }

    // 即使两次拖动的起点、工具和选区相同，也不能接收已结束手势的画面。
    pub fn begin_drag(&mut self) { self.ticket = self.ticket.wrapping_add(1); }

    pub fn pick(&mut self, start: Vec2, end: Vec2, extend: bool) {
        if !self.ready() || !start.is_finite() || !end.is_finite() { return; }
        self.ticket = self.ticket.wrapping_add(1);
        if !extend { self.after_pick = None; }
        self.picks.push(Pick { start: start.clamp(Vec2::ZERO, Vec2::ONE),
            end: end.clamp(Vec2::ZERO, Vec2::ONE), extend, mode: self.mode, ticket: self.ticket }, extend);
    }

    pub fn fit(&mut self) {
        self.camera = None;
        self.cancel_pick();
    }

    pub fn pan(&mut self, delta: Vec2) {
        if let Some(mut camera) = self.camera.or(self.fitted) && delta.is_finite() {
            camera.center -= delta.as_dvec2() / camera.scale;
            self.camera = Some(camera);
            self.cancel_pick();
        }
    }

    pub fn zoom(&mut self, point: Vec2, factor: f32) {
        let Some(mut camera) = self.camera.or(self.fitted) else { return; };
        if !point.is_finite() || !factor.is_finite() || factor <= 0. { return; }
        // 保持光标下的 UV 不动。倍率只受源浮点格式可表达的最小间距限制。
        let unit = f64::from(f32::from_bits(1));
        let scale = (camera.scale * f64::from(factor)).clamp(unit, unit.recip());
        camera.center += (point.as_dvec2() - DVec2::splat(0.5)) * (camera.scale.recip() - scale.recip());
        camera.scale = scale;
        self.camera = Some(camera);
        self.cancel_pick();
    }

    pub fn uv_delta(&self, delta: Vec2) -> Vec2 {
        let Some(camera) = self.camera.or(self.fitted) else { return Vec2::ZERO; };
        let offset = (delta.as_dvec2() / camera.scale).as_vec2();
        if offset.is_finite() { offset } else { Vec2::ZERO }
    }

    pub(super) fn bind(&mut self, fitted: Projection, islands: usize) {
        self.fitted = Some(fitted);
        self.islands = islands;
    }

    /// 文档换代后不能按旧边号认领新网格。保留用户手动缩放，以便连续拖动同一岛。
    pub(super) fn invalidate(&mut self) {
        self.fitted = None;
        self.problem = None;
        self.islands = 0;
        self.edges = MeshSelection::default();
        self.cancel_pick();
        self.offset = Vec2::ZERO;
        self.marquee = None;
    }
}
