//! What the picture of a page costs to turn into pixels.
//!
//! GPUI rasterises the SVG with `resvg`, on a thread that nothing can stop. An engine can write a
//! small SVG that takes a minute there, or that uses all the memory. So this module reads the tree
//! that `resvg` reads, makes the blurs as small as they can be, and refuses what is still too much.

use std::collections::HashMap;

use usvg::{Group, Node, Rect};

/// The most area under filters, in CSS pixels. At two device pixels for each one, a million takes
/// about 0.7 seconds.
const FILTERED_MAX: f32 = 6_000_000.0;

/// The most area of the layers that are open at one time. Such a pixel takes 16 bytes at two device
/// pixels for each one.
const OPEN_MAX: f32 = 30_000_000.0;

/// The most area of all the layers.
const LAYERS_MAX: f32 = 300_000_000.0;

/// The most dashes and dots.
const DASHES_MAX: f32 = 500_000.0;

const TOO_MUCH: &str = "the page has too many shadows, filters, layers or dots for its size. Draw \
                        a simpler one";

/// The same picture with small blurs, or an error where it costs too much.
pub(super) fn settle(svg: String) -> Result<String, String> {
    let options = usvg::Options {
        // The caller refused every address. This one opens no file either.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&svg, &options)
        .map_err(|_| "the HTML engine drew a picture that does not open".to_string())?;
    let (width, height) = (tree.size().width(), tree.size().height());
    // `resvg` cuts a layer two canvases away on each side.
    let canvas = Rect::from_xywh(-2.0 * width, -2.0 * height, 5.0 * width, 5.0 * height)
        .ok_or("the page is empty, so there is no picture")?;
    let mut cost = Cost {
        canvas,
        blurs: HashMap::new(),
        filtered: 0.0,
        layers: 0.0,
        dashes: 0.0,
    };
    if cost.group(tree.root(), 0.0) {
        Ok(narrow(&svg, &cost.blurs))
    } else {
        Err(TOO_MUCH.to_string())
    }
}

struct Cost {
    canvas: Rect,
    /// The region that each blur of a shadow needs, by the id of its filter.
    blurs: HashMap<String, Rect>,
    filtered: f32,
    layers: f32,
    dashes: f32,
}

impl Cost {
    /// Add one group, inside layers of `open` area. `false` is a cost over a limit.
    fn group(&mut self, group: &Group, open: f32) -> bool {
        let mut open = open;
        if group.should_isolate() {
            let layer = self.area(group.abs_layer_bounding_box().to_rect());
            self.layers += layer;
            open += layer;
        }
        for filter in group.filters() {
            let mut region = filter.rect().to_rect();
            if let [primitive] = filter.primitives()
                && let usvg::filter::Kind::GaussianBlur(blur) = primitive.kind()
            {
                // A blur has no effect past three deviations.
                let reach = 3.0 * blur.std_dev_x().get().max(blur.std_dev_y().get()) + 1.0;
                let ink = group.stroke_bounding_box();
                let needed = Rect::from_ltrb(
                    (ink.left() - reach).floor(),
                    (ink.top() - reach).floor(),
                    (ink.right() + reach).ceil(),
                    (ink.bottom() + reach).ceil(),
                );
                if let Some(small) = needed.and_then(|needed| needed.intersect(&region)) {
                    region = small;
                    self.blurs.insert(filter.id().to_string(), small);
                }
            }
            let on_page = region
                .transform(group.abs_transform())
                .unwrap_or(self.canvas);
            self.filtered += self.area(on_page) * filter.primitives().len() as f32;
        }
        self.filtered <= FILTERED_MAX
            && self.layers <= LAYERS_MAX
            && open <= OPEN_MAX
            && group.children().iter().all(|node| match node {
                Node::Group(group) => self.group(group, open),
                Node::Path(path) => self.dashes(path),
                _ => true,
            })
    }

    /// The area of the part of `rect` that gets pixels.
    fn area(&self, rect: Rect) -> f32 {
        rect.intersect(&self.canvas)
            .map_or(0.0, |seen| seen.width() * seen.height())
    }

    fn dashes(&mut self, path: &usvg::Path) -> bool {
        if let Some(dashes) = path.stroke().and_then(|stroke| stroke.dasharray()) {
            let pattern: f32 = dashes.iter().sum();
            let outline = path.bounding_box();
            let length = 2.0 * (outline.width() + outline.height());
            self.dashes += length / pattern.max(f32::EPSILON) * dashes.len() as f32;
        }
        self.dashes <= DASHES_MAX
    }
}

/// Write the small regions into the filters. An engine can give each shadow a blur of the whole
/// page, and 40 cards with a shadow then take a minute.
fn narrow(svg: &str, blurs: &HashMap<String, Rect>) -> String {
    const START: &str = "<filter id=\"";
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(at) = rest.find(START) {
        let (before, tag) = rest.split_at(at);
        out.push_str(before);
        let end = tag.find('>').map_or(tag.len(), |end| end + 1);
        let id = tag[START.len()..].split('"').next().unwrap_or_default();
        match blurs.get(id) {
            Some(region) if tag[..end].contains("userSpaceOnUse") => out.push_str(&format!(
                "{START}{id}\" filterUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" \
                 height=\"{}\">",
                region.x(),
                region.y(),
                region.width(),
                region.height()
            )),
            _ => out.push_str(&tag[..end]),
        }
        rest = &tag[end..];
    }
    out.push_str(rest);
    out
}
