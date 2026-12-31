//! 体检查阅沿用原文档报告。后台按路径覆盖同工程内的检查，定位仅授权当前面板的行。
use super::*;

#[derive(Resource, Clone)]
pub struct GlbHealth {
    pub project: AnimationProjectIdentity,
    pub files: Arc<[HealthFile]>,
    ticket: std::sync::Weak<AtomicBool>,
}

impl GlbHealth {
    pub(super) fn from_view(view: &Inspection, files: Arc<[HealthFile]>) -> Self {
        Self { project: view.project.clone(), files, ticket: Arc::downgrade(&view.cancel) }
    }

    pub fn group_count(&self) -> usize { self.files.last().map_or(0, |file| file.end) }

    pub fn group(&self, index: usize) -> Option<(&HealthFile, &[usize])> {
        let file = self.files.get(self.files.partition_point(|f| f.end <= index))?;
        let start = file.end - file.report.groups.len();
        Some((file, file.report.groups.get(index - start)?))
    }

    pub fn current(&self) -> bool {
        self.ticket.upgrade().is_some_and(|ticket| !ticket.load(Ordering::Acquire))
    }

    pub fn active(&self, file: &HealthFile) -> bool {
        self.current() && self.files.last().is_some_and(|last| Arc::ptr_eq(&file.report, &last.report))
    }

    pub fn can_locate(&self, file: &HealthFile, index: usize) -> bool {
        self.active(file) && file.report.data.issues.get(index).is_some_and(|i| locatable(i.owner))
    }

    pub fn action(&self, index: Option<usize>) -> GlbHealthAction {
        GlbHealthAction { ticket: self.ticket.clone(), index }
    }
}

pub(super) fn merge(previous: &[HealthFile], mut file: HealthFile, cancel: &AtomicBool)
    -> Result<Arc<[HealthFile]>, String> {
    // 在原工作槽维护前缀下标。关闭标签只撤回跳转资格，检查 B 不能清除 A 的未解决问题。
    let mut files = Vec::new();
    let mut end = 0;
    for old in previous {
        if cancel.load(Ordering::Acquire) { return Err("GLB 资源操作已取消".into()); }
        if old.path == file.path || old.report.groups.is_empty() { continue; }
        end += old.report.groups.len();
        files.push(HealthFile { end, ..old.clone() });
    }
    file.end = end + file.report.groups.len();
    files.push(file);
    Ok(files.into())
}

pub(super) fn locatable(owner: GlbResourceId) -> bool {
    matches!(owner.kind, "nodes" | "animations" | "meshes" | "skins" | "materials"
        | "textures" | "images" | "cameras")
}

#[test]
fn only_a_recheck_of_the_same_file_replaces_its_groups() {
    use crate::data::{GlbDependencies, GlbDependencyIssue};
    let cancel = AtomicBool::new(false);
    let check = |path: &str, count: usize| {
        let data = GlbDependencies { issues: (0..count).map(|index| GlbDependencyIssue {
            owner: GlbResourceId { kind: "materials", index }, missing: None, reason: format!("bad {index}"),
        }).collect(), ..default() };
        let report = Arc::new(DependencyReport { groups: groups(&data, &cancel).unwrap(),
            data, resource_count: count, rows: Vec::new(), selected: 0 });
        HealthFile { path: path.into(), generation: Some(1), cursor: 2, report, end: 0 }
    };
    let a = check("east/gate.glb", 2);
    let b = check("west/gate.glb", 0);
    let first = merge(&[], a.clone(), &cancel).unwrap();
    let ticket = Arc::new(AtomicBool::new(false));
    let health = GlbHealth {
        project: AnimationProjectIdentity { asset_root: "assets".into(), context: Some(7) },
        ticket: Arc::downgrade(&ticket), files: merge(&first, b.clone(), &cancel).unwrap(),
    };
    assert_eq!(health.group_count(), 2);
    let (old, rows) = health.group(1).unwrap();
    assert!(Arc::ptr_eq(&old.report, &a.report));
    assert_eq!(rows, [1]);
    assert!(!health.can_locate(old, 1));
    let both = merge(&health.files, check("west/gate.glb", 1), &cancel).unwrap();
    assert_eq!(both.last().unwrap().end, 3);
    let repaired = merge(&both, check("east/gate.glb", 0), &cancel).unwrap();
    assert_eq!(repaired[0].path, b.path);
    assert_eq!(repaired.last().unwrap().end, 1);
    cancel.store(true, Ordering::Release);
    assert!(merge(&repaired, b, &cancel).is_err());
}

/// None 在原文档重做整份检查。Some 采用该次报告内的原始行号。
#[derive(Message)]
pub struct GlbHealthAction {
    ticket: std::sync::Weak<AtomicBool>,
    index: Option<usize>,
}

pub(super) fn groups(data: &crate::data::GlbDependencies, cancel: &AtomicBool) -> Result<Vec<Vec<usize>>, String> {
    let mut groups = Vec::<Vec<usize>>::new();
    let mut keys = std::collections::HashMap::new();
    for (index, issue) in data.issues.iter().enumerate() {
        if cancel.load(Ordering::Acquire) { return Err("GLB 资源操作已取消".into()); }
        // 同一越界目标可能由不同字段引用。没有结构化目标时只合并同文档内相同的原始原因。
        let key = (issue.missing, issue.missing.is_none().then_some(issue.reason.as_str()));
        let group = *keys.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(index);
    }
    Ok(groups)
}

#[test]
fn missing_resource_keeps_every_owner_and_cancel_has_no_partial_result() {
    use crate::data::{GlbDependencies, GlbDependencyIssue};
    let missing = GlbResourceId { kind: "textures", index: 10 };
    let issue = |index, missing| GlbDependencyIssue {
        owner: GlbResourceId { kind: "materials", index }, missing, reason: format!("材质 {index} 引用纹理越界"),
    };
    let data = GlbDependencies {
        issues: vec![issue(3, Some(missing)), issue(5, None), issue(4, Some(missing))],
        ..Default::default()
    };
    assert_eq!(groups(&data, &AtomicBool::new(false)).unwrap(), [vec![0, 2], vec![1]]);
    assert!(groups(&data, &AtomicBool::new(true)).is_err());
}

pub(in crate::composition::panel) fn act_on_health(
    mut requests: MessageReader<GlbHealthAction>, mut panel: ResMut<State>, mut state: ResMut<AnimationEditorState>,
    context: AnimationContext, preview: Res<AssetPreviewState>, selection: Res<GlbTreeSelection>,
    media: Res<AssetPreviewWorkspace>, mut retirement: Option<ResMut<AuthoringRetirement>>,
    mut commands: Commands,
) {
    // 此帧可能同时收到有效点击和关闭面板前的消息，迟到的旧票不应盖过当前操作。
    let Some(request) = requests.read().filter(|request| panel.inspection.as_ref()
        .is_some_and(|view| request.ticket.ptr_eq(&Arc::downgrade(&view.cancel)))).last() else { return };
    if state.busy() || panel.motion.is_some() || !context.available(&preview, &media)
        || context.text_input_focused() || context.text.as_deref().is_some_and(|g| g.block_shortcuts)
        || context.host.scene_dragging { return; }
    let Some(view) = panel.inspection.as_mut() else { return };
    if view.request != Action::Health || !view.current(&state, &context.host, &preview, &selection, &media) { return; }
    let action = if let Some(index) = request.index {
        let Some(InspectionReport::Dependencies(report, _)) = &view.report else { return };
        if index >= report.data.issues.len() { return; }
        view.page = index;
        view.user = 0;
        Action::Locate
    } else {
        close(&mut panel, retirement.as_deref_mut());
        Action::Health
    };
    if let Err(error) = input(action, &mut panel, &mut state, &selection, &context.host,
        &preview, &media, None, retirement.as_deref_mut(), &mut commands) {
        panel.show_feedback = true;
        state.status = error;
    }
}
