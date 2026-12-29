//! 文件目录只在后台读取 GLB 的 JSON 块。索引、草稿和统计仍用模型的同一套解析。
use feathrise_editor_animation_model::data::AnimationDocument;
use feathrise_editor_scene_model::tree::content::{Index, active, decode_with_draft, from_json};
use std::{
    fs::File,
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

pub fn read_json(
    root: &Path,
    relative: &str,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    active(cancel)?;
    read_json_file(&mut open_asset(root, relative)?, cancel)
}

/// 调用方各自校验文件代次，只共用读盘与构建流程。IO 只读取文件前的 JSON，解析留给计算池。
pub async fn load(
    root: PathBuf, relative: String, draft: Option<Arc<AnimationDocument>>, cancel: Arc<AtomicBool>,
) -> Result<Arc<Index>, String> {
    use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool};
    if let Some(draft) = draft.as_ref().filter(|draft| draft.has_structure_draft()).cloned() {
        return AsyncComputeTaskPool::get().spawn(async move {
            from_json(draft.source_structure().json(), Some(&draft), &cancel).map(Arc::new)
        }).await;
    }
    let reading = cancel.clone();
    let bytes = IoTaskPool::get().spawn(async move { read_json(&root, &relative, &reading) }).await?;
    AsyncComputeTaskPool::get().spawn(async move {
        decode_with_draft(&bytes, draft.as_deref(), &cancel).map(Arc::new)
    }).await
}

/// 树和右侧属性使用同一只读路径门，文件符号链接也须留在工程资产根内。
pub fn open_asset(root: &Path, relative: &str) -> Result<File, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = feathrise_editor_assets::files::safe_asset_path(&root, relative)?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err("文件不属于当前工程资产目录".into());
    }
    File::open(path).map_err(|error| error.to_string())
}

/// 初读与复核使用同一容器解析。返回时句柄位于 JSON 首字节，后续不能把 BIN 算入目录。
fn json_length(file: &mut File, size: u64) -> Result<u64, String> {
    let mut header = [0; 20];
    let length = if size >= 4 {
        file.read_exact(&mut header[..4]).map_err(|error| error.to_string())?;
        if &header[..4] == b"glTF" {
            file.read_exact(&mut header[4..]).map_err(|error| error.to_string())?;
            feathrise_editor_assets::glb_metadata::json_length(&header, size)
                .ok_or("GLB 2.0 文件头或 JSON 块长度无效")? as u64
        } else {
            // 文本 glTF 的整个文件就是目录。两种容器共用解析、取消和文件版本校验。
            file.rewind().map_err(|error| error.to_string())?;
            size
        }
    } else { size };
    Ok(length)
}

pub fn verify_json_file(file: &mut File, expected: &[u8], cancel: &AtomicBool) -> Result<(), String> {
    use feathrise_editor_assets::files::{CancelRead, reader_matches_bytes};
    active(cancel)?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let length = json_length(file, size)?;
    let reader = CancelRead { inner: file.take(length), cancelled: Some(cancel) };
    if length != expected.len() as u64 || !reader_matches_bytes(reader, expected).map_err(|e| e.to_string())? {
        return Err("模型目录在统计期间发生变化，请刷新目录".into());
    }
    Ok(())
}

pub fn read_json_file(file: &mut File, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    active(cancel)?;
    let before = file.metadata().map_err(|error| error.to_string())?;
    let length = json_length(file, before.len())?;
    let length = usize::try_from(length).map_err(|_| "glTF 目录超过当前平台可寻址范围")?;
    // GLB 只读取 JSON，独立网格、贴图和动画二进制仍由原资源加载器持有。
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|error| format!("无法分配 GLB 目录读取缓冲：{error}"))?;
    bytes.resize(length, 0);
    for chunk in bytes.chunks_mut(64 * 1024) {
        active(cancel)?;
        file.read_exact(chunk).map_err(|error| error.to_string())?;
    }
    let after = file.metadata().map_err(|error| error.to_string())?;
    if after.len() != before.len() || after.modified().ok() != before.modified().ok() {
        return Err("GLB 已改变，等待预览重新加载".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, TaskPool, block_on};

    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
    }

    #[test]
    fn directory_verification_reads_only_json_and_rejects_equal_length_edits() {
        let root = fixtures();
        let cancel = AtomicBool::new(false);
        for relative in ["scene/probe.glb", "asset_reference/reference.gltf"] {
            let json = read_json(&root, relative, &cancel).unwrap();
            let bytes = std::fs::read(root.join(relative)).unwrap();
            if relative.ends_with(".glb") {
                let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
                assert!(20 + len < bytes.len(), "夹具必须包含独立的 BIN 块");
                assert_eq!(json, &bytes[20..20 + len]);
            } else {
                assert_eq!(json, bytes);
            }
            let verify = |expected: &[u8]| {
                verify_json_file(&mut open_asset(&root, relative)?, expected, &cancel)
            };
            verify(&json).unwrap();
            let mut changed = json;
            changed[0] ^= 1;
            assert!(verify(&changed).is_err());
        }
        assert!(open_asset(&root, "../fixtures/scene/probe.glb").is_err());
        let error = read_json(&root, "missing.glb", &AtomicBool::new(true)).unwrap_err();
        assert!(error.contains("已取消"));
    }

    #[test]
    fn structural_draft_wins_without_opening_the_disk_directory() {
        IoTaskPool::get_or_init(TaskPool::new);
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        let root = fixtures();
        let cancel = Arc::new(AtomicBool::new(false));
        let disk = block_on(load(root.clone(), "scene/probe.glb".into(), None, cancel.clone())).unwrap();
        assert!(disk.disk_summary.is_some());
        let document = AnimationDocument::load(&root.join("scene/probe.glb")).unwrap();
        let draft = document.edit_structure(|glb| glb.rename_node(0, "未保存节点")).unwrap();
        let live = block_on(load(root, "missing.glb".into(), Some(Arc::new(draft)), cancel)).unwrap();
        assert_eq!(live.get(live.node_row(0).unwrap()).unwrap().name, "未保存节点");
        assert!(live.disk_summary.is_none());
    }
}
