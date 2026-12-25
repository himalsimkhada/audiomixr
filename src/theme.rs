//! Colours, fonts and the window icon.

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, IconData,
    Painter, Pos2, Rect, Shape, Stroke, TextStyle, Theme, Visuals, vec2,
};
use egui::{FallbackRequest, FontInsert, FontProvider, epaint::text::VariationCoords};
use std::sync::{Arc, OnceLock};

pub const WINDOW: Color32 = Color32::from_rgb(15, 17, 21);
pub const CARD: Color32 = Color32::from_rgb(24, 27, 34);
pub const CHIP: Color32 = Color32::from_rgb(35, 39, 49);
pub const CHIP_HOVER: Color32 = Color32::from_rgb(45, 50, 63);
pub const BORDER: Color32 = Color32::from_rgb(43, 48, 60);
pub const TEXT: Color32 = Color32::from_rgb(234, 236, 242);
pub const MUTED_TEXT: Color32 = Color32::from_rgb(154, 162, 178);
pub const WARNING: Color32 = Color32::from_rgb(245, 180, 80);

const CHANNELS: [Color32; crate::model::MAX_CHANNELS] = [
    Color32::from_rgb(255, 122, 92),
    Color32::from_rgb(86, 169, 255),
    Color32::from_rgb(190, 140, 255),
    Color32::from_rgb(72, 207, 160),
    Color32::from_rgb(247, 200, 80),
    Color32::from_rgb(255, 128, 180),
    Color32::from_rgb(80, 210, 225),
    Color32::from_rgb(170, 215, 90),
];

/// The Default channel.
pub const DEFAULT: Color32 = Color32::from_rgb(150, 165, 190);

pub fn channel(index: usize) -> Color32 {
    CHANNELS[index % CHANNELS.len()]
}

/// Draws a channel's symbol: gamepad, speech bubble, play button, sliders,
/// music note, headphones, screen or microphone.
/// `cut` is the colour behind it, used for the holes.
pub fn paint_symbol(painter: &Painter, center: Pos2, index: usize, cut: Color32) {
    let color = channel(index);
    let at = |x: f32, y: f32| center + vec2(x, y);
    let block = |x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color32| {
        painter.rect_filled(Rect::from_center_size(at(x, y), vec2(w, h)), radius, color);
    };
    let shape = |points: Vec<Pos2>| {
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    match index % CHANNELS.len() {
        0 => {
            block(0.0, 0.0, 19.0, 12.0, 6.0, color);
            block(-4.5, 0.0, 6.0, 2.0, 0.0, cut);
            block(-4.5, 0.0, 2.0, 6.0, 0.0, cut);
            painter.circle_filled(at(3.5, 1.5), 1.3, cut);
            painter.circle_filled(at(6.0, -1.5), 1.3, cut);
        }
        1 => {
            block(0.0, -1.5, 17.0, 12.0, 4.0, color);
            shape(vec![at(-5.0, 3.5), at(1.0, 3.5), at(-5.0, 8.5)]);
            for x in [-4.0, 0.0, 4.0] {
                painter.circle_filled(at(x, -1.5), 1.2, cut);
            }
        }
        2 => {
            painter.circle_filled(center, 9.0, color);
            painter.add(Shape::convex_polygon(
                vec![at(-2.5, -4.2), at(4.5, 0.0), at(-2.5, 4.2)],
                cut,
                Stroke::NONE,
            ));
        }
        3 => {
            for (y, knob) in [(-5.5, 3.0), (0.0, -3.5), (5.5, 1.0)] {
                block(0.0, y, 17.0, 2.0, 1.0, color);
                painter.circle_filled(at(knob, y), 2.8, color);
            }
        }
        4 => {
            for x in [-4.5, 4.5] {
                painter.circle_filled(at(x, 5.5), 3.2, color);
                block(x + 2.2, -1.0, 2.0, 13.0, 0.0, color);
            }
            block(2.2, -6.5, 11.0, 3.5, 0.0, color);
        }
        5 => {
            painter.circle_filled(at(0.0, 0.5), 8.5, color);
            painter.circle_filled(at(0.0, 0.5), 6.3, cut);
            block(0.0, 6.0, 20.0, 8.0, 0.0, cut);
            for x in [-7.0, 7.0] {
                block(x, 4.0, 5.0, 8.0, 2.0, color);
            }
        }
        6 => {
            block(0.0, -2.0, 19.0, 13.0, 2.5, color);
            block(0.0, -2.0, 14.5, 8.5, 1.0, cut);
            block(0.0, 5.5, 3.0, 3.0, 0.0, color);
            block(0.0, 7.5, 10.0, 2.0, 1.0, color);
        }
        _ => {
            block(0.0, 0.5, 13.0, 11.0, 6.0, color);
            block(0.0, -1.0, 9.0, 13.0, 4.5, cut);
            block(0.0, -4.0, 13.0, 7.0, 0.0, cut);
            block(0.0, -2.5, 6.0, 12.0, 3.0, color);
            block(0.0, 7.0, 2.0, 4.0, 0.0, color);
            block(0.0, 8.5, 8.0, 2.0, 1.0, color);
        }
    }
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// Must run before the first frame, because `bold` is registered here.
pub fn apply(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.add_font_provider(Arc::new(SystemFonts::default()));
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|style| {
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(12.0));
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(10.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.slider_rail_height = 6.0;

        let mut v = Visuals::dark();
        v.panel_fill = WINDOW;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.extreme_bg_color = WINDOW;
        v.override_text_color = Some(TEXT);
        v.slider_trailing_fill = true;
        for (widget, fill) in [
            (&mut v.widgets.inactive, CHIP),
            (&mut v.widgets.hovered, CHIP_HOVER),
            (&mut v.widgets.active, CHIP_HOVER),
            (&mut v.widgets.open, CHIP_HOVER),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::NONE;
            widget.corner_radius = CornerRadius::same(8);
            widget.expansion = 0.0;
        }
        // Keep keyboard focus visible.
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, MUTED_TEXT);
        v.widgets.active.bg_stroke = Stroke::new(1.0, TEXT);
        style.visuals = v;
    });
}

/// Fonts for names in other scripts, such as Nepali or Japanese. Listing the
/// installed fonts takes memory, so that waits until one is needed.
#[derive(Default)]
struct SystemFonts(OnceLock<egui_system_font_provider::SystemFontProvider>);

impl FontProvider for SystemFonts {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        self.0.get_or_init(Default::default).font_for(request)
    }
}

/// Inter, which looks much like the font of macOS. One file has every weight.
/// egui's own fonts fill in what it lacks.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let weights = [
        (FontFamily::Proportional, "Inter", 400.0),
        (FontFamily::Name("bold".into()), "Inter bold", 600.0),
    ];
    for (family, name, weight) in weights {
        let mut data = FontData::from_static(include_bytes!("../assets/Inter.ttf"));
        data.tweak.coords = VariationCoords::new([(b"wght", weight)]);
        fonts.font_data.insert(name.into(), Arc::new(data));
        let mut names = vec![name.to_owned()];
        names.extend(fallback.iter().cloned());
        fonts.families.insert(family, names);
    }
    fonts
}

/// Heights of the bars in the icon, which is 64 high.
pub const ICON_BARS: [f32; 4] = [30.0, 54.0, 40.0, 22.0];

/// Four rounded bars in the channel colours.
pub fn window_icon() -> IconData {
    icon(64)
}

fn icon(size: usize) -> IconData {
    // Everything below is laid out for 64 by 64.
    let scale = 64.0 / size as f32;
    let mut rgba = vec![0; size * size * 4];
    for (i, height) in ICON_BARS.into_iter().enumerate() {
        let (x, radius) = (11.0 + 14.0 * i as f32, 5.0);
        let (top, bottom) = (32.0 - height / 2.0 + radius, 32.0 + height / 2.0 - radius);
        for (n, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (px, py) = (
                ((n % size) as f32 + 0.5) * scale,
                ((n / size) as f32 + 0.5) * scale,
            );
            let distance = (px - x).hypot(py - py.clamp(top, bottom));
            let alpha = ((radius - distance) / scale + 0.5).clamp(0.0, 1.0);
            if alpha > 0.0 {
                let [r, g, b, _] = channel(i).to_array();
                pixel.copy_from_slice(&[r, g, b, (alpha * 255.0) as u8]);
            }
        }
    }
    IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An .ico file: a list of sizes, then the pictures.
    fn ico() -> Vec<u8> {
        let sizes = [16, 20, 24, 32, 40, 48, 64, 256];
        let (mut list, mut pictures) = (vec![0, 0, 1, 0, sizes.len() as u8, 0], Vec::new());
        for size in sizes {
            let picture = if size == 256 {
                png(icon(size))
            } else {
                bitmap(icon(size))
            };
            let start = 6 + 16 * sizes.len() + pictures.len();
            // 256 is written as 0.
            list.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
            list.extend((picture.len() as u32).to_le_bytes());
            list.extend((start as u32).to_le_bytes());
            pictures.extend(picture);
        }
        list.extend(pictures);
        list
    }

    fn png(icon: IconData) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba)
            .unwrap()
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    /// Blue first, bottom row first, followed by an unused mask.
    fn bitmap(icon: IconData) -> Vec<u8> {
        let size = icon.width;
        let mut out = Vec::new();
        for field in [40, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            out.extend(field.to_le_bytes());
        }
        for row in icon.rgba.chunks(size as usize * 4).rev() {
            for pixel in row.as_chunks::<4>().0 {
                out.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        let mask_row = size.div_ceil(32) * 4;
        out.extend(vec![0; (mask_row * size) as usize]);
        out
    }

    /// The exe has the same icon as the window. After changing it, run the
    /// tests once with AUDIOMIXR_WRITE_ICON set.
    #[test]
    fn exe_icon_is_up_to_date() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icon.ico");
        if std::env::var_os("AUDIOMIXR_WRITE_ICON").is_some() {
            std::fs::write(path, ico()).unwrap();
        }
        assert!(
            std::fs::read(path).unwrap() == ico(),
            "icon.ico is outdated"
        );
    }
}
