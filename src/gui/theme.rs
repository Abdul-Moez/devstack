//! Shared color, spacing and typography for the window and custom widgets.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Margin, Response,
    RichText, Sense, Shadow, Stroke, StrokeKind, TextStyle, Theme, Ui, Vec2,
};

// ------------------------------------------------------------------ palette
// Each frame uses the host window's palette, including custom-painted widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    dark: bool,
    compact: bool,
    accent: u8,
}
thread_local! {static ACTIVE: std::cell::Cell<Appearance> = const { std::cell::Cell::new(Appearance{ dark:true,compact:false,accent:0 }) };}
pub fn compact() -> bool {
    ACTIVE.get().compact
}
pub fn configure(ctx: &egui::Context, app: &crate::core::App) {
    let dark = match app.settings.str("appearance.theme").as_str() {
        "light" => false,
        "dark" => true,
        _ => ctx.system_theme() != Some(Theme::Light),
    };
    let a = Appearance {
        dark,
        compact: app.settings.str("appearance.density") == "compact",
        accent: match app.settings.str("appearance.accent").as_str() {
            "blue" => 1,
            "teal" => 2,
            _ => 0,
        },
    };
    if ACTIVE.get() != a
        || ctx.style().visuals.dark_mode != dark
        || ctx.data(|d| d.get_temp::<Appearance>(egui::Id::new("appearance"))) != Some(a)
    {
        ACTIVE.set(a);
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("appearance"), a));
        ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
        let animate = crate::winutil::animations_enabled();
        ctx.style_mut_of(if dark { Theme::Dark } else { Theme::Light }, |s| style(s, animate));
    }
}
pub fn canvas() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(18, 17, 16)
    } else {
        Color32::from_rgb(245, 246, 249)
    }
}
pub fn surface() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(26, 25, 23)
    } else {
        Color32::from_rgb(255, 255, 255)
    }
}
pub fn raised() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(35, 33, 31)
    } else {
        Color32::from_rgb(235, 238, 244)
    }
}
pub fn hover() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(43, 41, 39)
    } else {
        Color32::from_rgb(225, 230, 237)
    }
}
pub fn pressed() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(52, 49, 46)
    } else {
        Color32::from_rgb(215, 220, 230)
    }
}
pub fn line() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(46, 44, 41)
    } else {
        Color32::from_rgb(214, 219, 228)
    }
}
pub fn line_strong() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(74, 71, 67)
    } else {
        Color32::from_rgb(163, 173, 190)
    }
}
pub fn text() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(239, 236, 232)
    } else {
        Color32::from_rgb(24, 31, 46)
    }
}
pub fn text_2() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(181, 176, 169)
    } else {
        Color32::from_rgb(64, 77, 99)
    }
}
pub fn text_3() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(140, 135, 127)
    } else {
        Color32::from_rgb(83, 96, 115)
    }
}
pub fn signal() -> Color32 {
    if ACTIVE.get().dark {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(121, 185, 255),
            2 => Color32::from_rgb(65, 211, 188),
            _ => Color32::from_rgb(255, 138, 61),
        }
    } else {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(24, 90, 183),
            2 => Color32::from_rgb(2, 110, 100),
            _ => Color32::from_rgb(177, 63, 9),
        }
    }
}
pub fn signal_hi() -> Color32 {
    if ACTIVE.get().dark {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(158, 205, 255),
            2 => Color32::from_rgb(119, 228, 214),
            _ => Color32::from_rgb(255, 160, 99),
        }
    } else {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(21, 76, 161),
            2 => Color32::from_rgb(0, 90, 82),
            _ => Color32::from_rgb(153, 53, 4),
        }
    }
}
pub fn signal_down() -> Color32 {
    if ACTIVE.get().dark {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(90, 158, 239),
            2 => Color32::from_rgb(44, 180, 160),
            _ => Color32::from_rgb(230, 118, 44),
        }
    } else {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(13, 61, 136),
            2 => Color32::from_rgb(1, 71, 65),
            _ => Color32::from_rgb(130, 43, 0),
        }
    }
}
pub fn on_signal() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(31, 14, 2)
    } else {
        Color32::from_rgb(255, 255, 255)
    }
}
pub fn signal_wash() -> Color32 {
    if ACTIVE.get().dark {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(25, 46, 69),
            2 => Color32::from_rgb(19, 58, 52),
            _ => Color32::from_rgb(56, 40, 28),
        }
    } else {
        match ACTIVE.get().accent {
            1 => Color32::from_rgb(224, 237, 255),
            2 => Color32::from_rgb(212, 245, 240),
            _ => Color32::from_rgb(255, 233, 214),
        }
    }
}
pub fn led_on() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(74, 222, 128)
    } else {
        Color32::from_rgb(14, 115, 69)
    }
}
pub fn led_warn() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(245, 197, 66)
    } else {
        Color32::from_rgb(142, 84, 3)
    }
}
pub fn led_err() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(248, 113, 113)
    } else {
        Color32::from_rgb(177, 31, 43)
    }
}
pub fn err_wash() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(41, 27, 26)
    } else {
        Color32::from_rgb(255, 236, 237)
    }
}
pub fn shadow() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_black_alpha(220)
    } else {
        Color32::from_black_alpha(70)
    }
}
pub fn backdrop() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_black_alpha(170)
    } else {
        Color32::from_black_alpha(105)
    }
}
pub fn led_dark() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(46, 44, 41)
    } else {
        Color32::from_rgb(185, 193, 204)
    }
}
pub fn run_wash() -> Color32 {
    if ACTIVE.get().dark {
        Color32::from_rgb(28, 44, 32)
    } else {
        Color32::from_rgb(217, 245, 229)
    }
}

/// Segoe Fluent Icons / Segoe MDL2 Assets code points (same in both fonts).
pub mod icon {
    pub const HOME: char = '\u{E80F}';
    pub const GLOBE: char = '\u{E774}';
    pub const ADD: char = '\u{E710}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const CODE: char = '\u{E943}';
    pub const DATABASE: char = '\u{EE94}';
    pub const TOOLS: char = '\u{E90F}';
    pub const LIST: char = '\u{E8FD}';
    pub const SETTINGS: char = '\u{E713}';
    pub const PLAY: char = '\u{E768}';
    pub const STOP: char = '\u{E71A}';
    pub const REFRESH: char = '\u{E72C}';
    pub const OPEN: char = '\u{E8A7}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const TERMINAL: char = '\u{E756}';
    pub const MAIL: char = '\u{E715}';
    pub const SHARE: char = '\u{E72D}';
    pub const COPY: char = '\u{E8C8}';
    pub const CHECK: char = '\u{E73E}';
    pub const WARNING: char = '\u{E7BA}';
    pub const EDIT: char = '\u{E70F}';
    pub const LOCK: char = '\u{E72E}';
    pub const DIAGNOSTIC: char = '\u{E9D9}';
    pub const CLOSE: char = '\u{E711}';
    pub const BACK: char = '\u{E72B}';
}

static ICONS: AtomicBool = AtomicBool::new(false);

pub fn icons_available() -> bool {
    ICONS.load(Ordering::Relaxed)
}

// ------------------------------------------------------------------ type roles
/// Page title 22, section 15, detail title 18, row titles 14: all Semibold.
pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

/// Body, buttons and nav 14, small text 12.5.
pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Data only: versions, ports, paths, logs.
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub const SMALL: f32 = 12.5;

// ------------------------------------------------------------------ setup
fn load_font(fonts: &mut FontDefinitions, dir: &std::path::Path, name: &str, files: &[&str]) -> bool {
    for f in files {
        if let Ok(bytes) = std::fs::read(dir.join(f)) {
            fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
            return true;
        }
    }
    false
}

/// Load the available system fonts once.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = crate::winutil::windows_dir().join("Fonts");
    let has_ui = load_font(&mut fonts, &dir, "ui", &["segoeui.ttf"]);
    let has_strong = load_font(&mut fonts, &dir, "strong", &["seguisb.ttf"]);
    let has_mono = load_font(&mut fonts, &dir, "mono", &["CascadiaMono.ttf", "consola.ttf"]);
    let has_icons = load_font(&mut fonts, &dir, "icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    if has_ui {
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui".into());
    }
    if has_mono {
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "mono".into());
    }
    let proportional = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, present) in [("strong", has_strong), ("icons", has_icons)] {
        let mut list = if present { vec![family.to_string()] } else { vec![] };
        list.extend(proportional.iter().cloned());
        fonts.families.insert(FontFamily::Name(family.into()), list);
    }
    ICONS.store(has_icons, Ordering::Relaxed);
    ctx.set_fonts(fonts);
}

fn style(s: &mut egui::Style, animate: bool) {
    use egui::style::{ScrollStyle, WidgetVisuals};
    let widget = |bg: Color32, border: Color32, fg: Color32| WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0_f32, border),
        corner_radius: CornerRadius::same(7),
        fg_stroke: Stroke::new(1.0_f32, fg),
        expansion: 0.0,
    };
    let v = &mut s.visuals;
    v.dark_mode = ACTIVE.get().dark;
    v.panel_fill = self::canvas();
    v.window_fill = self::surface();
    v.window_stroke = Stroke::new(1.0_f32, self::line_strong());
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow { offset: [0, 16], blur: 40, spread: 0, color: Color32::from_black_alpha(200) };
    v.popup_shadow = Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(180) };
    v.extreme_bg_color = self::surface(); // text fields
    v.faint_bg_color = self::surface();
    v.code_bg_color = self::raised();
    v.hyperlink_color = self::text();
    v.warn_fg_color = self::led_warn();
    v.error_fg_color = self::led_err();
    v.selection.bg_fill = self::signal().gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0_f32, self::signal());
    v.text_cursor.stroke = Stroke::new(2.0_f32, self::signal());
    v.striped = false;
    v.widgets.noninteractive = widget(self::surface(), self::line(), self::text_2());
    v.widgets.inactive = widget(self::surface(), self::line_strong(), self::text());
    v.widgets.hovered = widget(self::hover(), self::text_3(), self::text());
    v.widgets.active = widget(self::pressed(), self::signal(), self::text());
    v.widgets.open = widget(self::raised(), self::line_strong(), self::text());

    s.spacing.item_spacing = egui::vec2(8.0, if compact() { 5.0 } else { 8.0 });
    s.spacing.button_padding = egui::vec2(12.0, 6.0);
    s.spacing.interact_size = egui::vec2(36.0, 32.0);
    s.spacing.window_margin = Margin::same(24);
    s.spacing.menu_margin = Margin::same(6);
    s.spacing.combo_height = 320.0;
    s.spacing.scroll = ScrollStyle::thin();
    s.interaction.selectable_labels = false;
    s.animation_time = if animate { 0.15 } else { 0.0 };
    s.text_styles = [
        (TextStyle::Heading, strong(22.0)),
        (TextStyle::Body, body(14.0)),
        (TextStyle::Button, body(14.0)),
        (TextStyle::Small, body(SMALL)),
        (TextStyle::Monospace, mono(SMALL)),
    ]
    .into();
}

// ------------------------------------------------------------------ buttons
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Signal fill: the one main action on screen.
    Primary,
    /// Raised fill with a border.
    Secondary,
    /// No fill until hovered.
    Ghost,
    /// Red text and border: an action that moves or removes something.
    Danger,
}

/// A 32 px button with an optional icon.
pub fn button(ui: &mut Ui, kind: Kind, glyph: Option<char>, label: &str, enabled: bool) -> Response {
    button_h(ui, kind, glyph, label, enabled, 32.0)
}

/// A 28 px button, for rows.
pub fn button_sm(ui: &mut Ui, kind: Kind, glyph: Option<char>, label: &str, enabled: bool) -> Response {
    button_h(ui, kind, glyph, label, enabled, 28.0)
}

fn button_h(ui: &mut Ui, kind: Kind, glyph: Option<char>, label: &str, enabled: bool, h: f32) -> Response {
    let size = if h < 30.0 { 13.0 } else { 14.0 };
    let fg = match (kind, enabled) {
        (_, false) => self::text_3(),
        (Kind::Primary, true) => self::on_signal(),
        (Kind::Danger, true) => self::led_err(),
        (Kind::Ghost, true) => self::text_2(),
        _ => self::text(),
    };
    let icon_fg = match kind {
        Kind::Primary | Kind::Danger => fg,
        _ if enabled => self::text_2(),
        _ => fg,
    };
    let font = if kind == Kind::Primary { strong(size) } else { body(size) };
    let text = (!label.is_empty()).then(|| ui.painter().layout_no_wrap(label.to_owned(), font, fg));
    let glyph = glyph
        .filter(|_| icons_available())
        .map(|g| ui.painter().layout_no_wrap(g.to_string(), icon_font(size - 1.0), icon_fg));
    let pad = if text.is_some() {
        if h < 30.0 {
            10.0
        } else {
            13.0
        }
    } else {
        8.0
    };
    let gap = if text.is_some() && glyph.is_some() { 7.0 } else { 0.0 };
    let width =
        pad * 2.0 + gap + glyph.as_ref().map_or(0.0, |g| g.size().x) + text.as_ref().map_or(0.0, |t| t.size().x);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width.max(h), h), sense);
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let down = enabled && resp.is_pointer_button_down_on();
        let (fill, stroke) = match kind {
            Kind::Primary if !enabled => (self::raised(), Stroke::new(1.0_f32, self::line())),
            Kind::Primary => (
                if down {
                    self::signal_down()
                } else if hovered {
                    self::signal_hi()
                } else {
                    self::signal()
                },
                Stroke::NONE,
            ),
            Kind::Secondary => (
                if down {
                    self::pressed()
                } else if hovered {
                    self::hover()
                } else {
                    self::raised()
                },
                Stroke::new(1.0_f32, if enabled { self::line_strong() } else { self::line() }),
            ),
            Kind::Ghost => (
                if down {
                    self::pressed()
                } else if hovered {
                    self::raised()
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::NONE,
            ),
            Kind::Danger => (
                if hovered { self::err_wash() } else { Color32::TRANSPARENT },
                Stroke::new(1.0_f32, if enabled { self::led_err().gamma_multiply(0.45) } else { self::line() }),
            ),
        };
        let painter = ui.painter();
        painter.rect(rect, 7, fill, stroke, StrokeKind::Inside);
        if resp.has_focus() {
            painter.rect_stroke(rect.expand(2.0), 9, Stroke::new(2.0_f32, self::signal()), StrokeKind::Outside);
        }
        let mut x = rect.left() + pad;
        if let Some(g) = glyph {
            let w = g.size().x;
            painter.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, icon_fg);
            x += w + gap;
        }
        if let Some(t) = text {
            painter.galley(egui::pos2(x, rect.center().y - t.size().y / 2.0), t, fg);
        }
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// An on/off switch, 36 x 20. `clicked()` means the user flipped it. The only animated widget.
pub fn toggle(ui: &mut Ui, on: bool, enabled: bool) -> Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(36.0, 20.0), if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        // On is a light track with a dark knob: clear at a glance without spending Signal.
        let t = ui.ctx().animate_bool(resp.id, on);
        let track = self::surface().lerp_to_gamma(self::text(), t);
        let border = if !enabled {
            self::line()
        } else if on {
            self::text()
        } else if resp.hovered() {
            self::text_3()
        } else {
            self::line_strong()
        };
        let painter = ui.painter();
        painter.rect(
            rect,
            10,
            if enabled { track } else { self::surface() },
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
        let knob = if !enabled {
            self::line_strong()
        } else if on {
            self::canvas()
        } else {
            self::text_3()
        };
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, ""));
        painter.circle_filled(egui::pos2(x, rect.center().y), 7.0, knob);
        if resp.has_focus() {
            painter.rect_stroke(rect.expand(2.0), 12, Stroke::new(2.0_f32, self::signal()), StrokeKind::Outside);
        }
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

// ------------------------------------------------------------------ status
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Light {
    On,
    Warn,
    Err,
    Off,
}

/// A status light: a 9 px dot; lit ones carry a soft halo, unlit ones are a dark lens.
pub fn light(ui: &mut Ui, light: Light) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
    paint_light(ui, rect.center(), light);
    resp
}

pub fn paint_light(ui: &Ui, c: egui::Pos2, light: Light) {
    let p = ui.painter();
    let col = match light {
        Light::On => self::led_on(),
        Light::Warn => self::led_warn(),
        Light::Err => self::led_err(),
        Light::Off => {
            p.circle_filled(c, 4.5, self::led_dark());
            p.circle_stroke(c, 4.5, Stroke::new(1.0_f32, self::line_strong()));
            return;
        }
    };
    p.circle_filled(c, 7.5, col.gamma_multiply(0.16));
    p.circle_filled(c, 4.5, col);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    /// Green: only for things that are running (a live tunnel counts).
    Run,
}

/// A small label: "HTTPS", "In use", "Shared".
pub fn tag(ui: &mut Ui, text: &str, tone: Tone) -> Response {
    let (fg, bg) = match tone {
        Tone::Neutral => (self::text_2(), self::raised()),
        Tone::Run => (self::led_on(), self::run_wash()),
    };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), body(12.0), fg);
    let size = egui::vec2(galley.size().x + 14.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 5, bg);
    p.galley(rect.center() - galley.size() / 2.0, galley, fg);
    resp
}

/// A tag painted by hand inside a row, right-aligned at `right` (vertically centred on it).
/// Returns its width.
pub fn paint_tag(ui: &Ui, right: egui::Pos2, text: &str, tone: Tone) -> f32 {
    let (fg, bg) = match tone {
        Tone::Neutral => (self::text_2(), self::raised()),
        Tone::Run => (self::led_on(), self::run_wash()),
    };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), body(12.0), fg);
    let w = galley.size().x + 14.0;
    let rect = egui::Rect::from_min_size(egui::pos2(right.x - w, right.y - 10.0), egui::vec2(w, 20.0));
    ui.painter().rect_filled(rect, 5, bg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
    w
}

/// Background of a clickable list row: selected rows on the Signal wash, hovered on self::raised().
pub fn paint_row_bg(ui: &Ui, rect: egui::Rect, selected: bool, hovered: bool) {
    if selected {
        ui.painter().rect_filled(rect, 0, self::signal_wash());
    } else if hovered {
        ui.painter().rect_filled(rect, 0, self::raised());
    }
}

/// An explanation box (the "What is this?" text).
pub fn note_box() -> egui::Frame {
    egui::Frame::new().fill(self::raised()).corner_radius(8).inner_margin(Margin::symmetric(16, 12))
}

/// An on/off chip (PHP extensions): on = a lit outline and an orange check mark.
pub fn chip(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> Response {
    let fg = if !enabled {
        self::text_3()
    } else if on {
        self::text()
    } else {
        self::text_2()
    };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), mono(SMALL), fg);
    let check = (on && icons_available())
        .then(|| ui.painter().layout_no_wrap(icon::CHECK.to_string(), icon_font(10.0), self::signal()));
    let extra = check.as_ref().map_or(0.0, |c| c.size().x + 6.0);
    let size = egui::vec2(galley.size().x + extra + 20.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hovered = enabled && resp.hovered();
    let (fill, stroke) = if on {
        (self::raised(), Stroke::new(1.0_f32, if hovered { self::text_2() } else { self::text_3() }))
    } else {
        (if hovered { self::raised() } else { Color32::TRANSPARENT }, Stroke::new(1.0_f32, self::line_strong()))
    };
    let p = ui.painter();
    p.rect(rect, 6, fill, stroke, StrokeKind::Inside);
    let mut x = rect.left() + 10.0;
    if let Some(c) = check {
        let w = c.size().x;
        p.galley(egui::pos2(x, rect.center().y - c.size().y / 2.0), c, self::signal());
        x += w + 6.0;
    }
    p.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, label));
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), 8, Stroke::new(2.0_f32, self::signal()), StrokeKind::Outside);
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

// ------------------------------------------------------------------ navigation
/// One page in the sidebar: 34 px, an optional count on the right, the icon orange when
/// selected.
pub fn nav_item(ui: &mut Ui, glyph: char, label: &str, count: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if selected || hovered {
        p.rect_filled(rect, 7, self::raised());
    }
    let fg = if selected || hovered { self::text() } else { self::text_2() };
    let mut x = rect.left() + 10.0;
    if icons_available() {
        let g = p.layout_no_wrap(
            glyph.to_string(),
            icon_font(15.0),
            if selected { self::signal() } else { self::text_3() },
        );
        p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
        x += 28.0;
    }
    p.text(
        egui::pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        if selected { strong(14.0) } else { body(14.0) },
        fg,
    );
    if !count.is_empty() {
        p.text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            count,
            body(12.0),
            self::text_2(),
        );
    }
    if resp.has_focus() {
        p.rect_stroke(rect, 7, Stroke::new(2.0_f32, self::signal()), StrokeKind::Inside);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A shortcut at the foot of the sidebar ("localhost", "Terminal", ...): 30 px, 13 px text.
pub fn quick_item(ui: &mut Ui, glyph: char, label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if hovered {
        p.rect_filled(rect, 7, self::raised());
    }
    let fg = if hovered { self::text() } else { self::text_2() };
    let mut x = rect.left() + 10.0;
    if icons_available() {
        let g = p.layout_no_wrap(glyph.to_string(), icon_font(14.0), self::text_3());
        p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
        x += 28.0;
    }
    p.text(egui::pos2(x, rect.center().y), Align2::LEFT_CENTER, label, body(13.0), fg);
    if resp.has_focus() {
        p.rect_stroke(rect, 7, Stroke::new(2.0_f32, self::signal()), StrokeKind::Inside);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A selectable row in a side list (Install's tools), with an optional count.
pub fn list_item(ui: &mut Ui, label: &str, count: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if selected || hovered {
        p.rect_filled(rect, 7, self::raised());
    }
    let fg = if selected || hovered { self::text() } else { self::text_2() };
    p.text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        if selected { strong(14.0) } else { body(14.0) },
        fg,
    );
    if !count.is_empty() {
        p.text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            count,
            body(12.0),
            self::text_2(),
        );
    }
    if resp.has_focus() {
        p.rect_stroke(rect, 7, Stroke::new(2.0_f32, self::signal()), StrokeKind::Inside);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Mutually exclusive options; returns the index clicked.
pub fn segmented(ui: &mut Ui, options: &[&str], selected: usize, enabled: bool) -> Option<usize> {
    let mut clicked = None;
    let widths: Vec<f32> = options
        .iter()
        .enumerate()
        .map(|(i, o)| {
            ui.painter()
                .layout_no_wrap((*o).to_owned(), if i == selected { strong(13.0) } else { body(13.0) }, self::text())
                .size()
                .x
                + 24.0
        })
        .collect();
    let gap = 2.0;
    let inner = egui::vec2(widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1)) as f32, 26.0);
    egui::Frame::new()
        .fill(self::surface())
        .stroke(Stroke::new(1.0_f32, self::line_strong()))
        .corner_radius(8)
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            // Exactly as wide as the options, always left to right (also inside a right-aligned area).
            ui.allocate_ui_with_layout(inner, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                for (i, opt) in options.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(widths[i], 26.0),
                        if enabled { Sense::click() } else { Sense::hover() },
                    );
                    let on = i == selected;
                    let p = ui.painter();
                    if on {
                        p.rect(rect, 6, self::hover(), Stroke::new(1.0_f32, self::line_strong()), StrokeKind::Inside);
                    } else if enabled && resp.hovered() {
                        p.rect_filled(rect, 6, self::raised());
                    }
                    let color = if on {
                        self::text()
                    } else if enabled {
                        self::text_2()
                    } else {
                        self::text_3()
                    };
                    p.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        *opt,
                        if on { strong(13.0) } else { body(13.0) },
                        color,
                    );
                    if resp.has_focus() {
                        p.rect_stroke(rect, 6, Stroke::new(2.0_f32, self::signal()), StrokeKind::Inside);
                    }
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, on, *opt)
                    });
                    if enabled && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
                        clicked = Some(i);
                    }
                }
            });
        });
    clicked
}

/// Text tabs on a hairline, an orange line under the selected one (Settings).
pub fn tabs(ui: &mut Ui, labels: &[&str], selected: usize) -> Option<usize> {
    let mut clicked = None;
    let top = ui.cursor().min;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 20.0;
        for (i, l) in labels.iter().enumerate() {
            let on = i == selected;
            let galley =
                ui.painter().layout_no_wrap((*l).to_owned(), if on { strong(14.0) } else { body(14.0) }, self::text());
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x, 30.0), Sense::click());
            let color = if on || resp.hovered() { self::text() } else { self::text_2() };
            ui.painter().galley(egui::pos2(rect.left(), rect.top() + 2.0), galley, color);
            if on {
                ui.painter().hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(2.0_f32, self::signal()));
            }
            if resp.has_focus() {
                ui.painter().rect_stroke(
                    rect.expand(2.0),
                    4,
                    Stroke::new(2.0_f32, self::signal()),
                    StrokeKind::Outside,
                );
            }
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, *l));
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
                clicked = Some(i);
            }
        }
    });
    let w = ui.available_width();
    let y = ui.cursor().min.y - ui.spacing().item_spacing.y;
    ui.painter().hline(top.x..=top.x + w, y, Stroke::new(1.0_f32, self::line()));
    ui.add_space(8.0);
    clicked
}

// ------------------------------------------------------------------ layout
/// Left content and right-aligned controls on one row. The controls are laid out first and
/// the left side gets the width that remains, so long text wraps (or is cut short) instead of
/// pushing the row wider than the window, which is what `egui::Sides` does.
pub fn sides(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let height = ui.spacing().interact_size.y;
    let gap = ui.spacing().item_spacing.x * 2.0;
    let mut top = ui.available_rect_before_wrap();
    top.max.y = top.min.y + height;
    let mut right_ui =
        ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::right_to_left(egui::Align::Center)));
    right(&mut right_ui);
    let right_rect = right_ui.min_rect();
    let left_end = if right_rect.width() > 0.0 { right_rect.min.x - gap } else { top.max.x };
    let mut left_max = top;
    left_max.max.x = left_end.max(top.min.x + 120.0);
    let mut left_ui = ui
        .new_child(egui::UiBuilder::new().max_rect(left_max).layout(egui::Layout::left_to_right(egui::Align::Center)));
    left(&mut left_ui);
    let used = left_ui.min_rect().union(right_rect);
    ui.advance_cursor_after_rect(used);
}

/// Page title and one line of context, with actions on the right.
pub fn page_header(ui: &mut Ui, title: &str, lead: &str, actions: impl FnOnce(&mut Ui)) {
    sides(
        ui,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(title).font(strong(22.0)).color(self::text()));
                if !lead.is_empty() {
                    ui.add(egui::Label::new(RichText::new(lead).color(self::text_2())).truncate()).on_hover_text(lead);
                }
            });
        },
        actions,
    );
    ui.add_space(20.0);
}

/// A section heading inside a page.
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(24.0);
    ui.label(RichText::new(title).font(strong(15.0)).color(self::text()));
    ui.add_space(4.0);
}

/// The one surface that groups rows. Rows bring their own padding; never a sheet in a sheet.
pub fn sheet() -> egui::Frame {
    egui::Frame::new().fill(self::surface()).stroke(Stroke::new(1.0_f32, self::line())).corner_radius(10)
}

/// A hairline across the full width (between rows of a sheet).
pub fn hairline(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0_f32, self::line()));
    ui.add_space(1.0);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    Ok,
    Warn,
    Bad,
}

impl Msg {
    pub fn color(self) -> Color32 {
        match self {
            Msg::Ok => self::text_2(),
            Msg::Warn => self::led_warn(),
            Msg::Bad => self::led_err(),
        }
    }
}

/// One row of a sheet: title, an optional description and an optional inline message on the
/// left; controls on the right. Padding 16 x 11, at least 54 px high.
pub fn set_row(ui: &mut Ui, title: &str, desc: &str, msg: Option<(Msg, &str)>, control: impl FnOnce(&mut Ui)) {
    row_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height(32.0);
        sides(
            ui,
            |ui| {
                if desc.is_empty() && msg.is_none() {
                    // A title alone sits level with the control.
                    ui.label(RichText::new(title).font(strong(14.0)).color(self::text()));
                    return;
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).font(strong(14.0)).color(self::text()));
                    if !desc.is_empty() {
                        ui.label(RichText::new(desc).size(SMALL).color(self::text_2()));
                    }
                    if let Some((kind, text)) = msg {
                        ui.label(RichText::new(text).size(SMALL).color(kind.color()));
                    }
                });
            },
            control,
        );
    });
}

/// The padding of a sheet row, for rows drawn by hand.
pub fn row_frame() -> egui::Frame {
    egui::Frame::new().inner_margin(Margin::symmetric(16, if compact() { 5 } else { 11 }))
}

/// A problem banner: icon, title, one line of detail, buttons on the right.
pub fn banner(ui: &mut Ui, title: &str, detail: &str, buttons: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(self::err_wash())
        .stroke(Stroke::new(1.0_f32, self::led_err().gamma_multiply(0.4)))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            sides(
                ui,
                |ui| {
                    if icons_available() {
                        ui.label(RichText::new(icon::WARNING.to_string()).font(icon_font(16.0)).color(self::led_err()));
                        ui.add_space(4.0);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(title).font(strong(14.0)).color(self::text()));
                        if !detail.is_empty() {
                            ui.label(RichText::new(detail).size(SMALL).color(self::text_2()));
                        }
                    });
                },
                buttons,
            );
        });
    ui.add_space(12.0);
}

/// A centred message for a page or sheet with nothing to show yet.
pub fn empty_state(ui: &mut Ui, title: &str, text: &str, buttons: impl FnOnce(&mut Ui)) {
    ui.add_space(36.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(title).font(strong(16.0)).color(self::text()));
        ui.add_space(4.0);
        ui.set_max_width(460.0);
        ui.label(RichText::new(text).color(self::text_2()));
        ui.add_space(14.0);
        buttons(ui);
    });
    ui.add_space(36.0);
}

/// Buttons centred on one row (inside `empty_state`).
pub fn centered_row(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    ui.horizontal(|ui| {
        ui.add_space(((avail - width) / 2.0).max(0.0));
        add(ui);
    });
}

/// A bar at the bottom of the window: text on the left, buttons on the right (unsaved changes).
pub fn save_bar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(self::raised())
        .stroke(Stroke::new(1.0_f32, self::line_strong()))
        .inner_margin(Margin::symmetric(24, 10))
}

/// A single-line text field, 32 px high. Red border when `invalid`.
pub fn field(ui: &mut Ui, text: &mut String, width: f32, hint: &str, invalid: bool, data: bool) -> Response {
    let font = if data { mono(13.0) } else { body(14.0) };
    let mut edit = egui::TextEdit::singleline(text)
        .desired_width(width)
        .margin(Margin::symmetric(10, 7))
        .font(font)
        .hint_text(hint);
    if invalid {
        edit = edit.text_color(self::text());
    }
    let resp = ui.add(edit);
    if invalid {
        ui.painter().rect_stroke(resp.rect, 7, Stroke::new(1.0_f32, self::led_err()), StrokeKind::Inside);
    }
    resp
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(self::text_2())
}

pub fn faint(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(self::text_3())
}

pub fn small(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).size(SMALL).color(color)
}

/// Text that behaves like a link: underlined in a quiet colour, orange on hover.
pub fn link(ui: &mut Ui, text: impl Into<String>, size: f32) -> Response {
    let resp =
        ui.add(egui::Label::new(RichText::new(text.into()).size(size).color(self::text())).sense(Sense::click()));
    let r = resp.rect;
    ui.painter().hline(
        r.x_range(),
        r.bottom() - 1.0,
        Stroke::new(1.0_f32, if resp.hovered() { self::signal() } else { self::line_strong() }),
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Width-limited column used by row layouts.
/// Text cut to one line of at most `max_w` px with "…" (a version folder or port list in a
/// table column). The full text shows on hover when it was cut.
pub fn cut_text(ui: &mut Ui, text: &str, font: FontId, color: Color32, max_w: f32) -> Response {
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(10.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let cut =
        galley.rows.first().is_some_and(|r| r.ends_with_newline) || galley.size().x >= max_w - 1.0 && text.len() > 3;
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    if cut {
        resp.on_hover_text(text)
    } else {
        resp
    }
}

/// Its content keeps 10 px clear of the next column (long text is cut there).
pub fn cell<R>(ui: &mut Ui, width: f32, height: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let r =
        ui.allocate_ui_with_layout(Vec2::new(width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(Vec2::new(width, height));
            ui.set_max_width((width - 10.0).max(10.0));
            ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
            add(ui)
        });
    r.inner
}
