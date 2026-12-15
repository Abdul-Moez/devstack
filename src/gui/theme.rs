//! The look. A warm near-black canvas with one surface level; Signal orange is spent only on
//! the main action and on selection, green only on "running". The status lights are the one
//! bold element; everything else stays quiet. One type family (Segoe UI, Semibold for titles),
//! Cascadia Mono or Consolas only for data (versions, ports, paths, logs), icons from Segoe
//! Fluent Icons. Other systems fall back to egui's built-in fonts and text-only buttons.
//!
//! Colours never appear outside this file: pages use the constants below.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Margin, Response, RichText,
    Sense, Shadow, Stroke, StrokeKind, TextStyle, Theme, Ui, Vec2,
};

// ------------------------------------------------------------------ palette
// Text contrast (WCAG): TEXT is 12:1 or more on every background; TEXT_2 6.6:1 or more;
// TEXT_3 only 4.0-4.5:1 on RAISED, HOVER and SIGNAL_WASH, so it is used on CANVAS and
// SURFACE only.
pub const CANVAS: Color32 = Color32::from_rgb(18, 17, 16); // page background
pub const SURFACE: Color32 = Color32::from_rgb(26, 25, 23); // sidebar, sheets, fields
pub const RAISED: Color32 = Color32::from_rgb(35, 33, 31); // buttons, selected nav, save bar
pub const HOVER: Color32 = Color32::from_rgb(43, 41, 39);
pub const PRESSED: Color32 = Color32::from_rgb(52, 49, 46);
pub const LINE: Color32 = Color32::from_rgb(46, 44, 41); // hairlines
pub const LINE_STRONG: Color32 = Color32::from_rgb(74, 71, 67); // control borders
pub const TEXT: Color32 = Color32::from_rgb(239, 236, 232);
pub const TEXT_2: Color32 = Color32::from_rgb(181, 176, 169); // secondary text
pub const TEXT_3: Color32 = Color32::from_rgb(140, 135, 127); // hints, column heads
pub const SIGNAL: Color32 = Color32::from_rgb(255, 138, 61); // primary action, selection
pub const SIGNAL_HI: Color32 = Color32::from_rgb(255, 160, 99);
pub const SIGNAL_DOWN: Color32 = Color32::from_rgb(230, 118, 44);
pub const ON_SIGNAL: Color32 = Color32::from_rgb(31, 14, 2); // text on Signal (8:1)
pub const SIGNAL_WASH: Color32 = Color32::from_rgb(56, 40, 28); // selected row
pub const LED_ON: Color32 = Color32::from_rgb(74, 222, 128); // running
pub const LED_WARN: Color32 = Color32::from_rgb(245, 197, 66); // degraded, cautions
pub const LED_ERR: Color32 = Color32::from_rgb(248, 113, 113); // errors
pub const ERR_WASH: Color32 = Color32::from_rgb(41, 27, 26); // error banner and row
pub const SHADOW: Color32 = Color32::from_black_alpha(220); // under a dialog
pub const BACKDROP: Color32 = Color32::from_black_alpha(170); // behind a dialog
const LED_DARK: Color32 = Color32::from_rgb(46, 44, 41); // an unlit light
const RUN_WASH: Color32 = Color32::from_rgb(28, 44, 32); // green tag background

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

/// Fonts, colours and spacing. Always dark, whatever the Windows theme. Runs once, before the
/// first frame.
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
    ctx.set_theme(egui::ThemePreference::Dark);
    let animate = crate::winutil::animations_enabled();
    ctx.style_mut_of(Theme::Dark, |s| style(s, animate));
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
    v.dark_mode = true;
    v.panel_fill = CANVAS;
    v.window_fill = SURFACE;
    v.window_stroke = Stroke::new(1.0_f32, LINE_STRONG);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow { offset: [0, 16], blur: 40, spread: 0, color: Color32::from_black_alpha(200) };
    v.popup_shadow = Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(180) };
    v.extreme_bg_color = SURFACE; // text fields
    v.faint_bg_color = SURFACE;
    v.code_bg_color = RAISED;
    v.hyperlink_color = TEXT;
    v.warn_fg_color = LED_WARN;
    v.error_fg_color = LED_ERR;
    v.selection.bg_fill = SIGNAL.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0_f32, SIGNAL);
    v.text_cursor.stroke = Stroke::new(2.0_f32, SIGNAL);
    v.striped = false;
    v.widgets.noninteractive = widget(SURFACE, LINE, TEXT_2);
    v.widgets.inactive = widget(SURFACE, LINE_STRONG, TEXT);
    v.widgets.hovered = widget(HOVER, TEXT_3, TEXT);
    v.widgets.active = widget(PRESSED, SIGNAL, TEXT);
    v.widgets.open = widget(RAISED, LINE_STRONG, TEXT);

    s.spacing.item_spacing = egui::vec2(8.0, 8.0);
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
        (_, false) => TEXT_3,
        (Kind::Primary, true) => ON_SIGNAL,
        (Kind::Danger, true) => LED_ERR,
        (Kind::Ghost, true) => TEXT_2,
        _ => TEXT,
    };
    let icon_fg = match kind {
        Kind::Primary | Kind::Danger => fg,
        _ if enabled => TEXT_2,
        _ => fg,
    };
    let font = if kind == Kind::Primary { strong(size) } else { body(size) };
    let text = (!label.is_empty()).then(|| ui.painter().layout_no_wrap(label.to_owned(), font, fg));
    let glyph = glyph.filter(|_| icons_available()).map(|g| ui.painter().layout_no_wrap(g.to_string(), icon_font(size - 1.0), icon_fg));
    let pad = if text.is_some() { if h < 30.0 { 10.0 } else { 13.0 } } else { 8.0 };
    let gap = if text.is_some() && glyph.is_some() { 7.0 } else { 0.0 };
    let width = pad * 2.0 + gap + glyph.as_ref().map_or(0.0, |g| g.size().x) + text.as_ref().map_or(0.0, |t| t.size().x);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width.max(h), h), sense);
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let down = enabled && resp.is_pointer_button_down_on();
        let (fill, stroke) = match kind {
            Kind::Primary if !enabled => (RAISED, Stroke::new(1.0_f32, LINE)),
            Kind::Primary => (if down { SIGNAL_DOWN } else if hovered { SIGNAL_HI } else { SIGNAL }, Stroke::NONE),
            Kind::Secondary => (
                if down { PRESSED } else if hovered { HOVER } else { RAISED },
                Stroke::new(1.0_f32, if enabled { LINE_STRONG } else { LINE }),
            ),
            Kind::Ghost => (if down { PRESSED } else if hovered { RAISED } else { Color32::TRANSPARENT }, Stroke::NONE),
            Kind::Danger => (
                if hovered { ERR_WASH } else { Color32::TRANSPARENT },
                Stroke::new(1.0_f32, if enabled { LED_ERR.gamma_multiply(0.45) } else { LINE }),
            ),
        };
        let painter = ui.painter();
        painter.rect(rect, 7, fill, stroke, StrokeKind::Inside);
        if resp.has_focus() {
            painter.rect_stroke(rect.expand(2.0), 9, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Outside);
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
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(36.0, 20.0), if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        // On is a light track with a dark knob: clear at a glance without spending Signal.
        let t = ui.ctx().animate_bool(resp.id, on);
        let track = SURFACE.lerp_to_gamma(TEXT, t);
        let border = if !enabled { LINE } else if on { TEXT } else if resp.hovered() { TEXT_3 } else { LINE_STRONG };
        let painter = ui.painter();
        painter.rect(rect, 10, if enabled { track } else { SURFACE }, Stroke::new(1.0_f32, border), StrokeKind::Inside);
        let x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
        let knob = if !enabled { LINE_STRONG } else if on { CANVAS } else { TEXT_3 };
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, ""));
        painter.circle_filled(egui::pos2(x, rect.center().y), 7.0, knob);
        if resp.has_focus() {
            painter.rect_stroke(rect.expand(2.0), 12, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Outside);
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
        Light::On => LED_ON,
        Light::Warn => LED_WARN,
        Light::Err => LED_ERR,
        Light::Off => {
            p.circle_filled(c, 4.5, LED_DARK);
            p.circle_stroke(c, 4.5, Stroke::new(1.0_f32, LINE_STRONG));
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
        Tone::Neutral => (TEXT_2, RAISED),
        Tone::Run => (LED_ON, RUN_WASH),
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
        Tone::Neutral => (TEXT_2, RAISED),
        Tone::Run => (LED_ON, RUN_WASH),
    };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), body(12.0), fg);
    let w = galley.size().x + 14.0;
    let rect = egui::Rect::from_min_size(egui::pos2(right.x - w, right.y - 10.0), egui::vec2(w, 20.0));
    ui.painter().rect_filled(rect, 5, bg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
    w
}

/// Background of a clickable list row: selected rows on the Signal wash, hovered on RAISED.
pub fn paint_row_bg(ui: &Ui, rect: egui::Rect, selected: bool, hovered: bool) {
    if selected {
        ui.painter().rect_filled(rect, 0, SIGNAL_WASH);
    } else if hovered {
        ui.painter().rect_filled(rect, 0, RAISED);
    }
}

/// An explanation box (the "What is this?" text).
pub fn note_box() -> egui::Frame {
    egui::Frame::new().fill(RAISED).corner_radius(8).inner_margin(Margin::symmetric(16, 12))
}

/// An on/off chip (PHP extensions): on = a lit outline and an orange check mark.
pub fn chip(ui: &mut Ui, label: &str, on: bool, enabled: bool) -> Response {
    let fg = if !enabled { TEXT_3 } else if on { TEXT } else { TEXT_2 };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), mono(SMALL), fg);
    let check = (on && icons_available()).then(|| ui.painter().layout_no_wrap(icon::CHECK.to_string(), icon_font(10.0), SIGNAL));
    let extra = check.as_ref().map_or(0.0, |c| c.size().x + 6.0);
    let size = egui::vec2(galley.size().x + extra + 20.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hovered = enabled && resp.hovered();
    let (fill, stroke) = if on {
        (RAISED, Stroke::new(1.0_f32, if hovered { TEXT_2 } else { TEXT_3 }))
    } else {
        (if hovered { RAISED } else { Color32::TRANSPARENT }, Stroke::new(1.0_f32, LINE_STRONG))
    };
    let p = ui.painter();
    p.rect(rect, 6, fill, stroke, StrokeKind::Inside);
    let mut x = rect.left() + 10.0;
    if let Some(c) = check {
        let w = c.size().x;
        p.galley(egui::pos2(x, rect.center().y - c.size().y / 2.0), c, SIGNAL);
        x += w + 6.0;
    }
    p.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, label));
    if resp.has_focus() {
        p.rect_stroke(rect.expand(2.0), 8, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Outside);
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
        p.rect_filled(rect, 7, RAISED);
    }
    let fg = if selected || hovered { TEXT } else { TEXT_2 };
    let mut x = rect.left() + 10.0;
    if icons_available() {
        let g = p.layout_no_wrap(glyph.to_string(), icon_font(15.0), if selected { SIGNAL } else { TEXT_3 });
        p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
        x += 28.0;
    }
    p.text(egui::pos2(x, rect.center().y), Align2::LEFT_CENTER, label, if selected { strong(14.0) } else { body(14.0) }, fg);
    if !count.is_empty() {
        p.text(egui::pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, count, body(12.0), TEXT_2);
    }
    if resp.has_focus() {
        p.rect_stroke(rect, 7, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Inside);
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
        p.rect_filled(rect, 7, RAISED);
    }
    let fg = if hovered { TEXT } else { TEXT_2 };
    let mut x = rect.left() + 10.0;
    if icons_available() {
        let g = p.layout_no_wrap(glyph.to_string(), icon_font(14.0), TEXT_3);
        p.galley(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
        x += 28.0;
    }
    p.text(egui::pos2(x, rect.center().y), Align2::LEFT_CENTER, label, body(13.0), fg);
    if resp.has_focus() {
        p.rect_stroke(rect, 7, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Inside);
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
        p.rect_filled(rect, 7, RAISED);
    }
    let fg = if selected || hovered { TEXT } else { TEXT_2 };
    p.text(egui::pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, label, if selected { strong(14.0) } else { body(14.0) }, fg);
    if !count.is_empty() {
        p.text(egui::pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, count, body(12.0), TEXT_2);
    }
    if resp.has_focus() {
        p.rect_stroke(rect, 7, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Inside);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Mutually exclusive options; returns the index clicked.
pub fn segmented(ui: &mut Ui, options: &[&str], selected: usize, enabled: bool) -> Option<usize> {
    let mut clicked = None;
    let widths: Vec<f32> = options
        .iter()
        .enumerate()
        .map(|(i, o)| ui.painter().layout_no_wrap((*o).to_owned(), if i == selected { strong(13.0) } else { body(13.0) }, TEXT).size().x + 24.0)
        .collect();
    let gap = 2.0;
    let inner = egui::vec2(widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1)) as f32, 26.0);
    egui::Frame::new().fill(SURFACE).stroke(Stroke::new(1.0_f32, LINE_STRONG)).corner_radius(8).inner_margin(Margin::same(2)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = gap;
        // Exactly as wide as the options, always left to right (also inside a right-aligned area).
        ui.allocate_ui_with_layout(inner, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            for (i, opt) in options.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(widths[i], 26.0), if enabled { Sense::click() } else { Sense::hover() });
                let on = i == selected;
                let p = ui.painter();
                if on {
                    p.rect(rect, 6, HOVER, Stroke::new(1.0_f32, LINE_STRONG), StrokeKind::Inside);
                } else if enabled && resp.hovered() {
                    p.rect_filled(rect, 6, RAISED);
                }
                let color = if on { TEXT } else if enabled { TEXT_2 } else { TEXT_3 };
                p.text(rect.center(), Align2::CENTER_CENTER, *opt, if on { strong(13.0) } else { body(13.0) }, color);
                if resp.has_focus() {
                    p.rect_stroke(rect, 6, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Inside);
                }
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, on, *opt));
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
            let galley = ui.painter().layout_no_wrap((*l).to_owned(), if on { strong(14.0) } else { body(14.0) }, TEXT);
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(galley.size().x, 30.0), Sense::click());
            let color = if on || resp.hovered() { TEXT } else { TEXT_2 };
            ui.painter().galley(egui::pos2(rect.left(), rect.top() + 2.0), galley, color);
            if on {
                ui.painter().hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(2.0_f32, SIGNAL));
            }
            if resp.has_focus() {
                ui.painter().rect_stroke(rect.expand(2.0), 4, Stroke::new(2.0_f32, SIGNAL), StrokeKind::Outside);
            }
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, *l));
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
                clicked = Some(i);
            }
        }
    });
    let w = ui.available_width();
    let y = ui.cursor().min.y - ui.spacing().item_spacing.y;
    ui.painter().hline(top.x..=top.x + w, y, Stroke::new(1.0_f32, LINE));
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
    let mut right_ui = ui.new_child(egui::UiBuilder::new().max_rect(top).layout(egui::Layout::right_to_left(egui::Align::Center)));
    right(&mut right_ui);
    let right_rect = right_ui.min_rect();
    let left_end = if right_rect.width() > 0.0 { right_rect.min.x - gap } else { top.max.x };
    let mut left_max = top;
    left_max.max.x = left_end.max(top.min.x + 120.0);
    let mut left_ui = ui.new_child(egui::UiBuilder::new().max_rect(left_max).layout(egui::Layout::left_to_right(egui::Align::Center)));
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
                ui.label(RichText::new(title).font(strong(22.0)).color(TEXT));
                if !lead.is_empty() {
                    ui.add(egui::Label::new(RichText::new(lead).color(TEXT_2)).truncate());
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
    ui.label(RichText::new(title).font(strong(15.0)).color(TEXT));
    ui.add_space(4.0);
}

/// The one surface that groups rows. Rows bring their own padding; never a sheet in a sheet.
pub fn sheet() -> egui::Frame {
    egui::Frame::new().fill(SURFACE).stroke(Stroke::new(1.0_f32, LINE)).corner_radius(10)
}

/// A hairline across the full width (between rows of a sheet).
pub fn hairline(ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0_f32, LINE));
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
            Msg::Ok => TEXT_2,
            Msg::Warn => LED_WARN,
            Msg::Bad => LED_ERR,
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
                    ui.label(RichText::new(title).font(strong(14.0)).color(TEXT));
                    return;
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).font(strong(14.0)).color(TEXT));
                    if !desc.is_empty() {
                        ui.label(RichText::new(desc).size(SMALL).color(TEXT_2));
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
    egui::Frame::new().inner_margin(Margin::symmetric(16, 11))
}

/// A problem banner: icon, title, one line of detail, buttons on the right.
pub fn banner(ui: &mut Ui, title: &str, detail: &str, buttons: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(ERR_WASH)
        .stroke(Stroke::new(1.0_f32, LED_ERR.gamma_multiply(0.4)))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            sides(
                ui,
                |ui| {
                    if icons_available() {
                        ui.label(RichText::new(icon::WARNING.to_string()).font(icon_font(16.0)).color(LED_ERR));
                        ui.add_space(4.0);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(title).font(strong(14.0)).color(TEXT));
                        if !detail.is_empty() {
                            ui.label(RichText::new(detail).size(SMALL).color(TEXT_2));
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
        ui.label(RichText::new(title).font(strong(16.0)).color(TEXT));
        ui.add_space(4.0);
        ui.set_max_width(460.0);
        ui.label(RichText::new(text).color(TEXT_2));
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
    egui::Frame::new().fill(RAISED).stroke(Stroke::new(1.0_f32, LINE_STRONG)).inner_margin(Margin::symmetric(24, 10))
}

/// A single-line text field, 32 px high. Red border when `invalid`.
pub fn field(ui: &mut Ui, text: &mut String, width: f32, hint: &str, invalid: bool, data: bool) -> Response {
    let font = if data { mono(13.0) } else { body(14.0) };
    let mut edit = egui::TextEdit::singleline(text).desired_width(width).margin(Margin::symmetric(10, 7)).font(font).hint_text(hint);
    if invalid {
        edit = edit.text_color(TEXT);
    }
    let resp = ui.add(edit);
    if invalid {
        ui.painter().rect_stroke(resp.rect, 7, Stroke::new(1.0_f32, LED_ERR), StrokeKind::Inside);
    }
    resp
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(TEXT_2)
}

pub fn faint(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(TEXT_3)
}

pub fn small(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text.into()).size(SMALL).color(color)
}

/// Text that behaves like a link: underlined in a quiet colour, orange on hover.
pub fn link(ui: &mut Ui, text: impl Into<String>, size: f32) -> Response {
    let resp = ui.add(egui::Label::new(RichText::new(text.into()).size(size).color(TEXT)).sense(Sense::click()));
    let r = resp.rect;
    ui.painter().hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0_f32, if resp.hovered() { SIGNAL } else { LINE_STRONG }));
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Width-limited column used by row layouts.
/// Text cut to one line of at most `max_w` px with "…" (a version folder or port list in a
/// table column). The full text shows on hover when it was cut.
pub fn cut_text(ui: &mut Ui, text: &str, font: FontId, color: Color32, max_w: f32) -> Response {
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping { max_width: max_w.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let cut = galley.rows.first().is_some_and(|r| r.ends_with_newline) || galley.size().x >= max_w - 1.0 && text.len() > 3;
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
    let r = ui.allocate_ui_with_layout(Vec2::new(width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(Vec2::new(width, height));
        ui.set_max_width((width - 10.0).max(10.0));
        ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
        add(ui)
    });
    r.inner
}
