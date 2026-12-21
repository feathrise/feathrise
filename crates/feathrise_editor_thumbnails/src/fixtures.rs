//! 场景一体回归借用正式任务和相机。仅测试特性可访问在途状态，普通装配不提供注入入口。

use bevy::prelude::*;
use std::sync::Arc;
use feathrise_editor_thumbnails_model::{FileStamp, SourceInfo};
use super::{resources::{ThumbnailJob, ThumbnailState}, types::{JobPhase, NodeCursor, WindowKey}};

pub fn source(stamp: u64) -> SourceInfo {
    SourceInfo {
        primary: FileStamp {
            length: stamp,
            modified: None,
        },
        stamp,
        dependencies: Arc::from([]),
    }
}

pub fn current_state() -> ThumbnailState {
    ThumbnailState {
        identity: Some(WindowKey {
            folder: "gltf".into(),
            start: 0,
            count: 12,
            revision: 1,
        }),
        epoch: 2,
        paths: vec!["gltf/test.glb".into()],
        ..default()
    }
}

pub fn job(root: Option<Entity>) -> ThumbnailJob {
    ThumbnailJob {
        epoch: 2,
        path: "gltf/test.glb".into(),
        stamp: 1,
        started: 0.0,
        phase: JobPhase::Scanning,
        target: Handle::default(),
        camera: Entity::PLACEHOLDER,
        await_reload: false,
        refresh_after_load: false,
        root,
        scene: None,
        image: None,
        texture_preview: None,
        owned_mesh: None,
        owned_material: None,
        stack: root.map(NodeCursor::new).into_iter().collect(),
        nodes: 0,
        minimum: Vec3::splat(f32::INFINITY),
        maximum: Vec3::splat(f32::NEG_INFINITY),
        probes: Vec::new(),
    }
}

pub struct Fixture {
    pub root: std::path::PathBuf,
}
impl Fixture {
    pub fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "feathrise-thumbnail-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        Self { root }
    }
    pub fn scene(&self) {
        std::fs::write(self.root.join("scene.gltf"), r#"{"asset":{"version":"2.0"},"buffers":[{"uri":"buffer.bin","byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-1,-1,0],"max":[1,1,0]}],"materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0.2,0.8,0.3,1],"metallicFactor":0,"roughnessFactor":0.8},"doubleSided":true}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],"nodes":[{"mesh":0,"translation":[3,1,2]}],"scenes":[{"nodes":[0]}],"scene":0}"#).unwrap();
        let vertices: [f32; 9] = [-1.0, -1.0, 0.0, 1.0, -1.0, 0.0, 0.0, 1.0, 0.0];
        let bytes: Vec<u8> = vertices.into_iter().flat_map(f32::to_le_bytes).collect();
        std::fs::write(self.root.join("buffer.bin"), bytes).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // 只清理本测试明确创建的文件和空目录，不做递归删除。
        for file in ["scene.gltf", "buffer.bin", "texture.png", "cube.ktx2", "indices.ktx2", "warm.png"] {
            let _ = std::fs::remove_file(self.root.join(file));
        }
        let _ = std::fs::remove_file(self.root.join(feathrise_editor_core::FONT_PATH));
        for directory in [
            "fonts/open_source/noto_sans/cjk",
            "fonts/open_source/noto_sans",
            "fonts/open_source",
            "fonts",
        ] {
            let _ = std::fs::remove_dir(self.root.join(directory));
        }
        let _ = std::fs::remove_dir(&self.root);
    }
}
