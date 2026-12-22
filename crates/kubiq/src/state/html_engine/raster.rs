//! What the picture of a page costs to turn into pixels.
//!
//! GPUI rasterises the SVG with `resvg`, on a thread that nothing can stop. An engine can write a
//! small SVG that takes a minute there, or that uses all the memory. So this module reads the tree
//! that `resvg` reads, makes the blurs as small as they can be, and refuses what is still too much.
//! It also refuses a picture that names something outside itself.

use std::collections::{HashMap, HashSet};

use usvg::roxmltree::Document;
use usvg::{Group, Node, Paint, Rect, Transform};

use crate::state::diagrams::no_files;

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

/// The most area of the tiles of backgrounds that repeat. `resvg` draws each tile whole, for each
/// shape that it fills, also where it is larger than the page.
const TILES_MAX: f32 = 8_000_000.0;

/// The most area that is painted, each pixel counted once for each shape on it and for each stop of
/// a gradient. An engine writes 64 stops for a gradient of two colours, and `resvg` searches them for
/// each pixel.
const PAINTED_MAX: f32 = 200_000_000.0;

/// The most pixels of images, each image counted at each use. `resvg` decodes it again each time.
const DECODED_MAX: f32 = 64_000_000.0;

/// The deepest nesting of elements, and of groups with those of tiles, masks and clips. The parser
/// and `resvg` recurse, and an overflow of the stack ends the process. A debug build overflows 2 MB
/// at about 150. A page of the deepest nesting is at 101.
const DEPTH_MAX: usize = 110;

/// The most parts, with the parts of each tile, mask and clip counted at each use.
const PARTS_MAX: usize = 200_000;

const TOO_MUCH: &str = "the page has too many or too large shadows, filters, layers, gradients, \
                        images, dots or repeated backgrounds. Draw a simpler one";

/// The same picture with small blurs, or an error where it costs too much.
pub(super) fn settle(svg: String) -> Result<String, String> {
    let broken = || "the HTML engine drew a picture that does not open".to_string();
    if kubiq_draw::xml::depth(&svg).map_err(|_| broken())? > DEPTH_MAX {
        return Err(TOO_MUCH.to_string());
    }
    let document = Document::parse(&svg).map_err(|_| broken())?;
    if let Some(address) = outside(&document) {
        let address: String = address.chars().take(40).collect();
        return Err(format!("the page names \"{address}\", which is outside it"));
    }
    let options = usvg::Options {
        image_href_resolver: no_files(),
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&document, &options).map_err(|_| broken())?;
    let (width, height) = (tree.size().width(), tree.size().height());
    // `resvg` cuts a layer two canvases away on each side.
    let canvas = around(width, height).ok_or("the page is empty, so there is no picture")?;
    let mut cost = Cost {
        narrowed: document
            .descendants()
            .filter(|node| node.attribute("filterUnits") == Some("userSpaceOnUse"))
            .filter_map(|node| node.attribute("id"))
            .collect(),
        ..Default::default()
    };
    if cost.group(
        tree.root(),
        &Canvas {
            rect: canvas,
            scale: (1.0, 1.0),
        },
        0.0,
    ) {
        Ok(narrow(&svg, &cost.blurs))
    } else {
        Err(TOO_MUCH.to_string())
    }
}

/// The first address in the picture that is not a part of it. The rasteriser reads a file for such
/// a one.
fn outside<'a>(document: &'a Document) -> Option<&'a str> {
    document
        .descendants()
        .flat_map(|node| node.attributes())
        .filter(|attribute| attribute.name() == "href")
        .map(|attribute| attribute.value())
        .find(|value| {
            !["#", "data:image/png;base64,", "data:image/jpeg;base64,"]
                .iter()
                .any(|inside| value.starts_with(inside))
        })
}

/// What `resvg` keeps of a layer: the canvas, and two of them on each side.
fn around(width: f32, height: f32) -> Option<Rect> {
    Rect::from_xywh(-2.0 * width, -2.0 * height, 5.0 * width, 5.0 * height)
}

/// What a group is drawn on: the page, or one tile of a background.
#[derive(Clone, Copy)]
struct Canvas {
    /// The part that gets pixels, in the units of the group.
    rect: Rect,
    /// The CSS pixels for one unit.
    scale: (f32, f32),
}

impl Canvas {
    /// The area of the part of `rect` that gets pixels.
    fn area(&self, rect: Rect) -> f32 {
        rect.intersect(&self.rect).map_or(0.0, |seen| {
            seen.width() * seen.height() * self.scale.0 * self.scale.1
        })
    }
}

#[derive(Default)]
struct Cost<'a> {
    /// The filters whose region [`narrow`] can write. Another one keeps its own.
    narrowed: HashSet<&'a str>,
    /// The region that each blur of a shadow needs, by the id of its filter.
    blurs: HashMap<String, Rect>,
    filtered: f32,
    layers: f32,
    dashes: f32,
    tiles: f32,
    painted: f32,
    decoded: f32,
    parts: usize,
    /// How many groups are open, with those of tiles, masks and clips.
    depth: usize,
}

impl Cost<'_> {
    /// Add one group, inside layers of `open` area. `false` is a cost over a limit.
    fn group(&mut self, group: &Group, canvas: &Canvas, open: f32) -> bool {
        self.depth += 1;
        let fits = self.depth <= DEPTH_MAX && self.inside(group, canvas, open);
        self.depth -= 1;
        fits
    }

    fn inside(&mut self, group: &Group, canvas: &Canvas, open: f32) -> bool {
        let mut open = open;
        if group.should_isolate() {
            let layer = canvas.area(group.abs_layer_bounding_box().to_rect());
            self.layers += layer;
            open += layer;
        }
        for filter in group.filters() {
            let mut region = filter.rect().to_rect();
            if let [primitive] = filter.primitives()
                && let usvg::filter::Kind::GaussianBlur(blur) = primitive.kind()
                && self.narrowed.contains(filter.id())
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
                .unwrap_or(canvas.rect);
            self.filtered += canvas.area(on_page) * filter.primitives().len() as f32;
        }
        self.filtered <= FILTERED_MAX
            && self.layers <= LAYERS_MAX
            && open <= OPEN_MAX
            && self.cuts(group, canvas, open)
            && group.children().iter().all(|node| {
                self.parts += 1;
                self.parts <= PARTS_MAX
                    && match node {
                        Node::Group(group) => self.group(group, canvas, open),
                        Node::Path(path) => self.dashes(path) && self.paints(path, canvas, open),
                        Node::Image(image) => {
                            self.decoded += image.size().width() * image.size().height();
                            self.decoded <= DECODED_MAX
                        }
                        // The engine writes text as outlines, and nothing measures a font here.
                        Node::Text(_) => false,
                    }
            })
    }

    /// Add the masks and the clips of a group. Each one is drawn as a layer of its own.
    fn cuts(&mut self, group: &Group, canvas: &Canvas, open: f32) -> bool {
        let layer = canvas.area(group.abs_layer_bounding_box().to_rect());
        let masks = std::iter::successors(group.mask(), |mask| mask.mask());
        let clips = std::iter::successors(group.clip_path(), |clip| clip.clip_path());
        masks
            .map(|mask| mask.root())
            .chain(clips.map(|clip| clip.root()))
            .all(|root| {
                self.layers += layer;
                self.parts += 1;
                self.parts <= PARTS_MAX && self.group(root, canvas, open + layer)
            })
    }

    /// Add what fills a path and its outline, and the tiles in it.
    fn paints(&mut self, path: &usvg::Path, canvas: &Canvas, open: f32) -> bool {
        let fill = path.fill().map(|fill| fill.paint());
        let stroke = path.stroke().map(|stroke| stroke.paint());
        let area = canvas.area(path.abs_stroke_bounding_box());
        fill.into_iter().chain(stroke).all(|paint| {
            let stops = match paint {
                Paint::Color(_) | Paint::Pattern(_) => 1,
                Paint::LinearGradient(gradient) => gradient.stops().len(),
                Paint::RadialGradient(gradient) => gradient.stops().len(),
            };
            self.painted += area * stops as f32;
            if self.painted > PAINTED_MAX {
                return false;
            }
            let Paint::Pattern(pattern) = paint else {
                return true;
            };
            let (across, down) = canvas.scale;
            let scale = Transform::from_scale(across, down)
                .pre_concat(path.abs_transform())
                .pre_concat(pattern.transform())
                .get_scale();
            let (width, height) = (pattern.rect().width(), pattern.rect().height());
            let tile = width * scale.0 * height * scale.1;
            self.tiles += tile;
            // A value that is not a number is over the limit too.
            self.tiles <= TILES_MAX
                && around(width, height).is_some_and(|rect| {
                    self.group(pattern.root(), &Canvas { rect, scale }, open + tile)
                })
        })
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
