//! 虚拟文件夹格式和场景目录交互常量。
/// F12虚拟场景文件夹的编辑器专用资产路径；正式运行时不读取该文件。
pub const SCENE_FOLDER_ASSET_PATH: &str = "scenes/editor.scene_folders.json";
/// 虚拟场景文件夹JSON当前格式版本。
pub const SCENE_FOLDER_SCHEMA_VERSION: u32 = 1;
/// 虚拟文件夹结构文件最大字节数，损坏或异常大文件不得无界分配。
pub const SCENE_FOLDER_MAX_FILE_BYTES: usize = 256 * 1024;
/// 单项目最多保存的虚拟文件夹数量。
pub const SCENE_FOLDER_MAX_FOLDERS: usize = 512;
/// 虚拟文件夹最多允许的嵌套层数。
pub const SCENE_FOLDER_MAX_DEPTH: usize = 16;
/// 单项目最多保存的场景归属记录数量。
pub const SCENE_FOLDER_MAX_ASSIGNMENTS: usize = 4_096;
/// 单个虚拟文件夹显示名称最多允许的Unicode字符数。
pub const SCENE_FOLDER_NAME_MAX_CHARS: usize = 48;
/// 左栏场景树滚动视口的固定虚拟行池容量；只生成可视行和少量越界缓冲。
pub const SCENE_BROWSER_ROW_POOL_COUNT: usize = 28;
/// 场景树每一行的逻辑像素高度。
pub const SCENE_BROWSER_ROW_HEIGHT: f32 = 26.0;
/// 场景树相邻行之间的逻辑像素间距。
pub const SCENE_BROWSER_ROW_GAP: f32 = 0.0;
/// 场景树一项在滚动内容中的完整逻辑像素跨度。
pub const SCENE_BROWSER_ROW_PITCH: f32 = SCENE_BROWSER_ROW_HEIGHT + SCENE_BROWSER_ROW_GAP;
/// 大目录快照每帧最多读取的文件夹或场景记录数。
pub const SCENE_BROWSER_INDEX_ITEMS_PER_FRAME: usize = 256;
/// 场景左键移动达到该物理像素距离后才正式进入拖拽。
pub const SCENE_BROWSER_DRAG_THRESHOLD_PHYSICAL_PIXELS: f32 = 6.0;
/// 拖拽时连续悬停半秒才展开，避免经过目录时误展开整排子树。
pub const SCENE_BROWSER_DRAG_EXPAND_SECONDS: f64 = 0.5;
/// 场景树上下各28逻辑像素作为滚动带，窄矮视口最多各占一半。
pub const SCENE_BROWSER_DRAG_SCROLL_EDGE: f32 = 28.0;
/// 鼠标越靠近边缘越快，最高每秒360逻辑像素；只滚场景树，不传递到外栏。
pub const SCENE_BROWSER_DRAG_SCROLL_SPEED: f32 = 360.0;
