//! 独立计算标准 glTF 基本元，核验分片不能改变角顺序。

use super::*;
use serde_json::json;

fn empty() -> GlbStructure {
    let mut json = br#"{"asset":{"version":"2.0"}}"#.to_vec();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend(((20 + json.len()) as u32).to_le_bytes());
    bytes.extend((json.len() as u32).to_le_bytes());
    bytes.extend(b"JSON");
    bytes.extend(json);
    GlbStructure::from_bytes(&bytes).unwrap()
}

fn indexed(component_type: usize, indices: &[u32]) -> GlbStructure {
    let mut binary = Vec::new();
    for index in indices {
        match component_type {
            5121 => binary.push(*index as u8),
            5123 => binary.extend((*index as u16).to_le_bytes()),
            5125 => binary.extend(index.to_le_bytes()),
            _ => unreachable!(),
        }
    }
    let bytes = binary.len();
    binary.resize(binary.len().next_multiple_of(4), 0);
    let mut json = serde_json::to_vec(&json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bytes}],
        "bufferViews": [{"buffer": 0, "byteLength": bytes}],
        "accessors": [{"bufferView": 0, "componentType": component_type,
            "count": indices.len(), "type": "SCALAR"}]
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
    GlbStructure::from_bytes(&glb).unwrap()
}

#[test]
fn points_lines_strips_loops_triangles_and_fans_keep_their_original_corners() {
    let source = empty();
    let cancel = AtomicBool::new(false);
    for (mode, expected) in [
        (0, vec![0,1,2,3]),
        (1, vec![0,1,2,3]),
        (2, vec![0,1,1,2,2,3,3,0]),
        (3, vec![0,1,1,2,2,3]),
        (4, vec![0,1,2,3,4,5]),
        (5, vec![0,1,2,2,1,3]),
        (6, vec![0,1,2,0,2,3]),
    ] {
        let vertices = if mode == 4 { 6 } else { 4 };
        let topology = SourceTopology::read(&source, &json!({"mode":mode}), vertices, &cancel).unwrap();
        let result = topology.verify_piece(0, topology.elements(), vertices, expected.len(),
            |local| Ok(local as u32), |corner| Ok(expected[corner]), &cancel);
        assert!(result.is_ok(), "模式 {mode} 的真实角顺序不匹配：{result:?}");
        if mode >= 4 {
            let rotated: Vec<_> = expected.chunks_exact(3)
                .flat_map(|triangle| [triangle[1], triangle[2], triangle[0]]).collect();
            assert!(topology.verify_piece(0, topology.elements(), vertices, rotated.len(),
                |local| Ok(local as u32), |corner| Ok(rotated[corner]), &cancel).is_ok(),
                "模式 {mode} 的同向循环三角仍应有效");
        }
        let mut wrong = expected.clone();
        wrong[0] = (wrong[0] + 1) % vertices as u32;
        assert!(topology.verify_piece(0, topology.elements(), vertices, wrong.len(),
            |local| Ok(local as u32), |corner| Ok(wrong[corner]), &cancel).is_err());
    }
}

#[test]
fn cancellation_and_invalid_piece_do_not_grant_mapping() {
    let source = empty();
    let cancelled = AtomicBool::new(true);
    assert!(SourceTopology::read(&source, &json!({"mode":4}), 3, &cancelled).is_err());
    let cancel = AtomicBool::new(false);
    let topology = SourceTopology::read(&source, &json!({"mode":4}), 3, &cancel).unwrap();
    assert!(topology.verify_piece(0, 1, 3, 3, |local| Ok(local as u32),
        |corner| Ok([0,1,9][corner]), &cancel).is_err());
    assert!(topology.verify_piece(1, 1, 3, 3, |local| Ok(local as u32),
        |corner| Ok(corner as u32), &cancel).is_err());
}

#[test]
fn explicit_indices_reserve_the_component_maximum_for_restart() {
    let cancel = AtomicBool::new(false);
    for (component, maximum) in [(5121, u8::MAX as u32), (5123, u16::MAX as u32), (5125, u32::MAX)] {
        let source = indexed(component, &[0, maximum - 1, maximum]);
        // 在 64 位目标上给出足够顶点，证明失败原因是保留值而非普通越界。
        let vertices = usize::try_from(u64::from(maximum) + 1).unwrap_or(usize::MAX);
        let topology = SourceTopology::read(&source, &json!({"mode": 4, "indices": 0}), vertices, &cancel).unwrap();
        assert_eq!(topology.index(1).unwrap(), maximum - 1);
        assert!(topology.index(2).is_err(), "分量类型 {component} 的最大值不能作为显式索引");
    }
}
