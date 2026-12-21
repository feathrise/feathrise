//! 规则编辑会话只保留表单、后台任务和保存检查点，正文由文档会话持有。
use super::*;

pub(super) struct Job {
    pub(super) key: Identity,
    pub(super) task: Task<Result<Reply, String>>,
    pub(super) change: Option<Change>,
    pub(super) deleted: Option<String>,
    pub(super) save: bool,
    pub(super) submitted: Option<Form>,
}
/// 工具切换只暂存尚未提交的字段；正文、历史和正在写盘的事务始终只有一份。
pub(super) struct PageDraft {
    pub(super) selection: Selection,
    pub(super) form: Form,
    pub(super) baseline: Form,
    pub(super) alternate: AlternateInputs,
    pub(super) return_to: Option<Selection>,
}
#[derive(Resource, Default)]
pub(super) struct Studio {
    pub(super) key: Option<Identity>,
    /// 绑定写入后等待同一修订完成解析，才允许按追加行号定位。
    pub(super) reveal: Option<(Identity, usize)>,
    pub(super) sheet: Option<Arc<Sheet>>,
    pub(super) sheet_path: Option<PathBuf>,
    pub(super) job: Option<Job>,
    pub(super) sel: Selection,
    pub(super) editing_item: bool,
    pub(super) form: Form,
    pub(super) alternate: AlternateInputs,
    pub(super) baseline: Form,
    pub(super) revision: u64,
    pub(super) notice: String,
    pub(super) suggest: Option<(Field, usize)>,
    pub(super) return_to: Option<Selection>,
    pub(super) files: persistence::Persistence,
    pub(super) parked: HashMap<SidebarPage, PageDraft>,
    pub(super) scene_scope: Option<SceneId>,
    pub(super) tags: [TagFilter; 3],
    pub(super) picker: Option<usize>,
}
impl Studio {
    pub(super) fn refresh(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
    pub(super) fn hydrate(&mut self) {
        self.form = self
            .sheet
            .as_ref()
            .map(|s| Form::load(&s.model, &self.sel, self.scene(self.sel.tab)))
            .unwrap_or_default();
        self.baseline = self.form.clone();
        self.alternate = default();
        self.suggest = None;
        self.refresh();
    }

    pub(super) fn matches_page(&self, page: &SidebarPage) -> bool {
        self.sel.tab == page.tab && self.scene_scope == page.scene
    }

    pub(super) fn switch_page(&mut self, page: SidebarPage, focus: &mut InputFocus) {
        if self.matches_page(&page) {
            return;
        }
        self.picker = None;
        if self.scene_scope != page.scene {
            self.tags = default();
        }
        let preserve =
            self.editing_item && (self.sel.tab == Tab::Locations || self.has_unsaved_input());
        // 同一规则文件中的跨场景草稿必须按稳定场景 ID 归还，不能只用表单种类复位。
        let previous = SidebarPage {
            tab: self.sel.tab,
            scene: std::mem::replace(&mut self.scene_scope, page.scene.clone()),
        };
        if preserve {
            self.parked.insert(
                previous,
                PageDraft {
                    selection: self.sel,
                    form: std::mem::take(&mut self.form),
                    baseline: std::mem::take(&mut self.baseline),
                    alternate: std::mem::take(&mut self.alternate),
                    return_to: self.return_to.take(),
                },
            );
        }
        let tab = page.tab;
        if let Some(saved) = self.parked.remove(&page) {
            self.sel = saved.selection;
            self.notice.clear();
            if let Some(sheet) = self
                .sheet
                .as_ref()
                .filter(|_| saved.selection.item.is_some())
            {
                // 其它工具的编辑与撤销共用同一份正文。回到原表单时绝不能沿用旧行号覆盖邻近条目。
                self.sel.item = sheet.position(tab, self.scene(tab), &saved.baseline.id);
                let latest = Form::load(&sheet.model, &self.sel, self.scene(tab));
                if latest != saved.baseline {
                    if saved.form == saved.baseline {
                        self.editing_item = self.sel.item.is_some();
                        self.hydrate();
                        return;
                    }
                    self.notice = if self.sel.item.is_some() {
                        "原条目已有其它修改，已保留填写。请用不同标识保存，或取消后重新编辑。"
                    } else {
                        "原条目已不存在，已保留填写。可作为新条目保存，也可以取消。"
                    }
                    .into();
                    self.sel.item = None;
                }
            }
            self.form = saved.form;
            self.baseline = saved.baseline;
            self.alternate = saved.alternate;
            self.return_to = saved.return_to;
            self.editing_item = true;
            self.suggest = None;
            self.refresh();
        } else {
            let item = self
                .sheet
                .as_ref()
                .and_then(|sheet| self.rows(sheet, tab).first().copied());
            self.select(
                Selection {
                    tab,
                    item,
                    ..default()
                },
                false,
                None,
                focus,
            );
        }
    }

    pub(super) fn has_parked_input(&self) -> bool {
        self.parked.values().any(|p| p.form != p.baseline)
    }
}
