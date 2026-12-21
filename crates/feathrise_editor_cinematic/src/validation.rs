//! 只在实窗验收时借出正在展示的演出和选择，避免测试获得后台任务和可写草稿。
use super::*;
use feathrise_editor_documents_model::session::cinematic::validation::StudioView;

pub(super) fn read(world: &World) -> Option<StudioView<'_>> {
    let s = world.get_resource::<Studio>()?;
    Some(StudioView {
        film: s.timeline.as_ref().map(|timeline| timeline.film.as_ref()),
        bytes: s.timeline.as_ref().map(|timeline| &timeline.bytes),
        current: s.key == active(world.resource::<DocumentState>()),
        busy: s.job.is_some(),
        notice: &s.notice,
        lane: s.draft.lane,
        kind: s.draft.kind,
        camera: match s.draft.selection { Some(Item::Camera(index)) => Some(index), _ => None },
        name: &s.draft.form.name,
        at: &s.draft.form.at,
        smooth: s.draft.form.smooth,
        edited: s.has_form_edits(),
        playing: s.playing,
        previewing: s.previewing,
        cursor: s.cursor,
    })
}
