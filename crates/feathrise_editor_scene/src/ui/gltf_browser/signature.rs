//! GLB浏览器摆放结构签名的固定预算分帧构建。

use std::collections::hash_map;
use std::collections::{BTreeMap, BTreeSet, HashMap}; // 渐进识别重复ID、展开路径与共享资产计数。 // 取消草稿时用owning游标单调经过HashMap桶。

use feathrise_scene_content::ScenePlacementRecord;

use super::retirement::{BrowserRetirementBudget, BrowserRetirementStep}; // 取消草稿也必须逐项退役。
use super::{
    BrowserSessionObservation, PlacementSignature,
    MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME, MAX_GLTF_SIGNATURE_STRING_BYTES_PER_FRAME,
}; // 活动状态只在完整签名完成后原子采用。

/// 取消草稿中的实例ID到资产路径索引；预算不足时保留当前键值而不回扫桶前缀。
struct RetiringAssetPathIndex {
    remaining: hash_map::IntoIter<String, String>, // owning游标保证每个桶最多经过一次。
    current: Option<(String, String)>,             // 已取出但尚未取得字符预算的键值。
}

impl RetiringAssetPathIndex {
    fn advance(&mut self, budget: &mut BrowserRetirementBudget) -> BrowserRetirementStep {
        if self.current.is_none() {
            self.current = self.remaining.next(); // 跨帧只从上次桶位置继续。
        }
        let Some((key, value)) = self.current.as_ref() else {
            return BrowserRetirementStep::Complete;
        };
        if !budget.try_charge(1, 0, key.len().saturating_add(value.len())) {
            return BrowserRetirementStep::Blocked;
        }
        self.current = None; // 当前两个String在已计费后释放。
        BrowserRetirementStep::Progressed
    }
}

/// 取消草稿中的实例ID到作者下标索引，同样持有owning桶游标。
struct RetiringRecordIndex {
    remaining: hash_map::IntoIter<String, usize>, // 不使用每项keys().next()重复找首桶。
    current: Option<(String, usize)>,             // 当前实例ID等待预算。
}

impl RetiringRecordIndex {
    fn advance(&mut self, budget: &mut BrowserRetirementBudget) -> BrowserRetirementStep {
        if self.current.is_none() {
            self.current = self.remaining.next();
        }
        let Some((key, _)) = self.current.as_ref() else {
            return BrowserRetirementStep::Complete;
        };
        if !budget.try_charge_string(key) {
            return BrowserRetirementStep::Blocked;
        }
        self.current = None; // usize为Copy，只释放当前String键。
        BrowserRetirementStep::Progressed
    }
}

/// 当前结构代次尚未发布的签名、重复身份与展开资产需求草稿。
pub(super) struct BrowserSignatureBuild {
    pub(super) placement_group_names: BTreeSet<String>,
    /// 构建开始时冻结的确定性作者结构身份；变化后整个草稿失效并重启。
    pub(super) observation: BrowserSessionObservation,
    /// 下一条待读取的摆放索引。
    pub(super) next_placement: usize,
    /// 已完成的有界签名前缀；绝不在完成前暴露给UI。
    pub(super) signature: Vec<PlacementSignature>,
    /// 已见稳定ID用于O(log n)增量识别重复项。
    pub(super) seen_ids: BTreeSet<String>,
    /// 当前已经确认重复、因此不能展开或回写的实例ID。
    pub(super) duplicate_ids: BTreeSet<String>,
    /// 当前唯一实例ID到资产路径索引；第二次见到同ID时立即移除。
    pub(super) placement_asset_paths: HashMap<String, String>,
    /// 实例 ID 到作者 `placements` 数组下标的索引。
    pub(super) placement_record_indices: HashMap<String, usize>,
    /// 原展开集合中仍存在且唯一的实例ID，完成时原子替换旧集合。
    pub(super) expanded_live: BTreeSet<String>,
    /// 已展开唯一实例按资产路径汇总的引用计数。
    pub(super) asset_demand_counts: BTreeMap<String, usize>,
    /// 所有非零需求路径同步渐进收集，供后续分帧请求Scene0。
    pub(super) wanted_asset_paths: BTreeSet<String>,
    /// 退役阶段接管`placement_asset_paths`全部桶的单调owning游标。
    retiring_asset_paths: Option<RetiringAssetPathIndex>,
    /// 退役阶段接管`placement_record_indices`全部桶的单调owning游标。
    retiring_record_indices: Option<RetiringRecordIndex>,
}

impl BrowserSignatureBuild {
    /// 预留完整签名空间，逐帧读取记录并建立场景树和编辑共用的索引。
    pub(super) fn new(observation: BrowserSessionObservation) -> Self {
        let capacity = observation.source_placement_count;
        Self {
            placement_group_names: BTreeSet::new(),
            observation,                              // 冻结构身份供每帧继续前复核。
            next_placement: 0,                        // 从第一条摆放开始。
            signature: Vec::with_capacity(capacity),
            seen_ids: BTreeSet::new(),                // 尚未观察任何实例ID。
            duplicate_ids: BTreeSet::new(),           // 尚无重复诊断。
            placement_asset_paths: HashMap::new(),    // 尚无O(1)点击索引。
            placement_record_indices: HashMap::new(), // 尚无O(1)作者记录索引。
            expanded_live: BTreeSet::new(),           // 展开偏好随记录渐进确认。
            asset_demand_counts: BTreeMap::new(),     // 尚无Scene0强句柄需求。
            wanted_asset_paths: BTreeSet::new(),      // 尚无待请求路径。
            retiring_asset_paths: None, // 活动构建继续使用普通HashMap。
            retiring_record_indices: None, // 取消时才O(1)转换为IntoIter。
        }
    }

    /// 被取消的签名与已发布的旧代共用逐项回收预算。
    pub(super) fn retirement_step(
        &mut self,
        budget: &mut BrowserRetirementBudget,
    ) -> BrowserRetirementStep {
        if !self.signature.is_empty() { return budget.release_signature(&mut self.signature); }

        macro_rules! retire_string_set {
            ($field:expr) => {
                if let Some(value) = $field.first() {
                    if !budget.try_charge_string(value) {
                        return BrowserRetirementStep::Blocked;
                    }
                    $field.pop_first(); // BTreeSet无需复制键即可移出一个元素。
                    return BrowserRetirementStep::Progressed;
                }
            };
        }
        retire_string_set!(self.seen_ids);
        retire_string_set!(self.placement_group_names);
        retire_string_set!(self.duplicate_ids);
        retire_string_set!(self.expanded_live);
        retire_string_set!(self.wanted_asset_paths);

        if self.retiring_asset_paths.is_none() && !self.placement_asset_paths.is_empty() {
            self.retiring_asset_paths = Some(RetiringAssetPathIndex {
                remaining: std::mem::take(&mut self.placement_asset_paths).into_iter(), // O(1)接管桶数组。
                current: None, // 下一步再读取首桶。
            });
        }
        if let Some(retiring) = self.retiring_asset_paths.as_mut() {
            match retiring.advance(budget) {
                BrowserRetirementStep::Complete => self.retiring_asset_paths = None, // 空迭代器壳O(1)释放。
                step => return step,
            }
        }
        if self.retiring_record_indices.is_none() && !self.placement_record_indices.is_empty() {
            self.retiring_record_indices = Some(RetiringRecordIndex {
                remaining: std::mem::take(&mut self.placement_record_indices).into_iter(), // 不扫描桶。
                current: None,
            });
        }
        if let Some(retiring) = self.retiring_record_indices.as_mut() {
            match retiring.advance(budget) {
                BrowserRetirementStep::Complete => self.retiring_record_indices = None,
                step => return step,
            }
        }
        if let Some((path, _)) = self.asset_demand_counts.first_key_value() {
            if !budget.try_charge_string(path) {
                return BrowserRetirementStep::Blocked;
            }
            self.asset_demand_counts.pop_first();
            return BrowserRetirementStep::Progressed;
        }
        if let Some(scene_id) = self.observation.draft_scene_id.as_ref() {
            if !budget.try_charge_string(scene_id) {
                return BrowserRetirementStep::Blocked;
            }
            self.observation.draft_scene_id = None; // 最后释放草稿场景身份。
            return BrowserRetirementStep::Progressed;
        }
        BrowserRetirementStep::Complete // 所有深容器均为空，结构壳可以O(1)析构。
    }
}

/// 为一个仍唯一且展开的实例增加共享资产路径计数。
fn increment_asset_demand(build: &mut BrowserSignatureBuild, asset_path: &str) {
    let count = build
        .asset_demand_counts
        .entry(asset_path.to_owned())
        .or_default(); // 同模型多个实例共享唯一强句柄。
    *count = count.saturating_add(1); // 异常重复规模也不允许usize溢出。
    build.wanted_asset_paths.insert(asset_path.to_owned()); // 非零路径后续进入分帧请求集合。
}

/// ID后来被证明重复时撤销首次记录产生的展开资产需求。
fn decrement_asset_demand(build: &mut BrowserSignatureBuild, asset_path: &str) {
    let Some(count) = build.asset_demand_counts.get_mut(asset_path) else {
        return;
    };
    *count = count.saturating_sub(1); // 每个唯一实例最多增加一次。
    if *count == 0 {
        build.asset_demand_counts.remove(asset_path); // 零计数不进入活动目标表。
        build.wanted_asset_paths.remove(asset_path); // 结构采用后无需请求该Scene0。
    }
}

/// 把一条完整记录并入所有辅助索引。
fn finish_signature(
    build: &mut BrowserSignatureBuild,
    signature: PlacementSignature,
    placement_index: usize,
    expanded_placements: &BTreeSet<String>,
) {
    let placement_id = signature.placement_id.clone(); // 索引与最终签名各自拥有稳定ID。
    if build.seen_ids.insert(placement_id.clone()) {
        build
            .placement_asset_paths
            .insert(placement_id.clone(), signature.asset_path.clone()); // 首次ID暂视为唯一。
        build
            .placement_record_indices
            .insert(placement_id.clone(), placement_index); // 与同代次签名一起原子发布。
        if signature.asset_target.is_scene0() && expanded_placements.contains(&placement_id) {
            build.expanded_live.insert(placement_id); // 只有旧偏好中仍存在的唯一ID继续展开。
            increment_asset_demand(build, &signature.asset_path); // 同步渐进构造唯一路径引用计数。
        }
    } else {
        build.duplicate_ids.insert(placement_id.clone()); // 第二项及之后全部明确不可稳定回写。
        // 仅撤销该实例实际申请的展开需求。折叠实例与其他展开实例可以共用同一资产。
        let first_path = build.placement_asset_paths.remove(&placement_id);
        if build.expanded_live.remove(&placement_id) && let Some(path) = first_path {
            decrement_asset_demand(build, &path);
        }
        build.placement_record_indices.remove(&placement_id); // 重复ID没有可安全写回的唯一数组下标。
    }
    build.signature.push(signature); // 活动签名仍保留重复根供作者诊断。
}

/// 按记录数和实际字符串字节数分帧复制，单个长路径可独占一帧。
pub(super) fn advance_signature_build(
    build: &mut BrowserSignatureBuild, // 持续跨帧拥有全部未发布草稿。
    placements: &[ScenePlacementRecord], // 当前结构代次的权威Vec切片。
    expanded_placements: &BTreeSet<String>, // 上一活动代次要保留的稳定展开偏好。
    objects: Option<(&crate::ui::scene_objects::SceneObjectState, &crate::authoring::EditorAuthoringSession)>,
) -> bool {
    let first = build.next_placement;
    let mut copied = 0usize;
    for (index, placement) in placements.iter().enumerate().skip(first).take(MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME) {
        let metadata = objects.map_or(&placement.editor, |(state, session)| {
            crate::ui::scene_objects::effective_metadata(Some(state), session, placement)
        });
        let group = metadata.group.as_str();
        let new_group = (!group.is_empty() && !build.placement_group_names.contains(group)).then_some(group);
        // 签名、临时 ID、去重集合和两份索引各持一份 ID，路径由签名、索引和两份需求表持有。
        copied = copied.saturating_add(placement.id.len().saturating_mul(5))
            .saturating_add(placement.asset_path.len().saturating_mul(4))
            .saturating_add(new_group.map_or(0, str::len));
        if index > first && copied > MAX_GLTF_SIGNATURE_STRING_BYTES_PER_FRAME { break; }
        if let Some(group) = new_group { build.placement_group_names.insert(group.to_owned()); }
        let signature = PlacementSignature {
            editor: metadata.clone(),
            placement_id: placement.id.clone(),
            asset_path: placement.asset_path.clone(),
            asset_target: placement.asset_target.clone(),
        };
        finish_signature(build, signature, index, expanded_placements);
        build.next_placement = index + 1;
    }
    build.next_placement >= placements.len()
}

#[cfg(test)]
#[path = "signature/tests.rs"]
mod tests;
