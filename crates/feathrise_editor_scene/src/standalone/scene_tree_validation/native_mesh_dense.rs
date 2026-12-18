//! 大网格验收的有界逐帧取样和后台完整顶点比对。
//!
//! 取样只说明指定位置，没有替代实例身份、资源代次或真实显示回执；完整差异由独立
//! 后台任务检查，避免验收本身在编辑器帧内复制或遍历整份网格。

use std::{path::PathBuf, sync::Arc};

use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, Task, TaskPool, futures::check_ready};

/// 端点、中心与被编辑源角的端点/中心最多六项，生成成本与网格规模无关。
#[derive(Debug, PartialEq)]
pub(super) struct FrameSample {
    count: usize,
    points: Vec<(usize, [f32; 3])>,
}

impl FrameSample {
    pub(super) fn capture(positions: &[[f32; 3]], affected: &[usize]) -> Result<Self, String> {
        if positions.is_empty() {
            return Err("大网格验收缺少顶点".into());
        }
        // 选中前只观察固定三点；选中后还要覆盖目标源顶点的首、中、尾。
        let selected = |index: usize| affected.get(index).copied().unwrap_or(0);
        let mut indices = [0, positions.len() / 2, positions.len() - 1,
            selected(0), selected(affected.len() / 2), selected(affected.len().saturating_sub(1))];
        indices.sort_unstable();
        let mut points = Vec::with_capacity(indices.len());
        for index in indices {
            let position = *positions.get(index).ok_or("验收选区包含不存在的源顶点")?;
            if points.last().is_none_or(|(previous, _)| *previous != index) {
                points.push((index, position));
            }
        }
        Ok(Self { count: positions.len(), points })
    }

    #[cfg(test)]
    #[cfg(test)]
    pub(super) fn matches(&self, positions: &[[f32; 3]]) -> bool {
        positions.len() == self.count && self.points.iter().all(|&(index, point)|
            positions.get(index) == Some(&point))
    }

    pub(super) fn count(&self) -> usize { self.count }
    #[cfg(test)]
    #[cfg(test)]
    pub(super) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.points.iter().map(|(index, _)| *index)
    }
    pub(super) fn positions(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        self.points.iter().map(|(_, position)| *position)
    }
}

/// 真实文件读盘与逐块对照都在 I/O 池执行，不能让验收本身阻塞编辑帧。
pub(super) struct ReadSource(Task<Result<Arc<Vec<u8>>, String>>);

impl ReadSource {
    pub(super) fn start(path: PathBuf) -> Self {
        Self(IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            std::fs::read(path).map(Arc::new).map_err(|error| error.to_string())
        }))
    }

    pub(super) fn poll(&mut self) -> Option<Result<Arc<Vec<u8>>, String>> {
        check_ready(&mut self.0)
    }
}

pub(super) struct CheckSource(Task<Result<bool, String>>);

impl CheckSource {
    pub(super) fn start(path: PathBuf, expected: Arc<Vec<u8>>) -> Self {
        Self(IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            feathrise_editor_animation_model::data::file_matches_bytes(&path, &expected)
                .map_err(|error| error.to_string())
        }))
    }

    pub(super) fn poll(&mut self) -> Option<Result<bool, String>> { check_ready(&mut self.0) }
}

/// 在 Last 观察到输入被真实消费后，下一帧的 Real delta 才覆盖处理该输入的完整帧。
#[derive(Default)]
pub(super) struct InputFrameTimer {
    pending: Option<u32>,
}

impl InputFrameTimer {
    pub(super) fn begin(&mut self, frame: u32) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("上一次输入帧尚未完成计时".into());
        }
        self.pending = Some(frame);
        Ok(())
    }

    pub(super) fn observe(&mut self, frame: u32,
        elapsed: std::time::Duration) -> Result<Option<f64>, String> {
        let Some(input_frame) = self.pending else { return Ok(None) };
        match frame.wrapping_sub(input_frame) {
            0 => Ok(None),
            1 => {
                self.pending = None;
                let milliseconds = elapsed.as_secs_f64() * 1000.0;
                if milliseconds <= 0.0 || !milliseconds.is_finite() {
                    return Err("输入帧缺少有效的真实耗时".into());
                }
                Ok(Some(milliseconds))
            }
            _ => Err("输入帧计时跨过了下一帧，不能使用过期样本".into()),
        }
    }
}

/// 接收冻结版本，在后台取得验收用 GLB 字节并核对摘要和全部顶点。
pub(super) struct SourceComparison(Task<Result<ComparedSource, String>>);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ComparedSource {
    pub(super) before_sha256: String,
    pub(super) after_sha256: String,
    pub(super) vertices: usize,
    pub(super) changed: usize,
}

impl SourceComparison {
    pub(super) fn start(snapshot: impl FnOnce() -> Result<(Arc<Vec<u8>>, Arc<Vec<u8>>), String> + Send + 'static,
        node: usize, expected: Arc<Vec<usize>>) -> Self {
        let task = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
            let (before, after) = snapshot()?;
            compare_sources(&before, &after, node, &expected)
        });
        Self(task)
    }

    pub(super) fn poll(&mut self) -> Option<Result<ComparedSource, String>> {
        check_ready(&mut self.0)
    }
}

fn compare_sources(before: &[u8], after: &[u8], node: usize,
    expected: &[usize]) -> Result<ComparedSource, String> {
    if expected.is_empty() || expected.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("目标源顶点必须非空、严格递增且不重复".into());
    }
    let old = gltf::Gltf::from_slice(before).map_err(|error| error.to_string())?;
    let new = gltf::Gltf::from_slice(after).map_err(|error| error.to_string())?;
    let (old_binary, new_binary) = (old.blob.as_deref().ok_or("原始 GLB 缺少 BIN")?,
        new.blob.as_deref().ok_or("草稿 GLB 缺少 BIN")?);
    let old_mesh = old.nodes().nth(node).and_then(|node| node.mesh()).ok_or("原始节点缺少网格")?;
    let new_mesh = new.nodes().nth(node).and_then(|node| node.mesh()).ok_or("草稿节点缺少网格")?;
    let mut old_primitives = old_mesh.primitives();
    let mut new_primitives = new_mesh.primitives();
    let mut vertex = 0_usize;
    let mut changed = 0_usize;
    loop {
        match (old_primitives.next(), new_primitives.next()) {
            (None, None) => break,
            (Some(old), Some(new)) => {
                // 本专项接收完整冻结的 GLB；绝不能把未冻结的外链误当成 BIN 内容。
                let old_reader = old.reader(|buffer| match buffer.source() {
                    gltf::buffer::Source::Bin => Some(old_binary),
                    gltf::buffer::Source::Uri(_) => None,
                });
                let new_reader = new.reader(|buffer| match buffer.source() {
                    gltf::buffer::Source::Bin => Some(new_binary),
                    gltf::buffer::Source::Uri(_) => None,
                });
                let mut old_positions = old_reader.read_positions().ok_or("原始图元缺少 POSITION")?;
                let mut new_positions = new_reader.read_positions().ok_or("草稿图元缺少 POSITION")?;
                loop {
                    match (old_positions.next(), new_positions.next()) {
                        (None, None) => break,
                        (Some(old), Some(new)) => {
                            if old != new {
                                if expected.get(changed) != Some(&vertex) {
                                    return Err(format!("源顶点 {vertex} 的变化不属于当前选区"));
                                }
                                changed += 1;
                            }
                            vertex = vertex.checked_add(1).ok_or("源顶点数量溢出")?;
                        }
                        _ => return Err("图元顶点数量发生变化".into()),
                    }
                }
            }
            _ => return Err("节点图元数量发生变化".into()),
        }
    }
    if changed != expected.len() {
        return Err(format!("有 {} 个选中源顶点没有实际变化", expected.len() - changed));
    }
    Ok(ComparedSource {
        before_sha256: feathrise_scene_content::authoring_io::bytes_hash(before),
        after_sha256: feathrise_scene_content::authoring_io::bytes_hash(after),
        vertices: vertex,
        changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn triangle(points: [[f32; 3]; 3]) -> Vec<u8> {
        let binary: Vec<_> = points.into_iter().flatten().flat_map(f32::to_le_bytes).collect();
        let mut json = serde_json::to_vec(&json!({
            "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0}], "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "buffers":[{"byteLength":binary.len()}],
            "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":binary.len()}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3",
                "min":[-10,-10,-10],"max":[10,10,10]}]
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
    fn samples_include_the_actual_target_without_copying_the_mesh() {
        let mut positions = vec![[0.0; 3]; 20_000];
        let initial = FrameSample::capture(&positions, &[]).unwrap();
        assert_eq!(initial.indices().collect::<Vec<_>>(), vec![0, 10_000, 19_999]);
        let sample = FrameSample::capture(&positions, &[1, 6_843, 17_999]).unwrap();
        assert!(sample.points.len() <= 6 && sample.matches(&positions));
        positions[6_843][0] = 1.0;
        assert!(!sample.matches(&positions));
        assert!(FrameSample::capture(&positions, &[20_000]).is_err());
    }

    #[test]
    fn complete_comparison_rejects_unselected_or_missing_changes() {
        let points = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let old = triangle(points);
        let mut changed = points;
        changed[1][2] = 1.0;
        let new = triangle(changed);
        let result = compare_sources(&old, &new, 0, &[1]).unwrap();
        assert_eq!((result.vertices, result.changed), (3, 1));
        assert_ne!(result.before_sha256, result.after_sha256);
        assert!(compare_sources(&old, &new, 0, &[0]).is_err());
        assert!(compare_sources(&old, &new, 0, &[1, 2]).is_err());
        assert!(compare_sources(&old, &new, 0, &[1, 1]).is_err());
    }

    #[test]
    fn complete_comparison_can_run_without_blocking_the_frame() {
        let old = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let mut new = old;
        new[2][0] = 0.5;
        let mut job = SourceComparison::start(move || Ok((Arc::new(triangle(old)), Arc::new(triangle(new)))),
            0, Arc::new(vec![2]));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(result) = job.poll() {
                let result = result.unwrap();
                assert_eq!((result.vertices, result.changed), (3, 1));
                break;
            }
            assert!(std::time::Instant::now() < deadline, "后台完整比较未完成");
            std::thread::yield_now();
        }
    }

    #[test]
    fn input_timing_uses_the_next_frame_and_rejects_skipped_samples() {
        let mut timing = InputFrameTimer::default();
        timing.begin(41).unwrap();
        assert_eq!(timing.observe(41, std::time::Duration::from_millis(7)).unwrap(), None);
        assert_eq!(timing.observe(42, std::time::Duration::from_millis(19)).unwrap(), Some(19.0));
        timing.begin(42).unwrap();
        assert!(timing.observe(44, std::time::Duration::from_millis(2)).is_err());
        let mut wrap = InputFrameTimer::default();
        wrap.begin(u32::MAX).unwrap();
        assert_eq!(wrap.observe(0, std::time::Duration::from_millis(5)).unwrap(), Some(5.0));
    }
}
