//! 共享官方单行输入初始构造；焦点、光标和组合状态仍属于唯一实体。
pub fn single_line_input(value: &str, max: usize) -> bevy::text::EditableText {
    // 保持字段原有限长策略。
    bevy::text::EditableText {
        // 使用已验证的官方编辑器，不拼接模拟光标。
        max_characters: Some(max), // 按 Unicode 字符限制而非 UTF-8 字节。
        allow_newlines: false,     // 名称字段保持单行业务语义。
        ..bevy::text::EditableText::new(value)  // 原业务值仅在新会话开始时装入。
    } // 后续编辑由官方组件保留光标和预编辑状态。
} // 完成单行输入初始化。

/// 同实体回显名称必须沿用底层编辑器；重建EditableText会丢失只在样式变化时同步的字体与布局。
pub fn replace_single_line_value(text: &mut bevy::text::EditableText, value: &str, max: impl Into<Option<usize>>) {
    text.clear(); // 清理旧待处理字符、粘贴与组合状态，不替换已经配置字形样式的编辑器。
    text.editor.set_text(value);
    text.max_characters = max.into();
    text.allow_newlines = false;
    text.queue_edit(bevy::text::TextEdit::TextEnd(false)); // 原位更新布局代次并将新选择的光标移到末尾。
}
