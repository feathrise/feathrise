//! 在正式会话目录里校验回执与实际源字节，覆盖中断前后的清理与重试。
use super::*;

#[test]
#[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
fn interrupted_author_reply_can_retry_on_the_original_pipe() {
    use feathrise_editor_animation_model::data::{GlbStructure, MeshModifiers};
    let bytes = super::author_mesh_tests::plane(MeshModifiers { subdivisions: 1, ..Default::default() });
    let saved = super::author_mesh_tests::probe(&bytes, &["asset_file"], r#"
obj = next(o for o in bpy.context.scene.objects if o.get('feathrise_id') == 'source')
obj.location.x = 1.25
bpy.context.view_layer.update()
# 已存在的回执占位使 create_new 失败。该笔必须拒绝，解除占用后下一笔仍能收到编辑器回复。
(d/'author.reply').write_bytes(b'busy')
save(1, 'error')
assert '无法写入交接回执' in (d/'save.version').read_text(encoding='utf-8')
assert source.read_bytes() == initial
save(2, 'ready')
assert source.read_bytes() != initial
"#, 2);
    let document = GlbStructure::from_bytes(&saved).unwrap();
    assert_eq!(document.node_transform(1).unwrap().translation.x, 1.25);
}

#[test]
fn interrupted_glb_publish_recovers_only_the_confirmed_version() {
    let dir = create_session_directory().unwrap();
    let path = dir.join("model.glb");
    let before = bytes_hash(b"previous");
    let after = bytes_hash(b"candidate");
    let saving = format!("1\nwriting\n{before}\nmodel.blend");
    let publishing = format!("1\npublishing\n{before}\n{after}");
    let ready = format!("1\nready\n{before}\n{after}");
    fs::write(&path, b"previous").unwrap();
    assert!(confirmed_export(&path, &before, &saving).unwrap_err().contains("model.blend"));
    assert!(confirmed_export(&path, &before, &publishing).is_err());
    fs::write(&path, b"candidate").unwrap();
    for receipt in [&publishing, &ready] {
        assert_eq!(confirmed_export(&path, &before, receipt).unwrap().as_ref(), Some(&after));
        assert!(confirmed_export(&path, &after, receipt).is_err());
    }
    fs::write(&path, b"external").unwrap();
    assert!(confirmed_export(&path, &before, &publishing).is_err());
    assert!(confirmed_export(&path, &before, &ready).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    fs::remove_file(path).unwrap();
    assert!(confirmed_export(&dir.join("missing"), &before, &format!("1\nready\n{before}\nmissing")).is_err());
    fs::remove_dir(dir).unwrap();
}

#[test]
fn interrupted_save_keeps_working_copy_backups_and_long_errors() {
    let dir = create_session_directory().unwrap();
    let original = bytes_hash(b"source");
    let ready = format!("0\nready\n{original}\n");
    let receipt = dir.join(VERSION);
    let marker = dir.join(INTERRUPTED);
    let blend = dir.join("model.blend");
    let backup = dir.join("model.blend1");
    recovery_note(&dir, Path::new("源模型.glb"), &original, None).unwrap();
    fs::write(&blend, b"latest").unwrap();
    fs::write(&backup, b"previous").unwrap();
    fs::write(&receipt, &ready).unwrap();
    fs::write(&marker, []).unwrap();
    assert!(read_receipt(&dir).is_err());
    cleanup_directory(&dir);
    let note = fs::read_to_string(dir.join(RECOVERY)).unwrap();
    assert!(note.contains("源模型.glb") && note.contains(&original) && note.contains("外链单件"));
    assert_eq!(fs::read_to_string(&receipt).unwrap(), ready);
    fs::remove_file(marker).unwrap();
    for state in ["", "broken", "1\nwriting\n", "2\nready\n"] {
        fs::write(&receipt, state).unwrap();
        cleanup_directory(&dir);
        assert_eq!(fs::read(&blend).unwrap(), b"latest");
        assert_eq!(fs::read(&backup).unwrap(), b"previous");
    }
    let message = format!("{}。请释放空间并重新保存", "工作副本路径".repeat(300));
    fs::write(&receipt, format!("3\nerror\n{original}\n{message}")).unwrap();
    assert_eq!(parse_receipt(&read_receipt(&dir).unwrap()).unwrap().detail, Some(message.as_str()));
    fs::write(receipt, ready).unwrap();
    cleanup_directory(&dir);
    assert!(!dir.exists());
}
