//! GLB浏览器可见树行的固定预算分帧构建与原子发布。

mod status; // 稳定态摘要与深行构建游标分离，避免主实现越过模块拆分阈值。

use std::collections::BTreeMap; // 单实例最多64项水绑定先渐进建立稳定身份索引。
use crate::ui::asset_icons;
use super::{main_file::{MainRows, MainStep}, mounted::{FileRow, MountedFile}};

use super::helpers::{asset_file_name, revalidate_selection, water_kind_label}; // 行文字和选择校验复用稳定身份规则。
use super::retirement::{BrowserRetiredGeneration, BrowserRetirementBudget, BrowserRetirementStep}; // 发布旧树和取消草稿都进入同一有界退役队列。
use super::{
    CachedGltfAssetPhase, EditorGltfBrowserEntry, EditorGltfBrowserEntryKind,
    EditorGltfBrowserState, EditorGltfMeshSelection,
    MAX_GLTF_ENTRY_OPERATIONS_PER_FRAME, MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME,
    MAX_GLTF_ENTRY_ROWS_PER_FRAME, MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME,
}; // 所有硬预算和公开行类型集中在模块入口。
use status::idle_status; // 行草稿原子发布后复用唯一轻量状态摘要。

pub(super) enum CreatedItem { Folder(String), Placement(String), Cinematic(std::path::PathBuf) }

impl CreatedItem {
    fn matches(&self, entry: &EditorGltfBrowserEntry, state: &EditorGltfBrowserState) -> bool {
        match self {
            Self::Folder(id) => matches!(&entry.kind, EditorGltfBrowserEntryKind::Group { name, .. } if id == name),
            Self::Placement(id) => entry.placement_id(state) == Some(id.as_str()),
            Self::Cinematic(path) => matches!(&entry.kind, EditorGltfBrowserEntryKind::Cinematic(index)
                if state.cinematic_file(*index).is_some_and(|file| &file.path == path)),
        }
    }
}

/// 创建成功后等对应结构和行池发布，显示一次结果，随后交还作者滚动。
pub(super) struct CreatedRow { target: CreatedItem, revision: u64, pub(super) index: Option<usize> }

impl CreatedRow {
    pub(super) fn is_cinematic(&self) -> bool { matches!(self.target, CreatedItem::Cinematic(_)) }
}

impl EditorGltfBrowserState {
    pub(super) fn reveal_created(&mut self, target: CreatedItem, group: Option<&str>, revision: u64) {
        self.collapsed_main_glb = None;
        if let Some(group) = group { self.expanded_groups.insert(group.to_owned()); }
        self.created_row = Some(CreatedRow { target, revision, index: None });
    }
}

/// 当前分帧构建正在处理一个实例的哪个子阶段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum BrowserEntryBuildStage {
    /// 发布实例根并决定是否读取Ready网格。
    #[default]
    Placement,
    /// 把当前实例最多64项作者水绑定按稳定身份渐进建立索引。
    WaterBindingIndex(usize),
    /// GLB 目录按源文件的层级遍历，每个引用有自己的折叠状态。
    FileContent(usize),
    MainPlacement,
    DraftBuiltin(usize),
    /// 真实网格已从索引移除命中项，逐条发布剩余失效绑定。
    MissingWaterBinding,
}

/// 尚未发布的完整场景树草稿；每帧只推进固定操作和行数。
pub(super) struct BrowserEntriesBuild {
    projection: super::projection::RootProjection,
    cinematic_index: usize,
    main_root: Option<MainRows>,
    main_placement: MainRows,
    draft_builtin_root: usize,
    draft_builtin_raw: usize,
    /// 请求时的行修订；完成时与最新修订不一致则丢弃并从新状态重建。
    revision: u64,
    /// 请求时活动摆放结构代次；签名原子换代后旧任务不得采用。
    signature_revision: u64,
    /// 当前正在处理的摆放签名索引。
    placement_index: usize,
    /// 当前实例内部的根、网格或绑定阶段。
    stage: BrowserEntryBuildStage,
    /// 完成前不暴露给固定UI行池的拥有型结果。
    entries: Vec<EditorGltfBrowserEntry>,
    created_index: Option<usize>,
    main_glb_entry_count: usize,
    /// 当前实例尚未被真实网格命中的水绑定；真实网格阶段只做O(log 64)查找。
    unmatched_water_bindings:
        BTreeMap<(Vec<String>, String), (u32, feathrise_scene_content::ScenePlacementWaterKind)>,
}

impl BrowserEntriesBuild {
    /// 从当前活动签名建立空行草稿，不同步扫描任何实例。
    fn new(state: &EditorGltfBrowserState) -> Self {
        Self {
            projection: super::projection::RootProjection::default(),
            cinematic_index: 0,
            main_root: state.main_file.as_ref().map(|file| file.rows(None)),
            main_placement: MainRows::default(),
            draft_builtin_root: 0,
            draft_builtin_raw: 0,
            revision: state.entries_revision, // 锁定当前最新行请求修订。
            signature_revision: state.observation.placement_structure_revision, // 锁定当前活动签名身份。
            placement_index: 0,                       // 下一次从第一个实例根开始。
            stage: BrowserEntryBuildStage::Placement, // 每个实例必须先发布根。
            entries: Vec::with_capacity(state.signature.len()),
            created_index: None,
            main_glb_entry_count: 0,
            unmatched_water_bindings: BTreeMap::new(), // 每个实例重新渐进填入最多64项绑定。
        }
    }

    fn push_object(&mut self, state: &EditorGltfBrowserState, entry: EditorGltfBrowserEntry) {
        // 在已有的分帧构建里记录新对象索引，提交后无需重新扫描整棵树。
        if state.created_row.as_ref().is_some_and(|created| created.target.matches(&entry, state)) {
            self.created_index = Some(self.entries.len());
        }
        self.entries.push(entry);
    }

    /// 取消或迟到的行草稿逐条清空；深选择路径不会随`Option=None`集中析构。
    pub(super) fn retirement_step(
        &mut self,
        budget: &mut BrowserRetirementBudget,
    ) -> BrowserRetirementStep {
        if !self.entries.is_empty() { return budget.release_entry(&mut self.entries); }
        if let Some(((path, mesh_name), _)) = self.unmatched_water_bindings.first_key_value() {
            if !budget.try_charge_mesh_identity(path, mesh_name) {
                return BrowserRetirementStep::Blocked;
            }
            self.unmatched_water_bindings.pop_first(); // 单个稳定身份受公共路径硬门约束。
            return BrowserRetirementStep::Progressed;
        }
        if !budget.try_charge(1, 0, 1024) { return BrowserRetirementStep::Blocked; }
        if !self.projection.retire_one() {
            return BrowserRetirementStep::Progressed;
        }
        BrowserRetirementStep::Complete // 其余游标与标量可O(1)析构。
    }
}

/// 请求一次新的完整行构建；已有任务继续有界推进，完成时按修订拒绝过期结果。
pub(super) fn request_visible_entries_rebuild(state: &mut EditorGltfBrowserState) {
    state.entries_revision = state.entries_revision.wrapping_add(1); // 结构、展开和缓存阶段均拥有统一行身份。
    if state.entries_build.is_none() && state.signature_build.is_none() {
        state.entries_build = Some(BrowserEntriesBuild::new(state)); // 没有在途任务时立即建立O(1)空草稿。
    }
    state.status = "场景树：正在分帧构建，可见行完成后一次更新".to_owned(); // 旧活动行保持完整但输入系统会暂时拒绝点击。
}

/// 完成当前实例并清理只属于它的网格身份集合。
fn advance_to_next_placement(build: &mut BrowserEntriesBuild) {
    build.placement_index = build.placement_index.saturating_add(1); // 精确推进一个活动签名索引。
    build.stage = BrowserEntryBuildStage::Placement; // 下一实例重新从根行开始。
    debug_assert!(
        build.unmatched_water_bindings.is_empty(),
        "进入下一实例前必须已经逐项消费当前水绑定索引"
    ); // 禁止用clear把最多64条深路径集中析构。
}

/// 可见行除了操作和行数，还必须显式限制深路径遍历及字符串复制量。
#[derive(Default)]
pub(super) struct EntryBuildFrameBudget {
    path_segments: usize, // 本帧已经遍历/复制的节点路径段近似数。
    string_bytes: usize,  // 本帧已经复制或释放的UTF-8字符串字节近似数。
    charged_any: bool,    // 单个合法大项可独占新鲜帧，避免预算永久饿死。
}

impl EntryBuildFrameBudget {
    /// 预算足够时原子计费；不足时调用方保持当前stage与索引供下一帧继续。
    pub(super) fn try_charge(&mut self, path_segments: usize, string_bytes: usize) -> bool {
        let next_segments = self.path_segments.saturating_add(path_segments);
        let next_bytes = self.string_bytes.saturating_add(string_bytes);
        if next_segments > MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME
            || next_bytes > MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME
        {
            if self.charged_any {
                return false; // 本帧已有输出时余额不足，完整行留到下一Update。
            }
            self.path_segments = MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME; // 大项独占后耗尽路径额度。
            self.string_bytes = MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME; // 大项独占后耗尽字符额度。
            self.charged_any = true; // 下一条必然留到下一Update。
            return true; // 超出单帧额度的行仍能在下一空帧完整生成。
        }
        self.path_segments = next_segments; // 本帧路径段额度精确推进。
        self.string_bytes = next_bytes; // 本帧字符串额度精确推进。
        self.charged_any = true; // 后续项必须严格服从剩余额度。
        true
    }
}

/// 计算一个稳定路径当前拥有字符串的字节近似量，段数由调用方按复制份数计费。
pub(super) fn path_string_bytes(path: &[String]) -> usize {
    path.iter().map(String::len).sum()
}

/// 返回本次是否完成。一个原生节点或折叠分支算一次操作，主文件与引用均用相同的 FileRow。
fn append_main_step(state: &EditorGltfBrowserState, cursor: &mut MainRows, depth: usize, own_id: Option<&str>,
    budget: &mut EntryBuildFrameBudget, push: impl FnOnce(EditorGltfBrowserEntry)) -> Option<bool> {
    let Some(main) = &state.main_file else { return Some(true) };
    let mut next = *cursor;
    let mut row = None;
    let step = next.step(main, state.compact_tree, |raw| {
        let file = FileRow::at(&main.file, None, raw, state);
        let collapsed = file.collapsed == Some(true);
        row = Some(file);
        collapsed
    }, |id| {
        own_id != Some(id) && state.placement_record_indices.get(id).and_then(|i| state.signature.get(*i)).is_none_or(|p|
            !p.editor.group.is_empty() || !p.is_embedded_in(state.main_glb_path.as_deref()))
    });
    match step {
        MainStep::Done => return Some(true),
        MainStep::Row(relative) => {
            push(main_file_entry(state, row?, depth + relative, budget)?);
        }
        MainStep::Skipped => {}
    }
    *cursor = next;
    Some(false)
}

fn main_file_entry(state: &EditorGltfBrowserState, row: FileRow, depth: usize, budget: &mut EntryBuildFrameBudget) -> Option<EditorGltfBrowserEntry> {
    let data = row.file.index.get(row.raw)?;
    let bytes = row.builtin.as_ref().and_then(|(id, _)| state.builtin_placement(id))
        .map_or(data.name.len(), |placement| placement.editor.name.len() + placement.placement_id.len());
    if !budget.try_charge(0, bytes) { return None; }
    Some(EditorGltfBrowserEntry { display_name: row.label(state, Default::default()).0,
        kind: EditorGltfBrowserEntryKind::FileContent(row), depth, selection: None })
}

fn draft_builtin_entry(state: &EditorGltfBrowserState, file: &std::sync::Arc<MountedFile>, id: &str,
    raw: usize, depth: usize, budget: &mut EntryBuildFrameBudget) -> Option<(EditorGltfBrowserEntry, usize)> {
    let row = FileRow::draft_builtin(file, id, raw, state)?;
    let index = &file.index;
    let next = if state.compact_tree && !index.view_has_children(raw, true) { index.subtree_end(raw)? } else { row.next() };
    let depth = depth + index.view_depth(raw, state.compact_tree)?;
    Some((main_file_entry(state, row, depth, budget)?, next))
}

/// 将完成且身份仍匹配的行草稿一次替换为公开活动树。
fn publish_completed_entries(
    state: &mut EditorGltfBrowserState, // 当前活动签名、缓存和选择。
    mut build: BrowserEntriesBuild,     // 已完成且修订匹配的拥有型草稿。
) -> Result<(), BrowserEntriesBuild> {
    let has_projection = build.projection.root(0).is_some();
    if (!state.entries.is_empty() || has_projection) && !state.retirement.can_enqueue_normal() {
        return Err(build); // 旧活动树尚无退役槽时保留完整新草稿，最新修订继续合并。
    }
    let old_entries = std::mem::replace(&mut state.entries, std::mem::take(&mut build.entries));
    state.main_glb_entry_count = build.main_glb_entry_count; // 与完整行向量同代发布。
    state.published_entries_revision = build.revision;
    if state.created_row.as_ref().is_some_and(|created| build.signature_revision >= created.revision) {
        let index = state.created_row.as_ref().and_then(|created|
            build.created_index.filter(|&i| created.target.matches(&state.entries[i], state)));
        if let Some(index) = index { state.created_row.as_mut().unwrap().index = Some(index); }
        else { state.created_row = None; } // 创建已撤销或目标已移除。
    }
    let mut retired = BrowserRetiredGeneration::default(); // 旧根行与展开子行只移动所有权。
    retired.entries(old_entries); // 后续Update按元素/路径/字节预算逐条释放。
    if has_projection {
        retired.entries_build(Some(build)); // 分组索引也随旧行分帧释放。
    }
    state.retirement.enqueue_normal_reserved(retired); // release构建同样无条件转移旧树。
    let old_selection = state.selection.take(); // 避免同时借用状态和选择字段。
    state.selection = old_selection.and_then(|selection| {
        revalidate_selection(state, selection, &state.duplicate_placement_ids) // 热更、释放和绑定结构换代后重新确认。
    });
    state.status = idle_status(state); // 原子发布后恢复常规资产摘要。
    Ok(()) // 新树已完整发布且旧树进入有界退役。
}

/// 以固定操作与输出预算推进当前行草稿；返回true表示本帧发布了新活动树。
pub(super) fn advance_visible_entries_build(state: &mut EditorGltfBrowserState) -> bool {
    if state.signature_build.is_some() {
        return false; // 活动签名尚未换代时不为必然过期的结构继续复制行。
    }
    if state.entries_build.is_none() {
        return false; // 稳定帧O(1)短路。
    }
    let mut build = state.entries_build.take().expect("上方已经确认行构建存在"); // 独立拥有任务以便只读状态其余字段。
    if build.signature_revision != state.observation.placement_structure_revision {
        if !state.retirement.can_enqueue_normal() {
            state.entries_build = Some(build); // 退役背压时保留唯一旧草稿，不创建第二份。
            state.status = "场景树：等待上一代缓存分帧释放，最新结构已合并".to_owned();
            return false;
        }
        let mut retired = BrowserRetiredGeneration::default();
        retired.entries_build(Some(build)); // 过期深行和水绑定索引逐项释放。
        state.retirement.enqueue_normal_reserved(retired); // 不在debug_assert内隐藏所有权转移。
        build = BrowserEntriesBuild::new(state); // 签名已经原子换代，旧草稿不读取新索引。
    }
    let mut operations = 0usize; // 根、网格和绑定检查全部计入固定预算。
    if build.revision != state.entries_revision {
        if !state.retirement.can_enqueue_normal() { state.entries_build = Some(build); return false; }
        let mut retired = BrowserRetiredGeneration::default();
        retired.entries_build(Some(build));
        state.retirement.enqueue_normal_reserved(retired);
        build = BrowserEntriesBuild::new(state);
    }
    if !build.projection.advance(state) { state.entries_build = Some(build); return false; }
    let mut rows = 0usize; // 实际字符串/路径复制另受更紧的行预算。
    let mut copy_budget = EntryBuildFrameBudget::default(); // 深路径和字符串不能藏在单行额度内。
    let mut completed = false; // 完整根及其展开行读取完毕后发布。
    while operations < MAX_GLTF_ENTRY_OPERATIONS_PER_FRAME && rows < MAX_GLTF_ENTRY_ROWS_PER_FRAME {
        if let Some(file) = state.cinematics.files.get(build.cinematic_index) {
            // 演出是场景的直属文档，排序后先于细分 GLB 节点使用同一批可滚动行槽。
            if !copy_budget.try_charge(0, file.label.len()) { break; }
            build.push_object(state, EditorGltfBrowserEntry {
                kind: EditorGltfBrowserEntryKind::Cinematic(build.cinematic_index),
                display_name: file.label.clone(), depth: 0, selection: None,
            });
            build.cinematic_index += 1;
            operations += 1;
            rows += 1;
            continue;
        }
        if let Some(mut cursor) = build.main_root {
            if let Some(main) = &state.main_file && main.file.index.scene_zero().end == cursor.raw
                && let Some(&index) = build.projection.draft_builtin_roots.get(build.draft_builtin_root)
            {
                let Some(placement) = state.signature.get(index) else {
                    build.draft_builtin_root += 1;
                    build.draft_builtin_raw = 0;
                    operations += 1;
                    continue;
                };
                let file = main.draft_builtin(&placement.asset_target);
                let Some((entry, next)) = draft_builtin_entry(state, file, &placement.placement_id, build.draft_builtin_raw, 0, &mut copy_budget) else { break; };
                build.push_object(state, entry);
                build.draft_builtin_raw = next;
                if next == file.index.len() {
                    build.draft_builtin_root += 1;
                    build.draft_builtin_raw = 0;
                }
                operations += 1;
                rows += 1;
                continue;
            }
            let before = build.entries.len();
            let Some(done) = append_main_step(state, &mut cursor, 0, None, &mut copy_budget,
                |entry| build.push_object(state, entry)) else { break };
            operations += 1;
            rows += build.entries.len() - before;
            build.main_root = (!done).then_some(cursor);
            continue;
        }
        if build.stage == BrowserEntryBuildStage::Placement
            && build.placement_index == build.projection.main_glb_root_count()
        {
            // 碰到外部分支前，所有主 GLB 根与组内可见行已构建完成。
            build.main_glb_entry_count = build.entries.len() - build.cinematic_index;
        }
        let linear_token = super::projection::RootToken::Placement { index: build.placement_index, depth: 0 };
        let token = if build.projection.linear {
            (build.placement_index < state.signature.len()).then_some(&linear_token)
        } else { build.projection.root(build.placement_index) };
        let Some(token) = token else {
            completed = true;
            break; // 已处理全部活动签名。
        };
        let (source_index, group_depth) = match token {
            super::projection::RootToken::Group { name, count, collapsed, expandable, first_member, depth, toggles } => {
                build.push_object(state, EditorGltfBrowserEntry {
                    kind: EditorGltfBrowserEntryKind::Group {
                        name: name.clone(), count: *count, collapsed: *collapsed, expandable: *expandable,
                        first_member: *first_member, toggles: *toggles,
                    },
                    display_name: format!("{name}（{count}项）"),
                    depth: *depth, selection: None,
                });
                operations += 1; rows += 1; build.placement_index += 1; continue;
            }
            super::projection::RootToken::Placement { index, depth } => (*index, *depth),
        };
        let Some(placement) = state.signature.get(source_index) else { completed = true; break; };
        let file = state.mounted_file(&placement.asset_path);
        let native = state.main_file.as_ref().filter(|_|
            placement.is_embedded_in(state.main_glb_path.as_deref())).and_then(|main|
            Some((main, main.raw_for_placement(&placement.placement_id)?)));
        match build.stage {
            BrowserEntryBuildStage::Placement => {
                if let Some(main) = &state.main_file && state.builtin_placement(&placement.placement_id).is_some() {
                    // 逻辑文件夹重排同一对象；保持原属文件的目录选择与子层级。
                    if let Some((_, raw)) = native {
                        build.main_placement = main.subtree(raw);
                        build.stage = BrowserEntryBuildStage::MainPlacement;
                    } else { build.stage = BrowserEntryBuildStage::DraftBuiltin(0); }
                    continue;
                }
                let expandable = native.map_or_else(|| placement.asset_target.is_scene0(),
                    |(main, raw)| main.file.index.view_has_children(raw, state.compact_tree));
                let builtin = placement.asset_target.is_builtin();
                let source_name = if matches!(placement.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::EditableCuboid { .. } | feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh { .. }) {
                    "网格 · 编辑网格"
                } else if let Some(label) = crate::authoring::builtin_effect_label(&placement.asset_target) { label }
                else if builtin { "网格 · 立方体" } else { asset_file_name(&placement.asset_path) };
                let target_hint = if expandable || builtin {
                    String::new() // 历史Scene0根保持现有紧凑名称。
                } else {
                    format!(" · {}", placement.asset_target.label()) // 子资产根明确显示持久化数字身份。
                };
                let root_bytes = placement
                    .placement_id
                    .len()
                    .saturating_mul(2) // kind稳定ID与显示文本各拥有一份副本。
                    .saturating_add(source_name.len())
                    .saturating_add(target_hint.len())
                    .saturating_add(placement.editor.name.len())
                    .saturating_add(96); // 分隔符及阶段/重复诊断使用固定保守余量。
                if !copy_budget.try_charge(0, root_bytes) {
                    break; // 根ID或显示文本留到下一Update完整物化。
                }
                operations += 1; // 一个根判断消耗一个固定操作。
                rows += 1; // 根行拥有实例ID和文件名字符串。
                let collapsed =
                    !expandable || !state.expanded_placements.contains(&placement.placement_id); // 子资产固定为不可展开，Scene0默认折叠。
                let cache = expandable
                    .then(|| state.assets.get(&placement.asset_path))
                    .flatten(); // primitive根绝不借用同路径Scene0缓存或显示加载阶段。
                let phase_hint = if collapsed || native.is_some() {
                    "" // 折叠根没有Scene0需求，不能误报加载中。
                } else {
                    match cache.map(|cache| (cache.phase, cache.file.is_some())) {
                        Some((CachedGltfAssetPhase::Loading, true)) => " · 更新中",
                        Some((CachedGltfAssetPhase::Loading, false)) | None => " · 加载中",
                        Some((CachedGltfAssetPhase::Failed, true)) => " · 更新失败，沿用旧缓存",
                        Some((CachedGltfAssetPhase::Failed, false)) => " · 加载失败",
                        Some((CachedGltfAssetPhase::Ready, _)) => "",
                    }
                };
                let duplicate_hint = if state
                    .duplicate_placement_ids
                    .contains(&placement.placement_id)
                {
                    " · 重复ID" // 重复根只供诊断，输入系统拒绝展开。
                } else {
                    "" // 唯一根无需附加提示。
                };
                build.push_object(state, EditorGltfBrowserEntry {
                    kind: EditorGltfBrowserEntryKind::Placement {
                        placement_id: placement.placement_id.clone(), // 点击仍使用稳定作者ID。
                        collapsed,  // 箭头直接反映本次完整草稿的展开偏好。
                        expandable, // 输入系统据此拒绝为直接primitive产生Scene0需求。
                        glb: !builtin && !placement.is_embedded_in(state.main_glb_path.as_deref())
                            && asset_icons::is_glb(&placement.asset_path),
                    },
                    display_name: format!(
                        "{} · {}{target_hint}{phase_hint}{duplicate_hint}{}{}",
                        if placement.editor.name.is_empty() { &placement.placement_id } else { &placement.editor.name }, // 名称只属于这一份摆放，稳定ID仍在kind中定位。
                        source_name, // 内置形状没有GLB路径，明确显示其正式几何来源。
                        if placement.editor.hidden { " · 隐藏" } else { "" },
                        if placement.editor.locked { " · 锁定" } else { "" },
                    ),
                    depth: group_depth,
                    selection: None, // 根行只负责展开/折叠。
                });
                if !expandable || collapsed {
                    advance_to_next_placement(&mut build);
                } else if let Some((main, _)) = native {
                    build.main_placement = main.rows(Some(&placement.placement_id));
                    build.stage = BrowserEntryBuildStage::MainPlacement;
                } else if file.is_none() {
                    advance_to_next_placement(&mut build);
                } else {
                    build.stage = BrowserEntryBuildStage::WaterBindingIndex(0);
                }
            }
            BrowserEntryBuildStage::WaterBindingIndex(binding_index) => {
                operations += 1; // 索引检查即使到达末尾也占一个固定操作。
                let Some(binding) = placement.water_bindings.get(binding_index) else {
                    build.stage = BrowserEntryBuildStage::FileContent(0);
                    continue;
                };
                if file.is_some_and(|source| source.find_mesh(&binding.node_path, &binding.mesh_name).is_some()) {
                    // 文件夹折叠仅影响可见行，不能把其内部仍存在的水绑定误判为失效。
                    build.stage = BrowserEntryBuildStage::WaterBindingIndex(binding_index + 1);
                    continue;
                }
                let binding_bytes =
                    path_string_bytes(&binding.node_path).saturating_add(binding.mesh_name.len()); // 索引键拥有路径和网格名副本。
                if !copy_budget.try_charge(binding.node_path.len(), binding_bytes) {
                    break; // 当前绑定保持未复制，下一Update从同一下标继续。
                }
                build.unmatched_water_bindings.insert(
                    (binding.node_path.clone(), binding.mesh_name.clone()), // 稳定身份只复制一次进入有界索引。
                    (binding.mesh_index, binding.kind), // 诊断索引和类别为Copy小值。
                );
                build.stage = BrowserEntryBuildStage::WaterBindingIndex(
                    binding_index.saturating_add(1), // 精确推进一个作者绑定。
                );
            }
            BrowserEntryBuildStage::FileContent(raw) => {
                operations += 1;
                let Some(file) = file.filter(|file| raw < file.index.len()) else {
                    build.stage = BrowserEntryBuildStage::MissingWaterBinding;
                    continue;
                };
                let depth = match file.index.scene_row(raw, state.compact_tree) {
                    Ok(depth) => depth,
                    Err(next) => {
                        build.stage = BrowserEntryBuildStage::FileContent(next);
                        continue;
                    }
                };
                let item = super::mounted::FileRow::at(file, Some(placement.placement_id.clone()), raw, state);
                let row = file.index.get(raw).unwrap();
                let binding = file.binding(raw);
                let (segments, bytes) = binding.map_or((0, 0), |mesh|
                    (mesh.node_path.len(), path_string_bytes(&mesh.node_path) + mesh.mesh_name.len()));
                if !copy_budget.try_charge(segments, bytes + row.name.len() + placement.placement_id.len()) { break; }
                build.stage = BrowserEntryBuildStage::FileContent(item.next());
                let duplicate = state.duplicate_placement_ids.contains(&placement.placement_id);
                build.entries.push(EditorGltfBrowserEntry {
                    selection: item.mesh_selection(duplicate), kind: EditorGltfBrowserEntryKind::FileContent(item),
                    display_name: row.label(Default::default()).0, depth: group_depth + 1 + depth,
                });
                rows += 1;
            }
            BrowserEntryBuildStage::MainPlacement => {
                let before = build.entries.len();
                let mut cursor = build.main_placement;
                let builtin = state.builtin_placement(&placement.placement_id).is_some();
                let own_id = builtin.then_some(placement.placement_id.as_str());
                let Some(done) = append_main_step(state, &mut cursor, group_depth + usize::from(!builtin), own_id,
                    &mut copy_budget, |entry| build.push_object(state, entry)) else { break };
                build.main_placement = cursor;
                operations += 1;
                rows += build.entries.len() - before;
                if done { advance_to_next_placement(&mut build); }
            }
            BrowserEntryBuildStage::DraftBuiltin(raw) => {
                let Some(main) = &state.main_file else { advance_to_next_placement(&mut build); continue; };
                let file = main.draft_builtin(&placement.asset_target);
                let Some((entry, next)) = draft_builtin_entry(state, file, &placement.placement_id, raw, group_depth, &mut copy_budget) else { break; };
                build.push_object(state, entry);
                if next == file.index.len() { advance_to_next_placement(&mut build); }
                else { build.stage = BrowserEntryBuildStage::DraftBuiltin(next); }
                operations += 1;
                rows += 1;
            }
            BrowserEntryBuildStage::MissingWaterBinding => {
                operations += 1; // 取下一失效绑定或确认索引为空均占一个固定操作。
                let Some(((node_path, mesh_name), _)) =
                    build.unmatched_water_bindings.first_key_value()
                else {
                    advance_to_next_placement(&mut build); // 当前实例全部绑定已经检查。
                    continue;
                };
                let path_bytes = path_string_bytes(node_path); // 正式作者绑定总长受4096字符硬门。
                let row_segments = node_path.len().saturating_mul(3); // 旧键释放、选择clone与join各遍历一份。
                let row_bytes = path_bytes
                    .saturating_mul(4) // 旧键、选择、join及display的保守总量。
                    .saturating_add(mesh_name.len().saturating_mul(3))
                    .saturating_add(placement.placement_id.len())
                    .saturating_add(128); // 失效前缀、类别和分隔符固定余量。
                if !copy_budget.try_charge(row_segments, row_bytes) {
                    break; // 当前BTree首项保持完整，下一Update继续。
                }
                rows += 1; // 只有真实失效绑定才复制一条诊断行。
                let ((node_path, mesh_name), (mesh_index, kind)) = build
                    .unmatched_water_bindings
                    .pop_first()
                    .expect("上方已确认首个失效绑定存在"); // 移出后本实例索引单调收敛。
                let path = if node_path.is_empty() {
                    "[缺少节点路径]".to_owned() // 非法旧数据仍能定位并清除。
                } else {
                    node_path.join("/") // 使用作者保存的原路径核对Blender重命名。
                };
                build.entries.push(EditorGltfBrowserEntry {
                    kind: EditorGltfBrowserEntryKind::MissingWaterBinding, // 专用危险行不是当前真实网格。
                    display_name: format!(
                        "[失效水绑定] {path} · {} · {}",
                        mesh_name,              // 原Mesh datablock名。
                        water_kind_label(kind), // 原绑定类别。
                    ),
                    depth: group_depth + 1, // 失效绑定无现存节点，直接显示在所属 GLB 下。
                    selection: Some(EditorGltfMeshSelection {
                        placement_id: placement.placement_id.clone(), // 清除动作定位所属实例。
                        node_path, // 原路径所有权直接移入选择，不额外复制第三份Vec。
                        mesh_name, // 原网格名所有权直接移入选择。
                        mesh_index: Some(mesh_index), // 旧索引只作诊断。
                        node_index: None,
                        valid: false, // 任何赋水或数值动作必须拒绝。
                        orphaned_water_binding: true, // 属性区只开放取消水体。
                        empty_source_folder: false,
                    }),
                });
            }
        }
    }

    if completed {
        if build.revision == state.entries_revision
            && build.signature_revision == state.observation.placement_structure_revision
        {
            match publish_completed_entries(state, build) {
                Ok(()) => return true, // 身份仍匹配才一次发布完整树。
                Err(build) => {
                    state.entries_build = Some(build); // 退役槽释放后原草稿原子重试，不重建第二份。
                    state.status = "场景树：新树已完成，等待上一代分帧释放".to_owned();
                    return false;
                }
            }
        }
        if !state.retirement.can_enqueue_normal() {
            state.entries_build = Some(build); // 迟到完整草稿继续占唯一槽并合并最新修订。
            state.status = "场景树：等待上一代分帧释放，最新行请求已合并".to_owned();
            return false;
        }
        let mut retired = BrowserRetiredGeneration::default();
        retired.entries_build(Some(build)); // 不直接Drop最多12288条迟到行。
        state.retirement.enqueue_normal_reserved(retired); // 迟到深草稿逐条释放。
        state.entries_build = Some(BrowserEntriesBuild::new(state)); // 退役已接管旧草稿，再从最新状态重建。
    } else {
        state.status = format!(
            "场景树：正在分帧构建 {}/{} 实例 · 已生成{}行{}",
            build.placement_index, // 已完整经过的实例前缀。
            state.signature.len(), // 当前活动有界签名总数。
            build.entries.len(),   // 未发布草稿行进度。
            if build.revision != state.entries_revision {
                " · 有更新排队" // 缓存或展开在途变化会让本结果完成后重启。
            } else {
                "" // 当前草稿仍是最新请求。
            },
        );
        state.entries_build = Some(build); // 保存完整游标供下一Update继续。
    }
    false // 本帧尚未发布新活动树。
}

#[cfg(test)]
#[path = "entries/tests.rs"]
mod tests; // 最坏折叠根与单GLB多网格均不得突破每帧操作/行预算。
