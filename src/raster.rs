//! Draws egui's triangles in ordinary memory. A graphics driver would do the
//! same for some 60 MB of RAM, which is too much for a window this simple.

use egui::{
    ClippedPrimitive, Color32, ImageData, Rect, TextureId,
    epaint::{ColorImage, ImageDelta, Mesh, Primitive, Vertex},
    pos2,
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
}

impl Renderer {
    pub fn update_texture(&mut self, id: TextureId, delta: ImageDelta) {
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

    pub fn draw(&self, canvas: &mut Canvas<'_>, primitives: &[ClippedPrimitive], scale: f32) {
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in primitives
        {
            let clip = Clip::new(*clip_rect, scale, canvas);
            // Nothing in this app uses the other kinds.
            if let Primitive::Mesh(mesh) = primitive
                && let Some(texture) = self.textures.get(&mesh.texture_id)
            {
                draw_mesh(canvas, mesh, texture, &clip, scale);
            }
        }
    }
}

struct Clip {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Clip {
    fn new(rect: Rect, scale: f32, canvas: &Canvas<'_>) -> Self {
        let pixel = |v: f32, max: usize| (v * scale).round().clamp(0.0, max as f32) as i32;
        Self {
            left: pixel(rect.min.x, canvas.width),
            top: pixel(rect.min.y, canvas.height),
            right: pixel(rect.max.x, canvas.width),
            bottom: pixel(rect.max.y, canvas.height),
        }
    }
}

fn draw_mesh(canvas: &mut Canvas<'_>, mesh: &Mesh, texture: &ColorImage, clip: &Clip, scale: f32) {
    let size = [texture.width() as f32, texture.height() as f32];
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let corners = triangle.map(|i| {
            let Vertex { pos, uv, color } = mesh.vertices[i as usize];
            Vertex {
                pos: pos2(pos.x * scale, pos.y * scale),
                uv: pos2(uv.x * size[0], uv.y * size[1]),
                color,
            }
        });
        draw_triangle(canvas, corners, texture, clip);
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

fn draw_triangle(canvas: &mut Canvas<'_>, v: [Vertex; 3], texture: &ColorImage, clip: &Clip) {
    let [a, b, c] = v.map(|v| v.pos);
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

    let top = first_center(a.y.min(b.y).min(c.y)).max(clip.top);
    let bottom = first_center(a.y.max(b.y).max(c.y)).min(clip.bottom);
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
    pub struct Software(Renderer);

    impl TestRenderer for Software {
        fn handle_delta(&mut self, delta: &mut egui::TexturesDelta) {
            for (id, changes) in delta.set.drain() {
                for change in changes {
                    self.0.update_texture(id, change);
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
            let mut pixels = vec![0; width * height];
            let mut canvas = Canvas {
                pixels: &mut pixels,
                width,
                height,
            };
            let primitives = ctx.tessellate(output.shapes.clone(), scale);
            self.0.draw(&mut canvas, &primitives, scale);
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
        renderer.draw(&mut canvas, &[primitive], 1.0);
        for (i, pixel) in pixels.iter().enumerate() {
            let (x, y) = (i % 50, i / 50);
            let inside = (3..40).contains(&x) && (2..25).contains(&y);
            assert_eq!(*pixel, if inside { 0x640000 } else { 0 }, "at {x}, {y}");
        }
    }
}
