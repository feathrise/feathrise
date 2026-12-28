//! 资产预览的轻量会话状态与专用实体标记。

use std::{collections::{BTreeMap, HashMap, HashSet, VecDeque}, path::Path, sync::{Arc, Weak}}; // Scene0队列与GLTF材质/网格身份缓存都按当前文件会话持有。

use bevy::asset::AssetId; // 热更与缓存比较真实资产身份，不依赖作者名称。
use bevy::camera::primitives::Aabb; // Scene0已发布的局部边界可直接复用于单primitive取景。
use bevy::gltf::{Gltf, GltfMaterial, GltfMesh}; // 根元数据及材质/网格身份保持强类型句柄。
use bevy::prelude::*; // Component、Entity、Handle与Resource。
use bevy::world_serialization::WorldAsset; // GLB/GLTF Scene0正式资产类型。
use feathrise_scene_content::ScenePlacementAssetTarget; // 只向摆放工具公开当前预览的稳定数字目标。

/// 资产预览最外层；没有文件选择时完全退出布局。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewPanel;

/// 当前文件名标题。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewTitleText;

/// 图片、模型或说明共用的实际画布；模型取景读取它的真实宽高比。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewCanvas;

/// PNG/JPG/JPEG或二维KTX2的原比例图像节点。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewImage;

/// GLB/GLTF离屏相机输出节点。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewModelViewport;

/// 保留旧占位身份，只向底栏提供中央观察恢复说明，正文始终隐藏。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewPlaceholder;

/// 领域加载器维护的操作回执与错误摘要，统一由底栏呈现。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewStatusText;

/// 从已采用图片读取的真实尺寸与格式；与可被复制/错误回执覆盖的状态文本分开。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewMetadataText;

/// 真实加载阶段与具体诊断分开回显，复制成功不能把Failed误标为Ready。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewPhaseText;

/// 仅可交互内容显示的缩放和重置工具条。
#[derive(Component, Clone, Copy, Default)] // 只切Display，不随每次选择重建节点。
pub struct AssetPreviewControls;

/// 缩放工具按钮使用独立配色查询，不覆盖子资产当前选中态。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewNavigationButton;

/// 工具条当前缩放倍率文本。
#[derive(Component, Clone, Copy, Default)] // 与加载状态文本使用独立marker。
pub struct AssetPreviewZoomText;

/// 按图片或模型同步准确鼠标操作说明；正文隐藏，由标题旁?承载教程。
#[derive(Component, Clone, Copy, Default)] // 帮助文字不参与鼠标捕获。
pub struct AssetPreviewNavigationHint;

/// GLB/GLTF所选场景或图元的引用操作区；图片与数据文件完全退出布局。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewSubAssetPanel;

/// 子资产目录尚未Ready时的进度或失败，仅由公共底栏展示。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewSubAssetStatusText;

/// 当前完整场景或primitive的主引用文字。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewPrimaryReferenceText;

/// 只有primitive带有关联材质时才显示的第二条引用行。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewMaterialReferenceRow;

/// 当前primitive原关联StandardMaterial的完整引用文字。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewMaterialReferenceText;

/// 预览按钮不进入全局作者动作枚举，更不会产生场景修改。
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)] // BSN模板需要显式安全默认值。
pub enum AssetPreviewAction {
    ZoomOut, // 缩小当前图片或模型。
    #[default] // 默认仅恢复视图，不产生放大或作者数据副作用。
    Reset, // 清除临时观察偏移并恢复完整取景。
    ZoomIn,  // 放大当前图片或模型。
    PreviewSelected, // 显式预览左树当前选择的 Scene0 或精确图元。
    CopyPrimaryReference, // 复制Scene0或当前primitive的完整Bevy引用。
    CopyMaterialReference, // 复制当前primitive原关联材质的/std引用。
}

/// 按下时冻结的预览手势；移出画布仍由同一动作持有原鼠标键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)] // 小型值状态不引用场景或作者数据。
pub enum AssetPreviewDrag {
    ImagePan(MouseButton), // 图片允许左、右或中键平移。
    ModelOrbit,            // 模型右键只调整轨道方向。
    ModelPan,              // 模型中键只沿当前屏幕平面移动。
}

impl AssetPreviewDrag {
    /// 和弦中的其他按键不允许改变正在执行的手势。
    pub fn button(self) -> MouseButton {
        match self {
            Self::ImagePan(button) => button,       // 图片使用实际起始按键。
            Self::ModelOrbit => MouseButton::Right, // 与场景透视视口一致。
            Self::ModelPan => MouseButton::Middle,  // 与场景平移一致。
        } // 释放判断只读取冻结按键。
    }
}

/// 独立预览Camera3d。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewCamera;

/// 独立预览方向光。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewLight;

/// 当前按需生成的Scene0预览根。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewModelRoot;

/// 完整作者根撤销发布后先隐藏，等当帧Scene/动画延迟装配落地，再由公共Last阶段统一回收。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewRetiredRoot;

/// 当前最多一个手工组合的primitive预览实体；与完整Scene0根互斥显示。
#[derive(Component, Clone, Copy, Default)]
pub struct AssetPreviewPrimitiveRoot;

/// 文件扩展名决定的可视预览方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetPreviewFileKind {
    Image,       // 常见二维纹理；解码后还会复验是否为平面视图。
    Model,       // GLB或GLTF的Scene0。
    Audio,       // 白名单音频只用于试听，不进入场景摆放协议。
    Document,    // 白名单UTF-8文档、源码与配置，支持分页预览和显式编辑。
    Data,        // 二进制作者数据仅显示格式说明，不把内容误作图像或文字。
    Unsupported, // 其他当前没有专用预览器的文件。
}

/// 图片与模型优先使用专用预览；其余文件按共享文本白名单决定入口。
pub fn preview_file_kind(path: &str) -> AssetPreviewFileKind {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "ktx2" => AssetPreviewFileKind::Image,
        "glb" | "gltf" => AssetPreviewFileKind::Model,
        "ogg" | "wav" | "mp3" | "flac" => AssetPreviewFileKind::Audio,
        _ if feathrise_editor_assets::document_format(path).is_some() => AssetPreviewFileKind::Document,
        "r16" | "bin" => AssetPreviewFileKind::Data,
        _ => AssetPreviewFileKind::Unsupported,
    }
}

/// 图片或模型当前是否已有可提交给UI的完整结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetPreviewPhase {
    Loading,       // AssetServer仍在异步读取或解析。
    Scanning,      // Scene0后代或单primitive顶点正在按固定预算计算完整范围。
    RevealPending, // 所有后代层命令已提交，下一帧才安全解除根隐藏。
    Ready,         // UI可以显示真实内容。
    Failed,        // 加载或格式验证失败；热更Ready仍可恢复。
}

/// 模型预览目标只属于当前F12会话，不写入场景、预设或设置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssetPreviewModelTarget {
    #[default]
    Scene0, // 文件选择后的安全默认值，明确只代表第零个Scene。
    Primitive(AssetPreviewPrimitiveId), // 只显示一个真实MeshN/PrimitiveN。
    Material(usize), // 材质行的临时展示，无可写回的网格、节点或摆放身份。
}

/// 中央页只固定文件身份和轻量观察状态；图片句柄、模型树与RTT仍由唯一预览会话持有。
#[derive(Debug)]
pub struct ExpandedAssetPreview {
    pub id: u64,
    pub path: String,
    pub return_tab: feathrise_editor_core::PresetWorkspaceTab,
    pub view: super::view_math::AssetPreviewView,
    pub image: ImagePreviewView,
    pub framed: bool,
    pub target: AssetPreviewModelTarget,
    pub audio_position: f64, // 后台标签只记试听秒数，音频输出和解码数据仍由唯一会话持有。
}

impl feathrise_editor_core::workspace_tabs::FileTab for ExpandedAssetPreview {
    const KIND: feathrise_editor_core::PresetWorkspaceTab = feathrise_editor_core::PresetWorkspaceTab::AssetPreview;
    fn id(&self) -> u64 { self.id }
    fn path(&self) -> &str { &self.path }
    fn return_tab(&mut self) -> &mut feathrise_editor_core::PresetWorkspaceTab { &mut self.return_tab }

    fn new(id: u64, path: String, return_tab: feathrise_editor_core::PresetWorkspaceTab) -> Self {
        Self {
            id,
            path,
            return_tab,
            view: Default::default(),
            image: Default::default(),
            framed: false,
            target: Default::default(),
            audio_position: 0.0,
        }
    }
}

impl ExpandedAssetPreview {
    pub fn remember(&mut self, navigation: &AssetPreviewNavigation) {
        self.view = navigation.view;
        self.image = navigation.image;
        self.framed = navigation.framed;
    }

    pub fn restore(&self, navigation: &mut AssetPreviewNavigation) {
        navigation.view = self.view;
        navigation.image = self.image;
        navigation.framed = self.framed;
        navigation.drag = None;
    }
}

/// primitive编号使用GLTF正式索引，不以候选Vec下标冒充资产标签。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssetPreviewPrimitiveId {
    pub mesh: usize,      // GltfPrimitive::parent_mesh_index。
    pub primitive: usize, // GltfPrimitive::index。
}

/// 候选仅保存数字身份、原关联材质编号和常数成本蒙皮判定，不复制模型、顶点或作者长名称。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AssetPreviewPrimitiveChoice {
    pub id: AssetPreviewPrimitiveId, // 完整Mesh/Primitive标签身份。
    pub material: Option<usize>,     // None严格表示GLTF默认材质。
    pub requires_skinning: bool, // 蒙皮primitive保留可见目录行，但禁止脱离骨骼层级直接预览或摆放。
}

/// GLTF根加载与有界元数据枚举阶段；Ready前不向固定行池公开半套候选。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetPreviewCatalogPhase {
    Loading,    // 等待根和递归依赖完整就绪。
    Collecting, // 每帧最多推进固定数量材质或primitive。
    Ready,      // scene数量和全部primitive已原子发布。
    Failed,     // 元数据失败不伪造子列表，完整Scene0仍保留自身诊断。
}

/// 枚举游标把材质表和primitive表纳入同一个主线程预算。
#[derive(Debug, Default)]
pub struct AssetPreviewCatalogCursor {
    pub material: usize,  // 先为材质句柄建立O(1)真实编号索引。
    pub mesh: usize,      // 当前GltfMesh数组项。
    pub primitive: usize, // 当前网格内部primitive项。
}

/// 当前文件的完整子资产目录；按 glTF 原始 mesh、primitive 编号排序供树选区精确查询。
#[derive(Debug)]
pub struct AssetPreviewModelCatalog {
    pub gltf: Handle<Gltf>, // 强句柄保证枚举和作者选择期间根元数据存活。
    pub phase: AssetPreviewCatalogPhase, // UI只在Ready后展示选择行。
    pub cursor: AssetPreviewCatalogCursor, // 跨帧继续而非每帧从头扫描。
    pub material_indices: HashMap<AssetId<GltfMaterial>, usize>, // primitive关联材质O(1)映射到MaterialN。
    pub mesh_ids: HashSet<AssetId<GltfMesh>>, // 热更事件只使当前GLTF真实网格失效。
    pub choices: Vec<AssetPreviewPrimitiveChoice>, // 同一代原始目录只读。
    // 实网格晚于目录变成蒙皮时只修正当前图元。弱身份用于恢复可选状态，不能保活资产或授权摆放。
    pub rejected_skin: Option<(AssetPreviewPrimitiveId, AssetId<Mesh>)>,
    pub scene_count: usize, // 明确告诉作者Scene0不是多Scene文件的全部内容。
    pub status: String,     // 子列表自己的加载或失败诊断，不覆盖画布状态。
}

impl AssetPreviewModelCatalog {
    /// 加载器按原始 mesh/primitive 顺序枚举；查一个图元不用在界面线程遍历整个文件。
    pub fn primitive(&self, id: AssetPreviewPrimitiveId) -> Option<AssetPreviewPrimitiveChoice> {
        let index = self.choices.binary_search_by_key(&(id.mesh, id.primitive),
            |choice| (choice.id.mesh, choice.id.primitive)).ok()?;
        let mut choice = self.choices[index];
        choice.requires_skinning |= self.rejected_skin.is_some_and(|(blocked, _)| blocked == id);
        Some(choice)
    }

    /// 新文件从真实根加载开始，绝不沿用上一个GLB的候选或页码。
    pub fn new(gltf: Handle<Gltf>) -> Self {
        Self {
            gltf,                                         // 保持根元数据和全部依赖的强引用。
            phase: AssetPreviewCatalogPhase::Loading,     // 首帧只轮询，不同步解析磁盘。
            cursor: AssetPreviewCatalogCursor::default(), // 从材质零号开始有界枚举。
            material_indices: HashMap::new(),             // 真实元数据到达前没有猜测索引。
            mesh_ids: HashSet::new(), // 每次首次访问一个真实GltfMesh时增量登记。
            choices: Vec::new(),      // 候选按实际primitive数量增长，不预设产品上限。
            rejected_skin: None,
            scene_count: 0,           // 完成根读取后一次发布真实数量。
            status: "正在加载GLTF子资产目录".to_owned(), // 与Scene0画布加载并行说明。
        }
    }
}

/// 未被Scene0边界缓存覆盖时，单primitive按固定顶点预算继续计算局部Aabb。
#[derive(Debug)]
pub struct AssetPreviewPrimitiveBoundsScan {
    pub cursor: usize, // 下一待处理位置顶点下标。
    pub minimum: Vec3, // 已完成切片的局部最小值。
    pub maximum: Vec3, // 已完成切片的局部最大值。
}

impl Default for AssetPreviewPrimitiveBoundsScan {
    fn default() -> Self {
        Self {
            cursor: 0,                               // 第一帧从首顶点开始。
            minimum: Vec3::splat(f32::INFINITY),     // 任意有限首点都会正确收紧。
            maximum: Vec3::splat(f32::NEG_INFINITY), // 空网格最终会明确失败。
        }
    }
}

/// 当前单primitive的真实Mesh、StandardMaterial和边界进度。
#[derive(Debug)]
pub struct AssetPreviewPrimitiveLoad {
    pub generation: u64, // 换文件或热更后迟到加载不得生成旧实体。
    pub choice: AssetPreviewPrimitiveChoice, // 与当前目标再次核对的数字身份。
    pub mesh: Handle<Mesh>, // 精确#MeshN/PrimitiveN强句柄。
    pub material: Handle<StandardMaterial>, // 原primitive关联的#MaterialN/std或DefaultMaterial/std。
    pub bounds: AssetPreviewPrimitiveBoundsScan, // 不在一帧遍历任意大顶点数组。
}

/// Scene0 节点实体及其直接图元范围，跟随所在模型代回收。
#[derive(Debug)]
pub struct AssetPreviewSceneNode {
    pub entity: Entity,
    /// 当前节点直接拥有的图元范围，位于节点局部坐标系。
    pub local_bounds: Option<AssetPreviewModelBounds>,
}

/// 完整 Scene0 根、GLTF 依赖和作者草稿同代发布，拾取不能只凭文件路径或脏位猜测版本。
#[derive(Debug)]
pub struct DisplayedModelDocument {
    pub document: Arc<super::data::AnimationDocument>,
    pub root: Entity,
    pub generation: u64,
    pub gltf: Handle<Gltf>,
    /// 根实例化时采用的 Scene0 句柄；同根换句柄也必须撤销旧认领。
    pub scene: Handle<WorldAsset>,
    pub valid: bool,
    /// 节点级几何换代不会伪称所有实例句柄均来自新的 GLTF；权重拾取须等待完整认领。
    pub complete_root: bool,
}

/// 只证明建模基础几何可用于拾取；临时静态显示不认领完整蒙皮文档。
#[derive(Debug)]
pub struct DisplayedModelingBase {
    pub document: Arc<super::data::AnimationDocument>,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
}

/// 基准准备失败也绑定冻结身份，避免新标签显示旧任务的错误。
#[derive(Debug)]
pub struct FailedModelingBase {
    pub document: Arc<super::data::AnimationDocument>,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
    pub error: String,
}

/// 材质球借用当前单体显示位置。原图元存在时只交换句柄，返回时恢复同一实体和相机。
#[derive(Debug)]
pub struct MaterialPreviewReturn {
    pub owner: super::resources::ModelEditOwner,
    pub index: usize,
    // 借用的图元和临时球共用实体。连选或退场时必须仍是本次安装的整对句柄。
    pub sphere: Entity,
    pub installed: (AssetId<Mesh>, AssetId<StandardMaterial>),
    pub navigation: AssetPreviewNavigation,
    pub bounds: Option<AssetPreviewModelBounds>,
    pub status: String,
    pub phase: AssetPreviewPhase,
    pub primitive: Option<(AssetPreviewPrimitiveChoice, Handle<Mesh>, Handle<StandardMaterial>)>,
}

/// GLB/GLTF文件会话把目录、目标和互斥预览实体绑定到同一代身份。
#[derive(Debug)]
pub struct AssetPreviewModelSession {
    pub generation: u64, // 当前文件或热更新代，零保留为初始无效值。
    pub hot_reload_armed: bool, // 首次Scene与目录完整后再监听Modified，避免把同源标签补载误判为热更。
    pub target: AssetPreviewModelTarget, // 默认Scene0或作者明确选择的primitive。
    pub selected_primitive: Option<AssetPreviewPrimitiveChoice>, // 当前单体的材质身份保持O(1)可复制。
    pub catalog: AssetPreviewModelCatalog,                       // 完整候选与真实材质关联。
    pub primitive_load: Option<AssetPreviewPrimitiveLoad>, // 同时最多一个单体加载/扫描。
    pub primitive_root: Option<Entity>,                    // 同时最多一个单体渲染实体。
    pub material_return: Option<MaterialPreviewReturn>,
    pub scene_ready: bool, // WorldInstanceReady到达后才允许扫描或切回Scene0。
    pub scene_bounds: Option<AssetPreviewModelBounds>, // 切回Scene0复用，不重复扫描稳定层级。
    pub scene_mesh_count: usize,                       // 恢复Scene0时回显原完整网格数。
    // 文件节点号允许稀疏。局部换代后按序续扫，不能按最大编号遍历或每帧跳过旧条目。
    pub scene_nodes: BTreeMap<usize, AssetPreviewSceneNode>,
    pub bounds_refresh: Option<AssetPreviewBoundsRefresh>,
    pub local_bounds: HashMap<AssetId<Mesh>, Aabb>, // Scene0扫描顺带缓存primitive局部Aabb。
}

/// 局部网格替换不重建 Scene0；重新合并范围时只认同一实例、同一版显示文档。
#[derive(Debug)]
pub struct AssetPreviewBoundsRefresh {
    pub root: Entity,
    pub generation: u64,
    pub document: Weak<super::data::AnimationDocument>,
    pub next_node: usize,
    pub bounds: AssetPreviewModelBounds,
}

impl AssetPreviewModelSession {
    /// 创建只读模型会话；选择文件永远先显示完整Scene0。
    pub fn new(generation: u64, gltf: Handle<Gltf>) -> Self {
        Self {
            generation,                                   // 所有后续primitive加载结果必须匹配这一代。
            hot_reload_armed: false, // 首次加载产生的Added/Modified消息必须先排空，随后才接受真实热更。
            target: AssetPreviewModelTarget::Scene0, // 用户确认的默认完整场景行为。
            selected_primitive: None, // Scene0没有单独的材质引用。
            catalog: AssetPreviewModelCatalog::new(gltf), // 子目录与Scene0加载并行推进。
            primitive_load: None,    // 未明确点选时不加载单体副本。
            primitive_root: None,    // 默认只有Scene0根存在。
            material_return: None,
            scene_ready: false,      // 必须等待实际World实例通知。
            scene_bounds: None,      // 第一次WorldReady后有界计算。
            scene_mesh_count: 0,     // 尚未完成Scene0扫描。
            scene_nodes: BTreeMap::new(),
            bounds_refresh: None,
            local_bounds: HashMap::new(), // 热更或换文件不沿用旧几何范围。
        }
    }
}

/// 当前选择持有的唯一预览资产。
#[derive(Debug)]
pub enum AssetPreviewContent {
    None,
    Image {
        handle: Handle<Image>,
        phase: AssetPreviewPhase,
    },
    Model {
        handle: Handle<WorldAsset>,
        root: Entity,
        phase: AssetPreviewPhase,
    },
    Audio {
        phase: AssetPreviewPhase, // 音频句柄、后台解码与唯一输出由独立试听模块维护。
    },
    Document,
    Data,
    Unsupported,
}

impl Default for AssetPreviewContent {
    fn default() -> Self {
        Self::None
    }
}

/// 一个Scene0联合包围盒的有界主世界扫描。
#[derive(Debug)]
pub enum AssetPreviewScanStep {
    Visit(Entity),
    Child(Entity, usize),
}

#[derive(Debug)]
pub struct AssetPreviewBoundsScan {
    pub root: Entity,              // 换选择或热更时严格核对当前根。
    pub pending: VecDeque<AssetPreviewScanStep>, // 深度游标逐项进入子节点，宽层级也有固定预算。
    pub minimum: Vec3,             // 已看到网格世界Aabb最小值。
    pub maximum: Vec3,             // 已看到网格世界Aabb最大值。
    pub mesh_count: usize,         // 状态栏只回显实际网格数。
    pub visited_count: usize,      // 进度说明不扫描队列外数据。
}

impl AssetPreviewBoundsScan {
    pub fn new(root: Entity) -> Self {
        Self {
            root,
            pending: VecDeque::from([AssetPreviewScanStep::Visit(root)]),
            minimum: Vec3::splat(f32::INFINITY),
            maximum: Vec3::splat(f32::NEG_INFINITY),
            mesh_count: 0,
            visited_count: 0,
        }
    }

    pub fn has_bounds(&self) -> bool {
        self.minimum.is_finite() && self.maximum.is_finite() // 空Scene不伪造零尺寸网格。
    }
}

/// 完整Scene0扫描得到的稳定世界包围盒，用于窗口缩放后重新自动取景。
#[derive(Clone, Copy, Debug)]
pub struct AssetPreviewModelBounds {
    pub minimum: Vec3,
    pub maximum: Vec3,
}

/// 正文组合按草稿版本、距离档及独显部件隔离迟到结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EmbeddedModelKey {
    pub tab: u64,
    pub revision: u64,
    pub lod: usize,
    pub part: Option<usize>,
}

/// 预览只属于当前F12会话；关闭即释放所选图片或Scene0强引用。
#[derive(Resource, Debug, Default)]
pub struct AssetPreviewState {
    pub embedded_model: Option<EmbeddedModelKey>,
    pub embedded_primitive: Option<AssetPreviewPrimitiveId>, // 正文请求只加载指定图元，不实例化整个Scene0。
    pub embedded_root: Option<Entity>, // 正文提供的完整几何，生命周期由其作者域持有。
    pub external_preview: Option<ExternalPreviewIdentity>, // 应用提交完整来源，普通资产不解释领域类型。
    pub external_constructed: bool, // 组合根遵守应用完整Ready门，普通GLB仍保留原子热更与子资产扫描。
    pub external_title: Option<String>, // 领域标题由实际作者应用提供，不在编辑器内绑定游戏术语。
    pub render_visible: bool, // 角色画布滚出裁剪视口后同时暂停动画与额外渲染。
    pub scene_animation_tab: Option<u64>, // 场景相机展示绑定后的姿态，原模型画布不另开相机。
    pub scene_tool_layer: Option<usize>, // 在场景原位显示完整模型时，使用摆放所在的绘制层。
    pub sidebar_model_tools_hidden: bool, // 主场景根只查看文件信息，文件列表的小预览只浏览模型。
    pub selected_path: Option<String>, // 与SceneEditorState做O(1)身份比较。
    /// 实际装载此模型的中央标签；同路径关闭重开不能沿用旧实例。
    pub selected_tab: Option<u64>,
    pub content: AssetPreviewContent, // 当前唯一强句柄与加载阶段。
    pub texture_preview: Option<Handle<CompatiblePreviewTexture>>, // 唯一图片解码与安全label发布，元数据和画面属于同一代。
    pub display_image: Option<Handle<Image>>, // 只保存经过过滤采样契约验证的输出，等待/失败立即释放UI绑定。
    pub status: String,       // 画布下方的具体进度或错误。
    pub bounds_scan: Option<AssetPreviewBoundsScan>, // 只在Scene0 Ready后存在。
    pub model_bounds: Option<AssetPreviewModelBounds>, // 窗口尺寸变化只重算相机，不重扫Scene0。
    pub model: Option<AssetPreviewModelSession>, // 仅模型选择持有子资产目录和单体预览会话。
    pub displayed_document: Option<DisplayedModelDocument>, // 仅完整候选原子公开后认领文档版本。
    pub modeling_surface_active: bool, // 基础姿态切换和准备期间不能认领完整蒙皮画面。
    pub modeling_surface: Option<DisplayedModelingBase>, // 基础图元与冻结节点、姿态完全一致后才允许建模拾取。
    pub modeling_surface_failure: Option<FailedModelingBase>,
    pub next_model_generation: u64,              // 文件选择与热更新共用的迟到结果身份。
    pub camera: Option<Entity>,                  // 固定离屏相机，从不接管主相机。
    pub light: Option<Entity>,                   // 固定预览灯光，与相机共享专层。
    pub _render_target: Option<Handle<Image>>,   // 显式持有RTT生命周期。
}

impl AssetPreviewState {
    /// 同一实体可被其他标签或目标接管。连选、退场和停放视角只认本次展示。
    pub fn mounted_material(&self) -> Option<&MaterialPreviewReturn> {
        let (model, root) = self.modeling_base()?;
        let previous = model.material_return.as_ref()?;
        (self.selected_tab == Some(previous.owner.tab) && root == previous.owner.root
            && model.generation == previous.owner.generation && model.primitive_root == Some(previous.sphere)
            && model.target == AssetPreviewModelTarget::Material(previous.index)
            && model.selected_primitive.is_none()).then_some(previous)
    }

    /// 手势只替换原节点的图元表面，输入始终读取同一个节点实体和世界变换。
    pub fn modeling_base(&self) -> Option<(&AssetPreviewModelSession, Entity)> {
        Some((self.model.as_ref()?, self.scene_root()?))
    }

    pub fn modeling_base_document(&self, document: &Arc<super::data::AnimationDocument>) -> Option<&DisplayedModelDocument> {
        let displayed = self.displayed_document.as_ref()?;
        let (model, root) = self.modeling_base()?;
        let ready = matches!(&self.content, AssetPreviewContent::Model { handle, phase: AssetPreviewPhase::Ready, .. }
            if handle == &displayed.scene);
        (displayed.valid && Arc::ptr_eq(&displayed.document, document)
            && displayed.root == root && model.generation == displayed.generation
            && model.catalog.gltf == displayed.gltf && model.target == AssetPreviewModelTarget::Scene0
            && model.scene_ready && (self.render_visible || self.scene_tool_active()) && ready).then_some(displayed)
    }

    /// 基础表面的成功和失败都绑定到同一个实例。内嵌模型没有独立标签，
    /// 文件画布换代时也要先读失败原因，不能因显示票据已撤销而一直等待。
    pub fn modeling_surface_result(&self, document: &Arc<super::data::AnimationDocument>,
        node: usize, entity: Entity, world: Mat4) -> Option<Result<(), &str>> {
        if let Some(failure) = &self.modeling_surface_failure
            && Arc::ptr_eq(&failure.document, document) && failure.node == node
            && failure.entity == entity && failure.world == world {
            return Some(Err(&failure.error));
        }
        self.modeling_surface.as_ref().filter(|base| Arc::ptr_eq(&base.document, document)
            && base.node == node && base.entity == entity && base.world == world).map(|_| Ok(()))
    }

    pub fn modeling_base_mesh_ready(&self, document: &Arc<super::data::AnimationDocument>,
        node: usize, entity: Entity, world: Mat4) -> bool {
        self.modeling_base_document(document).is_some()
            && matches!(self.modeling_surface_result(document, node, entity, world), Some(Ok(())))
    }

    pub fn modeling_base_mesh_error(&self, document: &Arc<super::data::AnimationDocument>,
        node: usize, entity: Entity, world: Mat4) -> Option<&str> {
        self.modeling_surface_result(document, node, entity, world)?.err()
    }

    pub fn scene_tool_active(&self) -> bool {
        self.scene_tool_layer.is_some() && self.scene_animation_tab.is_some() && self.scene_animation_tab == self.selected_tab
    }

    /// 场景中的动画和模型工具共用当前文档。切换宿主时不能让新标签认领旧根。
    pub fn model_document_visible(&self) -> bool {
        self.render_visible || self.scene_animation_tab.is_some() && self.scene_animation_tab == self.selected_tab
    }

    /// 根、源文档和 GLTF 依赖必须同时仍是当前完整画面，任何换代立即使旧认领失效。
    pub fn displayed_model_document(&self, document: &Arc<super::data::AnimationDocument>) -> Option<&DisplayedModelDocument> {
        let displayed = self.displayed_document.as_ref()?;
        let model = self.model.as_ref()?;
        (!self.modeling_surface_active
            && displayed.valid && displayed.complete_root && Arc::ptr_eq(&displayed.document, document)
            && self.scene_root() == Some(displayed.root)
            && model.generation == displayed.generation
            && model.catalog.gltf == displayed.gltf
            && model.target == AssetPreviewModelTarget::Scene0
            && model.scene_ready
            && self.model_document_visible()
            && matches!(&self.content, AssetPreviewContent::Model { handle, phase: AssetPreviewPhase::Ready, .. }
                if handle == &displayed.scene))
            .then_some(displayed)
    }

    pub fn is_embedded(&self) -> bool {
        self.embedded_model.is_some() || self.embedded_primitive.is_some() || self.embedded_root.is_some()
    }

    /// 显式验收只读当前唯一RTT句柄；不能创建第二套预览相机或改写就绪状态。
    #[cfg(feature = "validation")]
    pub fn validation_render_target(&self) -> Option<Handle<Image>> { self._render_target.clone() }

    /// 与RTT一起冻结唯一预览相机，验收不能误认另一个指向同纹理的ViewportNode。
    #[cfg(feature = "validation")]
    pub fn validation_camera(&self) -> Option<Entity> { self.camera }

    /// 应用的完整组合根Ready后进入同一有界扫描，不向应用公开普通GLB目录和模型会话。
    pub fn begin_external_bounds_scan(&mut self, root: Entity) -> bool {
        if (self.external_preview.is_none() && self.embedded_root != Some(root)) || self.scene_root() != Some(root) {
            return false;
        }
        if let Some(model) = self.model.as_mut() {
            model.scene_ready = true;
            model.target = AssetPreviewModelTarget::Scene0;
            model.scene_bounds = None;
            model.scene_mesh_count = 0;
            model.local_bounds.clear();
        }
        if let AssetPreviewContent::Model { phase, .. } = &mut self.content {
            *phase = AssetPreviewPhase::Scanning;
        }
        self.bounds_scan = Some(AssetPreviewBoundsScan::new(root));
        self.model_bounds = None;
        true
    }

    /// 应用作者只读真实根、渲染资格及失败诊断，不另维护一套加载就绪判断。
    pub fn external_preview_status(&self) -> (Option<Entity>, bool, Option<&str>) {
        let root = self.external_preview.and_then(|_| self.scene_root());
        let ready = root.is_some() && self.render_visible
            && matches!(self.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. });
        let error = matches!(self.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. })
            .then_some(self.status.as_str());
        (root, ready, error)
    }

    pub fn preview_rendering(&self) -> bool { self.render_visible }
    /// 同文件的单体必须已采用实网格和原材质。旧文件的预览不能改变新文件的默认目标。
    pub fn placement_target_for(
        &self,
        selected_path: &str,
    ) -> Result<ScenePlacementAssetTarget, String> {
        if selected_path == CUBOID_SELECTION {
            return Ok(ScenePlacementAssetTarget::DEFAULT_CUBOID); // 编辑期内建选择沿用普通摆放真实命中，token不进入持久资产路径。
        }
        if self.is_embedded() || self.selected_path.as_deref() != Some(selected_path) {
            return Ok(ScenePlacementAssetTarget::Scene0); // 浏览切换中的旧预览不能影响新文件摆放。
        }
        let Some(model) = self.model.as_ref() else {
            return Ok(ScenePlacementAssetTarget::Scene0); // 非模型或尚未建立模型会话沿用历史语义。
        };
        match (model.target, model.selected_primitive) {
            (AssetPreviewModelTarget::Primitive(id), Some(choice)) if choice.id == id => {
                if choice.requires_skinning {
                    // 防御绕过点击入口构造出的蒙皮单体会话。
                    return Err("蒙皮primitive依赖骨骼层级，必须选择完整场景Scene0".to_owned()); // 不把缺失Skin的数据写进场景文件。
                }
                // 点选时只冻结目录编号。只有同代网格、材质与边界核验通过后才会发布单体根，
                // 不必等待下一帧相机解除隐藏，也不能把失败或在途选择改成整个 Scene0。
                if matches!(self.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }) {
                    return Err(format!("当前图元预览失败，无法摆放。{}", self.status));
                }
                if model.primitive_load.is_some() || model.primitive_root.is_none() {
                    return Err("当前图元尚未完成验证，请等待网格和材质加载".to_owned());
                }
                let mesh = u32::try_from(id.mesh)
                    .map_err(|_| "当前Mesh编号超出场景摆放格式范围".to_owned())?;
                let primitive = u32::try_from(id.primitive)
                    .map_err(|_| "当前Primitive编号超出场景摆放格式范围".to_owned())?;
                let material = choice
                    .material
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| "当前材质编号超出场景摆放格式范围".to_owned())?;
                Ok(ScenePlacementAssetTarget::Primitive {
                    mesh,
                    primitive,
                    material,
                    collision: false,
                })
            }
            (AssetPreviewModelTarget::Primitive(_), _) => {
                Err("当前图元与选择不一致，请重新选择图元或完整场景Scene0".to_owned())
            }
            // 无场景的库退出展示球后只恢复目录。加载中的目录还不能用初始计数断定没有场景。
            (AssetPreviewModelTarget::Scene0, _) if !model.scene_ready
                && model.catalog.phase == AssetPreviewCatalogPhase::Ready && model.catalog.scene_count == 0 =>
                Err("当前文件没有 Scene0，无法摆放完整场景".into()),
            (AssetPreviewModelTarget::Scene0, _) => Ok(ScenePlacementAssetTarget::Scene0),
            (AssetPreviewModelTarget::Material(_), _) => Err("材质球只用于预览，不能作为场景对象摆放".into()),
        }
    }

    /// 返回GLTF完整Scene0根，用于换文件时精确回收和WorldReady身份检查。
    pub fn scene_root(&self) -> Option<Entity> {
        match &self.content {
            AssetPreviewContent::Model { root, .. } if self.embedded_primitive.is_none() => Some(*root),
            _ => None,
        }
    }

    /// 返回当前目标实际应该解除隐藏的唯一根。
    pub fn current_model_root(&self) -> Option<Entity> {
        match self.model.as_ref()?.target {
            AssetPreviewModelTarget::Scene0 => self.scene_root(), // 完整模式只显示Scene0。
            AssetPreviewModelTarget::Primitive(_) | AssetPreviewModelTarget::Material(_) => self.model.as_ref()?.primitive_root,
        }
    }

    /// 每次文件选择或模型热更都生成新身份，溢出时跳过零号。
    pub fn allocate_model_generation(&mut self) -> u64 {
        let generation = self.next_model_generation.max(1); // Default的零号不能成为有效会话。
        self.next_model_generation = generation.wrapping_add(1).max(1); // 极端溢出仍回到有效编号。
        generation // 调用方与所有在途子资产共同冻结这一代。
    }
}


/// 供测试和清理验证编辑器离屏资源身份。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorOwnedEntity;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExternalPreviewIdentity {
    pub domain: &'static str,
    pub tab: u64,
    pub revision: u64,
    pub ticket: u64,
}

/// 只供编辑期选项使用；与磁盘资产路径分离，保存前必须归一为空路径。
pub const CUBOID_SELECTION: &str = "builtin://cuboid";

#[derive(Asset, TypePath, Debug)]
pub struct CompatiblePreviewTexture {
    pub image: Handle<Image>,
    pub description: String,
    pub failure: Option<String>, // 转换不支持仍发布真实源元数据；画面保持透明，诊断进入底栏。
}


/// 场景里正在编辑的引用。只持有当前摆放和一次打开的身份，不创建文件标签。
#[derive(Debug)]
pub struct SceneAnimationTarget {
    pub id: u64,
    pub path: String,
    pub scene: feathrise_scene_content::SceneId,
    pub asset_root: std::path::PathBuf,
    pub instance: String,
    pub index: usize,
    pub root: Entity,
    pub world: Mat4,
    pub layer: usize,
    pub model_tool: bool, // 直接展示源模型供建模或蒙皮使用。播放动作时由动画容器接管显示。
}

/// 图片/模型/音频按路径保留多个标签；只有活动文件使用唯一画布，后台只留下身份、视角或试听位置。
#[derive(Resource, Debug, Default)]
pub struct AssetPreviewWorkspace {
    pub scene_animation: Option<SceneAnimationTarget>,
    pub expanded: Option<ExpandedAssetPreview>,
    pub parked: Vec<ExpandedAssetPreview>,
    pub next_tab: u64,
    pub central_active: bool,
    pub restore_view: bool,
}

pub const MAX_MEDIA_TABS: usize = 32; // 仅32份轻量身份/视角/位置，绝不保留32套模型、RTT或音频输出。

impl AssetPreviewWorkspace {
    /// 已挂载到模型文档投影的来源。停放的普通文件不能覆盖场景当前引用。
    pub fn model_document(&self) -> Option<(u64, &String)> {
        if let Some(target) = &self.scene_animation { return Some((target.id, &target.path)); }
        self.expanded.as_ref().filter(|_| self.central_active).map(|tab| (tab.id, &tab.path))
    }

    pub fn scene_tool_active(&self) -> bool {
        self.scene_animation.as_ref().is_some_and(|target| target.model_tool)
    }

    /// 工具绑定看当前文档。只有独立标签和场景原位工具能取得基础网格的编辑权。
    pub fn model_tool_target(&self, tab: PresetWorkspaceTab) -> Option<(u64, &str)> {
        if tab == PresetWorkspaceTab::Scene && !self.scene_tool_active() { return None; }
        self.animation_target(tab)
    }

    /// 文件标签和挂到场景中的引用使用同一个文档地址。
    pub fn animation_target(&self, tab: PresetWorkspaceTab) -> Option<(u64, &str)> {
        if tab == PresetWorkspaceTab::Scene {
            return self.scene_animation.as_ref().map(|target| (target.id, target.path.as_str()));
        }
        Some((self.expanded.as_ref()?.id, central_glb(self, tab)?))
    }

    /// 中央模型文件只向三维工作台提交内容。图片、音频等继续使用媒体页。
    pub fn editing_model(&self) -> bool {
        self.central_active && self.expanded.as_ref()
            .is_some_and(|tab| preview_file_kind(&tab.path) == AssetPreviewFileKind::Model)
    }

    pub fn tabs(&self) -> impl Iterator<Item = &ExpandedAssetPreview> {
        self.expanded.iter().chain(self.parked.iter())
    }

    pub fn has_tabs(&self) -> bool {
        self.expanded.is_some() || !self.parked.is_empty()
    }

    /// 释放最多32份轻量文件/视角身份；唯一画布沿原加载链归还侧栏，不增加模型副本。
    pub fn close_all_tabs(&mut self) -> Option<(String, feathrise_editor_core::PresetWorkspaceTab)> {
        self.scene_animation = None;
        self.parked.clear();
        self.central_active = false;
        self.restore_view = false;
        self.expanded.take().map(|tab| (tab.path, tab.return_tab))
    }

    /// 动画媒体已经具有草稿；关闭未修改文件时保留这些标签，并延续唯一画布。
    pub fn close_unmodified_tabs(&mut self, mut dirty: impl FnMut(&str) -> bool)
        -> Option<(String, feathrise_editor_core::PresetWorkspaceTab)> {
        let removed = feathrise_editor_core::workspace_tabs::retain(
            &mut self.expanded, &mut self.parked, |tab| dirty(&tab.path),
        )?;
        self.restore_view = self.expanded.is_some();
        if self.expanded.is_none() { self.central_active = false; }
        Some((removed.path, removed.return_tab))
    }

    pub fn active(&self, tab: feathrise_editor_core::PresetWorkspaceTab) -> bool {
        self.expanded.is_some() && tab == feathrise_editor_core::PresetWorkspaceTab::AssetPreview
    }
}


use feathrise_editor_core::PresetWorkspaceTab;

/// 仅固定的中央标签决定树的数据来源。侧栏文件选择和独立资产预览不能抢占它。
pub fn central_glb(media: &AssetPreviewWorkspace, tab: PresetWorkspaceTab) -> Option<&str> {
    if !media.active(tab) {
        return None;
    }
    let path = media.expanded.as_ref()?.path.as_str();
    is_glb(path).then_some(path)
}

pub fn is_glb(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
}

#[derive(Component, Clone, Default)]
pub struct AssetPreviewCenterHost;

use super::view_math::AssetPreviewView;

/// 图片只有二维平移和倍率，不再与三维相机共用含义不同的字段。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImagePreviewView {
    pub zoom: f32,
    pub pan: Vec2,
}

impl Default for ImagePreviewView {
    fn default() -> Self { Self { zoom: 1.0, pan: Vec2::ZERO } }
}

/// 与加载状态分离，鼠标移动不能触发资产重新加载或模型包围盒扫描。
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)] // 稳定输入帧不触发资源Changed。
pub struct AssetPreviewNavigation {
    pub view: AssetPreviewView, // 场景和模型实例使用同型公共三维观察快照。
    pub image: ImagePreviewView,
    pub framed: bool, // 内容首次就绪才按真实范围取景；恢复标签不会覆盖已有视角。
    pub drag: Option<AssetPreviewDrag>, // 捕获后允许移出画布继续拖动，直到原按键松开。
    pub mouse_captured: bool,   // 极短按下/松开同帧也必须发布一次鼠标所有权。
    pub wheel_captured: bool,   // 仅真实可交互画布悬停时阻止外层资产页滚动。
}

impl AssetPreviewNavigation {
    /// 同一标签内切换整模与图元只重新取景。打开其他文件时由加载流程接管整份视图。
    pub fn reset_for_model_target(&mut self) {
        let shading = self.view.shading;
        *self = Self::default();
        self.view.shading = shading;
    }

    /// 共用编辑器鼠标门，使拖动越过画布也不会触发场景相机或笔刷。
    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.mouse_captured // release帧之后的和弦隔离交由既有统一门延续。
    }

    /// 外层滚动系统仍消费事件，但不能再应用已交给预览的滚轮。
    pub fn owns_wheel(&self) -> bool {
        self.wheel_captured || self.dragging() // 捕获拖动中也不能滚走当前预览画布。
    }
}
