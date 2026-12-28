//! The look shared by all windows: the colours of the web panel, its font and the few kinds of controls we use.
use crate::{i18n::tr, palette};
use egui::text::{LayoutJob, TextFormat};
use egui::{vec2, Align2, Color32, Role, FontData, FontDefinitions, FontFamily, FontId, Key, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo};

/// Colours that depend on the installation the program is connected with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Colors {
    bg: Color32,
    card: Color32,
    raised: Color32,
    chosen: Color32,
    line: Color32,
    ink: Color32,
    leaf: Color32,
    stem: Color32,
    soft: Color32,
    /// Selected text.
    marked: Color32,
    /// The main button, the same under the mouse, and its text.
    fill: Color32,
    fill_over: Color32,
    fill_on: Color32,
}

const GREEN: Colors = Colors {
    bg: Color32::from_rgb(11, 18, 13),
    card: Color32::from_rgb(18, 28, 21),
    raised: Color32::from_rgb(22, 35, 26),
    chosen: Color32::from_rgb(30, 50, 37),
    line: Color32::from_rgb(38, 56, 43),
    ink: Color32::from_rgb(126, 224, 138),
    leaf: Color32::from_rgb(95, 203, 112),
    stem: Color32::from_rgb(197, 232, 165),
    soft: Color32::from_rgb(143, 178, 150),
    marked: Color32::from_rgb(45, 92, 56),
    fill: Color32::from_rgb(95, 203, 112),
    fill_over: Color32::from_rgb(126, 224, 138),
    fill_on: Color32::from_rgb(11, 18, 13),
};
static COLORS: std::sync::RwLock<Colors> = std::sync::RwLock::new(GREEN);

impl Colors {
    /// Made in the same way as those of the panel in the dark theme.
    pub fn new(chosen: Option<(palette::Rgb, palette::Rgb)>) -> Colors {
        let Some((main, tint)) = chosen else { return GREEN };
        let all = palette::theme(true, main, tint);
        let of = |name: &str| all.iter().find(|c| c.0 == name).map_or(Color32::GRAY, |c| Color32::from_rgb(c.1[0], c.1[1], c.1[2]));
        let (fill, fill_on) = (of("fill"), of("fill-on"));
        // Away from the colour of the text, so that it stays readable.
        let far = if fill_on == Color32::WHITE { Color32::BLACK } else { Color32::WHITE };
        Colors {
            bg: of("bg"), card: of("card"), raised: of("raised"), chosen: of("chosen"), line: of("line"), ink: of("ink"), leaf: of("leaf"), stem: of("stem"), soft: of("soft"),
            marked: of("shade"), fill, fill_over: fill.lerp_to_gamma(far, 0.15), fill_on,
        }
    }

    pub fn set(self) {
        *COLORS.write().unwrap_or_else(|e| e.into_inner()) = self;
    }

    fn now() -> Colors {
        *COLORS.read().unwrap_or_else(|e| e.into_inner())
    }
}

pub fn bg() -> Color32 {
    Colors::now().bg
}

pub fn card() -> Color32 {
    Colors::now().card
}

pub fn raised() -> Color32 {
    Colors::now().raised
}

pub fn chosen() -> Color32 {
    Colors::now().chosen
}

pub fn line() -> Color32 {
    Colors::now().line
}

pub fn ink() -> Color32 {
    Colors::now().ink
}

pub fn leaf() -> Color32 {
    Colors::now().leaf
}

pub fn stem() -> Color32 {
    Colors::now().stem
}

pub fn soft() -> Color32 {
    Colors::now().soft
}

pub const RED: Color32 = Color32::from_rgb(255, 123, 107);
pub const AMBER: Color32 = Color32::from_rgb(255, 179, 0);

pub const TEXT: f32 = 14.0;
pub const SMALL: f32 = 12.5;
/// The height of buttons and fields.
pub const CONTROL: f32 = 32.0;
/// The height of a row with two lines.
pub const ROW: f32 = 48.0;

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// Sets the look of a new window.
pub fn apply(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let own: [(&str, &'static [u8]); 2] = [("mono", include_bytes!("fonts/mono.ttf")), ("mono-ext", include_bytes!("fonts/mono-ext.ttf"))];
    let spare = f.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    for (family, weight) in [(FontFamily::Monospace, 400.0), (FontFamily::Name("bold".into()), 700.0)] {
        let mut names = Vec::new();
        for (name, data) in own {
            let mut d = FontData::from_static(data);
            d.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
            let name = format!("{name}-{weight}");
            f.font_data.insert(name.clone(), d.into());
            names.push(name);
        }
        names.extend(spare.iter().cloned());
        if weight == 400.0 {
            f.families.insert(FontFamily::Proportional, names.clone());
        }
        f.families.insert(family, names);
    }
    ctx.set_fonts(f);
    ctx.add_font_provider(std::sync::Arc::new(super::sysfont::System));
    ctx.set_theme(egui::Theme::Dark);
    dress(ctx);
}

/// Everything but the letters; to be called again when the colours have changed.
pub fn dress(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        s.override_font_id = Some(font(TEXT));
        s.animation_time = 0.0; // every frame is drawn by the processor, so nothing moves needlessly
        s.interaction.selectable_labels = false;
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = CONTROL;
        s.spacing.scroll = egui::style::ScrollStyle::solid();
        s.spacing.scroll.bar_width = 8.0;
        let v = &mut s.visuals;
        v.override_text_color = Some(ink());
        (v.panel_fill, v.window_fill, v.extreme_bg_color, v.faint_bg_color) = (bg(), raised(), card(), card());
        v.window_stroke = Stroke::new(1.0, line());
        v.window_corner_radius = 8.into();
        v.menu_corner_radius = 6.into();
        v.popup_shadow = egui::Shadow::NONE;
        v.window_shadow = egui::Shadow::NONE;
        v.selection.bg_fill = Colors::now().marked;
        v.selection.stroke = Stroke::new(1.0, leaf());
        v.text_cursor.stroke = Stroke::new(2.0, leaf());
        v.text_cursor.blink = false;
        for (w, fill, line) in [(&mut v.widgets.noninteractive, bg(), line()), (&mut v.widgets.inactive, card(), line()), (&mut v.widgets.hovered, chosen(), leaf()), (&mut v.widgets.active, chosen(), leaf()), (&mut v.widgets.open, chosen(), leaf())] {
            (w.bg_fill, w.weak_bg_fill, w.bg_stroke, w.fg_stroke, w.expansion) = (fill, fill, Stroke::new(1.0, line), Stroke::new(1.0, ink()), 0.0);
            w.corner_radius = 6.into();
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Plain,
    /// What the window is for.
    Main,
    /// Takes something away.
    Red,
}

fn text_width(ui: &Ui, text: &str, f: FontId) -> f32 {
    ui.painter().layout_no_wrap(text.into(), f, ink()).size().x
}

/// The width a button with this text needs.
pub fn button_width(ui: &Ui, text: &str) -> f32 {
    (text_width(ui, text, font(TEXT)) + 28.0).ceil()
}

pub fn button_sized(ui: &mut Ui, text: &str, kind: Kind, on: bool, size: Vec2) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, if on { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, on, text));
    let over = on && resp.hovered();
    let (fill, line, ink) = match kind {
        _ if !on => (card(), card(), soft().gamma_multiply(0.6)),
        Kind::Main => (if over { Colors::now().fill_over } else { Colors::now().fill }, Colors::now().fill, Colors::now().fill_on),
        Kind::Red => (if over { chosen() } else { card() }, RED, RED),
        Kind::Plain => (if over { chosen() } else { card() }, if over { leaf() } else { line() }, ink()),
    };
    ui.painter().rect(r, 6.0, fill, Stroke::new(1.0, line), StrokeKind::Inside);
    focus_ring(ui, &resp, r);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, if kind == Kind::Main { bold(TEXT) } else { font(TEXT) }, ink);
    resp
}

fn focus_ring(ui: &Ui, resp: &Response, r: Rect) {
    if resp.has_focus() {
        ui.painter().rect_stroke(r.expand(3.0), 8.0, Stroke::new(1.0, stem()), StrokeKind::Inside);
    }
}

pub fn button(ui: &mut Ui, text: &str, kind: Kind, on: bool) -> bool {
    let w = button_width(ui, text);
    button_sized(ui, text, kind, on, vec2(w, CONTROL)).clicked()
}

/// A round mark for one of several choices, or a square one that is on or off.
pub fn mark(ui: &mut Ui, text: &str, on: bool, round: bool, enabled: bool) -> bool {
    let w = text_width(ui, text, font(TEXT)) + 28.0;
    let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), if enabled { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| WidgetInfo::selected(if round { Role::RadioButton } else { Role::CheckBox }, enabled, on, text));
    let ink = if enabled { leaf() } else { soft().gamma_multiply(0.6) };
    let b = Rect::from_center_size(r.left_center() + vec2(9.0, 0.0), Vec2::splat(16.0));
    let p = ui.painter();
    let (radius, back) = (if round { 8.0 } else { 4.0 }, if enabled && resp.hovered() { chosen() } else { card() });
    p.rect(b, radius, back, Stroke::new(1.5, ink), StrokeKind::Inside);
    if on {
        p.rect_filled(b.shrink(4.0), radius / 2.0, ink);
    }
    focus_ring(ui, &resp, r);
    p.text(r.left_center() + vec2(26.0, 0.0), Align2::LEFT_CENTER, text, font(TEXT), if enabled { self::ink() } else { soft().gamma_multiply(0.6) });
    resp.clicked()
}

/// A field for typing. Read-only ones can still be selected and copied.
pub struct Field<'a> {
    pub label: &'a str,
    pub hint: String,
    pub password: bool,
    pub read_only: bool,
    pub width: f32,
}

impl Default for Field<'_> {
    fn default() -> Self {
        Field { label: "", hint: String::new(), password: false, read_only: false, width: f32::INFINITY }
    }
}

impl Field<'_> {
    pub fn show(self, ui: &mut Ui, text: &mut String) -> Response {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let label = (!self.label.is_empty()).then(|| small(ui, self.label));
            let mut fixed = text.as_str();
            let buffer: &mut dyn egui::TextBuffer = if self.read_only { &mut fixed } else { text };
            let edit = egui::TextEdit::singleline(buffer).password(self.password).margin(vec2(10.0, 0.0)).align(Align2::LEFT_CENTER).char_limit(1000);
            let edit = edit.hint_text(RichText::new(&self.hint).color(soft().gamma_multiply(0.7)).font(font(TEXT))).text_color(if self.read_only { soft() } else { stem() });
            let width = self.width.min(ui.available_width());
            let r = ui.add_sized(vec2(width, CONTROL), edit);
            match label {
                Some(l) => r.labelled_by(l.id),
                None => r,
            }
        })
        .inner
    }
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(bold(16.0)).color(stem())).truncate());
}

pub fn head(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(bold(TEXT)).color(stem()));
}

pub fn small(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Label::new(RichText::new(text).font(font(SMALL)).color(soft())).wrap())
}

/// What the window has to say at the moment.
#[derive(Default)]
pub struct Status {
    pub text: String,
    failed: bool,
}

impl Status {
    pub fn say(&mut self, text: impl Into<String>) {
        (self.text, self.failed) = (text.into(), false);
    }

    pub fn fail(&mut self, text: impl Into<String>) {
        (self.text, self.failed) = (text.into(), true);
    }

    pub fn error(&mut self, e: &anyhow::Error) {
        self.fail(sentence(&crate::i18n::error(e)));
    }

    /// Always takes at least one line, so that the window does not jump.
    pub fn show(&self, ui: &mut Ui) {
        let color = if self.failed { RED } else { ink() };
        let r = ui.add(egui::Label::new(RichText::new(if self.text.is_empty() { " " } else { &self.text }).font(font(SMALL)).color(color)).wrap());
        if !self.text.is_empty() {
            r.ctx.accesskit_node_builder(r.id, |n| n.set_live(egui::accesskit::Live::Polite));
        }
    }
}

/// With a capital letter at the beginning.
pub fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next().into_iter().flat_map(char::to_uppercase).chain(c).collect()
}

fn put_line(ui: &Ui, text: &str, at: egui::Pos2, width: f32, f: FontId, color: Color32) {
    let mut j = LayoutJob::single_section(text.into(), TextFormat::simple(f, color));
    j.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().galley(at, ui.painter().layout_job(j), color);
}

/// What happened to a list.
pub struct Picked {
    pub row: usize,
    pub double: bool,
    /// Ctrl, or Command on a Mac: adds to the selection.
    pub add: bool,
    /// Shift: everything up to this row.
    pub range: bool,
}

/// Rows of two lines, `text` separates them with a new line. Arrow keys work when the list has focus.
pub fn list(ui: &mut Ui, id: &str, height: f32, count: usize, chosen: &dyn Fn(usize) -> bool, text: &dyn Fn(usize) -> String) -> Option<Picked> {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().rect(area, 6.0, card(), Stroke::new(1.0, line()), StrokeKind::Inside);
    let mut picked = None;
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink(1.0)).id_salt(id));
    inner.spacing_mut().item_spacing.y = 0.0;
    let focus = inner.scope_id().with("focus");
    let holds = inner.memory(|m| m.has_focus(focus));
    // The frame of the whole list takes the keyboard, so that Tab does not have to walk through all rows.
    let whole = inner.interact(area, focus, Sense::focusable_noninteractive());
    if holds {
        inner.memory_mut(|m| m.set_focus_lock_filter(focus, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
        let (up, down) = inner.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
        let now = (0..count).find(|i| chosen(*i));
        let to = match now {
            _ if count == 0 || !(up || down) => None,
            None => Some(0),
            Some(n) if up => n.checked_sub(1),
            Some(n) => (n + 1 < count).then_some(n + 1),
        };
        picked = to.map(|row| Picked { row, double: false, add: false, range: false });
        inner.painter().rect_stroke(area.expand(3.0), 8.0, Stroke::new(1.0, stem()), StrokeKind::Inside);
    }
    let mut scroll = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]);
    if let Some(p) = &picked {
        // Keep the row chosen with the keyboard in view.
        let top: f32 = inner.data(|d| d.get_temp(focus)).unwrap_or(0.0);
        let (row, page) = (p.row as f32 * ROW, area.height() - 2.0);
        scroll = scroll.vertical_scroll_offset(if row < top { row } else if row + ROW > top + page { row + ROW - page } else { top });
    }
    let shown = scroll.show_rows(&mut inner, ROW, count, |ui, rows| {
        for i in rows {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            let resp = ui.interact(r, ui.scope_id().with(("row", i)), Sense::CLICK);
            let (on, t) = (chosen(i), text(i));
            resp.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, on, t.replace('\n', ", ")));
            if on || resp.hovered() {
                ui.painter().rect_filled(r.shrink2(vec2(2.0, 1.0)), 5.0, if on { self::chosen() } else { raised() });
            }
            let (first, second) = t.split_once('\n').unwrap_or((&t, ""));
            let width = r.width() - 20.0;
            put_line(ui, first, r.min + vec2(10.0, 6.0), width, font(TEXT), if on { stem() } else { ink() });
            put_line(ui, second, r.min + vec2(10.0, 26.0), width, font(SMALL), soft());
            if resp.clicked() || resp.double_clicked() {
                whole.request_focus();
                let m = ui.input(|i| i.modifiers);
                picked = Some(Picked { row: i, double: resp.double_clicked(), add: m.command, range: m.shift });
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(focus, shown.state.clamped_offset().y));
    picked
}

/// A square picture, such as the broccoli.
pub fn picture(ui: &Ui, p: &crate::broccoli::Picture, r: Rect) {
    let n = p.side as f32;
    let scale = ui.pixels_per_point();
    if p.side > 32 {
        // A photograph has too many points for squares. It gets exactly as many as the screen shows.
        let side = (r.width() * scale).round().max(1.0) as usize;
        let id = egui::Id::unique(("picture", blake3::hash(p.cells.as_flattened()).as_bytes(), side));
        let t = ui.data(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied([side, side], p.resized(side).cells.as_flattened());
            let t = ui.ctx().load_texture("picture", image, egui::TextureOptions::NEAREST);
            ui.data_mut(|d| d.insert_temp(id, t.clone()));
            t
        });
        let at = egui::pos2((r.min.x * scale).round() / scale, (r.min.y * scale).round() / scale);
        ui.painter().image(t.id(), Rect::from_min_size(at, Vec2::splat(side as f32 / scale)), Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        return;
    }
    // Whole pixels of the screen, otherwise thin gaps show between the squares.
    let at = |from: f32, side: f32, i: usize| ((from + side * i as f32 / n) * scale).round() / scale;
    let mut m = egui::Mesh::default();
    for (i, [red, green, blue, alpha]) in p.cells.iter().copied().enumerate().filter(|c| c.1[3] > 0) {
        let (x, y) = (i % p.side, i / p.side);
        let cell = Rect::from_min_max(egui::pos2(at(r.min.x, r.width(), x), at(r.min.y, r.height(), y)), egui::pos2(at(r.min.x, r.width(), x + 1), at(r.min.y, r.height(), y + 1)));
        m.add_colored_rect(cell, Color32::from_rgba_unmultiplied(red, green, blue, alpha));
    }
    ui.painter().add(m);
}

/// A question over the window. Gives the answer once there is one.
pub fn confirm(ui: &Ui, question: &str, yes: &str, kind: Kind) -> Option<bool> {
    let mut answer = None;
    let first = question.split_once("\n\n");
    let m = egui::Modal::new(egui::Id::unique("confirm")).backdrop_color(Color32::from_black_alpha(150)).frame(egui::Frame::popup(ui.style()).inner_margin(20.0)).show(ui.ctx(), |ui| {
        ui.set_width(380.0);
        title_wrapped(ui, first.map_or(question, |x| x.0));
        if let Some((_, rest)) = first {
            ui.label(rest);
        }
        ui.add_space(6.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if button(ui, yes, kind, true) {
                answer = Some(true);
            }
            if button(ui, &tr("Cancel"), Kind::Plain, true) {
                answer = Some(false);
            }
        });
    });
    if answer.is_none() && m.should_close() {
        answer = Some(false);
    }
    answer
}

pub fn title_wrapped(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).font(bold(15.0)).color(stem())).wrap());
}
