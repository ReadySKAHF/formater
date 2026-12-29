//! Векторная отрисовка (tiny-skia) без внешних шрифтов и картинок:
//! круговое меню и компактная плашка прогресса.

use std::f32::consts::{PI, TAU};
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Mask, Paint, Path, PathBuilder, Pixmap,
    Point, Rect, Shader, SpreadMode, Stroke, Transform,
};

// ───────────────────────────── палитра ─────────────────────────────

pub(crate) type Rgb = (u8, u8, u8);

pub(crate) const ACCENT_A: Rgb = (255, 255, 255);
pub(crate) const ACCENT_B: Rgb = (232, 232, 232);
pub(crate) const INK: Rgb = (12, 12, 12);
pub(crate) const WHITE: Rgb = (255, 255, 255);
/// Полоса прогресса: в работе — от тёмно-серого к светлому, по завершении — чисто белая,
/// при ошибках остаётся серой (и появляется «!»).
const BAR_A: Rgb = (110, 110, 110);
const BAR_B: Rgb = (236, 236, 236);
const OK: (Rgb, Rgb) = (WHITE, WHITE);
const ERR: (Rgb, Rgb) = ((120, 120, 120), (165, 165, 165));

// ───────────────────────────── круговое меню ─────────────────────────────

pub const DESIGN_SIZE: f32 = 300.0;

const CENTER_R: f32 = 30.0;
const PETAL_R_IN: f32 = 48.0;
const PETAL_R_OUT: f32 = 100.0;
const PETAL_ROUNDING: f32 = 8.0;
const PETAL_SPAN_DEG: f32 = 92.0;

pub struct PetalView<'a> {
    pub label: &'a str,
    /// 0..1 — появление (вылет из центра + прозрачность); может слегка превышать 1.
    pub appear: f32,
    /// 0..1 — наведение курсора.
    pub hover: f32,
}

pub struct Scene<'a> {
    /// 0..1 — общее раскрытие/схлопывание меню.
    pub open: f32,
    pub petals: &'a [PetalView<'a>],
    pub text: &'a str,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Petal(usize),
    Center,
    Outside,
}

/// Центральный угол лепестка `i` из `n`, рад (0 — вправо, по часовой, т.к. ось Y вниз).
pub fn petal_angle(n: usize, i: usize) -> f32 {
    let deg = if n == 2 { [0.0, 180.0][i] } else { -90.0 + 360.0 / n as f32 * i as f32 };
    deg.to_radians()
}

/// Проверка попадания; `x`, `y` — в пикселях буфера, `size` — сторона буфера.
pub fn hit_test(size: f32, n: usize, x: f32, y: f32) -> Hit {
    let u = size / DESIGN_SIZE;
    let (dx, dy) = (x - size / 2.0, y - size / 2.0);
    let r = dx.hypot(dy) / u;
    if r < CENTER_R {
        return Hit::Center;
    }
    if !(PETAL_R_IN - 4.0..=PETAL_R_OUT + 12.0).contains(&r) {
        return Hit::Outside;
    }
    let angle = dy.atan2(dx);
    let half = (PETAL_SPAN_DEG / 2.0 + 3.0).to_radians();
    (0..n)
        .find(|&i| angle_diff(angle, petal_angle(n, i)).abs() <= half)
        .map_or(Hit::Outside, Hit::Petal)
}

fn angle_diff(a: f32, b: f32) -> f32 {
    (a - b + PI).rem_euclid(TAU) - PI
}

pub fn draw_menu(pixmap: &mut Pixmap, scene: &Scene) {
    pixmap.fill(Color::TRANSPARENT);
    let size = pixmap.width() as f32;
    let u = size / DESIGN_SIZE;
    let c = size / 2.0;
    let open = scene.open.clamp(0.0, 1.0);
    if open <= 0.0 {
        return;
    }
    for (i, petal) in scene.petals.iter().enumerate() {
        draw_petal(pixmap, c, u, scene.petals.len(), i, petal);
    }
    draw_center(pixmap, c, u, scene.text, open);
}

fn draw_petal(pixmap: &mut Pixmap, c: f32, u: f32, n: usize, i: usize, petal: &PetalView) {
    let a = petal.appear.clamp(0.0, 1.0);
    if a <= 0.001 {
        return;
    }
    let h = petal.hover.clamp(0.0, 1.0);
    let angle = petal_angle(n, i);
    // Лепесток вылетает из центра и при наведении слегка подаётся наружу.
    let shift = ((petal.appear - 1.0).min(0.0) * 26.0 + 7.0 * h) * u;
    let tf = Transform::from_translate(angle.cos() * shift, angle.sin() * shift);
    let Some(path) = petal_path(c, u, n, i, PETAL_ROUNDING) else { return };
    let width = PETAL_ROUNDING * u;

    // Тонкий ободок → тёмная заливка → акцентная заливка по мере наведения.
    let rim = Stroke { width: width + 2.0 * u, line_join: LineJoin::Round, ..Stroke::default() };
    let body = Stroke { width, line_join: LineJoin::Round, ..Stroke::default() };
    let rim_color = mix(WHITE, ACCENT_B, h);
    pixmap.stroke_path(&path, &solid(rgba(rim_color, (0.14 + 0.6 * h) * a)), &rim, tf, None);
    let dark = solid(rgba(INK, a));
    pixmap.fill_path(&path, &dark, FillRule::Winding, tf, None);
    pixmap.stroke_path(&path, &dark, &body, tf, None);
    if h > 0.01 {
        let accent = gradient_paint(c - 110.0 * u, c + 110.0 * u, ACCENT_A, ACCENT_B, h * a);
        pixmap.fill_path(&path, &accent, FillRule::Winding, tf, None);
        pixmap.stroke_path(&path, &accent, &body, tf, None);
    }

    let mid = (PETAL_R_IN + PETAL_R_OUT) / 2.0 * u + shift;
    let (lx, ly) = (c + angle.cos() * mid, c + angle.sin() * mid);
    draw_text(pixmap, petal.label, lx, ly, 12.0 * u, 1.9 * u, rgba(mix(WHITE, INK, h), (0.78 + 0.22 * h) * a));
}

fn draw_center(pixmap: &mut Pixmap, c: f32, u: f32, text: &str, open: f32) {
    let radius = CENTER_R * u * (0.3 + 0.7 * open);
    let Some(disc) = PathBuilder::from_circle(c, c, radius) else { return };
    pixmap.fill_path(&disc, &solid(rgba(INK, 0.97 * open)), FillRule::Winding, Transform::identity(), None);
    let ring = Stroke { width: 1.6 * u, ..Stroke::default() };
    pixmap.stroke_path(
        &disc,
        &gradient_paint(c - radius, c + radius, ACCENT_A, ACCENT_B, 0.55 * open),
        &ring,
        Transform::identity(),
        None,
    );
    draw_text(pixmap, text, c, c, 14.0 * u, 2.0 * u, rgba(WHITE, open));
}

/// Контур лепестка (кольцевой сектор), сжатый на половину скругления:
/// заливка + обводка с круглыми стыками дают скруглённые края.
fn petal_path(c: f32, u: f32, n: usize, i: usize, rounding: f32) -> Option<Path> {
    let inset = rounding / 2.0;
    let r0 = (PETAL_R_IN + inset) * u;
    let r1 = (PETAL_R_OUT - inset) * u;
    let center = petal_angle(n, i);
    let half = PETAL_SPAN_DEG.to_radians() / 2.0;
    let (a0, a1) = (center - half + inset / PETAL_R_IN, center + half - inset / PETAL_R_IN);

    let mut pb = PathBuilder::new();
    pb.move_to(c + r1 * a0.cos(), c + r1 * a0.sin());
    arc(&mut pb, c, r1, a0, a1);
    pb.line_to(c + r0 * a1.cos(), c + r0 * a1.sin());
    arc(&mut pb, c, r0, a1, a0);
    pb.close();
    pb.finish()
}

/// Рисует логотип (три лепестка) для иконки в трее, формат BGRA с обычной альфой.
pub fn logo_bgra(size: u32) -> Vec<u8> {
    let mut pixmap = Pixmap::new(size, size).expect("размер иконки не нулевой");
    let u = size as f32 / DESIGN_SIZE * 1.4;
    let c = size as f32 / 2.0;
    let paint = gradient_paint(c - 100.0 * u, c + 100.0 * u, ACCENT_A, ACCENT_B, 1.0);
    let stroke = Stroke { width: 12.0 * u, line_join: LineJoin::Round, ..Stroke::default() };
    let outline = solid(rgba(INK, 0.9));
    let outline_stroke = Stroke { width: 12.0 * u + 3.0 * u, line_join: LineJoin::Round, ..Stroke::default() };
    for i in 0..3 {
        if let Some(path) = petal_path(c, u, 3, i, 12.0) {
            pixmap.stroke_path(&path, &outline, &outline_stroke, Transform::identity(), None);
            pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for px in pixmap.pixels() {
        let c = px.demultiply();
        out.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    out
}

/// Переносит premultiplied RGBA из pixmap в буфер softbuffer (0xAARRGGBB, premultiplied).
pub fn blit(pixmap: &Pixmap, buffer: &mut [u32]) {
    let (pixels, _) = pixmap.data().as_chunks::<4>();
    for (dst, src) in buffer.iter_mut().zip(pixels) {
        *dst = u32::from(src[3]) << 24 | u32::from(src[0]) << 16 | u32::from(src[1]) << 8 | u32::from(src[2]);
    }
}

// ───────────────────────────── плашка прогресса ─────────────────────────────

pub const HUD_W: f32 = 176.0;
pub const HUD_H: f32 = 46.0;
const HUD_PAD: f32 = 16.0;

pub struct HudScene<'a> {
    /// 0..1 — доля выполненных файлов (уже сглаженная).
    pub fraction: f32,
    /// 0..1 — фаза «блика», бегущего по полосе.
    pub shimmer: f32,
    /// 0..1 — завершение: полоса меняет цвет, метка превращается в галочку.
    pub done: f32,
    pub failed: bool,
    pub count: &'a str,
    pub label: &'a str,
}

/// `u` — пикселей на логическую единицу (масштаб экрана).
pub fn draw_hud(pixmap: &mut Pixmap, u: f32, scene: &HudScene) {
    pixmap.fill(Color::TRANSPARENT);
    let (w, h) = (HUD_W * u, HUD_H * u);
    let done = scene.done.clamp(0.0, 1.0);
    let id = Transform::identity();

    // Корпус.
    if let Some(body) = rrect(0.5 * u, 0.5 * u, w - u, h - u, 11.0 * u) {
        pixmap.fill_path(&body, &solid(rgba(INK, 0.96)), FillRule::Winding, id, None);
        let border = Stroke { width: u, ..Stroke::default() };
        pixmap.stroke_path(&body, &solid(rgba(WHITE, 0.09)), &border, id, None);
    }

    // Счётчик слева.
    let row_y = 17.0 * u;
    let text_h = 13.0 * u;
    let count_w = text_width(scene.count, text_h);
    draw_text(pixmap, scene.count, HUD_PAD * u + count_w / 2.0, row_y, text_h, 1.9 * u, rgba(WHITE, 0.95));

    // Справа: формат назначения → галочка / восклицательный знак.
    let right = w - HUD_PAD * u;
    let label_h = 9.0 * u;
    let label_w = text_width(scene.label, label_h);
    draw_text(pixmap, scene.label, right - label_w / 2.0, row_y, label_h, 1.5 * u, rgba(WHITE, 0.5 * (1.0 - done)));
    if done > 0.0 {
        let mark = if scene.failed { (200, 200, 200) } else { WHITE };
        if scene.failed {
            draw_text(pixmap, "!", right - 4.0 * u, row_y, 12.0 * u, 2.2 * u, rgba(mark, done));
        } else {
            let k = (0.7 + 0.3 * done) * u;
            let (cx, cy) = (right - 6.0 * u, row_y);
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.5 * k, cy + 0.5 * k);
            pb.line_to(cx - 1.8 * k, cy + 4.2 * k);
            pb.line_to(cx + 5.5 * k, cy - 4.0 * k);
            if let Some(check) = pb.finish() {
                let stroke = Stroke { width: 2.2 * u, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
                pixmap.stroke_path(&check, &solid(rgba(mark, done)), &stroke, id, None);
            }
        }
    }

    // Полоса прогресса.
    let (bx, bw) = (HUD_PAD * u, w - 2.0 * HUD_PAD * u);
    let (by, bh) = (h - 14.0 * u, 4.0 * u);
    if let Some(track) = rrect(bx, by, bw, bh, bh / 2.0) {
        pixmap.fill_path(&track, &solid(rgba(WHITE, 0.10)), FillRule::Winding, id, None);
    }
    let fill_w = (bw * scene.fraction.clamp(0.0, 1.0)).max(bh);
    let Some(fill) = rrect(bx, by, fill_w, bh, bh / 2.0) else { return };
    let (end_a, end_b) = if scene.failed { ERR } else { OK };
    let (from, to) = (mix(BAR_A, end_a, done), mix(BAR_B, end_b, done));
    pixmap.fill_path(&fill, &h_gradient_paint(bx, bx + bw, from, to), FillRule::Winding, id, None);

    // Блик, бегущий по заполненной части, пока идёт работа.
    if done < 1.0
        && let Some(mut mask) = Mask::new(pixmap.width(), pixmap.height())
        && let Some(band) = Rect::from_xywh(bx, by, fill_w, bh)
    {
        mask.fill_path(&fill, FillRule::Winding, true, id);
        let span = 46.0 * u;
        let cx = bx - span + (fill_w + 2.0 * span) * scene.shimmer;
        let stops = vec![
            GradientStop::new(0.0, rgba(WHITE, 0.0)),
            GradientStop::new(0.5, rgba(WHITE, 0.5 * (1.0 - done))),
            GradientStop::new(1.0, rgba(WHITE, 0.0)),
        ];
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(cx - span / 2.0, 0.0),
            Point::from_xy(cx + span / 2.0, 0.0),
            stops,
            SpreadMode::Pad,
            id,
        ) {
            let paint = Paint { shader, anti_alias: true, ..Paint::default() };
            pixmap.fill_rect(band, &paint, id, Some(&mask));
        }
    }
}

// ─────────────────────────── векторный шрифт ───────────────────────────

/// Штрихи глифов на сетке 4×6 (x вправо, y вниз).
fn glyph(ch: char) -> &'static [&'static [(f32, f32)]] {
    match ch {
        '0' => &[&[(1., 0.), (3., 0.), (4., 1.), (4., 5.), (3., 6.), (1., 6.), (0., 5.), (0., 1.), (1., 0.)]],
        '1' => &[&[(1., 1.), (2., 0.), (2., 6.)]],
        '2' => &[&[(0., 0.), (4., 0.), (4., 3.), (0., 3.), (0., 6.), (4., 6.)]],
        '3' => &[&[(0., 0.), (4., 0.), (4., 6.), (0., 6.)], &[(1., 3.), (4., 3.)]],
        '4' => &[&[(0., 0.), (0., 3.), (4., 3.)], &[(4., 0.), (4., 6.)]],
        '5' => &[&[(4., 0.), (0., 0.), (0., 3.), (4., 3.), (4., 6.), (0., 6.)]],
        '6' => &[&[(4., 0.), (0., 0.), (0., 6.), (4., 6.), (4., 3.), (0., 3.)]],
        '7' => &[&[(0., 0.), (4., 0.), (1.5, 6.)]],
        '8' => &[&[(0., 0.), (4., 0.), (4., 6.), (0., 6.), (0., 0.)], &[(0., 3.), (4., 3.)]],
        '9' => &[&[(0., 6.), (4., 6.), (4., 0.), (0., 0.), (0., 3.), (4., 3.)]],
        '/' => &[&[(4., 0.), (0., 6.)]],
        '!' => &[&[(2., 0.), (2., 3.8)], &[(2., 5.9), (2., 6.)]],
        'M' => &[&[(0., 6.), (0., 0.), (2., 3.), (4., 0.), (4., 6.)]],
        'P' => &[&[(0., 6.), (0., 0.), (4., 0.), (4., 3.), (0., 3.)]],
        'W' => &[&[(0., 0.), (1., 6.), (2., 2.5), (3., 6.), (4., 0.)]],
        'A' => &[&[(0., 6.), (2., 0.), (4., 6.)], &[(0.9, 4.), (3.1, 4.)]],
        'V' => &[&[(0., 0.), (2., 6.), (4., 0.)]],
        'C' => &[&[(4., 0.), (0., 0.), (0., 6.), (4., 6.)]],
        _ => &[],
    }
}

fn text_width(text: &str, height: f32) -> f32 {
    let k = height / 6.0;
    (text.chars().count() as f32 * 6.0 - 2.0).max(0.0) * k
}

/// Рисует строку по центру точки (`cx`, `cy`); `height` — высота символов.
fn draw_text(pixmap: &mut Pixmap, text: &str, cx: f32, cy: f32, height: f32, weight: f32, color: Color) {
    if text.is_empty() || color.alpha() <= 0.0 {
        return;
    }
    let k = height / 6.0;
    let advance = 6.0 * k;
    let (x0, y0) = (cx - text_width(text, height) / 2.0, cy - height / 2.0);
    let stroke = Stroke { width: weight, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    let paint = solid(color);
    for (n, ch) in text.chars().enumerate() {
        let ox = x0 + n as f32 * advance;
        for line in glyph(ch) {
            let mut pb = PathBuilder::new();
            for (j, &(x, y)) in line.iter().enumerate() {
                let (px, py) = (ox + x * k, y0 + y * k);
                if j == 0 { pb.move_to(px, py) } else { pb.line_to(px, py) }
            }
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }
}

// ───────────────────────────── вспомогательное ─────────────────────────────

/// Добавляет дугу окружности (центр `c`,`c`) от угла `a0` к `a1`; текущая точка должна лежать в начале.
fn arc(pb: &mut PathBuilder, c: f32, r: f32, a0: f32, a1: f32) {
    let segments = ((a1 - a0).abs() / (PI / 2.0)).ceil().max(1.0) as usize;
    let step = (a1 - a0) / segments as f32;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    for s in 0..segments {
        let a = a0 + step * s as f32;
        let b = a + step;
        let (ca, sa, cb, sb) = (a.cos(), a.sin(), b.cos(), b.sin());
        pb.cubic_to(
            c + r * (ca - k * sa),
            c + r * (sa + k * ca),
            c + r * (cb + k * sb),
            c + r * (sb - k * cb),
            c + r * cb,
            c + r * sb,
        );
    }
}

/// Скруглённый прямоугольник.
pub(crate) fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = r * 0.552_285;
    let (x1, y1) = (x + w, y + h);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

pub(crate) fn rgba((r, g, b): Rgb, a: f32) -> Color {
    Color::from_rgba8(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

pub(crate) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    (f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

pub(crate) fn solid(color: Color) -> Paint<'static> {
    Paint { shader: Shader::SolidColor(color), anti_alias: true, ..Paint::default() }
}

fn linear(from: Point, to: Point, a: Color, b: Color) -> Paint<'static> {
    let stops = vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)];
    let shader = LinearGradient::new(from, to, stops, SpreadMode::Pad, Transform::identity()).unwrap_or(Shader::SolidColor(a));
    Paint { shader, anti_alias: true, ..Paint::default() }
}

/// Диагональный градиент (лепестки, кольцо, логотип): `start`..`end` — по обеим осям.
fn gradient_paint(start: f32, end: f32, a: Rgb, b: Rgb, alpha: f32) -> Paint<'static> {
    linear(Point::from_xy(start, start), Point::from_xy(end, end), rgba(a, alpha), rgba(b, alpha))
}

/// Горизонтальный градиент (полоса прогресса).
pub(crate) fn h_gradient_paint(start: f32, end: f32, a: Rgb, b: Rgb) -> Paint<'static> {
    linear(Point::from_xy(start, 0.0), Point::from_xy(end, 0.0), rgba(a, 1.0), rgba(b, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_finds_petals_center_and_outside() {
        let size = DESIGN_SIZE;
        let c = size / 2.0;
        assert_eq!(hit_test(size, 2, c, c), Hit::Center);
        assert_eq!(hit_test(size, 2, c + 75.0, c), Hit::Petal(0));
        assert_eq!(hit_test(size, 2, c - 75.0, c), Hit::Petal(1));
        assert_eq!(hit_test(size, 2, c, c - 75.0), Hit::Outside);
        assert_eq!(hit_test(size, 2, c + 140.0, c), Hit::Outside);
    }

    #[test]
    fn scenes_render_something_and_logo_has_expected_size() {
        let mut pixmap = Pixmap::new(300, 300).unwrap();
        let petals = [PetalView { label: "WAV", appear: 1.0, hover: 0.5 }, PetalView { label: "PCM", appear: 1.0, hover: 0.0 }];
        draw_menu(&mut pixmap, &Scene { open: 1.0, petals: &petals, text: "12" });
        assert!(pixmap.pixels().iter().any(|p| p.alpha() > 0));

        let mut hud = Pixmap::new(176, 46).unwrap();
        let scene = HudScene { fraction: 0.4, shimmer: 0.5, done: 0.0, failed: false, count: "2/5", label: "WAV" };
        draw_hud(&mut hud, 1.0, &scene);
        assert!(hud.pixels().iter().any(|p| p.alpha() > 0));
        assert_eq!(logo_bgra(32).len(), 32 * 32 * 4);
    }
}

#[cfg(test)]
mod preview {
    use super::*;

    #[test]
    #[ignore]
    fn dump_png() {
        let dir = std::env::var("PREVIEW_DIR").unwrap();
        let mut pixmap = Pixmap::new(600, 600).unwrap();
        let petals = [PetalView { label: "WAV", appear: 1.0, hover: 1.0 }, PetalView { label: "PCM", appear: 1.0, hover: 0.0 }];
        draw_menu(&mut pixmap, &Scene { open: 1.0, petals: &petals, text: "12" });
        pixmap.save_png(format!("{dir}/choose.png")).unwrap();
        let mut hud = Pixmap::new(352, 92).unwrap();
        let mut states = Pixmap::new(352, 92 * 3 + 40).unwrap();
        states.fill(Color::from_rgba8(70, 80, 110, 255));
        for (k, (frac, done, failed, count)) in [(0.4, 0.0, false, "2/5"), (1.0, 1.0, false, "5/5"), (0.8, 1.0, true, "4/5")].into_iter().enumerate() {
            draw_hud(&mut hud, 2.0, &HudScene { fraction: frac, shimmer: 0.5, done, failed, count, label: "WAV" });
            states.draw_pixmap(0, 20 * k as i32 + 92 * k as i32, hud.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
        }
        states.save_png(format!("{dir}/hud.png")).unwrap();
    }
}
