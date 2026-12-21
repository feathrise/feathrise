//! 地面查询与吸附点击使用同一冻结目标，外部域仍只持有自己的小型身份。
use crate::EditorTool;
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePortalTarget};
use std::sync::Arc;

/// 明确区分同一查询槽服务的作者对象，禁止植被与静水互相采用迟到命中。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroundCursorTarget {
    WallLine(u64), // 编辑意图换代后，迟到的地面点击不可用作下一条路线的控制点。
    TerrainSculpt(EditorTool), // 四种雕刻工具独立冻结身份，连续输入不得跨工具采用旧落点。
    VolumeSculpt(EditorTool),  // 真实三维表面命中，不受高度雕刻的单层投影限制。
    Surface {
        layer_id: String,
        preset_id: Option<String>,
    }, // 同预设独立层和预设选择都不能借用上一目标的迟到命中。
    Puddles,                   // 独立积水潜力画布，与静水层和地表权重隔离。
    Vegetation(String),        // 当前作者植被层稳定ID。
    StillWater(Option<String>), // Some为当前静水层；None只允许为首层取得真实地表初始水位。
    WaterLevel(String),        // “从光标取水位”消费后的独立用途身份。
    River(String),             // 当前河流稳定ID；异步点击不能跨特征追加控制点。
    Waterfall(String),         // 当前瀑布稳定ID；与河流共享查询槽但不共享完成值。
    PlaceAsset {
        asset_path: String,                    // 文件选择变化使旧点击立即失效。
        asset_target: ScenePlacementAssetTarget, // 子资产切换不能把旧落点交给另一primitive。
    },
    RelocatePlacement(String), // 当前普通摆放稳定ID；建筑继续使用独立五点地基流程。
    Domain(DomainGroundTarget),
    Portal(ScenePortalTarget),   // 目标场景、默认出生点或具体端点完整冻结，不在完成帧换目标。
    BoundaryPoint { path_id: String }, // 精确落点只属于放置中的墙。
    Building {
        preset_id: String,
        controls: [u32; 4],
        catalog_revision: u64,
    }, // 只解析点击种子；最终根高度由独立五点地基校验。
    RelocateBuilding {
        placement_id: String,
        duplicate: bool,
        controls: [u32; 4],
        catalog_revision: u64,
    }, // 已有建筑移动与复制仍各自冻结意图。
    Courtyard {
        mode: u8,
        preset_id: Option<String>,
        selected_id: Option<String>,
        quarter_turns: i32,
        catalogs: [u64; 2],
    }, // 模板、朝向、目标副本和两类目录热更不能跨点击混用。
}

impl GroundCursorTarget {
    /// 点击请求可在松键后完成一次；圆刷继续受按压代次约束。
    pub fn is_author_click(&self) -> bool {
        matches!(self, Self::Domain(target) if target.click_qualified) || matches!(
            self,
            Self::River(_)
                | Self::WallLine(_)
                | Self::VolumeSculpt(_)
                | Self::Waterfall(_)
                | Self::PlaceAsset { .. }
                | Self::RelocatePlacement(_)
                | Self::Portal(_)
                | Self::BoundaryPoint { .. }
                | Self::Building { .. }
                | Self::RelocateBuilding { .. }
                | Self::Courtyard { .. }
        )
    }
}

/// 外部工具只冻结自己的小型输入身份；地面查询不解释应用的点放、路线或笔刷结构。
#[derive(Clone)]
pub struct DomainGroundTarget {
    pub domain: &'static str,
    pub identity: String,
    pub continuous: bool,
    pub click_qualified: bool,
    pub payload: Arc<dyn std::any::Any + Send + Sync>,
}

impl std::fmt::Debug for DomainGroundTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainGroundTarget").field("domain", &self.domain)
            .field("identity", &self.identity).field("continuous", &self.continuous)
            .field("click_qualified", &self.click_qualified).finish()
    }
}
impl PartialEq for DomainGroundTarget {
    fn eq(&self, other: &Self) -> bool {
        (self.domain, &self.identity, self.continuous, self.click_qualified)
            == (other.domain, &other.identity, other.continuous, other.click_qualified)
    }
}
impl Eq for DomainGroundTarget {}
