//! 每个作者 World 的演出会话。未确认表单按文件代次和修订停放，后台只占一个编辑槽。
use super::*;

pub(super) struct Job {
    pub(super) key: Identity,
    pub(super) task: Task<Result<Prepared, String>>,
    pub(super) editing: bool,
}
#[derive(Default)]
pub(super) struct FormDraft {
    pub(super) lane: Lane,
    pub(super) kind: Kind,
    pub(super) selection: Option<Item>,
    pub(super) selected_marker: usize,
    pub(super) form: Form,
    pub(super) baseline: Form,
    pub(super) baseline_kind: Kind,
    pub(super) settings: bool,
    pub(super) control_camera: bool,
    pub(super) control_player: bool,
    pub(super) policy: policy::Policy,
    pub(super) policy_changed: bool,
}
#[derive(Resource, Default)]
pub(super) struct Studio {
    pub(super) key: Option<Identity>,
    pub(super) timeline: Option<Arc<Timeline>>,
    pub(super) job: Option<Job>,
    pub(super) notice: String,
    pub(super) cursor: f32,
    pub(super) playing: bool,
    pub(super) sampling: bool,
    pub(super) previewing: bool,
    pub(super) draft: FormDraft,
    pub(super) drag_preview: Option<drag::Preview>,
    // 只停放有未应用输入的表单，跟着文档代次及修订复用原文档会话的上限。
    pub(super) parked: Vec<(Identity, FormDraft, f32)>,
    pub(super) form_revision: u64,
    pub(super) rendered_form: Option<u64>,
    pub(super) pending_text: bool,
}
