//! 原生字形按固定预算取样，后台生成固定纹理，完整身份匹配后才采用。
mod math;
mod raster;
#[cfg(test)]
mod tests;

use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    tasks::{AsyncComputeTaskPool, futures::check_ready},
    text::TextLayoutInfo,
};
use feathrise_editor_documents_model::{
    constants::*,
    visuals::{Revision, minimap::*},
};
use math::OverviewMetrics;

/// 借用当前身份比较，稳定帧只读长度与数值，不拷贝路径或扫描字形。
fn matches(
    key: &MinimapKey,
    source: Entity,
    doc: Revision<'_>,
    layout: &TextLayoutInfo,
    node: &ComputedNode,
) -> bool {
    key.source == source
        && key.document.path == doc.path
        && key.document.generation == doc.generation
        && key.revision == doc.revision
        && key.extent == layout.size
        && key.view_width == node.content_box().size().x
        && key.glyphs == layout.glyphs.len()
}

pub(super) fn update_outline(doc: Option<Revision<'_>>, panel: MinimapOutline) {
    let MinimapOutline {
        mut state,
        sources,
        mut images,
    } = panel;
    let current = sources
        .single()
        .ok()
        .and_then(|(entity, binding, node, layout)| {
            let doc = doc?;
            (state.shown
                && binding
                    .key
                    .as_ref()
                    .is_some_and(|key| key.path == doc.path && key.generation == doc.generation)
                && layout.size.is_finite()
                && layout.size.x >= 0.0 && layout.size.y > 0.0 // 空文档仍有一行高度，轮廓应为空而不是永久等待。
                && node.content_box().size().x > 0.0)
                .then_some((entity, doc, node, layout))
        });
    if let Some(result) = state.task.as_mut().and_then(check_ready) {
        state.task = None;
        if current.is_some_and(|(entity, doc, node, layout)| {
            matches(&result.key, entity, doc, layout, node)
        }) {
            let image = Image::new(
                Extent3d {
                    width: MINIMAP_WIDTH,
                    height: MINIMAP_HEIGHT,
                    depth_or_array_layers: 1,
                },
                TextureDimension::D2,
                result.pixels,
                TextureFormat::Rgba8UnormSrgb,
                RenderAssetUsages::default(),
            );
            state.picture = Some(MinimapPicture {
                key: result.key,
                image: images.add(image),
            });
        }
    }
    let Some((entity, doc, node, layout)) = current else {
        state.collecting = None;
        state.picture = None;
        state.rejected = None;
        return; // 在途任务仍占唯一槽，关闭或快速切文件不会堆积并发任务。
    };
    if state
        .picture
        .as_ref()
        .is_some_and(|picture| !matches(&picture.key, entity, doc, layout, node))
    {
        state.picture = None;
    }
    if state.task.is_some()
        || state
            .picture
            .as_ref()
            .is_some_and(|picture| matches(&picture.key, entity, doc, layout, node))
        || state
            .rejected
            .as_ref()
            .is_some_and(|key| matches(key, entity, doc, layout, node))
    {
        return;
    }
    if state
        .collecting
        .as_ref()
        .is_none_or(|collection| !matches(&collection.key, entity, doc, layout, node))
    {
        let key = MinimapKey {
            source: entity,
            document: doc.source_key(),
            revision: doc.revision,
            extent: layout.size,
            view_width: node.content_box().size().x,
            glyphs: layout.glyphs.len(),
        };
        state.rejected = None;
        if layout.glyphs.len() > MINIMAP_MAX_GLYPHS {
            state.collecting = None;
            state.rejected = Some(key);
            return;
        }
        state.collecting = Some(MinimapCollection {
            key,
            cursor: 0,
            marks: Vec::with_capacity(layout.glyphs.len()),
        });
    }
    let collection = state.collecting.as_mut().unwrap();
    let end = (collection.cursor + MINIMAP_GLYPHS_PER_FRAME).min(layout.glyphs.len());
    for glyph in &layout.glyphs[collection.cursor..end] {
        // 横向保留原生视区比例，短行不能被放大到整条侧轨；纵向按全文高度归一化。
        let extent = Vec2::new(
            layout.size.x.max(node.content_box().size().x),
            layout.size.y,
        );
        if let Some(mark) = math::mark(glyph.position, glyph.atlas_info.rect.size(), extent) {
            collection.marks.push(mark);
        }
    }
    collection.cursor = end;
    if end == layout.glyphs.len() {
        let collection = state.collecting.take().unwrap();
        // 只烘焙白色轮廓遮罩；ImageNode负责语义着色，切换主题不重新分词或上传纹理。
        let color = [255, 255, 255, 255];
        state.task = Some(
            AsyncComputeTaskPool::get()
                .spawn(async move { raster::rasterize(collection.key, collection.marks, color) }),
        );
    }
}

pub(super) fn sync_viewport(doc: Option<Revision<'_>>, panel: MinimapViewport) {
    let MinimapViewport {
        state,
        sources,
        rails,
        mut pictures,
        mut thumbs,
        mut labels,
    } = panel;
    let current = sources.single().ok().zip(rails.single().ok()).and_then(
        |((entity, node, layout, scroll), rail)| {
            let metrics = OverviewMetrics::new(
                layout.size,
                node.content_box().size(),
                rail.size(),
                scroll.viewport.offset.y,
                node.inverse_scale_factor().recip(),
            )?;
            Some((entity, node, layout, metrics))
        },
    );
    let picture = current.and_then(|(entity, node, layout, _)| {
        let doc = doc?;
        state
            .picture
            .as_ref()
            .filter(|picture| state.shown && matches(&picture.key, entity, doc, layout, node))
    });
    for (mut image, mut node) in &mut pictures {
        let handle = picture
            .map(|picture| picture.image.clone())
            .unwrap_or_default();
        if image.image != handle {
            image.image = handle;
        }
        let display = if picture.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if let Some((_, source, _, metrics)) = current {
            let height = px(metrics.height * source.inverse_scale_factor());
            if node.height != height {
                node.height = height;
            }
        }
    }
    for mut node in &mut thumbs {
        let display = if state.shown && current.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if let Some((_, source, _, metrics)) = current {
            let top = px(metrics.thumb_top * source.inverse_scale_factor());
            let height = px(metrics.thumb_height * source.inverse_scale_factor());
            if node.top != top {
                node.top = top;
            }
            if node.height != height {
                node.height = height;
            }
        }
    }
    let label = if !state.shown {
        ""
    } else if state.rejected.is_some() {
        "轮廓不可用"
    } else if picture.is_none() && state.shown {
        "轮廓更新中…"
    } else {
        "" // 手势说明由标题旁?展示，底栏只收真实轮廓状态。
    };
    for mut text in &mut labels {
        if text.as_str() != label {
            **text = label.into();
        }
    }
}

/// 跳转和拖动只改变原生滚动偏移。窗口授权、滚轮单位和文档身份由宿主当帧提供。
pub(super) fn handle_input(
    doc: Option<Revision<'_>>,
    delta: f32,
    track: Option<MinimapTrack<'_>>,
    panel: MinimapPointer,
) {
    let MinimapPointer {
        mouse,
        mut state,
        mut sources,
    } = panel;
    state.mouse_owned = false;
    state.wheel_owned = false;
    let source = sources.single_mut().ok().filter(|(_, source, _, _, _)| {
        doc.zip(source.key.as_ref())
            .is_some_and(|(doc, key)| key.path == doc.path && key.generation == doc.generation)
    });
    let (
        Some(doc),
        Some((entity, _, node, layout, mut scroll)),
        Some(MinimapTrack {
            rail,
            cursor,
            interacted,
        }),
    ) = (doc, source, track)
    else {
        state.mouse_owned = state.drag.take().is_some(); // 取消帧继续保持鼠标所有权，直到公共释放门接管。
        return;
    };
    let scale = node.inverse_scale_factor().recip();
    let Some(metrics) = OverviewMetrics::new(
        layout.size,
        node.content_box().size(),
        rail.size(),
        scroll.viewport.offset.y,
        scale,
    ) else {
        state.mouse_owned = state.drag.take().is_some();
        return;
    };
    if state.drag.as_ref().is_some_and(|drag| {
        drag.source != entity
            || drag.document.path != doc.path
            || drag.document.generation != doc.generation
            || drag.revision != doc.revision
    }) {
        state.drag = None;
        state.mouse_owned = true;
        return;
    }
    // Bevy相对坐标以轨道中心为0、顶部为-0.5；先转成距顶部的物理像素。
    // 越界拖动保留原坐标，只在全文滚动范围内夹取，避免上半段点击和拖动被锁在开头。
    let pointer = cursor
        .normalized
        .map(|position| (position.y + 0.5) * rail.size().y)
        .filter(|y| y.is_finite());
    if let Some(grab_ratio) = state.drag.as_ref().map(|drag| drag.grab_ratio) {
        state.mouse_owned = true;
        if mouse.pressed(MouseButton::Left) {
            if let Some(y) = pointer {
                scroll.viewport.offset.y =
                    metrics.scroll_for_top(y - grab_ratio * metrics.thumb_height);
            }
        } else {
            state.drag = None;
        }
        // 拖动期间不再叠加滚轮，主键及release帧均由同一手势消费。
        state.wheel_owned = delta != 0.0;
        return;
    }
    if !cursor.cursor_over() || !interacted {
        return;
    }
    if delta.is_finite() && delta != 0.0 {
        scroll.viewport.offset.y =
            (scroll.viewport.offset.y + delta * scale).clamp(0.0, metrics.maximum);
        state.wheel_owned = true; // 到首尾也消费，不能继续滚动资产外栏。
    }
    if !mouse.just_pressed(MouseButton::Left)
        || [MouseButton::Right, MouseButton::Middle]
            .into_iter()
            .any(|button| mouse.pressed(button) || mouse.just_released(button))
    {
        return;
    }
    let Some(y) = pointer else {
        return;
    };
    let grab_ratio = if (metrics.thumb_top..=metrics.thumb_top + metrics.thumb_height).contains(&y)
    {
        ((y - metrics.thumb_top) / metrics.thumb_height).clamp(0.0, 1.0)
    } else {
        scroll.viewport.offset.y = metrics.scroll_for_top(y - metrics.thumb_height * 0.5);
        0.5
    };
    state.drag = Some(MinimapDrag {
        document: doc.source_key(),
        source: entity,
        revision: doc.revision,
        grab_ratio,
    });
    state.mouse_owned = true;
}
