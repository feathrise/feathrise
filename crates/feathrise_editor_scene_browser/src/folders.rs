//! 编辑器专用虚拟文件夹资产加载、并发检测和原子写入事务。
//!
//! 运行时场景目录完全不依赖本文件；只有F12编辑器注册这个加载器和这些系统。

use std::collections::BTreeSet; // 写入回滚冻结最多512个会话展开文件夹身份。
use std::io::{Error, ErrorKind}; // 有界资产读取把超限数据转换为标准加载失败。

use bevy::asset::{
    AssetEvent, AssetLoadError, AssetLoadFailedEvent, AssetLoader, AsyncReadExt, LoadContext,
    LoadState,
    io::{AssetReaderError, Reader},
}; // 自定义复合扩展、热更新和缺失文件识别。
use bevy::ecs::error::BevyError; // AssetLoader统一错误承载。
use bevy::prelude::*; // ECS系统参数与资源句柄。
use feathrise_editor_scene_model::browser::{
    DirectoryLoadFailure, constants::{SCENE_FOLDER_ASSET_PATH, SCENE_FOLDER_MAX_FILE_BYTES},
    folders::decode_folder_document, resources::{SceneBrowserState, SceneFolderAssetHandle, SceneFolderPersistence},
    types::{SceneBrowserItem, SceneFolderAsset, SceneFolderDocument},
};

const READ_CHUNK_BYTES: usize = 8 * 1024; // 固定小缓冲避免按损坏文件声明预分配。

/// 归类文档换代后清理已经失效的目录选择与会话展开身份。
fn reconcile_tree_session(browser: &mut SceneBrowserState) {
    let valid_folder_ids = browser
        .document
        .folders
        .iter()
        .map(|folder| folder.id.clone())
        .collect::<BTreeSet<_>>(); // 热更新采用帧一次建立最多512项受检身份集合。
    let old_expanded_count = browser.expanded_folder_ids.len(); // 只在真实清理后推进投影修订。
    browser
        .expanded_folder_ids
        .retain(|folder_id| valid_folder_ids.contains(folder_id)); // 失效展开身份不得跨多次外部换代累积。
    if browser.expanded_folder_ids.len() != old_expanded_count {
        browser.expansion_revision = browser.expansion_revision.wrapping_add(1); // 拒收仍包含旧目录的后台投影。
    }
    if matches!(
        browser.selected_item.as_ref(),
        Some(SceneBrowserItem::Folder(folder_id)) if !valid_folder_ids.contains(folder_id)
    ) {
        browser.select_only(None); // 外部删除所选目录后清除不可见结构操作目标。
    }
}

/// 有界读取归类文件，遇到第256KiB后的首字节立即拒绝。
async fn read_bounded(reader: &mut dyn Reader) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new(); // 仅在资产IO任务内拥有读取缓冲。
    let mut chunk = [0_u8; READ_CHUNK_BYTES]; // 栈上固定大小分块。
    loop {
        let read = reader.read(&mut chunk).await?; // 异步资产读取不占用主世界Update。
        if read == 0 {
            return Ok(bytes); // EOF后交给统一JSON与结构校验。
        }
        if read > SCENE_FOLDER_MAX_FILE_BYTES.saturating_sub(bytes.len()) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("场景归类文件超过{SCENE_FOLDER_MAX_FILE_BYTES}字节上限"),
            )); // 超限前不追加当前分块。
        }
        bytes.extend_from_slice(&chunk[..read]); // 始终保持Vec长度不超过硬预算。
    }
}

/// 只接管编辑器私有`.scene_folders.json`文件。
#[derive(Default, TypePath)]
pub(crate) struct SceneFolderAssetLoader;

impl AssetLoader for SceneFolderAssetLoader {
    type Asset = SceneFolderAsset; // 加载成功同时保留文档和精确源字节。
    type Settings = (); // 当前格式没有每句柄加载设置。
    type Error = BevyError; // IO、UTF-8/JSON和结构诊断统一进入Bevy错误链。

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        _load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let source_bytes = read_bounded(reader).await?; // 主线程从不读取或解析完整归类文件。
        let document = decode_folder_document(&source_bytes)
            .map_err(|message| Error::new(ErrorKind::InvalidData, message))?; // 损坏内容形成加载失败而非空目录。
        Ok(SceneFolderAsset {
            document,     // 已经过完整版本、层级和预算校验。
            source_bytes, // 并发检测必须比较作者原始字节而非重序列化结果。
        })
    }

    fn extensions(&self) -> &[&str] {
        &["scene_folders.json"] // 不抢占项目其他普通JSON或场景运行时JSON。
    }
}

/// 启动时请求唯一归类资产并以强句柄保持热更新订阅。
pub(crate) fn load_scene_folder_asset(mut commands: Commands, asset_server: Res<AssetServer>) {
    let handle = asset_server.load::<SceneFolderAsset>(SCENE_FOLDER_ASSET_PATH); // 文件缺失也保留稳定句柄等待首次创建。
    commands.insert_resource(SceneFolderAssetHandle { handle }); // 避免无强引用时资产被回收。
}

/// 统一采用缺失或损坏加载结果；初始LoadState回查和后续失败事件必须具有相同语义。
fn apply_scene_folder_load_failure(
    error: &AssetLoadError,        // Bevy保留的完整加载失败原因。
    path: &str,                    // 状态栏中的作者可读资产路径。
    browser: &mut SceneBrowserState, // 缺失归零，损坏保留上一有效树并禁写。
    notices: &mut MessageWriter<DirectoryLoadFailure>,   // F12打开时即时回显损坏诊断。
) {
    let missing = matches!(
        error,
        AssetLoadError::AssetReaderError(AssetReaderError::NotFound(_))
    ); // 只有真实NotFound允许解释为空分类。
    browser.initial_load_resolved = true; // 明确失败同样完成首次加载收口，稳定帧无需继续探测。
    if missing {
        browser.document = SceneFolderDocument::default(); // 缺失文件按计划显示全部场景在根目录。
        browser.source_bytes = None; // 下一次写入要求磁盘仍然缺失。
        browser.document_revision = browser.document_revision.wrapping_add(1); // 重建浏览索引。
        if !browser.expanded_folder_ids.is_empty() {
            browser.expanded_folder_ids.clear(); // 缺失文件没有任何可继续展开的文件夹身份。
            browser.expansion_revision = browser.expansion_revision.wrapping_add(1); // 拒收旧树投影。
        }
        browser.select_only(None); // 清除旧结构选择。
        browser.write_blocked = None; // 允许首次创建文件夹。
        browser.last_error = None; // 缺失不是作者错误。
        return;
    }
    let message = format!("场景归类文件损坏或加载失败：{path} ({error})"); // 保留精确Bevy诊断。
    browser.write_blocked = Some(message.clone()); // 禁止覆盖损坏原件。
    browser.last_error = Some(message.clone()); // UI可持续回显。
    notices.write(DirectoryLoadFailure(message));
}

/// 应用归类资产首次加载和热更新；损坏文件始终保留上一份有效内存结果。
pub(crate) fn apply_scene_folder_asset_events(
    assets: Res<Assets<SceneFolderAsset>>, // 读取已经由加载器完整验收的资产值。
    asset_server: Res<AssetServer>,      // 首次事件早到时只回查一次最终LoadState。
    handle: Option<Res<SceneFolderAssetHandle>>, // 独立系统测试可能尚未执行Startup。
    persistence: Res<SceneFolderPersistence>, // 在途乐观写入期间忽略文件监听中间事件。
    mut events: MessageReader<AssetEvent<SceneFolderAsset>>, // 成功首载和热更新。
    mut failures: MessageReader<AssetLoadFailedEvent<SceneFolderAsset>>, // 缺失与损坏需区分处理。
    mut browser: ResMut<SceneBrowserState>, // 原子替换有效树或保留旧树并禁写。
    mut notices: MessageWriter<DirectoryLoadFailure>,  // F12打开时提供直接可见诊断。
) {
    let Some(handle) = handle else {
        return; // Startup之前没有目标资产身份。
    };
    let target_id = handle.handle.id(); // 只处理唯一编辑器归类句柄。
    let changed = events.read().any(|event| {
        event.is_added(target_id)
            || event.is_modified(target_id)
            || event.is_loaded_with_dependencies(target_id)
    });
    let initial_asset_ready =
        !browser.initial_load_resolved && assets.get(&handle.handle).is_some(); // Startup内已完成加载时AssetEvent可能早于本系统读游标。
    if (changed || initial_asset_ready) && !persistence.busy() {
        if let Some(asset) = assets.get(&handle.handle) {
            if browser.source_bytes.as_ref() != Some(&asset.source_bytes)
                && browser.selection_count() > 1
            {
                let selected = browser.selected_item.clone();
                browser.select_only(selected); // 外部分类换代收为单选；本次批量自写的同字节重载保留整组选集。
            }
            browser.document = asset.document.clone(); // 完整有效文档一次替换。
            browser.source_bytes = Some(asset.source_bytes.clone()); // 更新精确并发基线。
            browser.initial_load_resolved = true; // 后续稳定帧只依赖资产事件，不比较整份源字节。
            browser.document_revision = browser.document_revision.wrapping_add(1); // 作废旧索引后台结果。
            reconcile_tree_session(&mut browser); // 保留仍有效展开分支，清理外部删除的稳定身份。
            browser.write_blocked = None; // 成功加载重新开放结构写入。
            browser.last_error = None; // 清除旧损坏或并发诊断。
        }
    }

    for failure in failures.read() {
        if failure.id != target_id || persistence.busy() {
            continue; // 无关资产和在途自写事件不影响乐观状态。
        }
        let failure_path = failure.path.to_string(); // 借用前固定诊断路径。
        apply_scene_folder_load_failure(&failure.error, &failure_path, &mut browser, &mut notices);
    }

    if !browser.initial_load_resolved
        && !persistence.busy()
        && let Some(LoadState::Failed(error)) = asset_server.get_load_state(target_id)
    {
        apply_scene_folder_load_failure(
            error.as_ref(),
            SCENE_FOLDER_ASSET_PATH,
            &mut browser,
            &mut notices,
        ); // Startup内已完成失败时，事件早到也能一次收口为缺失或损坏语义。
    }
}
