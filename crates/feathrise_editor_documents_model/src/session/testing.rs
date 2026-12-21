//! 各专业文档库和场景共用的独占文件夹具。读取与清理均核对本轮所有权。
use super::{io, types::{Document, ViewMode}};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static COUNTER: AtomicU64 = AtomicU64::new(0);
pub struct Fixture {
    pub root: PathBuf,
    parent: PathBuf,
    owner: String,
}
impl Fixture {
    pub fn new() -> Self {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let owner = format!(
            "rpg-markdown-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let root = parent.join(&owner);
        std::fs::create_dir(&root).unwrap(); // 独占创建失败即停止，不能接管旧验收留下的目录。
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join(".feathrise-test-owner"), &owner).unwrap();
        Self { root, parent, owner }
    }
    pub fn write(&self, value: impl AsRef<[u8]>) {
        self.write_at("说明.md", value);
    }
    pub fn write_at(&self, path: &str, value: impl AsRef<[u8]>) {
        // 搜索和引用夹具也可创建子目录，写入范围只限本轮独占根。
        assert!(std::path::Path::new(path).components()
            .all(|part| matches!(part, std::path::Component::Normal(_))));
        let file = self.root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, value).unwrap();
    }
    pub fn document(&self) -> Document {
        self.document_at("说明.md")
    }
    pub fn document_at(&self, path: &str) -> Document {
        let (disk, pages) = io::load(&self.root, path).unwrap();
        Document::from_loaded(path.into(), 1, disk, pages, ViewMode::Edit)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // 递归清理前复核绝对路径、临时父根与本轮标记；目录被替换或改归属时保留现场。
        if self.root.is_absolute()
            && self.root.parent() == Some(self.parent.as_path())
            && self.root.canonicalize().ok().as_ref() == Some(&self.root)
            && std::fs::read_to_string(self.root.join(".feathrise-test-owner")).ok().as_deref() == Some(self.owner.as_str())
        {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}
