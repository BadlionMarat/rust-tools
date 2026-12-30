//! Shared drawing and controls for the two native Rust Tools windows.
mod icons;
use egui::{
    Align, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
pub use icons::{Icon, Product};
use std::sync::Arc;

pub const BG_WINDOW: Color32 = Color32::from_rgb(16, 18, 22);
const CARD: Color32 = Color32::from_rgb(25, 28, 34);
const RAISED: Color32 = Color32::from_rgb(36, 40, 48);
const BORDER: Color32 = Color32::from_rgb(49, 54, 64);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(240, 243, 248);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(161, 170, 186);
pub const SUCCESS: Color32 = Color32::from_rgb(116, 214, 164);
pub const WARN: Color32 = Color32::from_rgb(241, 194, 116);
pub const DANGER: Color32 = Color32::from_rgb(255, 135, 140);

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| egui::lerp(x as f32..=y as f32, t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}
fn semibold() -> FontFamily {
    FontFamily::Name("Segoe Semibold".into())
}
pub fn heading(text: &str, size: f32) -> RichText {
    RichText::new(text)
        .family(semibold())
        .size(size)
        .color(TEXT_PRIMARY)
}
pub fn format_bytes(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut units = ["Б", "КБ", "МБ", "ГБ", "ТБ", "ПБ", "ЭБ"].into_iter();
    let mut unit = units.next().unwrap();
    while value >= 1024. {
        value /= 1024.;
        unit = units.next().unwrap();
    }
    if bytes < 1024 {
        format!("{bytes} Б")
    } else {
        format!("{value:.2} {unit}").replace('.', ",")
    }
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.).color(TEXT_MUTED)
}
pub fn accent(ui: &Ui) -> Color32 {
    ui.visuals().hyperlink_color
}

pub fn setup(ctx: &Context, product: Product) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.insert(semibold(), fallback);
    for (name, family) in [
        ("segoeui", FontFamily::Proportional),
        ("seguisb", semibold()),
        ("consola", FontFamily::Monospace),
    ] {
        if let Ok(bytes) = std::fs::read(format!(r"C:\Windows\Fonts\{name}.ttf")) {
            fonts
                .font_data
                .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.into());
        }
    }
    ctx.set_fonts(fonts);
    let color = product.accent();
    let mut v = egui::Visuals::dark();
    v.window_fill = BG_WINDOW;
    v.panel_fill = BG_WINDOW;
    v.faint_bg_color = CARD;
    v.extreme_bg_color = BG_WINDOW;
    v.hyperlink_color = color;
    v.selection.bg_fill = mix(CARD, color, 0.35);
    v.selection.stroke = Stroke::new(1.5, color);
    for (w, fill, line) in [
        (&mut v.widgets.noninteractive, CARD, BORDER),
        (&mut v.widgets.inactive, RAISED, BORDER),
        (
            &mut v.widgets.hovered,
            mix(RAISED, color, 0.12),
            mix(BORDER, color, 0.6),
        ),
        (&mut v.widgets.active, mix(RAISED, color, 0.22), color),
        (&mut v.widgets.open, RAISED, color),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1., line);
        w.fg_stroke = Stroke::new(1.5, TEXT_PRIMARY);
        w.corner_radius = egui::CornerRadius::same(8);
    }
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.animation_time = 0.15;
        s.spacing.item_spacing = vec2(8., 8.);
        s.spacing.button_padding = vec2(12., 6.);
        s.spacing.interact_size.y = 28.;
        s.text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.));
    });
}

pub fn window() -> Frame {
    Frame::new()
        .fill(BG_WINDOW)
        .inner_margin(Margin::symmetric(20, 16))
}
pub fn brand(ui: &mut Ui, product: Product) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(32.), Sense::hover());
    product.paint(ui.painter(), r);
    ui.label(heading(
        match product {
            Product::ClipPress => "ClipPress",
            Product::UltraPack => "UltraPack",
        },
        21.,
    ));
}
pub fn glyph(ui: &mut Ui, icon: Icon, color: Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(18.), Sense::hover());
    icon.paint(ui.painter(), r.center(), 18., color);
}
pub fn clipped(ui: &mut Ui, text: &str, color: Color32, width: f32) {
    let width = width.max(8.);
    ui.allocate_ui_with_layout(
        vec2(width, 24.),
        egui::Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.add(egui::Label::new(RichText::new(text).size(13.).color(color)).truncate())
                .on_hover_text(text);
        },
    );
}
pub fn badge(ui: &mut Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(mix(CARD, color, 0.11))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .family(semibold())
                    .size(12.)
                    .color(color),
            );
        });
}

fn surface(ui: &mut Ui, compact: bool, drop: bool, body: impl FnOnce(&mut Ui)) {
    let id = ui.next_auto_id();
    let mut f = Frame::new()
        .corner_radius(if compact { 8 } else { 14 })
        .inner_margin(if compact {
            Margin::symmetric(8, 4)
        } else {
            Margin::symmetric(16, 12)
        })
        .stroke(Stroke::new(if compact { 0. } else { 1. }, BORDER))
        .begin(ui);
    let inner = &mut f.content_ui;
    inner.set_min_width(inner.available_width());

    body(inner);
    let rect = f.frame.outer_rect(inner.min_rect());
    let hover = ui.rect_contains_pointer(rect);
    let down = hover && ui.input(|i| i.pointer.primary_down());
    let ctx = ui.ctx();
    let h = ctx.animate_bool_responsive(id.with("hover"), hover);
    let p = ctx.animate_bool_responsive(id.with("down"), down);
    let d = ctx.animate_bool_responsive(id.with("drop"), drop);
    let tint = accent(ui);
    f.frame.fill = mix(
        CARD,
        tint,
        if compact {
            h * 0.08 + p * 0.06
        } else {
            h * 0.018 + p * 0.015 + d * 0.09
        },
    );
    f.frame.stroke.color = mix(BORDER, tint, h * 0.12 + d * 0.86);
    f.end(ui);
}
pub fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    surface(ui, false, false, body)
}
pub fn drop_card(ui: &mut Ui, enabled: bool, body: impl FnOnce(&mut Ui)) {
    surface(ui, false, enabled && dragging(ui), body)
}
pub fn row(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    surface(ui, true, false, |ui| {
        ui.horizontal(body);
    })
}
pub fn dragging(ui: &Ui) -> bool {
    ui.input(|i| !i.raw.hovered_files.is_empty())
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Action,
    Primary,
    Choice(bool),
    Tab(bool),
    Stop,
}
fn control(ui: &mut Ui, label: &str, icon: Option<Icon>, kind: Kind, enabled: bool) -> Response {
    let enabled = enabled && ui.is_enabled();
    let main = matches!(kind, Kind::Primary | Kind::Stop);
    let tab = matches!(kind, Kind::Tab(_));
    let choice = matches!(kind, Kind::Choice(_));
    let selected = matches!(kind, Kind::Tab(true) | Kind::Choice(true));
    let tint = if kind == Kind::Stop {
        DANGER
    } else {
        accent(ui)
    };
    let font = FontId::new(if main || tab { 14. } else { 13. }, semibold());
    let galley = ui
        .painter()
        .layout_no_wrap(label.into(), font, TEXT_PRIMARY);
    let pad = if label.is_empty() {
        6.
    } else if choice && ui.ctx().content_rect().width() < 900. {
        8.
    } else if main {
        16.
    } else {
        12.
    };
    let lead = if icon.is_some() {
        if label.is_empty() { 18. } else { 26. }
    } else {
        0.
    };
    let height = if main || tab {
        40.
    } else if choice {
        28.
    } else {
        32.
    };
    let (r, resp) = ui.allocate_exact_size(
        vec2(galley.size().x.ceil() + lead + pad * 2., height),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let ctx = ui.ctx();
    let hover = ctx.animate_bool_responsive(
        resp.id.with("h"),
        enabled && (resp.hovered() || resp.has_focus()),
    );
    let down = ctx.animate_bool_responsive(
        resp.id.with("p"),
        enabled && resp.is_pointer_button_down_on(),
    );
    let on = ctx.animate_bool_responsive(resp.id.with("on"), selected);
    let (bg, fg, border) = if !enabled {
        (RAISED, mix(RAISED, TEXT_MUTED, 0.64), RAISED)
    } else if main {
        (
            mix(
                mix(tint, TEXT_PRIMARY, hover * 0.20),
                BG_WINDOW,
                down * 0.18,
            ),
            BG_WINDOW,
            tint,
        )
    } else {
        let base = if tab {
            BG_WINDOW
        } else if choice {
            CARD
        } else {
            RAISED
        };
        let bg = mix(
            mix(base, TEXT_PRIMARY, hover * 0.055),
            tint,
            on * 0.135 + down * 0.09,
        );
        let fg = mix(
            if choice || tab {
                mix(TEXT_MUTED, TEXT_PRIMARY, hover)
            } else {
                TEXT_PRIMARY
            },
            tint,
            on,
        );
        (
            bg,
            fg,
            if tab {
                bg
            } else {
                mix(BORDER, tint, 0.2 * hover + 0.45 * on)
            },
        )
    };
    let p = ui.painter();
    p.rect(
        r.shrink(down),
        8,
        bg,
        Stroke::new(
            1.,
            if resp.has_focus() {
                TEXT_PRIMARY
            } else {
                border
            },
        ),
        StrokeKind::Inside,
    );
    let start = pos2(r.left() + pad, r.center().y + down);
    if let Some(icon) = icon {
        icon.paint(p, start + vec2(9., 0.), 18., fg);
    }
    p.galley_with_override_text_color(start + vec2(lead, -galley.size().y * 0.5), galley, fg);
    resp
}

pub fn action(ui: &mut Ui, icon: Icon, text: &str, enabled: bool) -> Response {
    control(ui, text, Some(icon), Kind::Action, enabled)
}
pub fn primary(ui: &mut Ui, icon: Icon, text: &str, enabled: bool) -> Response {
    control(ui, text, Some(icon), Kind::Primary, enabled)
}
pub fn stop(ui: &mut Ui) -> Response {
    control(ui, "Остановить", Some(Icon::Stop), Kind::Stop, true)
}
pub fn choice(ui: &mut Ui, text: &str, selected: bool, enabled: bool) -> Response {
    control(ui, text, None, Kind::Choice(selected), enabled)
}
pub fn toggle(ui: &mut Ui, icon: Icon, text: &str, selected: bool) -> Response {
    control(ui, text, Some(icon), Kind::Choice(selected), true)
}
pub fn select<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, items: &[(T, &str)], enabled: bool) {
    for &(v, label) in items {
        if choice(ui, label, *value == v, enabled).clicked() {
            *value = v;
        }
    }
}

pub fn tabs<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, items: &[(T, Icon, &str)]) {
    let id = ui.scope_id().with("indicator");
    let mut target = None;
    for &(v, icon, text) in items {
        let r = control(ui, text, Some(icon), Kind::Tab(*value == v), true);
        if r.clicked() {
            *value = v;
        }
        if *value == v {
            target = Some(r.rect);
        }
    }
    if let Some(r) = target {
        let left = ui.ctx().animate_value_with_time(id, r.left(), 0.18);
        let width = ui
            .ctx()
            .animate_value_with_time(id.with("width"), r.width(), 0.18);
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(left + 10., r.bottom() - 2.), vec2(width - 20., 2.)),
            1,
            accent(ui),
        );
    }
}

/// Keep labels truthful even as the fill eases towards the latest worker sample.
pub fn progress(ui: &mut Ui, label: &str, fraction: f32) {
    let id = ui.next_auto_id().with("progress");
    let fraction = fraction.clamp(0., 1.);
    let fill =
        ui.ctx()
            .animate_value_with_time(id, fraction, if fraction == 0. { 0. } else { 0.16 });
    ui.vertical(|ui| {
        ui.label(muted(label));
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 3, BORDER);
        let mut bar = r;
        bar.set_width(r.width() * fill);
        if bar.width() > 0. {
            p.rect_filled(bar, 3, accent(ui));
        }
        let track = if bar.width() > 4. { bar } else { r };
        let phase = (ui.input(|i| i.time) / 1.45).fract() as f32;
        let x = track.left() - 48. + phase * (track.width() + 96.);
        let p = p.with_clip_rect(track);
        for i in 0..12 {
            let width = 96. - i as f32 * 8.;
            p.rect_filled(
                Rect::from_center_size(pos2(x, r.center().y), vec2(width, r.height())),
                3,
                Color32::from_white_alpha(9),
            );
        }
    });
    // This widget is only mounted while a worker is active.
    ui.ctx().request_repaint();
}

pub fn banner(
    ui: &mut Ui,
    key: &str,
    icon: Icon,
    color: Color32,
    text: &str,
    actions: impl FnOnce(&mut Ui),
) {
    let id = ui.make_persistent_id(key);
    let time = ui.input(|i| i.time);
    let frame = ui.ctx().cumulative_frame_nr();
    let start = ui.data_mut(|d| {
        let state = d.get_temp_mut_or_insert_with(id, || (text.to_owned(), time, frame));
        if state.0 != text || frame > state.2 + 1 {
            *state = (text.to_owned(), time, frame);
        }
        state.2 = frame;
        state.1
    });
    let t = ((time - start) / 0.2).clamp(0., 1.) as f32;
    if t < 1. {
        ui.ctx().request_repaint();
    }
    ui.scope(|ui| {
        ui.set_opacity(1. - (1. - t).powi(3));
        Frame::new()
            .inner_margin(Margin::symmetric(12, 8))
            .corner_radius(10)
            .fill(mix(CARD, color, 0.07))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    glyph(ui, icon, color);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        actions(ui);
                        clipped(ui, text, color, ui.available_width());
                    });
                });
            });
    });
}

// A small product illustration drawn at logical resolution, including at fractional Windows DPI.
fn illustration(ui: &Ui, product: Product, rect: Rect) {
    let p = ui.painter();
    let a = product.accent();
    let s = (rect.height() / 164.).min(rect.width() / 204.);
    let pt = |x: f32, y: f32| rect.center() + vec2(x, y) * s;
    let shade = |v| mix(CARD, a, v);
    let poly = |points: &[(f32, f32)], color| {
        p.add(egui::Shape::convex_polygon(
            points.iter().map(|&(x, y)| pt(x, y)).collect(),
            color,
            Stroke::NONE,
        ));
    };
    if product == Product::ClipPress {
        for i in (0..3).rev() {
            let offset = vec2(16., -14.) * s * i as f32;
            let r = Rect::from_center_size(pt(-14., 14.) + offset, vec2(132., 92.) * s);
            p.rect(
                r,
                12,
                shade([0.24, 0.14, 0.06][i]),
                Stroke::new(s * 1.6, shade([0.95, 0.54, 0.28][i])),
                StrokeKind::Inside,
            );
        }
        let screen = Rect::from_min_max(pt(-70., -22.), pt(42., 38.));
        p.rect_filled(screen, 6, shade(0.10));
        for x in 0..11 {
            for y in [-27., 54.] {
                p.rect_filled(
                    Rect::from_center_size(pt(-69. + x as f32 * 11., y), vec2(6., 4.) * s),
                    1,
                    shade(0.65),
                );
            }
        }
        poly(&[(-24., -9.), (4., 8.), (-24., 25.)], a);
        p.rect_filled(
            Rect::from_min_max(pt(2., 21.), pt(83., 73.)),
            12,
            shade(0.06),
        );
        for (i, h) in [5., 10., 6., 14., 21., 11., 17., 6., 11., 4.]
            .iter()
            .enumerate()
        {
            let x = 11. + i as f32 * 7.;
            p.line_segment(
                [pt(x, 47. - h), pt(x, 47. + h)],
                Stroke::new(4. * s, shade(1.)),
            );
        }
    } else {
        for (y, t) in [(12., 0.55), (-12., 0.78), (-36., 1.)] {
            let bottom = if y > 0. { 44. } else { y + 10. };
            poly(
                &[(-76., y), (0., y + 34.), (0., bottom + 34.), (-76., bottom)],
                shade(t * 0.52),
            );
            poly(
                &[(76., y), (0., y + 34.), (0., bottom + 34.), (76., bottom)],
                shade(t * 0.32),
            );
            poly(
                &[(-76., y), (0., y - 34.), (76., y), (0., y + 34.)],
                shade(t),
            );
        }
        poly(
            &[(-46., -49.), (-27., -58.), (49., -24.), (30., -15.)],
            shade(0.6),
        );
        poly(
            &[(30., -15.), (49., -24.), (49., -14.), (30., -5.)],
            shade(0.19),
        );
        poly(
            &[(-62., 30.), (-34., 43.), (-34., 54.), (-62., 41.)],
            shade(0.88),
        );
    }
}

/// Reserve the right part of an empty pane for the product drawing.
pub fn empty(
    ui: &mut Ui,
    product: Product,
    height: f32,
    title: &str,
    hint: &str,
    buttons: impl FnOnce(&mut Ui),
) {
    let size = vec2(ui.available_width(), height.max(132.));
    let rect = Rect::from_min_size(ui.cursor().min, size);
    let art_width = (size.x * 0.34).min(320.);
    let art = Rect::from_center_size(
        pos2(rect.right() - art_width * 0.52, rect.center().y),
        vec2(art_width, (size.y - 12.).min(220.)),
    );
    illustration(ui, product, art);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(Align::Min), |ui| {
        ui.set_min_height(size.y);
        ui.add_space((size.y - 112.) * 0.5);
        Frame::new()
            .inner_margin(Margin {
                left: if size.x > 700. { 36 } else { 12 },
                ..Default::default()
            })
            .show(ui, |ui| {
                ui.set_max_width(size.x - art_width - 20.);
                ui.label(heading(title, if size.x > 660. { 23. } else { 19. }));
                ui.label(muted(hint));
                ui.add_space(8.);
                ui.horizontal(buttons);
            });
    });
}
