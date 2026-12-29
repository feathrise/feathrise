//! 实际v3作者输出、重开和驻留范围分离；测试仅写独立临时目录。
use super::*;
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
struct Temp(std::path::PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "rpg-volume-editor-stream-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn volume_streamed_author_output_reopens_small_root_and_separates_resident_cutouts() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    let temp = Temp::new();
    let folder = "scenes/STREAM-EDITOR";
    let objects = temp.0.join(folder).join("volume_sculpt/objects");
    let mut version = PagedVolume::new(0.25).unwrap();
    // 负 X 落在第 -1 块，Z 恰在块边界。地形命中减原点后可精确得到 8，回传时却会舍入。
    let origin = 4.0_f32.next_up();
    let near = [-4., 0., 12.0_f32.next_up() - origin];
    assert_eq!(near[2], 8.);
    assert!((near[2] + origin) - origin < 8.);
    for p in [near, [164., 0., 164.]] {
        let brush = VolumeBrush {
            kind: feathrise_terrain::volume::VolumeBrushKind::Dig,
            from: p,
            to: p,
            radius: 2.,
            strength: 1.,
            ..Default::default()
        };
        let old = load_edit_window(&objects, &version, brush, Arc::default()).unwrap();
        let next = apply_sparse_brush(
            &old,
            brush,
            Rect::from_corners(Vec2::splat(-1024.), Vec2::splat(1024.)),
            |_| Ok(0.07),
        )
        .unwrap();
        version = write_delta(
            &objects,
            &version,
            prepare_delta(Some(&old), &next).unwrap(),
        )
        .unwrap();
    }
    version.focus = near;
    let record = serde_json::from_value(serde_json::json!({
        "id":"volume", "asset_path":"scenes/STREAM-EDITOR/volume_sculpt/pending.glb",
        "translation":[13,10,-11], "yaw_degrees":0, "scale":[1,1,1],
        "terrain_patch":{"sculpted_volume":true,"cutouts":[{"min":[-8,0],"max":[0,16]}]}
    }))
    .unwrap();
    let JobOutput::Prepared(prepared) = bevy::tasks::block_on(prepare(
        record,
        version,
        folder,
        &objects,
        &temp.0,
        None,
        default(),
    ))
    .unwrap() else {
        panic!()
    };
    assert!(prepared.bytes.len() < 4096);
    assert!(prepared.snapshot.source.memory_bytes() < 1024);
    assert_eq!(
        prepared.resident_window.unwrap(),
        feathrise_scene::StreamedVolumeResident {
            lod_signature: 0,
            center: [-1, 0, 1],
            physics_center: None,
        }
    );
    assert_ne!(
        prepared.snapshot.record.terrain_patch,
        prepared.render_record.terrain_patch
    );
    assert_eq!(
        prepared
            .render_record
            .terrain_patch
            .as_ref()
            .unwrap()
            .cutouts
            .len(),
        2
    );
    assert!(
        prepared.meshes.iter().any(|mesh| {
            let VertexAttributeValues::Float32x3(points) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap()
            else {
                panic!()
            };
            points.iter().any(|p| p[0] > 150.)
        }),
        "未驻留精细块的远处地形也必须显示"
    );
    let JobOutput::Opened(reopened) =
        super::super::jobs::open_at(&temp.0, prepared.snapshot.record.clone()).unwrap()
    else {
        panic!()
    };
    assert_eq!(reopened.source, prepared.snapshot.source);
    let VolumeSource::Paged(stored) = reopened.source.as_ref() else {
        panic!()
    };
    let JobOutput::Prepared(dual) = bevy::tasks::block_on(prepare(
        reopened.record.clone(),
        stored.clone(),
        folder,
        &objects,
        &temp.0,
        // 玩家点已在地形源坐标中，只减一次体积记录原点才对应远处的 [164, 0, 164]。
        Some(Vec3::new(177., 10., 153.)),
        default(),
    ))
    .unwrap() else {
        panic!()
    };
    assert_eq!(
        dual.snapshot.record.asset_path,
        prepared.snapshot.record.asset_path
    );
    assert_eq!(
        dual.resident_window.unwrap(),
        feathrise_scene::StreamedVolumeResident {
            lod_signature: 0,
            center: [-1, 0, 1],
            physics_center: Some([20, 0, 20]),
        }
    );
    assert_eq!(
        dual.render_record
            .terrain_patch
            .as_ref()
            .unwrap()
            .cutouts
            .len(),
        2
    );
    // 主场景可独立平移同一份体积源。显示窗口必须与流送的地形坐标一致，私有 GLB 不变。
    let player = Vec3::new(9., 10., 12.0_f32.next_up());
    for (offset, physics) in [(origin, Some(player)), (0.4, None)] {
        let mut moved = reopened.record.clone();
        moved.translation[2] = offset;
        let JobOutput::Prepared(result) = bevy::tasks::block_on(prepare(
            moved,
            stored.clone(),
            folder,
            &objects,
            &temp.0,
            physics,
            default(),
        ))
        .unwrap() else {
            panic!()
        };
        let window = result.resident_window.unwrap();
        assert_eq!(window.center, [-1, 0, 0]);
        // 玩家从地形源点直接进入窗口，没有落笔回写的往返，仍在边界上方的块。
        assert_eq!(window.physics_center, physics.map(|_| [-1, 0, 1]));
        assert_eq!(result.snapshot.source, reopened.source);
        assert_eq!(result.bytes, prepared.bytes);
    }
    let mut wrong = reopened.record.clone();
    wrong.terrain_patch.as_mut().unwrap().volume_cell_size = Some(0.125);
    assert!(super::super::jobs::open_at(&temp.0, wrong).is_err());
}
