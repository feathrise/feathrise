//! 记录个人设置的保存目录，并在新会话开始前统一切换两个设置文件。

use super::{
    Preferences, WriteLease, author_file, publish_checked, read_optional, validate_absolute,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Directory {
    #[default]
    User,
    Custom(PathBuf),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Selection {
    current: Directory,
    pending: Option<Directory>,
}

#[derive(Clone, Debug)]
pub(crate) struct Location {
    default_file: PathBuf,
    program_directory: PathBuf,
    selection: Selection,
    original: Option<Vec<u8>>,
}

impl Location {
    pub(crate) fn load(default_file: PathBuf, program_directory: PathBuf) -> Result<Self, String> {
        let original = read_optional(&Self::selector(&default_file))?;
        let selection = original
            .as_deref()
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|error| format!("设置保存目录记录损坏，已保留原文件：{error}"))?
            .unwrap_or_default();
        Ok(Self {
            default_file,
            program_directory,
            selection,
            original,
        })
    }

    fn selector(default_file: &Path) -> PathBuf {
        default_file.with_file_name("settings-location.json")
    }

    fn file(&self, directory: &Directory) -> Result<PathBuf, String> {
        match directory {
            Directory::User => Ok(self.default_file.clone()),
            Directory::Custom(path) => {
                let path = resolve(path, &self.program_directory)?;
                let filename = self
                    .default_file
                    .file_name()
                    .ok_or("个人设置文件缺少文件名")?;
                Ok(path.join(filename))
            }
        }
    }

    pub(crate) fn current_file(&self) -> Result<PathBuf, String> {
        self.file(&self.selection.current)
    }

    pub(crate) fn configured(&self) -> String {
        match self
            .selection
            .pending
            .as_ref()
            .unwrap_or(&self.selection.current)
        {
            Directory::User => self
                .default_file
                .parent()
                .expect("默认设置文件应位于用户目录内")
                .to_string_lossy()
                .into_owned(),
            Directory::Custom(path) => path.to_string_lossy().into_owned(),
        }
    }

    pub(crate) fn pending_directory(&self) -> Option<PathBuf> {
        self.file(self.selection.pending.as_ref()?)
            .ok()
            .and_then(|path| path.parent().map(Path::to_path_buf))
    }

    pub(crate) fn set_directory(&mut self, input: Option<&str>, home: &Path) -> Result<(), String> {
        let mut directory = Directory::User;
        if let Some(input) = input {
            let input = input.trim();
            let input = input
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .unwrap_or(input);
            directory = Directory::Custom(PathBuf::from(input));
        }
        let file = self.file(&directory)?;
        if matches!(&directory, Directory::Custom(path) if path.is_absolute())
            && file == self.default_file
        {
            directory = Directory::User;
        }
        let mut selection = self.selection.clone();
        selection.pending = (directory != selection.current).then_some(directory);
        if selection != self.selection {
            if selection.pending.is_some() {
                prepare_destination(&file, home)?;
            }
            self.save(selection)?;
        }
        Ok(())
    }

    pub(crate) fn apply_pending(&mut self, home: &Path) -> Result<(), String> {
        let Some(directory) = &self.selection.pending else {
            return Ok(());
        };
        let source = self
            .current_file()
            .unwrap_or_else(|_| self.default_file.clone());
        let destination = self.file(directory)?;
        prepare_destination(&destination, home)?;
        let mut copies = Vec::new();
        for (from, to) in [
            (author_file(&source), author_file(&destination)),
            (source.clone(), destination.clone()),
        ] {
            if read_optional(&to)?.is_none()
                && let Some(bytes) = read_optional(&from)?
            {
                copies.push((to, bytes));
            }
        }
        if !copies.is_empty() {
            // 在旧会话的保存槽收口后读取最新文件。目标已有的任何设置均由它原来的所有者保留。
            validate_pair(&source, home)?;
            for (file, bytes) in copies {
                publish_checked(&file, &None, &bytes)?;
            }
            validate_pair(&destination, home)?;
        }
        // 两份配置就绪后，才提交启动选址。失败重试只补齐缺失文件，并沿用原来的有效目录。
        self.save(Selection {
            current: directory.clone(),
            pending: None,
        })
    }

    fn save(&mut self, selection: Selection) -> Result<(), String> {
        let mut bytes = serde_json::to_vec_pretty(&selection).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        publish_checked(&Self::selector(&self.default_file), &self.original, &bytes)?;
        self.original = Some(bytes);
        self.selection = selection;
        Ok(())
    }
}

fn resolve(path: &Path, program_directory: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("请输入设置保存目录，或选择使用用户目录".into());
    }
    if path.is_absolute() {
        validate_absolute(path, "设置保存目录")?;
        return Ok(path.to_path_buf());
    }
    let mut directory = program_directory.to_path_buf();
    // 启动时始终相对可执行文件解析，保留记录中的相对拼写；工程切换不会影响目录基准。
    for component in path.components() {
        match component {
            Component::Normal(name) => directory.push(name),
            Component::CurDir => (),
            Component::ParentDir if directory.pop() => (),
            _ => return Err("设置保存目录应使用完整绝对路径或相对编辑器程序的路径".into()),
        }
    }
    validate_absolute(&directory, "设置保存目录")?;
    Ok(directory)
}

fn validate_pair(file: &Path, home: &Path) -> Result<(), String> {
    let main = Preferences::load_at(file, home)?;
    let (_, error) = crate::native_editor::preferences::load(&main);
    error.map_or(Ok(()), Err)
}

fn prepare_destination(file: &Path, home: &Path) -> Result<(), String> {
    let directory = file.parent().ok_or("设置文件没有父目录")?;
    validate_pair(file, home)?;
    fs::create_dir_all(directory).map_err(|error| format!("无法创建设置保存目录：{error}"))?;
    for file in [file.to_path_buf(), author_file(file)] {
        if file
            .metadata()
            .is_ok_and(|metadata| metadata.permissions().readonly())
        {
            return Err(format!("设置文件为只读：{}", file.display()));
        }
        // 使用正常写入的租约检查目录是否可写，即使目标已经有设置也不改动它的内容。
        drop(WriteLease::acquire(&file)?);
    }
    Ok(())
}
