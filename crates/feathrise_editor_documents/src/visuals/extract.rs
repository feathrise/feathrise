//! 着色只改Bevy已经提取的原生字形颜色；原有图集、裁剪、选区和光标继续由官方系统绘制。

use feathrise_editor_documents_model::visuals::syntax::{GlyphKey, SyntaxPaint};
use std::ops::Range;
const EXTRACT_NODES: usize = 4_096;

#[derive(Resource, Default)]
pub(super) struct SyntaxExtraction {
    pub source: Option<PaintIdentity>,
    pub text_start: usize,
}

#[derive(PartialEq)]
pub(super) struct PaintIdentity {
    pub key: GlyphKey,
    pub selection: Range<usize>,
    pub selected_color: bool,
    pub palette: &'static str,
}

use bevy::{
    prelude::*,
    render::Extract,
    ui_render::{ExtractedUiItem, ExtractedUiNodes},
};

pub(super) fn begin(nodes: Res<ExtractedUiNodes>, mut state: ResMut<SyntaxExtraction>) {
    // 同一实体内，阴影先提取，正文批次随后按原字形索引追加。
    state.text_start = state
        .source
        .as_ref()
        .and_then(|identity| {
            let main = bevy::render::sync_world::MainEntity::from(identity.key.source);
            nodes.uinodes.get(&main).map(|(_, draws)| draws.len())
        })
        .unwrap_or(0);
}

pub(super) fn invalidate(
    mut commands: Commands,
    mut nodes: ResMut<ExtractedUiNodes>,
    paint: Extract<Res<SyntaxPaint>>,
    palette: Extract<Res<feathrise_editor_ui::EditorPalette>>,
    mut state: ResMut<SyntaxExtraction>,
) {
    let next = paint.visible.as_ref().map(|visible| PaintIdentity {
        key: visible.key.clone(),
        selection: paint.selection.clone(),
        selected_color: paint.selected_color,
        palette: palette.name(),
    });
    if state.source == next {
        return;
    }
    // 异步分词发布、选区变化和切换文档都会使已有正文失效，从原生颜色重新开始。
    for identity in state.source.iter().chain(next.iter()) {
        let main = identity.key.source.into();
        if nodes.changed.insert(main)
            && let Some((_, mut draws)) = nodes.uinodes.remove(&main)
        {
            for (render_entity, _) in draws.drain(..) {
                commands.entity(render_entity).despawn();
            }
        }
    }
    state.source = next;
}

pub(super) fn color(
    mut nodes: ResMut<ExtractedUiNodes>,
    paint: Extract<Res<SyntaxPaint>>,
    palette: Extract<Res<feathrise_editor_ui::EditorPalette>>,
    mut state: ResMut<SyntaxExtraction>,
) {
    apply_palette(&mut nodes, &paint, &mut state, palette.syntax_colors());
}

#[cfg(test)]
pub(super) fn apply(
    nodes: &mut ExtractedUiNodes,
    paint: &SyntaxPaint,
    state: &mut SyntaxExtraction,
) {
    apply_palette(
        nodes,
        paint,
        state,
        feathrise_editor_ui::EditorPalette::warm_copper().syntax_colors(),
    );
}

fn apply_palette(
    nodes: &mut ExtractedUiNodes,
    paint: &SyntaxPaint,
    state: &mut SyntaxExtraction,
    palette: [Color; 6],
) {
    let Some(visible) = &paint.visible else {
        return;
    };
    let main = bevy::render::sync_world::MainEntity::from(visible.key.source);
    if !nodes.changed.contains(&main) {
        return;
    }
    let Some((_, draws)) = nodes.uinodes.get_mut(&main) else {
        return;
    };
    let palette = palette.map(|color| color.to_linear());
    let mut base = 0;
    let mut colors = visible.colors.iter().peekable();
    for (_, draw) in draws.iter_mut().skip(state.text_start).take(EXTRACT_NODES) {
        if colors.peek().is_none() {
            break;
        }
        let ExtractedUiItem::Glyphs { glyphs } = &mut draw.item else {
            continue;
        };
        let end = base + glyphs.len();
        // 图集换批只拆分绘制项，字形仍按原排版顺序。仅处理可见映射中的索引。
        while colors
            .peek()
            .is_some_and(|color| (color.glyph as usize) < end)
        {
            let color = colors.next().unwrap();
            if !paint.selected_color
                || (color.start as usize) >= paint.selection.end
                || (color.end as usize) <= paint.selection.start
            {
                glyphs[color.glyph as usize - base].color = palette[color.kind as usize];
            }
        }
        base = end;
    }
}

#[test]
fn extract_colors_original_glyph_indices_and_preserves_native_selection() {
    use bevy::{
        ecs::entity::EntityIndexMap,
        prelude::*,
        render::sync_world::MainEntity,
        ui_render::{ExtractedGlyph, ExtractedUiItem, ExtractedUiNode, ExtractedUiNodes},
    };
    use feathrise_editor_documents_model::{
        syntax::Kind,
        types::SourceKey,
        visuals::syntax::{GlyphColor, SyntaxKey, VisibleColors},
    };
    let source = Entity::from_raw_u32(7).unwrap();
    let other = Entity::from_raw_u32(8).unwrap();
    let plain = feathrise_editor_ui::colors::TEXT_PRIMARY.to_linear();
    let selected = LinearRgba::WHITE;
    let main = MainEntity::from(source);
    let other_main = MainEntity::from(other);
    let draw = |color| ExtractedUiNode {
        z_order: 1.0,
        image: default(),
        clip: None,
        item: ExtractedUiItem::Glyphs {
            glyphs: vec![ExtractedGlyph {
                color,
                translation: Vec2::ZERO,
                rect: Rect::default(),
            }],
        },
        transform: default(),
    };
    let shadow = Entity::from_raw_u32(9).unwrap();
    let first = Entity::from_raw_u32(10).unwrap();
    let second = Entity::from_raw_u32(11).unwrap();
    let mut draws = EntityIndexMap::default();
    draws.insert(shadow, draw(plain));
    draws.insert(first, draw(plain));
    draws.insert(second, draw(selected));
    let mut untouched = EntityIndexMap::default();
    untouched.insert(first, draw(plain));
    let mut nodes = ExtractedUiNodes::default();
    nodes.uinodes.insert(main, (other, draws));
    nodes.uinodes.insert(other_main, (other, untouched));
    nodes.changed.insert(main);
    let paint = SyntaxPaint {
        visible: Some(VisibleColors {
            key: GlyphKey {
                source,
                syntax: SyntaxKey {
                    document: SourceKey {
                        path: "code.rs".into(),
                        generation: 4,
                    },
                    revision: 3,
                    language: Some(feathrise_editor_documents_model::syntax::Language::Rust),
                },
                generation: None,
                preview_tick: 0,
                lines: 0..1,
                extent: Vec2::ONE,
                width: 1.0,
                scale: 1.0,
                glyphs: 2,
            },
            colors: vec![
                GlyphColor {
                    glyph: 0,
                    start: 0,
                    end: 3,
                    kind: Kind::Keyword,
                },
                GlyphColor {
                    glyph: 1,
                    start: 4,
                    end: 5,
                    kind: Kind::Number,
                },
            ],
        }),
        selection: 4..5,
        selected_color: true,
    };
    let mut extraction = SyntaxExtraction {
        text_start: 1,
        ..default()
    };
    apply(&mut nodes, &paint, &mut extraction);
    let color = |main: MainEntity, render: Entity| {
        let ExtractedUiItem::Glyphs { glyphs } = &nodes.uinodes[&main].1[&render].item else {
            panic!("预期字形绘制项");
        };
        glyphs[0].color
    };
    assert_eq!(
        color(main, first),
        feathrise_editor_ui::colors::SYNTAX_KEYWORD.to_linear()
    );
    assert_eq!(color(main, second), selected);
    assert_eq!(color(main, shadow), plain);
    assert_eq!(color(other_main, first), plain);
}
