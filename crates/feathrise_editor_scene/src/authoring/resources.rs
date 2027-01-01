//! 当前场景作者草稿、撤销历史和有界后台任务资源。

use bevy::prelude::*; // Entity、Handle、Mesh、Resource与Task。
use bevy::tasks::Task; // 加载与保存各自最多一个后台任务。
use feathrise_scene_content::{
    SceneBoundariesAsset, SceneId, SceneManifestAsset, ScenePlacementsAsset, ScenePortalsAsset,
    SceneSurfaceAsset, SceneVegetationAsset, SceneWaterAsset, WorldEnvironmentAsset,
};
use feathrise_terrain::{TerrainEditingIndex, TerrainMeshInput}; // GLB顶点与原索引成为动态地形唯一作者源。
use std::collections::{BTreeMap, BTreeSet, VecDeque}; // 预览实体、脏层和笔刷首次值使用确定性容器。
use std::sync::Arc; // 河水整图后台预览共享R8画布，避免每次任务启动复制完整遮罩。 // 草稿复用正式热加载格式。

use crate::types::WaterLevelInputTarget; // 水位左拖事务冻结场景、层与期望作者修订。

pub use super::commands::{ByteChange, EditorCommand, HeightChange}; // 保持现有作者子模块的集中类型入口。
use super::surface_layer_edit::PendingSurfaceBrushSample; // 引入地表作者层事务所需类型和纯助手。
use super::vegetation_compile::{CompiledDensityImage, CompiledDensityStats}; // 最终密度、统计与冲突覆盖同修订原子采用。

mod previews; // 各类有界后台预览、地形文件交接和GPU采用状态。
use feathrise_editor_scene_model::scene_identity as identity; // 新对象身份独立于可重置的场景修订和显示序号，重开不复用持久ID。

pub(crate) use previews::{
    PendingWaterPreviewBatch, SurfacePreviewCandidate, SurfacePreviewImage, SurfacePreviewState,
    TerrainLiveApplyState, TerrainPreviewState, VegetationMeshLayerPreview,
    VegetationPreviewBuild, VegetationPreviewInstall, VegetationPreviewState, WaterPreviewState,
    WaterPreviewRuntimeTarget, WaterPreviewSource,
}; // 保持`authoring::resources::*`既有路径和可见性不变。
#[cfg(test)]
pub(crate) use previews::{TerrainPreviewBuild, TerrainPreviewIdentity};
/// 保存事务返回场景身份、作者修订和结构化结果；失败可要求主线程重载已回滚正式路径。
type DraftSaveTaskResult = (
    u64,
    u64,
    Result<super::save::DraftSaveSuccess, super::save::DraftSaveError>,
);

/// 全局世界环境单文件保存返回票据、联合作者修订、全局修订、完整快照与事务结果。
type GlobalEnvironmentSaveTaskResult = (
    u64,
    u64,
    u64,
    WorldEnvironmentAsset,
    Result<(), super::save::DraftSaveError>,
);

/// 大R8共享画布在后台物化独立写侧，完成值绑定场景、层、修订和原Arc身份。
type WaterMaskMaterializeResult = (SceneId, String, u64, Arc<Vec<u8>>, Vec<u8>);

/// 一张已完整载入、可编辑和可保存的场景草稿。
#[derive(Clone)]
pub struct EditorSceneDraft {
    pub scene_id: SceneId,
    /// 相对assets根的场景私有目录。
    pub folder: String,
    /// 目录实际声明的水域JSON路径；允许旧场景沿用私有目录内的自定义文件名。
    pub(crate) water_asset_path: String,
    pub manifest: SceneManifestAsset,
    /// 多地形的不可变空间索引由后台构建；保存只写作者清单，不序列化派生查询状态。
    pub terrain_ground: Option<Arc<super::terrain_ground::TerrainGroundSnapshot>>,
    pub(crate) terrain_documents: super::terrain_documents::TerrainDocumentStore,
    pub(crate) placements: ScenePlacementsAsset,
    /// 显式新建的外层文件夹；即使没有摆放成员仍随该场景保存。
    pub(crate) object_folders: Arc<super::placement_folders::PlacementFolders>,
    pub(crate) motion: super::scene_motion::SceneMotionDocument,
    pub(crate) source_glb_edits: super::source_glbs::SourceGlbEdits,
    /// 与摆放删除的原历史一致，只在下一次正常场景保存后删除经验证的源文件。
    pub(crate) glb_deletions: super::source_glbs::deletion::GlbDeletions,
    /// 存在摘要时，摆放直接写回场景 GLB；摘要来自实际打开的字节。
    pub(crate) placement_glb_hash: Option<String>,
    /// 旧 JSON 与 GLB 分开记账，不能用 JSON 摘要改变原保存格式。
    pub(crate) placement_json_hash: Option<String>,
    pub(crate) manifest_hash: Option<String>, // 场景环境和摆放约束来自哪一份清单。
    /// 恢复不回放历史。即使撤销栈为空，正常保存前仍须保护恢复的摆放。
    pub(crate) recovered_placements: bool,
    /// 撤销预算淘汰了尚未落盘且不能随摆放恢复的命令。清栈、换签都不能消除这份责任。
    pub(crate) pruned_unrecoverable: bool,
    /// 主 GLB 打开时目录和清单共同的索引名。草稿显示名可以已采用文件中的新名称。
    pub(crate) scene_index_name: Option<String>,
    pub(crate) portals: ScenePortalsAsset,
    pub domain: Option<super::domain_documents::SceneDomainDocument>, // 普通场景不定义外部作者正文。
    pub(crate) preserved_asset_paths: Arc<[String]>, // 未安装适配时仍保护原目录登记的文件。
    /// GLB世界空间顶点与原三角索引；F12只修改位置Y并保持拓扑不变。
    pub terrain_mesh: Option<Arc<TerrainMeshInput>>,
    /// 与当前GLB拓扑修订绑定的X/Z空间桶和真实邻接表。
    pub terrain_editing_index: Option<Arc<TerrainEditingIndex>>,
    /// 打开草稿时terrain.glb的SHA-256；保存开始与正式替换前都重新核对。
    pub(crate) terrain_source_sha256: Option<[u8; 32]>,
    /// 用户明确选择“使用草稿覆盖”时冻结的当前外部GLB摘要；只授权覆盖这一个版本。
    pub(crate) terrain_overwrite_authorized_sha256: Option<[u8; 32]>,
    /// 从GLB派生的16位规则高度；仅供水域、植被和边界查询，不再保存到磁盘。
    pub(crate) heights: Option<Arc<Vec<u16>>>,
    /// 动态场景可编辑地表描述；旧场景未声明时为None。
    pub(crate) surface: Option<SceneSurfaceAsset>,
    pub(crate) puddle_mask: Option<Arc<Vec<u8>>>, // 独立潜力R8；背景任务和整笔历史浅共享完整版本。
    pub(crate) puddles_dirty: bool, // raw源与GPU KTX2配对保存，撤销到空层也需更新清单。
    /// 四个局部材质槽的 RGBA8 归一化权重作者源。
    pub(crate) surface_weights: Option<Arc<Vec<u8>>>, // 删除历史、预览和保存浅共享；整图写侧只在后台物化。
    /// 与权重同分辨率的 RGBA32_UINT 局部场景层索引源，每像素四个小端 `u32`。
    pub(crate) surface_indices: Option<Arc<Vec<u8>>>, // 与权重共同冻结和采用，输入帧不得为删层深拷贝整图。
    /// 动态场景可编辑植被层描述；旧场景未声明时为None。
    pub(crate) vegetation: Option<SceneVegetationAsset>,
    /// 每个正式运行时层ID到编译完成的R8密度；实际LOD与保存只读取此表。
    pub(crate) vegetation_densities: BTreeMap<String, Arc<Vec<u8>>>,
    /// 当前完整编译修订中至少含一个非零像素的正式层ID；预览系统据此避免主线程整图扫描。
    pub(crate) vegetation_nonzero_layers: BTreeSet<String>,
    /// 每个正式运行时层的常数大小密度统计；只随完整后台编译结果原子替换。
    pub(crate) vegetation_density_stats: BTreeMap<String, CompiledDensityStats>,
    /// 每个作者层ID到独立R8画布；笔刷只修改此表，正式运行时从不直接读取。
    pub(crate) vegetation_author_densities: BTreeMap<String, Arc<Vec<u8>>>,
    /// 每个作者组的重叠诊断R8；只供F12冲突预览，不写入运行时资产。
    pub(crate) vegetation_conflicts: BTreeMap<String, CompiledDensityImage>,
    /// 动态场景可编辑水域描述；旧动态场景打开时会在内存中补零对象水域文件。
    pub(crate) water: Option<SceneWaterAsset>,
    /// 每层稳定ID到R8水域覆盖；Arc让single-flight预览任务只复制句柄。
    pub(crate) water_masks: BTreeMap<String, Arc<Vec<u8>>>,
    /// 独立空气墙对象文档；未创建墙的动态场景使用空列表。
    pub(crate) boundaries: Option<SceneBoundariesAsset>,
    /// 已登记的空气墙正文路径；首次创建时使用场景私有目录内的标准文件名。
    pub(crate) boundary_catalog_path: Option<String>,
    /// 顶点高度变化时保存任务重写唯一 terrain.glb。
    pub(crate) terrain_dirty: bool,
    /// 地表权重或层参数发生变化。
    pub(crate) surface_dirty: bool,
    /// 需要重新派生R8 KTX2的植被层ID。
    pub(crate) vegetation_dirty_layers: BTreeSet<String>,
    /// 需要写入无Mip R8作者源的作者层ID。
    pub(crate) vegetation_author_dirty_layers: BTreeSet<String>,
    /// 需要重新派生R8 KTX2的水域层ID。
    pub(crate) water_dirty_layers: BTreeSet<String>,
    /// 场景环境草稿已经修改；保存前由同一内存值实时接管离屏与玩法相机。
    pub(crate) environment_dirty: bool,
    /// 旧动态场景首次补水域时，保存事务最后为全局目录登记water_path。
    pub(crate) water_catalog_registration_required: bool,
    /// 旧Clipmap首次登记水域时的原文件摘要；`missing`表示打开时不存在，防止覆盖稍后出现的作者文件。
    pub(crate) water_registration_source_hash: Option<String>,
    /// 旧Clipmap首次植被登记责任及打开时私有JSON摘要；missing表示当时不存在，防止覆盖后来写入的内容。
    pub(crate) vegetation_registration_source_hash: Option<String>,
    /// 首次创建空气墙文档时，保存事务最后为全局目录登记boundary_path。
    pub(crate) boundary_catalog_registration_required: bool,
    /// 区域控制点、闭合状态或墙体规格发生变化。
    pub(crate) boundaries_dirty: bool,
}

impl EditorSceneDraft {
    pub(crate) fn adopt_scene_name(&mut self, name: Option<String>) -> Result<(), String> {
        if let Some(index) = &self.scene_index_name
            && index != &self.manifest.display_name
        {
            return Err(format!(
                "场景目录名称“{index}”与清单名称“{}”冲突，请核对后重新打开",
                self.manifest.display_name
            ));
        }
        if let Some(name) = name {
            self.manifest.display_name = name;
        }
        Ok(())
    }

    pub(crate) fn scene_name_pending(&self) -> bool {
        self.scene_index_name.as_ref().is_some_and(|index| index != &self.manifest.display_name)
    }

    pub(crate) fn boundary_asset_path(&self) -> String {
        self.boundary_catalog_path.clone().unwrap_or_else(|| {
            let folder = self.folder.trim_end_matches('/');
            format!("{folder}/{}", feathrise_scene_content::SCENE_BOUNDARIES_FILE_NAME)
        })
    }

    pub(crate) fn placements_path(&self) -> String {
        let name = if self.placement_glb_hash.is_some() {
            feathrise_scene_content::SCENE_PLACEMENTS_GLB_FILE_NAME
        } else {
            feathrise_scene_content::SCENE_PLACEMENTS_FILE_NAME
        };
        format!("{}/{name}", self.folder.trim_end_matches('/'))
    }
}

/// 当前场景编辑会话及未保存预览实体。
#[derive(Resource, Default)]
pub struct EditorAuthoringSession {
    pub(crate) source_glb_busy: bool, // 后台还未完整采用的跨源编辑不能被保存和撤销越过。
    pub(crate) vegetation_cross_busy: bool, // 冻结笔划及完整发布期间，姿态等作者事务不得插入历史顺序。
    /// 玩法选择记忆只绑定场景和稳定路径ID；不保存、不进入撤销、不随控制点松手清空。
    pub(crate) selected_boundary_path: Option<(SceneId, String)>,
    pub(crate) draft: Option<EditorSceneDraft>,
    /// 每次作者修改或完整来源采用时递增；后台保存只采用身份仍匹配的结果。
    pub(crate) revision: u64,
    /// 仅当前修订的保存完整成功才递增，供“保存并切换场景”识别正式回执，禁止解析状态文字或把清脏当成功。
    pub(crate) successful_save_sequence: u64,
    /// 打开旧图时的兼容补齐修订，可随无编辑的自动来源采用延续；作者编辑或开始保存后失效。
    pub(crate) loaded_migration_revision: Option<u64>,
    /// 只在摆放增删、来源变化及草稿换代时递增。
    /// GLB浏览器依赖此确定性身份跳过流速、高度、变换等非树结构修改，禁止用内存地址猜测换代。
    pub(crate) placement_structure_revision: u64,
    /// 仅贴地等派生任务实际采用姿态时递增；使旧世界锚点和异步事务失效，不记作者历史或脏位。
    pub(crate) placement_derived_pose_revision: u64,
    /// 名称、分组和保护状态独立换代，不重建建筑BVH或真实模型。
    pub(crate) scene_objects_revision: u64,
    /// 只在传送点增删、目标修改或草稿换代时递增，双列表稳定帧不扫描完整传送图。
    pub(crate) portal_revision: u64,
    pub(crate) history: Option<feathrise_editor_scene_model::history::SceneHistory>,
    pub(crate) water_network: Option<feathrise_editor_scene_queries::water::WaterNetwork>,
    pub(crate) undo: super::HistoryStack,
    pub(crate) redo: super::HistoryStack,
    pub(crate) placement_previews: BTreeMap<String, Entity>,
    pub(crate) placement_deletions: super::placement_deletion::PlacementDeletionIntents,
    pub(crate) portal_previews: BTreeMap<String, Entity>,
    pub(crate) next_serial: u64,
    pub(crate) author_ids: identity::AuthorIdSource,
    pub(crate) saving: bool,
    /// 水体预设删除独占引用写侧，持续至文件事务及目录采用收口；不冒充场景保存或冻结视图。
    pub(crate) water_preset_delete_pending: bool,
    /// 地表预设冻结的规范 ID 和草稿游标；文件和目录收口前不能恢复或新建该引用。
    pub(crate) surface_preset_delete: Option<crate::ui::preset_reference_check::PresetReferenceCheck>,
    /// 分帧预检通过后，在原文件发布与目录热采用之间只拦截被删除的规范 ID。
    pub(crate) building_preset_delete: Option<String>,
    pub(crate) vegetation_preset_delete: Option<String>,
    /// 只在高度变化时递增，避免摆放模型触发无关全地形重建。
    pub(crate) terrain_revision: u64,
    /// 新图稀疏高度块尚未写回清单；它不能借用旧GLB的terrain_dirty保存分支。
    pub(crate) sparse_terrain_dirty: bool,
    /// 只在地表变化时递增，驱动后台综合色预览。
    pub(crate) surface_revision: u64,
    /// 只在植被层或密度变化时递增，驱动实际模型抽样预览。
    pub(crate) vegetation_revision: u64,
    /// 图层结构、画布交换和来源重载独立换代；连续密度刷印允许采用同源的完整中间预览。
    pub(crate) vegetation_structure_revision: u64,
    /// 最近一次完整编译并原子采用到正式层的植被作者修订。
    pub(crate) vegetation_compiled_revision: u64,
    /// 当前正式密度属于哪一代图层结构；换画布后不能用旧输出构建新网格预览。
    pub(crate) vegetation_compiled_structure_revision: u64,
    /// 只在水域遮罩或水位变化时递增，驱动正式GPU水面后台预览。
    pub(crate) water_revision: u64,
    /// 只在场景环境变化或切换场景时递增，离屏与玩法相机据此拒绝迟到天空资产。
    pub(crate) environment_revision: u64,
    /// 只在边界操作完成时递增，拖动期间不逐帧重建Avian静态碰撞。
    pub(crate) boundary_revision: u64,
}

impl EditorAuthoringSession {
    /// 全局预设共用作者来源门，各自只限制本域的新引用。
    pub(crate) fn preset_delete_pending(&self) -> bool {
        self.water_preset_delete_pending || self.surface_preset_delete.is_some()
            || self.building_preset_delete.is_some() || self.vegetation_preset_delete.is_some()
    }

    /// 二维层和三维洞面共用规范预设身份；目录不可用时暂停新增引用。
    pub(crate) fn blocks_surface_preset_reference(
        &self,
        id: &str,
        registry: Option<&feathrise_scene_content::SurfacePresetRegistry>,
    ) -> bool {
        self.surface_preset_delete.as_ref().is_some_and(|check| {
            registry
                .and_then(|registry| registry.resolve(id))
                .is_none_or(|preset| preset.id == check.id)
        })
    }

    /// 保存建立新历史基线时，同帧复位画布归属游标；后续新笔不能继承旧栈下标。
    pub(crate) fn clear_history(
        &mut self,
        retirement: Option<&mut super::AuthoringRetirement>,
    ) {
        if let Some(draft) = self.draft.as_mut() {
            draft.terrain_documents.scoped_through = 0;
        }
        if let Some(retirement) = retirement {
            retirement.push(std::mem::take(&mut self.undo));
            retirement.push(std::mem::take(&mut self.redo));
        } else {
            self.undo.clear();
            self.redo.clear();
        } // 独立作者测试未安装退役资源时保留原清理方式。
    }

    /// 仅新载入的原件和正式成功回执能证明当前历史起点。撤销会重新置脏，
    /// 因此不能靠编辑器脏位反推保存位置，也不能把一次普通清栈当成保存。
    pub(crate) fn confirm_history_start(&mut self, editor: &crate::resources::SceneEditorState) {
        let saved = self.draft.is_some() && !editor.dirty && !self.saving
            && self.undo.is_empty() && self.redo.is_empty() && !self.has_scene_data_changes();
        self.undo.set_saved_start(saved);
    }

    pub(crate) fn record_successful_save(&mut self, editor: &crate::resources::SceneEditorState) {
        self.successful_save_sequence = self.successful_save_sequence.wrapping_add(1);
        if !editor.dirty && let Some(draft) = self.draft.as_mut() {
            draft.recovered_placements = false;
            draft.pruned_unrecoverable = false;
        }
        self.confirm_history_start(editor);
    }

    /// 旧文件批次的迟到结果不能撤回另一张图的保存标记。
    pub(crate) fn forget_history_start_for(&mut self, scene: &SceneId) {
        if self.draft.as_ref().is_some_and(|draft| &draft.scene_id == scene) {
            self.undo.set_saved_start(false);
        }
    }

    /// 停放或关闭时只继承当前 App 的插件绑定，历史、掩膜和任务仍归各标签独占。
    pub(crate) fn take_session(&mut self) -> Self {
        std::mem::replace(self, Self { history: self.history, water_network: self.water_network, ..Default::default() })
    }

    pub(crate) fn water_network(&self) -> feathrise_editor_scene_queries::water::WaterNetwork {
        #[cfg(test)]
        if self.water_network.is_none() { return feathrise_editor_water::NETWORK; }
        self.water_network.expect("作者会话需要安装 WaterEditorPlugin")
    }

    pub(crate) fn history_engine(&self) -> feathrise_editor_scene_model::history::SceneHistory {
        #[cfg(test)]
        if self.history.is_none() { return feathrise_editor_scene_history::HISTORY; }
        self.history.expect("作者会话需要安装 SceneHistoryPlugin")
    }

    pub(crate) fn push_bounded_water_history(&mut self, command: EditorCommand) {
        self.redo.clear();
        self.append_bounded(command, None);
    }

    pub(crate) fn push_redone_bounded_water_history(&mut self, command: impl Into<Arc<EditorCommand>>) {
        self.append_bounded(command, None);
    }

    pub(crate) fn push_bounded_history_retiring(&mut self, command: impl Into<Arc<EditorCommand>>, retired: &mut Vec<Arc<EditorCommand>>) {
        self.append_bounded(command, Some(retired));
    }

    fn append_bounded(&mut self, command: impl Into<Arc<EditorCommand>>, retired: Option<&mut Vec<Arc<EditorCommand>>>) {
        let previous_len = self.undo.len();
        self.undo.push(command);
        let count = (self.history_engine().prune)(self.undo.len(), &|i, cost| super::commands::charge(&self.undo[i], cost));
        if count != 0 {
            // 随原前缀一起退役，不再遍历整栈。后续撤销已无法触及这段未保存的修改。
            let mut retired = retired;
            for command in self.undo.drain_prefix(count) {
                if let Some(draft) = self.draft.as_mut() {
                    draft.pruned_unrecoverable |= !super::recovery::supported(&command);
                }
                if let Some(queue) = &mut retired { queue.push(command); }
            }
        }
        self.adjust_history_scope_after_append(previous_len);
    }

    /// 新操作终止旧重做分支，两个栈的退役内容一并交后台释放。
    pub(crate) fn push_history_branch(&mut self, command: EditorCommand) -> super::RetiredHistory {
        let mut retired = super::RetiredHistory { redo: std::mem::take(&mut self.redo), pruned: Vec::new() };
        self.push_bounded_history_retiring(command, &mut retired.pruned);
        retired
    }

    /// 弹出撤销记录立即缩短已核对前缀，保护同帧从撤销状态起笔的新历史分支。
    pub(crate) fn pop_undo(&mut self) -> Option<Arc<EditorCommand>> {
        let command = self.undo.pop();
        if let Some(draft) = self.draft.as_mut() {
            draft.terrain_documents.scoped_through =
                draft.terrain_documents.scoped_through.min(self.undo.len());
        }
        command
    }

    fn adjust_history_scope_after_append(&mut self, previous_len: usize) {
        let removed_prefix = previous_len
            .saturating_add(1)
            .saturating_sub(self.undo.len());
        if let Some(draft) = self.draft.as_mut() {
            draft.terrain_documents.scoped_through = draft
                .terrain_documents
                .scoped_through
                .min(previous_len)
                .saturating_sub(removed_prefix);
        } // 新命令仍等待既有64条/帧归属门；裁剪不能把它误认为已核对。
    }
    /// 自动补齐仍有显式保存责任，但星号和离开保护只提示作者编辑；按完整场景与修订身份判断。
    pub(crate) fn is_unedited_load_migration_for(&self, scene_id: &SceneId) -> bool {
        self.loaded_migration_revision == Some(self.revision)
            && !self.saving
            && !self.sparse_terrain_dirty
            && self.draft.as_ref().is_some_and(|draft| {
                &draft.scene_id == scene_id
                    && !draft.recovered_placements && !draft.pruned_unrecoverable
                    && !draft.domain_dirty()
                    && !draft.stored_terrain_edits()
                    && !draft.terrain_dirty
                    && !draft.surface_dirty
                    && !draft.puddles_dirty
                    && !draft.environment_dirty
                    && !draft.boundaries_dirty
            }) // 身份、修订及真实编辑脏位共同证明，不能仅因没有撤销记录就放行。
    }

    pub(crate) fn current_draft_is_unedited_load_migration(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| self.is_unedited_load_migration_for(&draft.scene_id))
    }

    /// 重载外部领域正文使旧任务失效，只有仍然有效的加载补齐可以延续至新修订。
    pub fn adopt_domain_reload(&mut self) {
        let migration = self.loaded_migration_revision == Some(self.revision);
        self.revision = self.revision.wrapping_add(1);
        if migration { self.loaded_migration_revision = Some(self.revision); }
    }

    pub(crate) fn advance_terrain_canvas_revision(&mut self, preserve_load_migration: bool) {
        // 浏览画布仍让旧输入和派生结果失效；换槽前已确认的纯加载补齐可一起换代。
        self.revision = self.revision.wrapping_add(1);
        self.loaded_migration_revision = preserve_load_migration.then_some(self.revision);
        self.surface_revision = self.surface_revision.wrapping_add(1);
        self.vegetation_revision = self.vegetation_revision.wrapping_add(1);
        self.vegetation_structure_revision = self.vegetation_structure_revision.wrapping_add(1);
        self.water_revision = self.water_revision.wrapping_add(1);
    }

    pub(crate) fn focus_root_terrain_canvas(&mut self) {
        let preserve_load_migration = self.current_draft_is_unedited_load_migration();
        if self.draft.as_mut().is_some_and(super::terrain_documents::root_water::focus) {
            self.advance_terrain_canvas_revision(preserve_load_migration);
        }
    }

    /// 加载补齐仍可显式保存，但未编辑的兼容草稿可由下次打开重建，不应阻止浏览场景。
    /// 这里只查询状态：关闭等待和切换场景轮询都会调用，不能在谓词内逐帧写日志。
    pub(crate) fn needs_save_before_scene_switch(
        &self,
        editor: &crate::resources::SceneEditorState,
        global: &GlobalEnvironmentAuthoringState,
    ) -> bool {
        if !editor.dirty {
            return false;
        }
        let only_loaded_migration = editor
            .selected_scene_id
            .as_ref()
            .is_some_and(|scene_id| self.is_unedited_load_migration_for(scene_id));
        global.dirty || !only_loaded_migration
    }

    /// 返回当前会话是否含有不能由“仅保存全局环境”处理的场景作者修改。
    pub fn has_scene_changes(&self) -> bool {
        self.has_scene_data_changes()
            || self
                .undo
                .iter()
                .chain(self.redo.iter())
                .any(|command| !command.is_global_environment())
    }

    /// 文档暂停只读取固定脏位；完整历史是否含场景命令在后台交接中判定。
    pub(crate) fn has_scene_data_changes(&self) -> bool {
        let draft_dirty = self.draft.as_ref().is_some_and(|draft| {
            draft.recovered_placements || draft.pruned_unrecoverable || draft.scene_name_pending()
                || draft.motion.dirty || draft.domain_dirty() || draft.stored_terrain_changes()
                || draft.terrain_dirty
                || draft.surface_dirty
                || draft.puddles_dirty // 积水编辑同样进入统一关闭与切换场景保存门。
                || !draft.vegetation_dirty_layers.is_empty()
                || !draft.vegetation_author_dirty_layers.is_empty()
                || !draft.water_dirty_layers.is_empty()
                || draft.environment_dirty
                || draft.vegetation_registration_source_hash.is_some() // 首次植被登记同样必须保留未保存责任。
                || draft.water_catalog_registration_required
                || draft.boundary_catalog_registration_required
                || draft.boundaries_dirty
        }); // 首载迁移和运行时交接失败即使没有撤销命令，也由专用脏位保留场景责任。
        self.sparse_terrain_dirty || draft_dirty
    }

    /// 稀疏高度已经独立落盘后，判断是否还需要继续旧的联合场景保存事务。
    pub(crate) fn has_non_sparse_scene_changes(&self) -> bool {
        let draft_dirty = self.draft.as_ref().is_some_and(|draft| {
            draft.recovered_placements || draft.pruned_unrecoverable || draft.scene_name_pending()
                || draft.motion.dirty || draft.domain_dirty() || draft.stored_terrain_changes()
                || draft.terrain_dirty
                || draft.surface_dirty
                || draft.puddles_dirty
                || !draft.vegetation_dirty_layers.is_empty()
                || !draft.vegetation_author_dirty_layers.is_empty()
                || !draft.water_dirty_layers.is_empty()
                || draft.environment_dirty
                || draft.vegetation_registration_source_hash.is_some() // 首次植被登记同样必须保留未保存责任。
                || draft.water_catalog_registration_required
                || draft.boundary_catalog_registration_required
                || draft.boundaries_dirty
        });
        draft_dirty
            || self
                .undo
                .iter()
                .chain(self.redo.iter())
                .any(|command| !command.is_global_environment() && !command.is_sparse_terrain())
    }
}

pub use feathrise_editor_scene_model::environment::GlobalEnvironmentAuthoringState;

/// 一次水位左拖的作者事务；途中可实时刷新，松开只压入一条前后值命令。
#[derive(Resource, Default)]
pub struct WaterLevelScrubState {
    pub target: Option<WaterLevelInputTarget>, // 按第一次真实变化冻结的场景、稳定层ID和起始修订。
    pub before: f32,                           // 拖动前作者水位，用于唯一撤销命令。
    pub after: f32,                            // 最近一次已应用到草稿的水位。
    pub expected_revision: u64,                // 只接受由本事务连续推进后的全局作者修订。
    pub dirty_before: bool,                    // 拖回原值时恢复进入事务前的保存门状态。
    pub aborted: bool,                         // 冲突后保留取消态到松手，防止同次拖动重绑。
}

impl WaterLevelScrubState {
    pub fn clear(&mut self) {
        *self = Self::default(); // 释放稳定身份，下一次拖动必须从当前草稿重新绑定。
    }
}

impl EditorAuthoringSession {
    pub fn mark_changed(&mut self, editor: &mut crate::resources::SceneEditorState) {
        self.revision = self.revision.wrapping_add(1);
        editor.dirty = true;
    }

    pub(crate) fn mark_scene_objects_changed(&mut self, editor: &mut crate::resources::SceneEditorState) {
        self.scene_objects_revision = self.scene_objects_revision.wrapping_add(1);
        self.mark_changed(editor);
    }

    /// 完成一次会改变GLB实例树的作者动作，并进入统一保存门。
    pub(crate) fn mark_placement_structure_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
    ) {
        self.placement_structure_revision = self.placement_structure_revision.wrapping_add(1); // 仅结构动作换代，连续数值拖动不触发最多8192实例扫描。
        self.mark_changed(editor); // placements JSON仍复用全局修订与dirty语义。
    }

    /// 完成一次传送图结构或目标修改，并只换代传送双列表相关缓存。
    pub(crate) fn mark_portals_changed(
        &mut self,                                     // 当前作者会话持有传送专用修订。
        editor: &mut crate::resources::SceneEditorState, // 全局dirty和保存门仍由编辑器状态统一发布。
    ) {
        self.portal_revision = self.portal_revision.wrapping_add(1); // 当前/目标列表只在真实传送变化时重读可见行。
        self.mark_changed(editor); // 传送JSON仍属于统一场景保存事务。
    }

    pub(crate) fn mark_terrain_changed(&mut self, editor: &mut crate::resources::SceneEditorState) {
        self.terrain_revision = self.terrain_revision.wrapping_add(1);
        self.mark_changed(editor);
        if let Some(draft) = self.draft.as_mut() {
            draft.terrain_dirty = true;
        }
    }

    /// 新图高度沿用地形派生修订，但只标记局部块保存责任，绝不进入旧GLB整图写入。
    pub(crate) fn mark_sparse_terrain_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
    ) {
        self.terrain_revision = self.terrain_revision.wrapping_add(1); // Clipmap页与近场碰撞使用同一作者代次拒收迟到结果。
        self.sparse_terrain_dirty = true; // F12保存门先提交局部块和清单。
        self.mark_changed(editor); // 顶栏、关闭确认和跨场景门继续共用唯一dirty信号。
    }

    /// 建筑与地形联合事务只推进一次全局作者修订，同时精确换代两个受影响领域。
    pub(crate) fn mark_building_sparse_terrain_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
        structure_changed: bool,
        terrain_changed: bool,
    ) {
        if structure_changed {
            self.placement_structure_revision = self.placement_structure_revision.wrapping_add(1);
        }
        if terrain_changed {
            self.terrain_revision = self.terrain_revision.wrapping_add(1);
            self.sparse_terrain_dirty = true; // 仅局部块/清单保存，绝不触发GLB或Blender派生。
        }
        self.mark_changed(editor);
    }

    /// 建筑与GLB地形联合事务只推进一次全局作者修订。
    pub(crate) fn mark_building_terrain_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
        placement_structure_changed: bool,
        terrain_changed: bool,
    ) {
        if placement_structure_changed {
            self.placement_structure_revision = self.placement_structure_revision.wrapping_add(1); // 新建或复制使数组和场景树换代。
        }
        if terrain_changed {
            self.terrain_revision = self.terrain_revision.wrapping_add(1); // Mesh、高度、碰撞和水岸共同换代。
        }
        self.mark_changed(editor); // 两个领域属于同一次Ctrl+Z事务，全局revision严格只增加一次。
        if terrain_changed && let Some(draft) = self.draft.as_mut() {
            draft.terrain_dirty = true; // 保存必须把联合结果中的GLB顶点一并发布。
        }
    }

    pub(crate) fn mark_surface_changed(&mut self, editor: &mut crate::resources::SceneEditorState) {
        self.surface_revision = self.surface_revision.wrapping_add(1);
        self.mark_changed(editor);
        if let Some(draft) = self.draft.as_mut() {
            draft.surface_dirty = true;
        }
    }

    pub(crate) fn mark_vegetation_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
        layer_id: &str,
    ) {
        self.vegetation_revision = self.vegetation_revision.wrapping_add(1);
        self.mark_changed(editor);
        if let Some(draft) = self.draft.as_mut() {
            super::terrain_documents::root_vegetation::mark_registration(draft);
            draft
                .vegetation_author_dirty_layers
                .insert(layer_id.to_owned()); // 传入身份始终是作者层，不再冒充正式运行时层。
        }
    }

    /// 已按各画布登记脏责任的场景级事务只发布一次结构修订。
    pub(crate) fn mark_vegetation_structure_changed(&mut self, editor: &mut crate::resources::SceneEditorState) {
        self.vegetation_structure_revision = self.vegetation_structure_revision.wrapping_add(1);
        self.vegetation_revision = self.vegetation_revision.wrapping_add(1);
        self.mark_changed(editor);
    }

    /// 图层增删、组关系或编译参数变化使全部当前作者源和正式输出进入同一新修订。
    pub(crate) fn mark_vegetation_authoring_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
    ) {
        self.mark_vegetation_structure_changed(editor);
        if let Some(draft) = self.draft.as_mut() {
            super::terrain_documents::root_vegetation::mark_registration(draft);
        }
        if let Some(draft) = self.draft.as_mut()
            && let Some(authoring) = draft
                .vegetation
                .as_ref()
                .and_then(|vegetation| vegetation.authoring.as_ref())
        {
            draft
                .vegetation_author_dirty_layers
                .extend(authoring.layers.iter().map(|layer| layer.id.clone())); // Arc浅快照恢复后，当前存在的全部作者源都可安全原子写回。
        }
    }

    /// 河水复合笔划用一次全局作者换代共同发布R8覆盖与可选GLB顶点下挖。
    pub(crate) fn mark_water_stroke_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
        layer_id: &str,
        terrain_changed: bool,
    ) {
        self.water_revision = self.water_revision.wrapping_add(1); // 每个真实刷印都使旧水面候选失效。
        if terrain_changed {
            self.terrain_revision = self.terrain_revision.wrapping_add(1); // 只有GLB顶点真实变化才重建地形、碰撞和联合岸线。
        }
        self.mark_changed(editor); // 水与地形属于同一次作者操作，全局revision严格只增加一次。
        if let Some(draft) = self.draft.as_mut() {
            draft.water_dirty_layers.insert(layer_id.to_owned()); // R8作者源与KTX2等待同次保存。
            if terrain_changed {
                draft.terrain_dirty = true; // GLB顶点和水域R8等待同次保存。
            }
        }
    }

    /// 水位等JSON参数变化不要求重写R8/KTX2，但必须重建预览并保存水域文件。
    pub(crate) fn mark_water_definition_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
    ) {
        self.water_revision = self.water_revision.wrapping_add(1);
        self.mark_changed(editor);
        if let Some(draft) = self.draft.as_mut() {
            draft.terrain_documents.active_dirty = true; // 只有JSON变化也必须进入活动/停放画布的保存门。
        }
    }

    /// 水层增删或复制会同时改变JSON与遮罩表，当前全部层均需重新派生正式KTX2。
    pub(crate) fn mark_water_layers_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
    ) {
        self.water_revision = self.water_revision.wrapping_add(1); // 迟到旧层预览按修订拒收。
        self.mark_changed(editor); // 水域JSON与作者源进入同一次保存事务。
        if let Some(draft) = self.draft.as_mut() {
            draft.terrain_documents.active_dirty = true; // 删除最后一层时没有剩余R8，仍要保存空层表。
        }
        if let Some(draft) = self.draft.as_mut()
            && let Some(water) = draft.water.as_ref()
        {
            draft
                .water_dirty_layers
                .extend(water.layers.iter().map(|layer| layer.id.clone()));
        }
    }

    /// 环境JSON变化不重建地形或密度，只换代统一天空盒请求并标记整份清单待保存。
    pub(crate) fn mark_environment_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
    ) {
        self.environment_revision = self.environment_revision.wrapping_add(1); // 旧Image事件不再拥有当前作者身份。
        self.mark_changed(editor); // 环境仍属于场景作者文档，复用统一保存与关闭提示。
        if let Some(draft) = self.draft.as_mut() {
            draft.environment_dirty = true; // 保存前保持玩法相机内存覆盖，关闭F12查看实景时也不会退回旧天空。
        }
    }

    /// 区域边界变化只换代小型静态碰撞集合，不触发地形、纹理或植被任务。
    pub(crate) fn mark_boundaries_changed(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
    ) {
        self.boundary_revision = self.boundary_revision.wrapping_add(1); // 每个完成操作只产生一个碰撞修订。
        self.mark_changed(editor); // 边界JSON属于场景作者文档，进入统一保存与关闭提示。
        if let Some(draft) = self.draft.as_mut() {
            draft.boundaries_dirty = true; // 保存成功前由F12内存覆盖继续拥有运行时权威。
        }
    }
}

/// 场景草稿加载任务槽。
#[derive(Resource, Default)]
pub struct DraftLoadTask {
    pub ticket: u64,
    pub desired_scene_id: Option<SceneId>,
    pub task: Option<Task<(u64, Result<EditorSceneDraft, String>)>>,
}

pub use feathrise_editor_scene_model::io::rollback::{WaterSaveHandoffSnapshot, TerrainWaterSaveHandoffSnapshot};

/// 一个保存批次对精确作者预览的回收证据；Entity地址不能代表同地址上的后来作者版本。
#[derive(Debug)]
pub struct PlacementPreviewHandoffSnapshot {
    pub id: String,
    pub root: Entity,
    instance_version: Option<feathrise_scene::AuthoringVersion>,
    transform: Option<Transform>,
    parent: Option<Entity>,
    pub cleanup_owned: bool, // 只有核验成功并撤销作者资格的根才可以进入后续DFS。
}

impl PlacementPreviewHandoffSnapshot {
    pub fn from_components(scene_id: &SceneId, id: &str, root: Entity,
        instance: Option<&feathrise_scene::ScenePlacementInstance>, transform: Option<&Transform>,
        parent: Option<&ChildOf>) -> Option<Self> {
        if instance.is_some_and(|instance| instance.scene_id() != scene_id || instance.id() != id) {
            return None; // 陈旧session地址不能认领另一场景或同批相邻记录，即使它们共享相同gate。
        }
        Some(Self { id: id.to_owned(), root, instance_version: instance.map(feathrise_scene::ScenePlacementInstance::authoring_version),
            transform: transform.copied(), parent: parent.map(ChildOf::parent),
            cleanup_owned: false })
    }

    /// 真实世界捕获与保存Query共用同一轻量证据；不复制作者记录或后代树。
    #[cfg(test)]
    pub fn capture(world: &World, scene_id: &SceneId, id: &str, root: Entity) -> Option<Self> {
        world.get::<crate::components::EditorPlacedAsset>(root)?;
        Self::from_components(scene_id, id, root, world.get(root), world.get(root), world.get(root))
    }

    pub fn matches_world(&self, world: &World, scene_id: &SceneId) -> bool {
        world.get::<crate::components::EditorPlacedAsset>(self.root).is_some()
            && world.get::<feathrise_scene::ScenePlacementInstance>(self.root)
                .is_none_or(|instance| instance.scene_id() == scene_id && instance.id() == self.id)
            && self.instance_version == world.get::<feathrise_scene::ScenePlacementInstance>(self.root)
                .map(feathrise_scene::ScenePlacementInstance::authoring_version)
            && self.transform.as_ref() == world.get::<Transform>(self.root)
            && self.parent == world.get::<ChildOf>(self.root).map(ChildOf::parent)
    } // 局部Transform覆盖尚未提交的手柄预览，父身份覆盖整组临时重挂。
}

/// IO启动时冻结的正式摆放交接基线；只有实际发布当前玩法场景时才消费。
#[derive(Debug)]
pub struct PlacementSaveHandoffSnapshot {
    pub scene_id: SceneId, // 保存期间切换场景时旧摆放结果不能阻塞新的作者场景。
    pub baseline_revision: u64, // 新Ready必须严格越过的已采用修订。
    pub baseline_attempt_revision: u64, // 新Failed必须严格越过的正式尝试修订。
    pub retry_failed_runtime: bool, // 上一交接失败时允许不修改资产内容而显式重建。
    /// 保存启动时仍属于本批草稿的精确预览实体；正式严格新Ready前持续保留。
    pub editor_previews: Vec<PlacementPreviewHandoffSnapshot>,
    /// 只冻结删除意图的弱票据；旧保存确认不能清除后来同ID的新删除。
    pub deleted: Vec<super::placement_deletion::PlacementDeletionSnapshot>,
}

#[derive(Resource, Default)]
pub struct DraftSaveTask {
    pub ticket: u64,
    pub task: Option<Task<DraftSaveTaskResult>>,
    /// 真实删除回执不可失效保存启动以后重新打开的动画会话。
    pub(crate) glb_deletion_generation: u64,
    /// 保存IO启动前冻结的正式水域完整身份；成功或失败回滚都只能使用这份不可变快照建门。
    pub water_handoff_snapshot: Option<WaterSaveHandoffSnapshot>,
    /// 保存IO启动前冻结的正式摆放修订；内容无变化时完成路径会直接丢弃它。
    pub placement_handoff_snapshot: Option<PlacementSaveHandoffSnapshot>,
    /// 联合事务启动时冻结的全局配置与修订；成功后才清除全局脏状态。
    pub global_environment_snapshot: Option<(u64, WorldEnvironmentAsset)>,
}

/// 只有全局配置脏时使用的单文件原子保存槽；不进入任何场景预检。
#[derive(Resource, Default)]
pub struct GlobalEnvironmentSaveTask {
    pub ticket: u64, // 每次启动递增，迟到任务不能清理当前脏状态。
    pub task: Option<Task<GlobalEnvironmentSaveTaskResult>>, // 同时最多一个小型 IO 事务。
}

/// 水笔划至多一个后台整图复制；Update只轮询并原子替换完整Vec。
#[derive(Resource, Default)]
pub struct WaterMaskMaterializeTask {
    pub task: Option<Task<WaterMaskMaterializeResult>>,
    pub terrain_task: Option<Task<(SceneId, u64, Arc<TerrainMeshInput>, TerrainMeshInput)>>, // 历史长期共享GLB时只允许一个后台写侧副本。
}

/// 传送点预览共享几何与材质，避免每次点击创建资产。
#[derive(Resource)]
pub struct EditorPreviewAssets {
    pub portal_base_mesh: Handle<Mesh>, // 未保存预览保留正式传送范围底盘，衬托中央方向箭头。
    pub portal_arrow_head_mesh: Handle<Mesh>, // 三角箭头头部明确表达出口方向。
    pub portal_arrow_shaft_mesh: Handle<Mesh>, // 矩形杆身与头部共同构成完整方向标记。
    pub portal_edge_beam_mesh: Handle<Mesh>, // 未保存传送点共享十四米高且顶部渐隐的固定半径圆柱壁。
    pub portal_edge_ring_mesh: Handle<Mesh>, // 地面边缘环明确表达传送范围。
    pub portal_base_material: Handle<StandardMaterial>, // 深色半透明底盘让箭头在复杂地表上保持可读。
    pub portal_arrow_material: Handle<StandardMaterial>, // 橙金自发光材质恢复中央方向箭头。
    pub portal_edge_beam_material: Handle<StandardMaterial>, // 低透明叠加材质形成边缘直光幕。
    pub portal_edge_ring_material: Handle<StandardMaterial>, // 环面在草根间提供高亮边界。
    pub portal_label_font: Handle<Font>, // 作者预览与正式传送点共享可完整烘焙中文名称的字体。
                                                // 地表预览由SurfacePreviewState持有正式PBR材质，不再分配纯色替代材质。
}

/// 当前左键地形笔划；只保存触及GLB顶点的首次世界Y，不复制完整网格。
#[derive(Resource, Default)]
pub struct TerrainBrushStroke {
    pub active: bool,
    #[cfg(test)]
    pub before: BTreeMap<usize, f32>, // 顶点下标到笔划首次世界Y。
    #[cfg(test)]
    pub flatten_target: Option<f32>,  // 压平目标直接使用世界米制高度。
}

/// 地表笔划分别记录权重与局部层索引的首次字节，撤销时两张作者图必须原子恢复。
#[derive(Resource, Default)]
pub struct SurfaceBrushStroke {
    pub active: bool,
    pub pending_ground: Option<(
        SceneId,
        crate::viewport::vegetation_ground::GroundCursorTarget,
        u64,
        u64,
    )>, // 缺页起笔冻结场景、层/预设、作者高度和地表修订，仅本次按住可延迟开始。
    pub ground_target: Option<crate::viewport::vegetation_ground::GroundCursorTarget>, // 活动Clipmap笔划不跨作者目标。
    pub ground_content: Option<[u64; 7]>, // 已受理样本绑定高度内容，视角换代可继续，内容换代取消旧段。
    pub before_weights: BTreeMap<usize, u8>,
    pub before_indices: BTreeMap<usize, u8>,
    pub last_world: Option<Vec3>, // 连续采样连接相邻鼠标帧，快速拖动也不会留下断线。
    pub waiting_amount: Option<(bool, f32)>, // 同笔真实查询在途累计曝光；擦除语义变化或明确断点不转嫁旧时间。
    pub scene_id: Option<SceneId>,    // 待补段不能跨场景或草稿换代后误写。
    pub layer_id: Option<String>, // 同预设多个合法层仍按按下时稳定作者ID绘制。
    pub layer_index: usize,       // 当前笔划绑定的场景局部索引。
    pub expected_revision: u64,   // 只允许本笔连续推进后的完整作者修订。
    pub expected_surface_revision: u64, // 同图地表换代后禁止用新像素重新构造旧笔撤销。
    pub pending_sample: Option<PendingSurfaceBrushSample>, // 共享等待时保留完整原落点，松键仍会补画。
    pub queued_samples: VecDeque<PendingSurfaceBrushSample>, // 只保存有界标量折线段，不持有作者画布或高度快照。
    pub tail_disconnected: bool, // 队列背压或明确断点后，下个受理点不能跨被跳过的输入拉弦。
    pub release_requested: bool, // 松键、切工具和关闭请求都等待冻结段完成后形成历史。
}

/// 植被R8笔划与开始时的稳定层身份绑定，切层不会污染撤销记录。
#[derive(Resource, Default)]
pub struct VegetationBrushStroke {
    pub pending_ground: Option<(SceneId, String)>, // 缺页按下保持意图，仅本次按住可延迟开始。
    pub volume_handoff: Option<(SceneId, String)>, // 同次按住从三维面回到外部地表，绑定原场景/作者层后续画。
    pub ground_scene: Option<SceneId>,               // 防止跨场景同名层生成错误撤销。
    pub active: bool,
    pub layer_id: Option<String>,
    pub before: BTreeMap<usize, u8>,
    pub last_world: Option<Vec3>, // 当前笔划上一世界点，只在按住左键期间有效。
    /// 同一次按住的真实射线在途时累计流量；等待不是松笔，不能让采样延迟降低涂抹强度。
    pub waiting_exposure: f32,
    /// 本帧从上一点到当前点的完整刷段，两个即时GPU消费者据此同步中间插值刷印。
    pub segment_start: Option<Vec3>,
}

/// R8或GLB地形网格暂时被后台任务共享时冻结的唯一待补水笔刷段。
#[derive(Clone, Copy)]
pub struct PendingWaterBrushSample {
    pub from: Vec3,           // 资源共享前最后已采用落点。
    pub to: Vec3,             // 本次必须补做的实际鼠标落点。
    pub radius: f32,          // 采样帧冻结的可见硬半径。
    pub erase: bool,          // Shift语义不能随等待期间键盘状态变化。
    pub amount: f32,          // 单击立即强度或连续帧时间积分完成值。
    pub cursor: usize,        // 大图分帧扫描的候选样本游标；仅完整完成后才能推进to。
    pub mask_changed: bool,   // 各局部块合并后只在完整段末发布一次R8修订。
    pub height_changed: bool, // GLB顶点变化同样跨块累积，避免每块触发后台重建。
}

/// 河水复合笔划与稳定层、水位绑定；R8覆盖和GLB顶点河床共享一次撤销边界。
#[derive(Resource, Default)]
pub struct WaterBrushStroke {
    pub active: bool,
    pub pending_ground: Option<(SceneId, String)>, // Clipmap按下后等待真实三角命中，松手或换层立即取消。
    pub ground_scene: Option<SceneId>, // 当前笔划是否绑定Clipmap地表，切换场景时整笔失效。
    pub scene_id: Option<SceneId>, // pending补画必须严格回到按下时草稿，禁止同名layer跨场景串写。
    pub layer_id: Option<String>,
    pub water_level: Option<f32>, // 笔划中途即使UI状态变化，河床仍使用按下时的静止水位。
    pub mask_before: BTreeMap<usize, u8>, // 当前R8笔划首次触及值。
    pub height_before: BTreeMap<usize, f32>, // 同笔下挖的GLB顶点首次世界Y；Shift擦除时保持为空。
    pub last_world: Option<Vec3>,
    pub segment_start: Option<Vec3>, // 本帧已受理刷段起点，供Clipmap地表覆盖局部即时刷新。
    pub pending_sample: Option<PendingWaterBrushSample>, // 资源共享期间冻结一段，快速松键也必须补做。
    pub queued_sample: Option<PendingWaterBrushSample>, // pending期间合并最新尾段，拖动后松键也不丢B→C。
    pub release_requested: bool, // pending采用后立即收口，不能把click-release静默丢成空笔。
    pub snapshot_mask: Option<Arc<Vec<u8>>>, // 整笔按下前R8版本，不随内部检查点推进。
    pub snapshot_terrain: Option<Arc<TerrainMeshInput>>, // 首次下挖前GLB版本；纯擦除不保留网格。
    pub snapshot_changed: bool, // 内部块变化跨检查点累计，松开才生成一个历史点。
    pub snapshot_height_changed: bool, // 只有真实下挖的笔划才保留前后GLB快照。
}

/// 完成前的空气墙草稿。已就位的墙交给公共对象变换和网格编辑。
#[derive(Resource, Default)]
pub struct BoundaryEditState {
    pub(crate) sketch: Option<super::boundary::placement::BoundarySketch>,
}

/// 河流或瀑布控制点拖动事务；按下冻结完整水域，松手只登记一条撤销命令。
#[derive(Resource, Default)]
pub struct WaterNetworkEditState {
    /// 当前拖动所属场景，切换场景后旧事务立即失效。
    pub scene_id: Option<SceneId>,
    /// 当前拖动河流或瀑布的稳定ID。
    pub feature_id: Option<String>,
    /// 当前拖动控制点的稳定ID。
    pub point_id: Option<String>,
    /// true表示当前特征属于瀑布集合，false表示属于河流集合。
    pub waterfall: bool,
    /// 拖动开始前完整小型水域文档，用于单条撤销或非法事务回退。
    pub before: Option<SceneWaterAsset>,
    /// 只接受本事务逐帧推进产生的作者修订，拒绝并发按钮修改。
    pub expected_revision: u64,
    /// 进入拖动前保存门状态，拖回原位时据此恢复。
    pub dirty_before: bool,
    /// 本次拖动是否真实改变过控制点XZ。
    pub moved: bool,
}

impl WaterNetworkEditState {
    /// 结束当前拖动并释放全部稳定身份与完整快照。
    pub fn clear_drag(&mut self) {
        *self = Self::default(); // 下一次按下必须从当前场景和修订重新冻结事务。
    }

    /// 当前是否拥有完整的水网控制点拖动身份。
    pub fn dragging(&self) -> bool {
        self.scene_id.is_some() && self.feature_id.is_some() && self.point_id.is_some()
    }
}

pub use feathrise_editor_scene_model::boundary::BoundaryLiveOverrideState;
