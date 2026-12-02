//! 主 GLB 原始片段的顺序叠加作者草稿。只读片段索引在后台建立，改名和改帧无需重排整份文件。

use super::{EditableClip, MainFile, SceneClip};
use std::{collections::{BTreeMap, HashSet}, sync::Arc};

pub(crate) enum SceneTreeClip<'a> {
    Editable { author_index: usize, id: &'a str, name: &'a str, source: Option<usize> },
    ReadOnly { source: usize, name: &'a str },
}

#[derive(Clone, Copy)]
struct AuthorRow {
    author: usize,
    source: Option<usize>,
    foreign_before: usize,
}

#[derive(Clone, Default)]
pub(super) struct ClipDirectory {
    foreign: Arc<[(usize, String)]>,
    authors: Vec<AuthorRow>,
}

impl ClipDirectory {
    pub(super) fn from_file(file: &MainFile, original: &BTreeMap<String, EditableClip>, clips: &[SceneClip]) -> Self {
        let owned: HashSet<_> = original.values().map(|clip| clip.source_index).collect();
        let foreign = file.animation_names().filter(|(source, _)| !owned.contains(source)).map(|(source, name)| {
            let name = if name.trim().is_empty() { format!("动画 {}", source + 1) } else { name.to_owned() };
            (source, name)
        }).collect();
        let mut directory = Self { foreign, authors: Vec::with_capacity(clips.len()) };
        for (author, clip) in clips.iter().enumerate() {
            let source = original.get(&clip.id).map(|clip| clip.source_index);
            directory.authors.push(directory.row(author, source));
        }
        directory.authors.sort_by_key(|row| (row.source.unwrap_or(usize::MAX), row.author));
        directory
    }

    fn row(&self, author: usize, source: Option<usize>) -> AuthorRow {
        let foreign_before = source.map_or(self.foreign.len(), |slot| self.foreign.partition_point(|(i, _)| *i < slot));
        AuthorRow { author, source, foreign_before }
    }

    pub(super) fn inserted(&mut self, author: usize, source: Option<usize>) {
        if author != self.authors.len() {
            for row in &mut self.authors { row.author += usize::from(row.author >= author); }
        }
        let key = (source.unwrap_or(usize::MAX), author);
        let slot = self.authors.partition_point(|row| (row.source.unwrap_or(usize::MAX), row.author) < key);
        self.authors.insert(slot, self.row(author, source));
    }

    pub(super) fn removed(&mut self, author: usize) {
        self.authors.retain_mut(|row| {
            if row.author == author { return false; }
            row.author -= usize::from(row.author > author);
            true
        });
    }

    pub(super) fn foreign_count(&self) -> usize { self.foreign.len() }
    pub(super) fn foreign_by_source(&self, source: usize) -> Option<&str> {
        let index = self.foreign.binary_search_by_key(&source, |(i, _)| *i).ok()?;
        Some(&self.foreign[index].1)
    }
    pub(super) fn len(&self) -> usize { self.authors.len() + self.foreign.len() }

    pub(super) fn at<'a>(&'a self, visible: usize, clips: &'a [SceneClip]) -> Option<SceneTreeClip<'a>> {
        // 作者行前只有两类条目：原文件中更早的只读片段，及此列表中更早的作者行。
        let (mut lo, mut hi) = (0, self.authors.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let row = self.authors[mid];
            match (mid + row.foreign_before).cmp(&visible) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let clip = clips.get(row.author)?;
                    return Some(SceneTreeClip::Editable {
                        author_index: row.author, id: &clip.id, name: &clip.name, source: row.source,
                    });
                }
            }
        }
        let (source, name) = self.foreign.get(visible.checked_sub(lo)?)?;
        Some(SceneTreeClip::ReadOnly { source: *source, name })
    }
}
