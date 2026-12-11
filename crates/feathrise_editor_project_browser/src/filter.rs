//! 工程目录的资源类型、GLB 元数据与列表、缩略图共用的扫描快照。

use std::{
    collections::HashMap,
    fs::Metadata,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use feathrise_editor_animation_model::media::{AssetPreviewFileKind, preview_file_kind};
use feathrise_editor_project_browser_model::{AnimationClipInfo, AssetTypeFilter};

#[derive(Clone, Copy, Default)]
pub(super) struct ResourceTypes(u16);

impl ResourceTypes {
    // 工程发现只需一个清单存在位，在原目录遍历中与各资产类型共用汇总位置。
    pub(super) const MATCHING_MANIFEST: Self = Self(1 << 15);

    pub(super) fn has_matching_manifest(self) -> bool {
        self.0 & Self::MATCHING_MANIFEST.0 != 0
    }

    pub(super) fn matches(self, filter: AssetTypeFilter) -> bool {
        filter == AssetTypeFilter::All || self.0 & (1 << filter as u8) != 0
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.0 |= other.0;
    }

    fn insert(&mut self, kind: AssetTypeFilter) {
        self.0 |= 1 << kind as u8;
    }

    pub(super) fn from_path(path: &Path, registered_asset: bool) -> Self {
        use AssetTypeFilter::*;
        let mut types = Self::default();
        if registered_asset {
            types.insert(Asset);
        }
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match extension.as_str() {
            "glb" => types.insert(Glb),
            "mp4" | "m4v" | "webm" | "mov" | "avi" | "mkv" | "wmv" | "mpg" | "mpeg" | "ogv" => {
                types.insert(Video)
            }
            "bmp" | "webp" | "gif" | "tif" | "tiff" | "tga" | "dds" | "hdr" | "exr" | "avif"
            | "ico" | "svg" => types.insert(Image),
            "aac" | "m4a" | "opus" | "aif" | "aiff" | "wma" => types.insert(Audio),
            _ => match preview_file_kind(&path.to_string_lossy()) {
                AssetPreviewFileKind::Image => types.insert(Image),
                AssetPreviewFileKind::Audio => types.insert(Audio),
                _ => {}
            },
        }
        types
    }
}

#[derive(Clone, Default)]
pub(super) struct GlbMetadata {
    pub(super) types: ResourceTypes,
    pub(super) clips: Arc<[AnimationClipInfo]>,
}

impl GlbMetadata {
    fn read(path: &Path, cancelled: Option<&AtomicBool>) -> Self {
        let Ok(summary) = feathrise_editor_assets::glb_metadata::read_summary(path, cancelled) else {
            return Self::default();
        };
        let mut types = ResourceTypes::default();
        if summary.has_mesh {
            types.insert(AssetTypeFilter::Model);
        }
        if summary.has_skeleton {
            types.insert(AssetTypeFilter::Skeleton);
        }
        if !summary.clips.is_empty() {
            types.insert(AssetTypeFilter::Animation);
        }
        let names = summary.clips.iter().map(String::as_str);
        let mut name_counts = HashMap::new();
        for name in names.clone() {
            *name_counts.entry(name).or_insert(0) += 1;
        }
        // 使用 GLB 数组的原下标，空名和同名只影响显示标签，不会重排片段身份。
        let clips = names
            .enumerate()
            .map(|(index, name)| AnimationClipInfo {
                index,
                unique_name: (!name.trim().is_empty() && name_counts[name] == 1)
                    .then(|| name.to_owned()),
                label: if name.trim().is_empty() {
                    format!("#{}", index + 1)
                } else if name_counts[name] > 1 {
                    format!("#{} · {name}", index + 1)
                } else {
                    name.to_owned()
                },
            })
            .collect();
        Self { types, clips }
    }
}

/// 文件路径之外还校验写入时间、大小及创建时间，目录事件会使同尺寸同时间戳的替换失效。
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileRevision {
    bytes: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}

impl FileRevision {
    fn of(metadata: &Metadata) -> Option<Self> {
        Some(Self {
            bytes: metadata.len(),
            modified: metadata.modified().ok()?,
            created: metadata.created().ok(),
        })
    }
}

#[derive(Default)]
pub(super) struct GlbMetadataCache {
    entries: HashMap<PathBuf, (FileRevision, GlbMetadata, usize)>,
    label_bytes: usize,
}

impl GlbMetadataCache {
    pub(super) fn read(&mut self, path: &Path, metadata: &Metadata, cancelled: Option<&AtomicBool>) -> GlbMetadata {
        let Some(revision) = FileRevision::of(metadata) else {
            return GlbMetadata::read(path, cancelled);
        };
        if let Some((old, cached, _)) = self.entries.get(path)
            && *old == revision
        {
            return cached.clone();
        }
        self.invalidate(path, false);
        let parsed = GlbMetadata::read(path, cancelled);
        // 取消可能中断 JSON 解析；这不是文件的真实分类，不能写入缓存。
        if cancelled.is_some_and(|cancelled| cancelled.load(Ordering::Relaxed)) { return parsed; }
        let bytes = parsed
            .clips
            .iter()
            .map(|clip| clip.label.len() + std::mem::size_of::<AnimationClipInfo>())
            .sum::<usize>();
        // 目录结果完整交付；缓存超预算时只停止留存新的解析副本，不截断作者条目。
        if self.entries.len() < 16_384
            && self.label_bytes + bytes < 32 * 1024 * 1024
            && std::fs::metadata(path)
                .ok()
                .as_ref()
                .and_then(FileRevision::of)
                == Some(revision)
        {
            self.entries
                .insert(path.to_path_buf(), (revision, parsed.clone(), bytes));
            self.label_bytes += bytes;
        }
        parsed
    }

    pub(super) fn invalidate(&mut self, path: &Path, subtree: bool) {
        if subtree {
            self.entries.retain(|file, (_, _, bytes)| {
                let keep = !file.starts_with(path);
                if !keep {
                    self.label_bytes -= *bytes;
                }
                keep
            });
        } else if let Some((_, _, bytes)) = self.entries.remove(path) {
            self.label_bytes -= bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn glb_filters_and_clip_labels_keep_original_identities() {
        let mut json = serde_json::to_vec(&serde_json::json!({
            "asset": {"version": "2.0"},
            "meshes": [{}], "nodes": [{}, {}], "skins": [{"joints": [1]}],
            "animations": [{"name": "idle"}, {"name": "行走"}, {"name": "idle"}, {}]
        }))
        .unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!(
            "feathrise-browser-{}-{nonce}.glb",
            std::process::id()
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.write_all(b"glTF").unwrap();
        file.write_all(&2_u32.to_le_bytes()).unwrap();
        file.write_all(&u32::try_from(20 + json.len()).unwrap().to_le_bytes()).unwrap();
        file.write_all(&u32::try_from(json.len()).unwrap().to_le_bytes()).unwrap();
        file.write_all(b"JSON").unwrap();
        file.write_all(&json).unwrap();
        drop(file);

        let mut cache = GlbMetadataCache::default();
        let file_metadata = fs::metadata(&path).unwrap();
        let cancelled = AtomicBool::new(true);
        let _ = cache.read(&path, &file_metadata, Some(&cancelled));
        cancelled.store(false, Ordering::Relaxed);
        let metadata = cache.read(&path, &file_metadata, Some(&cancelled));
        fs::remove_file(&path).unwrap();
        assert!(metadata.types.matches(AssetTypeFilter::Model));
        assert!(metadata.types.matches(AssetTypeFilter::Skeleton));
        assert!(metadata.types.matches(AssetTypeFilter::Animation));
        assert_eq!(
            metadata.clips.iter().map(|clip| clip.label.as_str()).collect::<Vec<_>>(),
            ["#1 · idle", "行走", "#3 · idle", "#4"]
        );
        assert_eq!(
            metadata.clips.iter().map(|clip| clip.unique_name.as_deref()).collect::<Vec<_>>(),
            [None, Some("行走"), None, None]
        );
        assert_eq!(metadata.clips.iter().map(|clip| clip.index).collect::<Vec<_>>(), [0, 1, 2, 3]);
    }
}
