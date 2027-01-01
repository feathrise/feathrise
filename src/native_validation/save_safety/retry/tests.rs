//! 连续重开的负例。退出码相同也要核到具体故障，替换或链接过的夹具不能用于原地外改。
use super::*;
use std::fs;

#[test]
fn recovery_refusal_requires_the_exact_target_phase_and_native_error() {
    let assets = std::env::temp_dir().join("本轮重开").join("assets");
    let copy = Path::new("scenes/M1-SAMPLE/.portals.scene_portals.json.scene-save-9-0-1.backup");
    let denial = std::io::Error::from_raw_os_error(32);
    let external = format!("{REFUSED}正式目标已被外部改写，保留事务：{}", assets.join(SOURCE).display());
    let cleanup = format!("{REFUSED}清理{}失败：{denial}", assets.join(copy).display());
    let retire = format!("{REFUSED}场景事务记录读写失败：{denial}");
    assert_eq!(Refusal::External.diagnostic(&assets, &external).unwrap(), None);
    assert_eq!(Refusal::Backup(copy).diagnostic(&assets, &cleanup).unwrap(), Some(32));
    assert_eq!(Refusal::Manifest.diagnostic(&assets, &retire).unwrap(), Some(32));
    assert!(Refusal::External.diagnostic(&assets, &external.replace("safety-b", "safety-a")).is_err());
    assert!(Refusal::Backup(copy).diagnostic(&assets, &cleanup.replace("-9-0-", "-8-0-")).is_err());
    assert!(Refusal::Manifest.diagnostic(&assets, &cleanup).is_err());
    assert!(Refusal::Backup(copy).diagnostic(&assets, &retire).is_err());
    assert!(Refusal::Manifest.diagnostic(&assets, &retire.replace(&denial.to_string(), "读失败")).is_err());
    assert!(Refusal::External.diagnostic(&assets, "作者进程与本次启动请求不一致").is_err());
}

#[test]
fn only_the_original_unlinked_file_with_expected_bytes_may_be_changed_and_put_back() {
    let mut glb = bevy::gltf::gltf::Glb::from_slice(fixture::scene_fixture("probe.glb").unwrap()).unwrap();
    let mut doc: Value = serde_json::from_slice(&glb.json).unwrap();
    doc["nodes"][0]["name"] = json!(joint::ORIGINAL[1]);
    doc["meshes"][0]["name"] = json!(joint::MESHES[1]);
    glb.json = serde_json::to_vec(&doc).unwrap().into();
    let original = glb.to_vec().unwrap();
    let (at, changed) = alternate(&original).unwrap();
    assert_eq!(changed.len(), original.len());
    assert_eq!(changed.iter().zip(&original).filter(|(a, b)| a != b).count(), 1);
    assert!(alternate(&changed).is_err());

    let root = std::env::temp_dir().join(format!("v2-retry-{}", bevy::asset::uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let path = root.join("owned.glb");
    let other = root.join("alias.glb");
    fixture::write_new(&path, &original).unwrap();
    let id = identity(&File::open(&path).unwrap(), &path).unwrap();
    let modified = path.metadata().unwrap().modified().unwrap();
    let write = |key, bytes: &[u8], byte| change_byte(&path, key, modified, bytes, at, byte);
    let ordinary = |size| single_file(&File::open(&path).unwrap(), size).unwrap();
    assert!(ordinary(original.len() as u64));
    assert!(!ordinary(original.len() as u64 + 1));
    fs::hard_link(&path, &other).unwrap();
    assert!(!ordinary(original.len() as u64));
    assert!(write(id, &original, changed[at]).is_err());
    assert_eq!(fs::read(&other).unwrap(), original);
    fs::remove_file(&other).unwrap();
    assert!(write((id.0 ^ 1, id.1), &original, changed[at]).is_err());
    write(id, &original, changed[at]).unwrap();
    assert_eq!(fs::read(&path).unwrap(), changed);
    assert!(write(id, &original, original[at]).is_err());
    write(id, &changed, original[at]).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    fs::remove_file(path).unwrap();
    fs::remove_dir(root).unwrap();
}
