//! 底栏摘要、上下文与诊断组装；完成/失败只取结构化证据，不搜索文案关键词。

use bevy::prelude::*;

use super::types::{RuntimeEntry, RuntimePhase, StatusPhase};
use feathrise_editor_ui::colors;

pub fn summary(message: &str) -> String {
    let mut result = String::new();
    for (index, character) in message.chars().take(89).enumerate() {
        if index == 88 || character == '\n' || character == '\r' {
            result.push('…'); // 最多检查89个字符，长诊断不在稳定帧整段扫描。
            break;
        }
        result.push(character);
    }
    if result.is_empty() {
        "等待操作".into()
    } else {
        result
    }
}

pub fn copy_detail(
    detail: &str,
    write: impl FnOnce(&str) -> Result<(), bevy::clipboard::ClipboardError>,
) -> (bool, String) {
    match write(detail) {
        Ok(()) => (false, "完整详情已复制".into()),
        Err(error) => (true, format!("复制失败：{error:?}；诊断仍可在正文查看")),
    }
}

pub fn phase_color(phase: StatusPhase) -> Color {
    match phase {
        StatusPhase::Error => colors::DANGER_TEXT,
        StatusPhase::Warning | StatusPhase::Working => colors::TEXT_ACCENT,
        StatusPhase::Success => colors::TEXT_GREEN,
        StatusPhase::Ready => colors::TEXT_MUTED,
    }
}

pub fn runtime_detail(entries: &[RuntimeEntry<'_>; 5], locale: feathrise_editor_ui::localization::EditorLocale) -> String {
    let mut result = String::new();
    for entry in entries {
        let Some(phase) = entry.phase else { continue };
        let phase = match phase {
            RuntimePhase::Working => "处理中",
            RuntimePhase::Ready => "已采用",
            RuntimePhase::Disabled => "未启用",
            RuntimePhase::Failed => "失败（未采用本次结果）",
        };
        result.push_str(&locale.format("status.detail.runtime_stage", &[
            ("task", locale.editor_label(entry.label).into()),
            ("stage", locale.editor_label(phase).into()),
        ]));
        if !entry.detail.is_empty() {
            result.push_str("\n");
            result.push_str(entry.detail);
        }
    }
    result
}
