use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::base::text::markdown_ast::Node;
use gpui_kit::base::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin,
};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use image::{Frame, RgbaImage};

pub fn init() {}

pub fn extensions() -> MarkdownExtensions {
    MarkdownExtensions::default()
        .raw_html(false)
        .plugin(InlineMathPlugin)
        .plugin(BlockMathPlugin)
        .plugin(MermaidPlugin)
}

#[derive(Clone, Copy)]
struct InlineMathPlugin;

impl MarkdownPlugin for InlineMathPlugin {
    fn name(&self) -> &str {
        "scroll_math_inline"
    }

    fn parse(&self, node: &Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineMath(math) = node else {
            return None;
        };
        Some(
            MarkdownNode::new("scroll_math_inline", math.value.clone())
                .text(math.value.clone())
                .markdown(format!("${}$", math.value)),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        render_math(node, 18.0, false, window, cx)
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        Some(InlineElement::new(render_math(
            node, 18.0, false, window, cx,
        )))
    }
}

#[derive(Clone, Copy)]
struct BlockMathPlugin;

impl MarkdownPlugin for BlockMathPlugin {
    fn name(&self) -> &str {
        "scroll_math_block"
    }

    fn is_block(&self) -> bool {
        true
    }

    fn parse(&self, node: &Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Math(math) = node else {
            return None;
        };
        Some(
            MarkdownNode::new("scroll_math_block", math.value.clone())
                .text(math.value.clone())
                .markdown(format!("$$\n{}\n$$", math.value)),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        render_math(node, 22.0, true, window, cx)
    }
}

#[derive(Clone, Copy)]
struct MermaidPlugin;

impl MarkdownPlugin for MermaidPlugin {
    fn name(&self) -> &str {
        "scroll_mermaid"
    }

    fn is_block(&self) -> bool {
        true
    }

    fn parse(&self, node: &Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Code(code) = node else {
            return None;
        };
        let language = code.lang.as_deref().unwrap_or_default();
        if !language.eq_ignore_ascii_case("mermaid") {
            return None;
        }
        Some(
            MarkdownNode::new("scroll_mermaid", code.value.clone())
                .text(code.value.clone())
                .markdown(format!("```mermaid\n{}\n```", code.value)),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(diagram) = node.data::<String>() else {
            return fallback_block(node.as_text(), cx).into_any_element();
        };
        let Some(rendered) = render_mermaid(diagram, window, cx) else {
            return fallback_block(
                &format!("Mermaid could not render this diagram.\n\n{diagram}"),
                cx,
            )
            .into_any_element();
        };
        let max_width = 680.0;
        let scale = (max_width / rendered.width).min(1.0);
        div()
            .w_full()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_lg()
            .bg(cx.theme().background)
            .child(
                img(rendered.image)
                    .w(px(rendered.width * scale))
                    .h(px(rendered.height * scale)),
            )
            .into_any_element()
    }
}

fn render_math(
    node: &MarkdownNode,
    font_size: f32,
    block: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(latex) = node.data::<String>() else {
        return fallback_block(node.as_text(), cx).into_any_element();
    };
    let dark = cx.theme().is_dark();
    let key = format!("math|{latex}|{font_size}|{}|{dark}", window.scale_factor());
    let rendered = MATH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(rendered) = cache.get(&key) {
            return Some(rendered.clone());
        }
        let rendered = ratex_gpui::render::render_latex(
            latex,
            font_size,
            window.scale_factor(),
            cx.theme().foreground,
        )
        .map(|rendered| RenderedImage {
            image: rendered.image,
            width: rendered.width,
            height: rendered.height,
        })?;
        cache.insert(key, rendered.clone());
        Some(rendered)
    });

    let Some(rendered) = rendered else {
        return fallback_block(&format!("${latex}$"), cx).into_any_element();
    };

    if block {
        div()
            .w_full()
            .flex()
            .justify_center()
            .py_3()
            .child(
                img(rendered.image)
                    .w(px(rendered.width))
                    .h(px(rendered.height)),
            )
            .into_any_element()
    } else {
        img(rendered.image)
            .w(px(rendered.width))
            .h(px(rendered.height))
            .into_any_element()
    }
}

fn fallback_block(text: &str, cx: &App) -> Div {
    div()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .font_family(cx.theme().mono_font_family.clone())
        .text_sm()
        .child(text.to_string())
}

#[derive(Clone)]
struct RenderedImage {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
}

thread_local! {
    static MATH_CACHE: RefCell<HashMap<String, RenderedImage>> = RefCell::new(HashMap::new());
    static MERMAID_CACHE: RefCell<HashMap<String, RenderedImage>> = RefCell::new(HashMap::new());
}

fn render_mermaid(diagram: &str, window: &mut Window, cx: &App) -> Option<RenderedImage> {
    let dark = cx.theme().is_dark();
    let key = format!("mermaid|{diagram}|{}|{dark}", window.scale_factor());
    MERMAID_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(rendered) = cache.get(&key) {
            return Some(rendered.clone());
        }

        let theme = if dark {
            mermaid_rs_renderer::Theme::dark()
        } else {
            mermaid_rs_renderer::Theme::modern()
        };
        let options = mermaid_rs_renderer::RenderOptions {
            theme,
            layout: mermaid_rs_renderer::LayoutConfig::default(),
        };
        let svg = mermaid_rs_renderer::render_with_options(diagram, options).ok()?;
        let rendered = rasterize_svg(&svg, window.scale_factor())?;
        cache.insert(key, rendered.clone());
        Some(rendered)
    })
}

fn rasterize_svg(svg: &str, scale_factor: f32) -> Option<RenderedImage> {
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_str(svg, &options).ok()?;
    let size = tree.size();
    let width = (size.width() * scale_factor).ceil() as u32;
    let height = (size.height() * scale_factor).ceil() as u32;
    if width == 0 || height == 0 {
        return None;
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)?;
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale_factor, scale_factor),
        &mut pixmap.as_mut(),
    );

    let mut bytes = pixmap.data().to_vec();
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    let image = RgbaImage::from_raw(width, height, bytes)?;
    Some(RenderedImage {
        image: Arc::new(RenderImage::new(vec![Frame::new(image)])),
        width: size.width(),
        height: size.height(),
    })
}
