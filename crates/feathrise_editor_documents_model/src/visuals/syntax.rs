//! 后台分词结果与原生字形颜色的缓存身份。渲染只借用当帧通过校验的分词结果。
use super::Revision;
use crate::{
    components::DocumentSource,
    syntax::{Kind, Language, Token},
    types::SourceKey,
};
use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    text::{
        ComputedTextBlock, EditableText, EditableTextGeneration, TextCursorStyle, TextLayoutInfo,
    },
};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    #[default]
    Preview,
    Edit,
}

#[derive(Component)]
pub struct SyntaxPreview(pub SyntaxKey);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxKey {
    pub document: SourceKey,
    pub revision: u64,
    pub language: Option<Language>,
}

impl SyntaxKey {
    pub fn new(doc: Revision<'_>) -> Self {
        Self {
            document: doc.source_key(),
            revision: doc.revision,
            language: Language::from_path(doc.path),
        }
    }

    pub fn current(&self, doc: Revision<'_>) -> bool {
        self.document.path == doc.path
            && self.document.generation == doc.generation
            && self.revision == doc.revision
            && self.language == Language::from_path(doc.path)
    }
}

pub struct SyntaxResult {
    pub key: SyntaxKey,
    pub tokens: Vec<Token>,
}

#[derive(Clone, PartialEq)]
pub struct GlyphKey {
    pub source: Entity,
    pub syntax: SyntaxKey,
    pub generation: Option<EditableTextGeneration>,
    pub preview_tick: u32,
    pub lines: Range<usize>,
    pub extent: Vec2,
    pub width: f32,
    pub scale: f32,
    pub glyphs: usize,
}

/// 每项固定16字节；字节范围用于让原生选区颜色优先，索引用于直接修改已提取字形。
pub struct GlyphColor {
    pub glyph: u32,
    pub start: u32,
    pub end: u32,
    pub kind: Kind,
}

pub struct VisibleColors {
    pub key: GlyphKey,
    pub colors: Vec<GlyphColor>,
}

#[derive(Resource, Default)]
pub struct SyntaxPaint {
    pub visible: Option<VisibleColors>,
    pub selection: Range<usize>,
    pub selected_color: bool,
}

#[derive(SystemParam)]
pub struct SyntaxPanel<'w, 's> {
    pub paint: ResMut<'w, SyntaxPaint>,
    pub sources: Query<
        'w,
        's,
        (
            Entity,
            &'static ComputedNode,
            &'static InheritedVisibility,
            &'static UiGlobalTransform,
            Option<&'static CalculatedClip>,
            &'static ComputedTextBlock,
            Ref<'static, TextLayoutInfo>,
            &'static TextFont,
            Option<&'static TextCursorStyle>,
            Option<(
                &'static DocumentSource,
                &'static EditableText,
                &'static EditableTextGeneration,
            )>,
            Option<&'static SyntaxPreview>,
        ),
        Or<(With<DocumentSource>, With<SyntaxPreview>)>,
    >,
}
