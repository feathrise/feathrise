//! 碰撞工作页的选择、显示和唯一后台任务。
use super::*;

#[derive(Resource, Default)]
pub(super) struct Panel {
    pub(super) selected: CollisionLayerId,
    pub(super) layout: Layout,
    pub(super) detail_page: DetailPage,
    pub(super) name_edit: Option<NameEdit>,
    pub(super) search: String,
    pub(super) status: String,
    pub(super) references: Option<ReferenceResults>,
    pub(super) reference_status: String,
    pub(super) reference_scope: ReferenceScope,
    pub(super) task: Option<Task<Result<Outcome, String>>>,
    pub(super) pending: Option<Pending>,
    pub(super) return_tab: Option<PresetWorkspaceTab>,
    pub(super) revision: u64,
}

impl Panel {
    pub(super) fn shows_references(&self) -> bool {
        self.layout == Layout::Matrix || self.detail_page == DetailPage::References
    }
    pub(super) fn clear_references(&mut self) {
        self.reference_status.clear();
        if let Some(old) = self.references.take() {
            // 旧查询可能包含整个工程的对象名称，换层时让后台回收旧结果。
            IoTaskPool::get().spawn(async move { drop(old) }).detach();
        }
    }
    pub(super) fn refresh(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn cancel_reference_read(&mut self, work: &mut CollisionWork) {
        if self.pending == Some(Pending::ReferenceRead) {
            self.pending = None;
            self.reference_status.clear();
            let job = (work.scan.take(), self.task.take());
            work.disk_busy = false;
            // 快速切层或修改规则时只撤销旧的只读请求，避免在交互帧回收大量引用。
            IoTaskPool::get().spawn(async move { drop(job) }).detach();
        }
    }

    pub(super) fn scan_references(&mut self, work: &mut CollisionWork, delete: bool) {
        self.cancel_reference_read(work);
        self.clear_references();
        let current = !delete && self.reference_scope == ReferenceScope::Current;
        if current && work.source.active_scene.is_none() {
            self.reference_status = "当前没有打开的场景".into();
        } else {
            // 视图只决定显示位置。范围、查询与删除校验始终由同一条主流程维护。
            work.deleting = delete.then_some(self.selected);
            work.scan = Some(Scan::new(
                self.selected,
                self.reference_scope,
                delete,
                &work.source,
            ));
            self.pending = (!delete).then_some(Pending::ReferenceRead);
            let message = if current {
                "正在检查当前场景…"
            } else {
                "正在检查所有场景和工程引用…"
            };
            if delete {
                self.status = message.into();
            } else {
                self.reference_status = message.into();
            }
        }
        self.refresh();
    }

    pub(super) fn load_visible_references(&mut self, work: &mut CollisionWork) {
        if self.shows_references()
            && !work.writing()
            && self
                .references
                .as_ref()
                .is_none_or(|result| !result.source.matches(&work.source))
        {
            self.scan_references(work, false);
        }
    }
}
