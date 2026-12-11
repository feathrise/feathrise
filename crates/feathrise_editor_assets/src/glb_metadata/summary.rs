//! GLB 资源筛选摘要：流式跳过节点和几何，只保留实际需要的类型及动画名称。

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, SeqAccess, Visitor},
};
use std::{
    fmt,
    io::{self, BufReader, Read},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub struct GlbSummary {
    pub has_mesh: bool,
    pub has_skeleton: bool,
    pub clips: Vec<String>,
}

/// 在后台顺序读取 JSON，骨架和节点只累计摘要，不按关节总数或元数据大小截断。
pub fn read_summary(path: &Path, cancelled: Option<&AtomicBool>) -> Result<GlbSummary, String> {
    let (file, size, _) = super::json_chunk(path, u64::from(u32::MAX), None)?;
    // 取消检查放在缓冲器内层，每次读盘检查一次，避免 JSON 解析逐字节做原子读取。
    let reader = BufReader::new(CancelRead {
        inner: file.take(size as u64),
        cancelled,
    });
    let source: Source =
        serde_json::from_reader(reader).map_err(|error| format!("解析 GLB 目录失败：{error}"))?;
    Ok(GlbSummary {
        has_mesh: source.meshes.0 > 0,
        has_skeleton: source
            .skins
            .0
            .is_some_and(|index| index < source.nodes.0 as u64),
        clips: source
            .animations
            .into_iter()
            .map(|clip| clip.name.unwrap_or_default())
            .collect(),
    })
}

struct CancelRead<'a, R> {
    inner: R,
    cancelled: Option<&'a AtomicBool>,
}

impl<R: Read> Read for CancelRead<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self
            .cancelled
            .is_some_and(|cancelled| cancelled.load(Ordering::Relaxed))
        {
            return Err(io::Error::other("目录扫描已取消"));
        }
        self.inner.read(buffer)
    }
}

#[derive(Default, Deserialize)]
struct Source {
    #[serde(default)]
    meshes: Count,
    #[serde(default)]
    nodes: Count,
    #[serde(default)]
    skins: Skins,
    #[serde(default)]
    animations: Vec<Clip>,
}

#[derive(Default, Deserialize)]
struct Clip {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Default)]
struct Count(usize);

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CountVisitor;
        impl<'de> Visitor<'de> for CountVisitor {
            type Value = Count;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("数组")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Count, A::Error> {
                let mut count = 0;
                while seq.next_element::<IgnoredAny>()?.is_some() {
                    count += 1;
                }
                Ok(Count(count))
            }
        }
        deserializer.deserialize_seq(CountVisitor)
    }
}

#[derive(Default, Deserialize)]
struct Skin {
    #[serde(default)]
    joints: JointMinimum,
}

#[derive(Default)]
struct JointMinimum(Option<u64>);

impl<'de> Deserialize<'de> for JointMinimum {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct JointVisitor;
        impl<'de> Visitor<'de> for JointVisitor {
            type Value = JointMinimum;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("关节索引数组")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<JointMinimum, A::Error> {
                let mut smallest: Option<u64> = None;
                while let Some(index) = seq.next_element::<serde_json::Value>()? {
                    if let Some(index) = index.as_u64() {
                        smallest = Some(smallest.map_or(index, |previous| previous.min(index)));
                    }
                }
                Ok(JointMinimum(smallest))
            }
        }
        deserializer.deserialize_seq(JointVisitor)
    }
}

#[derive(Default)]
struct Skins(Option<u64>);

impl<'de> Deserialize<'de> for Skins {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SkinVisitor;
        impl<'de> Visitor<'de> for SkinVisitor {
            type Value = Skins;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("蒙皮数组")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Skins, A::Error> {
                let mut smallest: Option<u64> = None;
                while let Some(skin) = seq.next_element::<Skin>()? {
                    if let Some(index) = skin.joints.0 {
                        smallest = Some(smallest.map_or(index, |previous| previous.min(index)));
                    }
                }
                Ok(Skins(smallest))
            }
        }
        deserializer.deserialize_seq(SkinVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn cancelling_between_buffer_reads_stops_the_old_scan() {
        let cancelled = AtomicBool::new(false);
        let source = io::Cursor::new(vec![b'x'; 32]);
        let mut reader = BufReader::with_capacity(
            8,
            CancelRead {
                inner: source,
                cancelled: Some(&cancelled),
            },
        );
        let mut first = [0; 8];
        reader.read_exact(&mut first).unwrap();
        cancelled.store(true, Ordering::Relaxed);
        assert!(reader.read_exact(&mut [0; 1]).is_err());
    }

    #[test]
    fn large_metadata_keeps_high_joint_and_animation_filters() {
        let source = json!({
            "asset": {"version": "2.0", "extras": "x".repeat(16 * 1024 * 1024)},
            // skin 先于节点出现，仍需使用完整节点计数核对关节身份。
            "skins": [{"joints": [999999, 299]}],
            "nodes": (0..300).map(|_| json!({})).collect::<Vec<_>>(),
            "meshes": [{}],
            "animations": [{"name": "动作"}, {}, {"name": "动作"}]
        });
        let mut json = serde_json::to_vec(&source).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let length = u32::try_from(20 + json.len() + 12).unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let fixture = Fixture(std::env::temp_dir().join(format!(
            "feathrise-glb-summary-{}-{nonce}.glb",
            std::process::id()
        )));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&fixture.0)
            .unwrap();
        file.write_all(b"glTF").unwrap();
        file.write_all(&2_u32.to_le_bytes()).unwrap();
        file.write_all(&length.to_le_bytes()).unwrap();
        file.write_all(&(json.len() as u32).to_le_bytes()).unwrap();
        file.write_all(b"JSON").unwrap();
        file.write_all(&json).unwrap();
        // JSON 后故意放非 UTF-8 数据，验证流只读首块而不会吞入 BIN。
        file.write_all(&4_u32.to_le_bytes()).unwrap();
        file.write_all(b"BIN\0").unwrap();
        file.write_all(&[255; 4]).unwrap();
        drop(file);

        let directory = super::super::read_directory(&fixture.0).unwrap();
        assert_eq!(directory["skins"][0]["joints"][1], 299);
        let summary = read_summary(&fixture.0, None).unwrap();
        assert!(summary.has_mesh && summary.has_skeleton);
        assert_eq!(summary.clips, ["动作", "", "动作"]);
    }
}
