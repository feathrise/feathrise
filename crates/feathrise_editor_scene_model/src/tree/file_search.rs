//! 独立文件与场景挂载行共用同一套名称、别名和父路径查找。一次扫描只消费本帧剩余预算。

use super::{
    MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME, MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME,
    content::Index, search::SceneTreeSearchRow,
};
use feathrise_editor_ui::localization::EditorLocale;

pub enum Match {
    Pending,
    Skip,
    Found(SceneTreeSearchRow),
}

pub struct FileSearch {
    needle: String,
    name_row: Option<usize>,
    name_offset: usize,
}

impl FileSearch {
    pub fn new(needle: String) -> Self {
        Self { needle, name_row: None, name_offset: 0 }
    }

    pub fn reset(&mut self) {
        self.name_row = None;
        self.name_offset = 0;
    }

    pub fn matches(&self, value: &str) -> bool {
        value.contains(&self.needle) || value.to_lowercase().contains(&self.needle)
    }

    fn matches_extended_name(&mut self, lowercase: &str, remaining: &mut usize) -> Option<bool> {
        let start = &mut self.name_offset;
        let end = lowercase.floor_char_boundary(start.saturating_add(*remaining).min(lowercase.len()));
        // 额外比较一个查询长度内的重叠区，避免漏掉横跨分帧边界的 UTF-8 名称片段。
        let scan_end = lowercase.ceil_char_boundary(end.saturating_add(self.needle.len().saturating_sub(1)).min(lowercase.len()));
        let matched = lowercase[*start..scan_end].contains(&self.needle);
        *remaining = remaining.saturating_sub(scan_end - *start);
        *start = end;
        (matched || end == lowercase.len()).then_some(matched)
    }

    /// 目录行的标题、原名、所挂网格和父路径共用一个游标。精简显示隐藏网格行时仍能定位所属对象。
    pub fn scan(&mut self, index: &Index, raw: usize, path: &str, frame: &mut SearchFrame) -> Match {
        let label = index.search_label(raw, frame.locale).expect("调用方已确认目录行可见");
        let mut matched = self.matches(&label);
        let mut cursor = self.name_row.or(Some(raw));
        while !matched && let Some(i) = cursor {
            self.name_row = Some(i);
            if frame.path_segments == 0 || frame.string_bytes < 4 { return Match::Pending; }
            frame.path_segments -= 1;
            matched = if let Some(name) = index.extended_search_name(i) {
                let Some(hit) = self.matches_extended_name(name, &mut frame.string_bytes) else { return Match::Pending; };
                hit
            } else {
                i != raw && index.full_name(i).is_some_and(|name| self.matches(name))
            };
            self.name_offset = 0;
            cursor = index.next_search_alias(raw, i);
        }
        self.name_row = None;
        if matched { Match::Found(SceneTreeSearchRow { label, path: file_location(path, index, raw) }) }
        else { Match::Skip }
    }
}

pub struct SearchFrame {
    pub locale: EditorLocale,
    pub string_bytes: usize,
    pub path_segments: usize,
}

impl SearchFrame {
    pub fn new(locale: EditorLocale) -> Self {
        Self { locale, string_bytes: MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME, path_segments: MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME }
    }
}

fn file_location(path: &str, file: &Index, raw: usize) -> String {
    let child = file.search_path(raw).unwrap_or_default();
    if child.is_empty() { path.to_owned() } else { format!("{path} / {child}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_asset_name_search_resumes_at_unicode_boundaries() {
        let mut search = FileSearch::new("丁戊".into());
        let name = "甲乙丙丁戊己";
        assert_eq!(search.matches_extended_name(name, &mut 7), None);
        assert_eq!(search.matches_extended_name(name, &mut 7), Some(true));
    }
}
