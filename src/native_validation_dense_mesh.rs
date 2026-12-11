//! 大模型专项只读取指定源文件，并把同一字节复制到本轮独占夹具工程。

use std::{fs, io::Write, path::Path, sync::atomic::{AtomicU64, Ordering}};

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(super) struct DenseFixture {
    pub bytes: Vec<u8>,
    pub source_sha256: String,
    pub copy_sha256: String,
    pub nodes: usize,
    pub vertices: usize,
    pub indices: usize,
    pub index_type: &'static str,
}

/// 调用方必须传入刚由验收器创建并登记归属的工程，源文件始终只读。
pub(super) fn copy_source(root: &Path, source: &Path, node: usize) -> Result<DenseFixture, String> {
    let root = fs::canonicalize(root).map_err(|error| error.to_string())?;
    let source = fs::canonicalize(source).map_err(|error| error.to_string())?;
    let destination = fs::canonicalize(root.join("assets/scene/probe.glb"))
        .map_err(|error| format!("验收工程缺少既有目标 GLB：{error}"))?;
    if !destination.starts_with(&root) || destination == source {
        return Err("大模型验收目标必须是独占工程内的另一个文件".into());
    }
    let bytes = fs::read(&source).map_err(|error| error.to_string())?;
    let glb = bevy::gltf::gltf::Gltf::from_slice(&bytes).map_err(|error| error.to_string())?;
    if glb.buffers().any(|buffer| !matches!(buffer.source(), bevy::gltf::gltf::buffer::Source::Bin))
        || glb.images().any(|image| matches!(image.source(), bevy::gltf::gltf::image::Source::Uri { uri, .. }
            if !uri.starts_with("data:"))) {
        return Err("真实大模型夹具必须携带完整内嵌缓冲和图片".into());
    }
    let binary = glb.blob.as_deref().ok_or("真实大模型缺少 BIN")?;
    let nodes = glb.nodes().count();
    let mesh = glb.nodes().nth(node).and_then(|node| node.mesh()).ok_or("指定源节点缺少网格")?;
    let mut primitives = mesh.primitives();
    let primitive = primitives.next().ok_or("指定源节点缺少图元")?;
    if primitives.next().is_some() || primitive.mode() != bevy::gltf::gltf::mesh::Mode::Triangles {
        return Err("该专项要求指定节点为单个三角图元；多图元专项独立验收".into());
    }
    let reader = primitive.reader(|_| Some(binary));
    let vertices = reader.read_positions().ok_or("真实大模型缺少 POSITION")?.count();
    let index_type = match primitive.indices().map(|accessor| accessor.data_type()) {
        Some(bevy::gltf::gltf::accessor::DataType::U8) => "u8",
        Some(bevy::gltf::gltf::accessor::DataType::U16) => "u16",
        Some(bevy::gltf::gltf::accessor::DataType::U32) => "u32",
        _ => return Err("真实大模型缺少有效的无符号索引".into()),
    };
    let mut indices = 0_usize;
    for index in reader.read_indices().ok_or("真实大模型缺少索引数据")?.into_u32() {
        if index as usize >= vertices { return Err("真实大模型索引引用不存在的顶点".into()); }
        indices = indices.checked_add(1).ok_or("真实大模型索引数量溢出")?;
    }
    if vertices == 0 || indices == 0 || indices % 3 != 0 {
        return Err("真实大模型的顶点或三角索引无效".into());
    }
    let source_sha256 = feathrise_scene_content::authoring_io::bytes_hash(&bytes);
    // 目标可能是指向用户源的硬链接；先写独立新文件再替换目录项，绝不打开旧文件做截断。
    let temporary = destination.with_file_name(format!(".dense-fixture-{}-{}.tmp", std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)));
    struct RemoveTemp(std::path::PathBuf);
    impl Drop for RemoveTemp {
        fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
    }
    let _cleanup = RemoveTemp(temporary.clone());
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)
        .map_err(|error| format!("创建验收工程独立副本失败：{error}"))?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    drop(file);
    if feathrise_scene_content::authoring_io::bytes_hash(&fs::read(&temporary).map_err(|error| error.to_string())?) != source_sha256 {
        return Err("验收工程临时副本与只读原文件不一致".into());
    }
    fs::remove_file(&destination).map_err(|error| format!("替换验收工程原目标失败：{error}"))?;
    fs::rename(&temporary, &destination).map_err(|error| format!("采用验收工程副本失败：{error}"))?;
    let copy_sha256 = feathrise_scene_content::authoring_io::bytes_hash(&fs::read(&destination).map_err(|error| error.to_string())?);
    if copy_sha256 != source_sha256 { return Err("独占工程副本与只读原文件不一致".into()); }
    Ok(DenseFixture { bytes, source_sha256, copy_sha256, nodes, vertices, indices, index_type })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn triangle() -> Vec<u8> {
        let mut binary: Vec<_> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .into_iter().flat_map(f32::to_le_bytes).collect();
        for index in [0_u16, 1, 2] { binary.extend(index.to_le_bytes()); }
        let buffer_len = binary.len();
        binary.resize(binary.len().next_multiple_of(4), 0);
        let mut json = serde_json::to_vec(&serde_json::json!({
            "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0}], "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],
            "buffers":[{"byteLength":buffer_len}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},
                {"buffer":0,"byteOffset":36,"byteLength":6}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3",
                "min":[0,0,0],"max":[1,1,0]},
                {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}]
        })).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut glb = b"glTF".to_vec();
        glb.extend(2_u32.to_le_bytes());
        glb.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        glb.extend((binary.len() as u32).to_le_bytes());
        glb.extend(b"BIN\0");
        glb.extend(binary);
        glb
    }

    #[test]
    fn real_fixture_copy_is_identical_and_never_overwrites_its_source() {
        struct Temp(PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                let root = fs::canonicalize(std::env::temp_dir()).ok();
                let target = fs::canonicalize(&self.0).ok();
                if root.as_deref().zip(target.as_deref()).is_some_and(|(root, target)| target.parent() == Some(root)) {
                    let _ = fs::remove_dir_all(&self.0);
                }
            }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let temp = Temp(std::env::temp_dir().join(format!("feathrise-dense-fixture-{}-{nonce}", std::process::id())));
        let project = temp.0.join("owned");
        fs::create_dir_all(project.join("assets/scene")).unwrap();
        let source = temp.0.join("original.glb");
        let original = triangle();
        fs::write(&source, &original).unwrap();
        let target = project.join("assets/scene/probe.glb");
        fs::write(&target, b"owned fixture").unwrap();
        let result = copy_source(&project, &source, 0).unwrap();
        assert_eq!(result.source_sha256, result.copy_sha256);
        assert_eq!(result.bytes, original);
        assert!(result.vertices > 0 && result.indices > 0 && result.nodes > 0);
        assert_eq!(result.index_type, "u16");
        assert_eq!(fs::read(&source).unwrap(), original);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert!(copy_source(&project, &target, 0).is_err());
        fs::remove_file(&target).unwrap();
        fs::hard_link(&source, &target).unwrap();
        copy_source(&project, &source, 0).unwrap();
        fs::write(&target, b"independent fixture").unwrap();
        assert_eq!(fs::read(&source).unwrap(), original, "替换硬链接后仍不能改动只读源文件");
        fs::write(&target, &original).unwrap();
        let external = super::super::fixture::scene_fixture("probe.glb").unwrap();
        fs::write(&source, external).unwrap();
        assert!(copy_source(&project, &source, 0).is_err(), "未冻结的外链不能悄悄指向用户目录");
        assert_eq!(fs::read(&target).unwrap(), original, "失败时不得改写已有夹具");
    }
}
