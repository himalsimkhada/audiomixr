//! Draws egui's triangles in ordinary memory. A graphics driver would do the
//! same for some 60 MB of RAM, which is too much for a window this simple.

use egui::{
    ClippedPrimitive, Color32, ImageData, Rect, TextureId,
    epaint::{ColorImage, ImageDelta, Mesh, Primitive, Vertex},
    pos2, vec2,
};
use std::{collections::HashMap, sync::Arc};

/// Pixels are 0x00RRGGBB, row by row.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
}

#[derive(Default)]
pub struct Renderer {
    textures: HashMap<TextureId, ColorImage>,
    /// What the last picture was made of, to find what has changed since.
    last: Vec<ClippedPrimitive>,
    last_scale: f32,
    textures_changed: bool,
}

/// With more separate changes than this, some are drawn together.
const MAX_AREAS: usize = 32;

impl Renderer {
    pub fn update_texture(&mut self, id: TextureId, delta: ImageDelta) {
        self.textures_changed = true;
        let ImageData::Color(image) = delta.image;
        let Some([x, y]) = delta.pos else {
            self.textures.insert(id, Arc::unwrap_or_clone(image));
            return;
        };
        let Some(texture) = self.textures.get_mut(&id) else {
            return;
        };
        let (width, [w, h]) = (texture.width(), image.resolution());
        for row in 0..h {
            let start = (y + row) * width + x;
            texture.pixels_mut()[start..start + w]
                .copy_from_slice(&image.pixels()[row * w..(row + 1) * w]);
        }
    }

    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.remove(&id);
    }

    /// Draws a picture. If the canvas still holds the last one, only the parts
    /// that differ are drawn. Returns the areas that were drawn.
    pub fn draw(
        &mut self,
        canvas: &mut Canvas<'_>,
        primitives: Vec<ClippedPrimitive>,
        scale: f32,
        holds_last: bool,
    ) -> Vec<Area> {
        let whole = Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(canvas.width as f32, canvas.height as f32) / scale,
        );
        let comparable = holds_last && !self.textures_changed && self.last_scale == scale;
        let areas = if comparable {
            changed_areas(&self.last, &primitives, 1.0 / scale)
        } else {
            vec![whole]
        };
        let areas: Vec<Area> = areas
            .into_iter()
            .map(|area| Area::new(area, scale, canvas))
            .filter(|area| !area.is_empty())
            .collect();
        for area in &areas {
            for y in area.top..area.bottom {
                let row = y as usize * canvas.width;
                canvas.pixels[row + area.left as usize..row + area.right as usize].fill(0);
            }
        }
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in &primitives
        {
            let clip = Area::new(*clip_rect, scale, canvas);
            let clips: Vec<Area> = areas
                .iter()
                .map(|area| clip.and(area))
                .filter(|clip| !clip.is_empty())
                .collect();
            // Nothing in this app uses the other kinds of primitive.
            if !clips.is_empty()
                && let Primitive::Mesh(mesh) = primitive
                && let Some(texture) = self.textures.get(&mesh.texture_id)
            {
                draw_mesh(canvas, mesh, texture, &clips, scale);
            }
        }
        self.last = primitives;
        self.last_scale = scale;
        self.textures_changed = false;
        areas
    }
}

/// Where two pictures differ. Shapes are drawn in order, so what comes before
/// and after the changes looks the same if it is the same.
fn changed_areas(old: &[ClippedPrimitive], new: &[ClippedPrimitive], pixel: f32) -> Vec<Rect> {
    let mut changes = Changes {
        areas: Vec::new(),
        pixel,
    };
    // Something may have appeared or gone, such as a box being dragged.
    let alike = |a: &ClippedPrimitive, b: &ClippedPrimitive| match (&a.primitive, &b.primitive) {
        (Primitive::Mesh(m), Primitive::Mesh(n)) => {
            a.clip_rect == b.clip_rect && m.texture_id == n.texture_id
        }
        _ => false,
    };
    let (start, end) = same_ends(old, new, alike);
    let (old_end, new_end) = (old.len() - end, new.len() - end);
    for primitive in old[start..old_end].iter().chain(&new[start..new_end]) {
        if let Primitive::Mesh(mesh) = &primitive.primitive {
            for corners in triangles(mesh) {
                changes.add(corners, primitive.clip_rect);
            }
        }
    }
    let first = old[..start].iter().zip(&new[..start]);
    for (old, new) in first.chain(old[old_end..].iter().zip(&new[new_end..])) {
        if let (Primitive::Mesh(a), Primitive::Mesh(b)) = (&old.primitive, &new.primitive) {
            changes.compare(a, b, new.clip_rect);
        }
    }
    changes.areas
}

/// How many are the same at the start and at the end of two lists.
fn same_ends<T>(old: &[T], new: &[T], same: impl Fn(&T, &T) -> bool) -> (usize, usize) {
    let start = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    let rest = old[start..].iter().rev().zip(new[start..].iter().rev());
    (start, rest.take_while(|(a, b)| same(a, b)).count())
}

fn triangles(mesh: &Mesh) -> impl Iterator<Item = [Vertex; 3]> {
    let triangles = mesh.indices.as_chunks::<3>().0.iter();
    triangles.map(|triangle| triangle.map(|i| mesh.vertices[i as usize]))
}

struct Changes {
    /// They do not overlap.
    areas: Vec<Rect>,
    pixel: f32,
}

impl Changes {
    fn compare(&mut self, old: &Mesh, new: &Mesh, clip: Rect) {
        if old.indices == new.indices && old.vertices.len() == new.vertices.len() {
            if old.vertices == new.vertices {
                return;
            }
            for (a, b) in triangles(old).zip(triangles(new)) {
                if a != b {
                    self.add(a, clip);
                    self.add(b, clip);
                }
            }
            return;
        }
        let (old, new): (Vec<_>, Vec<_>) = (triangles(old).collect(), triangles(new).collect());
        let (start, end) = same_ends(&old, &new, |a, b| a == b);
        let changed = old[start..old.len() - end].iter();
        for corners in changed.chain(&new[start..new.len() - end]) {
            self.add(*corners, clip);
        }
    }

    fn add(&mut self, corners: [Vertex; 3], clip: Rect) {
        let mut area = Rect::NOTHING;
        for corner in corners {
            area.extend_with(corner.pos);
        }
        let mut area = area.expand(self.pixel).intersect(clip);
        if !area.is_positive() {
            return;
        }
        loop {
            // Join what is close together, such as the parts of one shape.
            let near = |a: &Rect| a.expand(4.0).intersects(area);
            let mut join = self.areas.iter().position(near);
            if join.is_none() && self.areas.len() == MAX_AREAS {
                let growth = |a: &Rect| a.union(area).area() - a.area();
                let least = |(_, a): &(usize, &Rect), (_, b): &(usize, &Rect)| {
                    growth(a).total_cmp(&growth(b))
                };
                join = self.areas.iter().enumerate().min_by(least).map(|(i, _)| i);
            }
            let Some(i) = join else {
                break;
            };
            area = area.union(self.areas.swap_remove(i));
        }
        self.areas.push(area);
    }
}

/// In pixels, with `right` and `bottom` just outside.
#[derive(Clone, Copy)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    fn new(rect: Rect, scale: f32, canvas: &Canvas<'_>) -> Self {
        let pixel = |v: f32, max: usize| (v * scale).round().clamp(0.0, max as f32) as i32;
        Self {
            left: pixel(rect.min.x, canvas.width),
            top: pixel(rect.min.y, canvas.height),
            right: pixel(rect.max.x, canvas.width),
            bottom: pixel(rect.max.y, canvas.height),
        }
    }

    fn and(self, other: &Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

/// The clips must not overlap. Going through the mesh once for all of them
/// matters: it is far bigger than the few shapes that usually change.
fn draw_mesh(
    canvas: &mut Canvas<'_>,
    mesh: &Mesh,
    texture: &ColorImage,
    clips: &[Area],
    scale: f32,
) {
    let mut all = clips[0];
    for clip in clips {
        all.left = all.left.min(clip.left);
        all.top = all.top.min(clip.top);
        all.right = all.right.max(clip.right);
        all.bottom = all.bottom.max(clip.bottom);
    }
    // A pixel to spare, for rounding.
    let (left, right) = (
        (all.left - 1) as f32 / scale,
        (all.right + 1) as f32 / scale,
    );
    let (top, bottom) = (
        (all.top - 1) as f32 / scale,
        (all.bottom + 1) as f32 / scale,
    );
    let size = [texture.width() as f32, texture.height() as f32];
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|i| mesh.vertices[i as usize].pos);
        if a.y.max(b.y).max(c.y) < top
            || a.y.min(b.y).min(c.y) > bottom
            || a.x.max(b.x).max(c.x) < left
            || a.x.min(b.x).min(c.x) > right
        {
            continue;
        }
        let corners = triangle.map(|i| {
            let Vertex { pos, uv, color } = mesh.vertices[i as usize];
            Vertex {
                pos: pos2(pos.x * scale, pos.y * scale),
                uv: pos2(uv.x * size[0], uv.y * size[1]),
                color,
            }
        });
        for clip in clips {
            draw_triangle(canvas, corners, texture, clip);
        }
    }
}

/// First pixel whose centre is at or after `v`. Triangles sharing an edge
/// agree on it, so there are no gaps and no pixel is drawn twice.
fn first_center(v: f32) -> i32 {
    (v - 0.5).ceil() as i32
}

/// A value that changes evenly across the triangle.
struct Slope {
    start: f32,
    dx: f32,
    dy: f32,
}

fn draw_triangle(canvas: &mut Canvas<'_>, v: [Vertex; 3], texture: &ColorImage, clip: &Area) {
    let [a, b, c] = v.map(|v| v.pos);
    let top = first_center(a.y.min(b.y).min(c.y)).max(clip.top);
    let bottom = first_center(a.y.max(b.y).max(c.y)).min(clip.bottom);
    let outside = first_center(a.x.min(b.x).min(c.x)) >= clip.right
        || first_center(a.x.max(b.x).max(c.x)) <= clip.left;
    if top >= bottom || outside {
        return;
    }
    let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    if !area.is_normal() {
        return;
    }
    let slope = |[va, vb, vc]: [f32; 3]| Slope {
        start: va,
        dx: ((vb - va) * (c.y - a.y) - (vc - va) * (b.y - a.y)) / area,
        dy: ((vc - va) * (b.x - a.x) - (vb - va) * (c.x - a.x)) / area,
    };
    let same_color = v[0].color == v[1].color && v[0].color == v[2].color;
    let same_texel = v[0].uv == v[1].uv && v[0].uv == v[2].uv;
    let colors: [Slope; 4] =
        std::array::from_fn(|i| slope(v.map(|v| f32::from(v.color.to_array()[i]))));
    let (u, w) = (slope(v.map(|v| v.uv.x)), slope(v.map(|v| v.uv.y)));
    let color0 = v[0].color.to_array().map(f32::from);
    let texel0 = sample(texture, v[0].uv.x, v[0].uv.y);

    for y in top..bottom {
        let center = y as f32 + 0.5;
        let (mut from, mut to) = (f32::INFINITY, f32::NEG_INFINITY);
        for (p, q) in [(a, b), (b, c), (c, a)] {
            // Same end first whichever triangle asks, for identical rounding.
            let (p, q) = if (p.y, p.x) <= (q.y, q.x) {
                (p, q)
            } else {
                (q, p)
            };
            if p.y <= center && center < q.y {
                let x = p.x + (center - p.y) * (q.x - p.x) / (q.y - p.y);
                from = from.min(x);
                to = to.max(x);
            }
        }
        if from >= to {
            continue;
        }
        let left = first_center(from).max(clip.left);
        let right = first_center(to).min(clip.right);
        if left >= right {
            continue;
        }
        let row = y as usize * canvas.width;
        let span = &mut canvas.pixels[row + left as usize..row + right as usize];

        if same_color && same_texel {
            fill(span, multiply(color0, texel0));
            continue;
        }
        let dy = center - a.y;
        for (i, pixel) in span.iter_mut().enumerate() {
            let dx = (left + i as i32) as f32 + 0.5 - a.x;
            let at = |s: &Slope| s.start + s.dx * dx + s.dy * dy;
            let texel = if same_texel {
                texel0
            } else {
                sample(texture, at(&u), at(&w))
            };
            let color = if same_color {
                color0
            } else {
                colors.each_ref().map(at)
            };
            *pixel = blend(*pixel, multiply(color, texel));
        }
    }
}

fn fill(span: &mut [u32], color: Color32) {
    if color.a() == 255 {
        span.fill(blend(0, color));
    } else if color != Color32::TRANSPARENT {
        for pixel in span {
            *pixel = blend(*pixel, color);
        }
    }
}

fn multiply(color: [f32; 4], texel: [f32; 4]) -> Color32 {
    // `as u8` keeps the result within 0 to 255.
    let [r, g, b, a] = std::array::from_fn(|i| (color[i] * texel[i] / 255.0 + 0.5) as u8);
    Color32::from_rgba_premultiplied(r, g, b, a)
}

/// Smooth lookup; `u` and `v` count in texels.
fn sample(texture: &ColorImage, u: f32, v: f32) -> [f32; 4] {
    let (width, height) = (texture.width(), texture.height());
    let u = (u - 0.5).clamp(0.0, (width - 1) as f32);
    let v = (v - 0.5).clamp(0.0, (height - 1) as f32);
    let (x, y) = (u as usize, v as usize);
    let (fx, fy) = (u - x as f32, v - y as f32);
    let texel = |x: usize, y: usize| {
        let (x, y) = (x.min(width - 1), y.min(height - 1));
        texture.pixels()[y * width + x].to_array().map(f32::from)
    };
    let first = texel(x, y);
    if fx < 0.004 && fy < 0.004 {
        return first; // text lines up with pixels, so this is the usual case
    }
    let (right, below, both) = (texel(x + 1, y), texel(x, y + 1), texel(x + 1, y + 1));
    std::array::from_fn(|i| {
        let upper = first[i] + (right[i] - first[i]) * fx;
        let lower = below[i] + (both[i] - below[i]) * fx;
        upper + (lower - upper) * fy
    })
}

/// Puts a colour over a pixel. egui's colours are already multiplied by alpha.
fn blend(under: u32, over: Color32) -> u32 {
    let [r, g, b, a] = over.to_array().map(u32::from);
    let mix = |shift: u32, over: u32| {
        let under = (under >> shift) & 0xff;
        (over + (under * (255 - a) + 127) / 255).min(255) << shift
    };
    mix(16, r) | mix(8, g) | mix(0, b)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use egui_kittest::TestRenderer;

    /// Lets the window tests draw with this renderer.
    #[derive(Default)]
    pub struct Software {
        renderer: Renderer,
        /// The last picture, as the window keeps it.
        pixels: Vec<u32>,
    }

    thread_local! {
        /// Pixels gone over for the last picture.
        pub static DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    impl TestRenderer for Software {
        fn handle_delta(&mut self, delta: &mut egui::TexturesDelta) {
            for (id, changes) in delta.set.drain() {
                for change in changes {
                    self.renderer.update_texture(id, change);
                }
            }
        }

        fn render(
            &mut self,
            ctx: &egui::Context,
            output: &egui::FullOutput,
        ) -> Result<image::RgbaImage, String> {
            let scale = output.pixels_per_point;
            let size = ctx.content_rect().size() * scale;
            let (width, height) = (size.x.round() as usize, size.y.round() as usize);
            let holds_last = self.pixels.len() == width * height;
            self.pixels.resize(width * height, 0);
            let mut draw = |pixels: &mut [u32], holds_last| {
                let primitives = ctx.tessellate(output.shapes.clone(), scale);
                let mut canvas = Canvas {
                    pixels,
                    width,
                    height,
                };
                self.renderer
                    .draw(&mut canvas, primitives, scale, holds_last)
            };
            let areas = draw(&mut self.pixels, holds_last);
            let size = |a: &Area| ((a.right - a.left) * (a.bottom - a.top)) as usize;
            DRAWN.set(areas.iter().map(size).sum());
            for (i, a) in areas.iter().enumerate() {
                assert!(areas[..i].iter().all(|b| a.and(b).is_empty()), "overlap");
            }
            // Drawing only the changes must give the very same picture.
            let mut pixels = vec![0; width * height];
            draw(&mut pixels, false);
            assert!(pixels == self.pixels, "leftovers from the last picture");
            let bytes = pixels
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255])
                .collect();
            image::RgbaImage::from_raw(width as u32, height as u32, bytes)
                .ok_or_else(|| "wrong size".into())
        }
    }

    #[test]
    fn see_through_colors_mix() {
        let half_white = Color32::from_rgba_premultiplied(128, 128, 128, 128);
        assert_eq!(blend(0x000000, half_white), 0x808080);
        assert_eq!(blend(0xffffff, half_white), 0xffffff);
        assert_eq!(blend(0x123456, Color32::TRANSPARENT), 0x123456);
        assert_eq!(blend(0x123456, Color32::RED), 0xff0000);
    }

    /// A rectangle of two see-through triangles has no visible seam and
    /// covers exactly its own pixels.
    #[test]
    fn triangles_meet_without_a_seam() {
        let mut renderer = Renderer::default();
        let white = ColorImage::filled([1, 1], Color32::WHITE);
        let delta = ImageDelta::full(white, egui::TextureOptions::LINEAR);
        renderer.update_texture(TextureId::default(), delta);
        let mut mesh = Mesh::default();
        let rect = Rect::from_min_max(pos2(3.0, 2.0), pos2(40.0, 31.0));
        mesh.add_colored_rect(rect, Color32::from_rgba_premultiplied(100, 0, 0, 100));
        let primitive = ClippedPrimitive {
            clip_rect: Rect::from_min_max(pos2(0.0, 0.0), pos2(50.0, 25.0)),
            primitive: Primitive::Mesh(mesh),
        };
        let mut pixels = vec![0; 50 * 40];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 50,
            height: 40,
        };
        renderer.draw(&mut canvas, vec![primitive], 1.0, false);
        for (i, pixel) in pixels.iter().enumerate() {
            let (x, y) = (i % 50, i / 50);
            let inside = (3..40).contains(&x) && (2..25).contains(&y);
            assert_eq!(*pixel, if inside { 0x640000 } else { 0 }, "at {x}, {y}");
        }
    }
}
