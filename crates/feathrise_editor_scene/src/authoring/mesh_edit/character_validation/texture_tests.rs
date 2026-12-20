//! 用真实角色夹具确认首笔镜像和撤销，另以一次橡皮擦和连通填充测试图像回读。
use super::*;
use crate::authoring::mesh_edit::PaintAction;
use feathrise_editor_animation_model::resources::{Edit, StructureOrigin};
use std::{fs, io::Write};

#[test]
fn texture_paint_reloads_mirrored_shirt_undo_and_erase() -> Result<(), String> {
    let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[]}]}"#.to_vec();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    for value in [2, 20 + json.len() as u32, json.len() as u32] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(b"JSON");
    bytes.extend(json);
    let path = std::env::temp_dir().join(format!(
        "feathrise-paint-{}-{}.glb",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut file = fs::File::create_new(&path).unwrap();
    file.write_all(&bytes).unwrap();
    drop(file);
    struct Fixture<'a>(&'a Path);
    impl Drop for Fixture<'_> {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0);
        }
    }
    let _fixture = Fixture(&path);

    let ops = feathrise_editor_mesh::OPERATIONS.surface;
    author(&path, &feathrise_editor_mesh::OPERATIONS)?;
    let report = verify(&path, false)?;
    assert!(report["painted_texels"].as_u64().unwrap() > 1);
    let allocations = || {
        let glb = bevy::gltf::gltf::Gltf::open(&path).unwrap();
        (
            glb.images().len(),
            glb.textures().len(),
            glb.views().len(),
            glb.materials().len(),
        )
    };
    let initial = allocations();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let before = Arc::new(AnimationDocument::load(&path)?);
    let (stroke, mesh) = before.inspect_structure(|draft| {
        let node = before
            .scene_node_indices()
            .into_iter()
            .find(|&i| draft.node(i).is_ok_and(|n| n.mesh.is_some()))
            .unwrap();
        let expected = draft.node(node)?.mesh.unwrap();
        let (mut stroke, mesh) = shirt(draft, node, expected, super::BLOCK_SEAM)?;
        // 从对侧读取，防止只有原笔触生效。抹去一侧后另一侧不变。
        let clicked = stroke.points[0];
        stroke.points = vec![Vec2::new(-clicked.x, clicked.y)];
        assert_eq!((ops.sample)(&stroke, draft, &mesh, &cancel)?, THREAD);
        stroke.mirror = None;
        stroke.mode = PaintAction::Erase;
        Ok((stroke, mesh))
    })?;
    let erased = Arc::new(before.edit_structure(|draft| {
        assert!((ops.paint)(&stroke, draft, &mesh, &cancel)?);
        assert_eq!((ops.sample)(&stroke, draft, &mesh, &cancel)?, [0; 3]);
        Ok(())
    })?);
    let mut restored = erased.save_rebased(&path)?;
    let edit = Edit::Structure {
        before,
        after: erased,
        origin: StructureOrigin::General,
    };
    edit.apply(&mut restored, false)?;
    assert_eq!(
        restored.inspect_structure(|d| (ops.sample)(&stroke, d, &mesh, &cancel))?,
        THREAD
    );
    edit.apply(&mut restored, true)?;
    let filled = Stroke {
        mode: PaintAction::Fill,
        color: [72, 143, 235],
        ..stroke
    };
    let filled_doc = restored.edit_structure(|draft| {
        assert!((ops.paint)(&filled, draft, &mesh, &cancel)?);
        assert!(!(ops.paint)(&filled, draft, &mesh, &cancel)?, "重复填充不能增加无效历史");
        Ok(())
    })?;
    filled_doc.save_rebased(&path)?;
    assert_eq!(allocations(), initial, "连续手绘不能逐笔追加整张图");
    // 衣襟原图位于其他材质和几何之前。重排缓冲后仍须保留后方的图像和节点配方。
    verify(&path, false)?;
    let saved = AnimationDocument::load(&path)?;
    assert_eq!(
        saved.inspect_structure(|d| (ops.sample)(&filled, d, &mesh, &cancel))?,
        filled.color
    );
    Ok(())
}
