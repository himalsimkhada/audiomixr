//! Colours, fonts and the window icon.

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, IconData,
    Painter, Pos2, Rect, Shape, Stroke, TextStyle, Theme, Visuals, vec2,
};
use egui::{FallbackRequest, FontInsert, FontProvider};
use std::sync::{Arc, OnceLock};

pub const WINDOW: Color32 = Color32::from_rgb(15, 17, 21);
pub const CARD: Color32 = Color32::from_rgb(24, 27, 34);
pub const CHIP: Color32 = Color32::from_rgb(35, 39, 49);
pub const CHIP_HOVER: Color32 = Color32::from_rgb(45, 50, 63);
pub const BORDER: Color32 = Color32::from_rgb(43, 48, 60);
pub const TEXT: Color32 = Color32::from_rgb(234, 236, 242);
pub const MUTED_TEXT: Color32 = Color32::from_rgb(154, 162, 178);
pub const WARNING: Color32 = Color32::from_rgb(245, 180, 80);

const CHANNELS: [Color32; 4] = [
    Color32::from_rgb(255, 122, 92),
    Color32::from_rgb(86, 169, 255),
    Color32::from_rgb(190, 140, 255),
    Color32::from_rgb(72, 207, 160),
];

pub fn channel(index: usize) -> Color32 {
    CHANNELS[index % CHANNELS.len()]
}

/// Draws a channel's symbol: gamepad, speech bubble, play button or sliders.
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
        _ => {
            for (y, knob) in [(-5.5, 3.0), (0.0, -3.5), (5.5, 1.0)] {
                block(0.0, y, 17.0, 2.0, 1.0, color);
                painter.circle_filled(at(knob, y), 2.8, color);
            }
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

/// Uses the Windows font when present, with egui's own as the fallback.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), fallback);
    let choices = [
        (FontFamily::Proportional, ["segoeui.ttf", "Arial.ttf"]),
        (
            FontFamily::Name("bold".into()),
            ["seguisb.ttf", "Arial Bold.ttf"],
        ),
    ];
    for (family, files) in choices {
        let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let paths = [
            format!(r"{windows}\Fonts\{}", files[0]),
            format!("/System/Library/Fonts/Supplemental/{}", files[1]),
        ];
        if let Some(data) = paths.iter().find_map(|path| std::fs::read(path).ok()) {
            fonts
                .font_data
                .insert(files[0].into(), Arc::new(FontData::from_owned(data)));
            fonts
                .families
                .get_mut(&family)
                .unwrap()
                .insert(0, files[0].into());
        }
    }
    fonts
}

/// Four rounded bars in the channel colours.
pub fn window_icon() -> IconData {
    const SIZE: usize = 64;
    let mut rgba = vec![0; SIZE * SIZE * 4];
    for (i, height) in [30.0_f32, 54.0, 40.0, 22.0].into_iter().enumerate() {
        let (x, radius) = (11.0 + 14.0 * i as f32, 5.0);
        let (top, bottom) = (32.0 - height / 2.0 + radius, 32.0 + height / 2.0 - radius);
        for (n, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (px, py) = ((n % SIZE) as f32 + 0.5, (n / SIZE) as f32 + 0.5);
            let distance = (px - x).hypot(py - py.clamp(top, bottom));
            let alpha = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if alpha > 0.0 {
                let [r, g, b, _] = channel(i).to_array();
                pixel.copy_from_slice(&[r, g, b, (alpha * 255.0) as u8]);
            }
        }
    }
    IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}
