//! Окно настроек: те же правки, что и в `config.toml`, но в интерфейсе.
//! Любое изменение сразу сохраняется на диск.

use crate::config::{Config, Route};
use crate::format::Format;
use crate::gdi_text::{Align, TextCache};
use crate::hotkey::{self, Hotkey};
use crate::render::{ACCENT_A, ACCENT_B, INK, WHITE, h_gradient_paint, mix, rgba, rrect, solid};
use crate::shell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiny_skia::{Color, FillRule, LineCap, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::platform::windows::WindowAttributesExtWindows;
use winit::window::Window;

const W: f32 = 640.0;
const H: f32 = 590.0;
const PAD: f32 = 28.0;
const FIELD_X: f32 = 146.0;
const FIELD_H: f32 = 30.0;
const FIELD_W: f32 = (W - PAD - FIELD_X - 12.0) / 2.0;
const ROW_Y0: f32 = 322.0;
const ROW_STEP: f32 = 42.0;
const TIMEOUT_STEP: u64 = 30;
const TIMEOUT_RANGE: (u64, u64) = (30, 7200);
const HOTKEY_W: f32 = 190.0;
const OPEN_TIME: f32 = 0.24;

const WEIGHT_NORMAL: i32 = 400;
const WEIGHT_BOLD: i32 = 600;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Side {
    Input,
    Output,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Close,
    Drag,
    Destination,
    Hotkey,
    CopySource,
    TimeoutDec,
    TimeoutInc,
    Route(usize, Side),
}

pub enum Action {
    None,
    Close,
}

/// Прямоугольник в логических единицах: x, y, ширина, высота.
type Rect = [f32; 4];

fn routes() -> Vec<(Format, Format)> {
    Format::ALL.into_iter().flat_map(|from| from.targets().map(move |to| (from, to))).collect()
}

fn layout() -> Vec<(Target, Rect)> {
    let mut items = vec![
        (Target::Close, [W - 56.0, 18.0, 28.0, 28.0]),
        (Target::Drag, [0.0, 0.0, W - 60.0, 64.0]),
        (Target::Destination, [FIELD_X, 83.0, W - PAD - FIELD_X, FIELD_H]),
        (Target::Hotkey, [W - PAD - HOTKEY_W, 131.0, HOTKEY_W, FIELD_H]),
        (Target::CopySource, [PAD, 178.0, W - 2.0 * PAD, 32.0]),
        (Target::TimeoutDec, [W - PAD - 28.0 - 8.0 - 76.0 - 8.0 - 28.0, 228.0, 28.0, 28.0]),
        (Target::TimeoutInc, [W - PAD - 28.0, 228.0, 28.0, 28.0]),
    ];
    for i in 0..routes().len() {
        let y = ROW_Y0 + i as f32 * ROW_STEP;
        items.push((Target::Route(i, Side::Input), [FIELD_X, y, FIELD_W, FIELD_H]));
        items.push((Target::Route(i, Side::Output), [FIELD_X + FIELD_W + 12.0, y, FIELD_W, FIELD_H]));
    }
    items
}

fn contains(r: &Rect, x: f32, y: f32) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

pub struct Settings {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    pixmap: Pixmap,
    layer: Pixmap,
    scale: f32,
    cfg: Config,
    regions: Vec<(Target, Rect)>,
    hover: Vec<f32>,
    hovered: Option<usize>,
    toggle: f32,
    /// Идёт запись нового сочетания; `mods` — зажатые сейчас модификаторы.
    capturing: bool,
    mods: u32,
    /// 0..1 — вспышка ошибки (сочетание недопустимо).
    reject: f32,
    texts: TextCache,
    /// Подготовленные (обрезанные) строки полей: назначение, затем вход/выход каждого маршрута.
    shown: Vec<String>,
    last_frame: Instant,
    time: f32,
}

impl Settings {
    pub fn open(event_loop: &ActiveEventLoop, cfg: Config) -> Option<Settings> {
        let attrs = Window::default_attributes()
            .with_title("Formater — настройки")
            .with_inner_size(LogicalSize::new(W, H))
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_visible(false)
            .with_skip_taskbar(true);
        let window = Arc::new(event_loop.create_window(attrs).ok()?);
        let scale = window.scale_factor() as f32;
        let size = window.inner_size();

        let monitor = event_loop.primary_monitor();
        let (mp, ms) = monitor.map_or(((0, 0), (size.width, size.height)), |m| ((m.position().x, m.position().y), (m.size().width, m.size().height)));
        window.set_outer_position(PhysicalPosition::new(
            mp.0 + (ms.0 as i32 - size.width as i32) / 2,
            mp.1 + (ms.1 as i32 - size.height as i32) / 2,
        ));

        let context = softbuffer::Context::new(window.clone()).ok()?;
        let mut surface = softbuffer::Surface::new(&context, window.clone()).ok()?;
        surface.resize(size.width.try_into().ok()?, size.height.try_into().ok()?).ok()?;

        let regions = layout();
        let mut settings = Settings {
            window,
            surface,
            pixmap: Pixmap::new(size.width, size.height)?,
            layer: Pixmap::new(size.width, size.height)?,
            scale,
            toggle: if cfg.copy_source { 1.0 } else { 0.0 },
            cfg,
            hover: vec![0.0; regions.len()],
            regions,
            hovered: None,
            capturing: false,
            mods: 0,
            reject: 0.0,
            texts: TextCache::default(),
            shown: Vec::new(),
            last_frame: Instant::now(),
            time: 0.0,
        };
        settings.refresh_texts();
        settings.window.set_visible(true);
        settings.window.focus_window();
        settings.window.request_redraw();
        Some(settings)
    }

    pub fn window_id(&self) -> winit::window::WindowId {
        self.window.id()
    }

    pub fn focus(&self) {
        self.window.focus_window();
    }

    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    pub fn animating(&self) -> bool {
        let hovering = self.hover.iter().enumerate().any(|(i, &h)| (h - self.hover_target(i)).abs() > 0.003);
        let toggling = (self.toggle - if self.cfg.copy_source { 1.0 } else { 0.0 }).abs() > 0.003;
        self.time < OPEN_TIME + 0.05 || hovering || toggling || self.capturing || self.reject > 0.003
    }

    pub fn next_frame(&self) -> Instant {
        self.last_frame + Duration::from_millis(16)
    }

    fn hover_target(&self, i: usize) -> f32 {
        if self.hovered == Some(i) { 1.0 } else { 0.0 }
    }

    pub fn handle_event(&mut self, event: &WindowEvent) -> Action {
        match event {
            WindowEvent::CloseRequested => Action::Close,
            WindowEvent::Focused(false) if self.capturing => {
                self.end_capture();
                Action::None
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.mods = [
                    (state.control_key(), hotkey::MOD_CTRL),
                    (state.alt_key(), hotkey::MOD_ALT),
                    (state.shift_key(), hotkey::MOD_SHIFT),
                    (state.super_key(), hotkey::MOD_WIN),
                ]
                .into_iter()
                .filter(|(held, _)| *held)
                .fold(0, |acc, (_, bit)| acc | bit);
                self.window.request_redraw();
                Action::None
            }
            WindowEvent::KeyboardInput { event, .. } if self.capturing => {
                self.capture_key(event);
                Action::None
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                Action::Close
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = (position.x as f32 / self.scale, position.y as f32 / self.scale);
                self.hovered = self.regions.iter().position(|(t, r)| *t != Target::Drag && contains(r, x, y));
                self.window.request_redraw();
                Action::None
            }
            WindowEvent::CursorLeft { .. } => {
                self.hovered = None;
                self.window.request_redraw();
                Action::None
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => self.click(),
            WindowEvent::RedrawRequested => {
                self.redraw();
                Action::None
            }
            _ => Action::None,
        }
    }

    fn end_capture(&mut self) {
        if self.capturing {
            self.capturing = false;
            shell::suspend_hotkey(false);
            self.window.request_redraw();
        }
    }

    fn capture_key(&mut self, event: &winit::event::KeyEvent) {
        use winit::keyboard::PhysicalKey;
        if event.state != ElementState::Pressed || event.repeat {
            return;
        }
        let PhysicalKey::Code(code) = event.physical_key else { return };
        if code == winit::keyboard::KeyCode::Escape {
            self.end_capture();
            return;
        }
        let Some(vk) = hotkey::vk_from_key_code(code) else { return };
        let candidate = Hotkey { mods: self.mods, vk };
        if !candidate.is_valid() {
            self.reject = 1.0;
            self.window.request_redraw();
            return;
        }
        // Сначала возвращаем прежнее сочетание, затем пробуем занять новое: так видно, занято ли оно.
        self.end_capture();
        match shell::set_hotkey(candidate) {
            Ok(()) => {
                self.cfg.hotkey = candidate.to_string();
                self.changed();
            }
            Err(e) => {
                self.reject = 1.0;
                shell::balloon("Formater", &e);
            }
        }
    }

    fn click(&mut self) -> Action {
        let was_capturing = self.capturing;
        self.end_capture();
        let Some((target, _)) = self.hovered.map(|i| self.regions[i]) else {
            let _ = self.window.drag_window();
            return Action::None;
        };
        match target {
            Target::Close => return Action::Close,
            Target::Drag => {}
            Target::Hotkey => {
                if !was_capturing {
                    self.capturing = true;
                    self.mods = 0;
                    shell::suspend_hotkey(true);
                }
            }
            Target::Destination => {
                if let Some(path) = self.pick(&self.cfg.destination.clone()) {
                    self.cfg.destination = path;
                    self.changed();
                }
            }
            Target::CopySource => {
                self.cfg.copy_source = !self.cfg.copy_source;
                self.changed();
            }
            Target::TimeoutDec => {
                self.cfg.timeout_secs = self.cfg.timeout_secs.saturating_sub(TIMEOUT_STEP).max(TIMEOUT_RANGE.0);
                self.changed();
            }
            Target::TimeoutInc => {
                self.cfg.timeout_secs = (self.cfg.timeout_secs + TIMEOUT_STEP).min(TIMEOUT_RANGE.1);
                self.changed();
            }
            Target::Route(i, side) => {
                let (from, to) = routes()[i];
                let key = Config::route_key(from, to);
                let current = self.cfg.routes.get(&key).map(|r| if side == Side::Input { r.input.clone() } else { r.output.clone() });
                if let Some(path) = self.pick(&current.unwrap_or_default()) {
                    let route = self.cfg.routes.entry(key).or_insert_with(|| Route { input: PathBuf::new(), output: PathBuf::new() });
                    match side {
                        Side::Input => route.input = path,
                        Side::Output => route.output = path,
                    }
                    self.changed();
                }
            }
        }
        Action::None
    }

    /// Системный диалог выбора папки.
    fn pick(&self, initial: &Path) -> Option<PathBuf> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let owner = match self.window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => h.hwnd.get(),
            _ => 0,
        };
        shell::pick_folder(owner, initial)
    }

    fn changed(&mut self) {
        if let Err(e) = self.cfg.save() {
            shell::balloon("Formater: не удалось сохранить настройки", &e);
        }
        self.refresh_texts();
        self.window.request_redraw();
    }

    fn px(&self, logical: f32) -> i32 {
        (logical * self.scale).round() as i32
    }

    /// Заново готовит строки путей (обрезка слева под ширину поля).
    fn refresh_texts(&mut self) {
        let px = self.px(12.0);
        let inner = (FIELD_W - 22.0) * self.scale;
        let wide_inner = (W - PAD - FIELD_X - 22.0) * self.scale;
        let fit = |texts: &mut TextCache, path: &Path, width: f32| {
            let text = path.to_string_lossy().replace('/', "\\");
            if text.is_empty() { "Не задано".to_owned() } else { texts.fit_left(&text, px, WEIGHT_NORMAL, width) }
        };
        let mut shown = vec![fit(&mut self.texts, &self.cfg.destination, wide_inner)];
        for (from, to) in routes() {
            let route = self.cfg.routes.get(&Config::route_key(from, to));
            for side in [Side::Input, Side::Output] {
                let path = route.map(|r| if side == Side::Input { &r.input } else { &r.output });
                shown.push(fit(&mut self.texts, path.map_or(Path::new(""), |p| p.as_path()), inner));
            }
        }
        self.shown = shown;
    }

    fn rect(&self, target: Target) -> Rect {
        self.regions.iter().find(|(t, _)| *t == target).map_or([0.0; 4], |(_, r)| *r)
    }

    fn hover_of(&self, target: Target) -> f32 {
        self.regions.iter().position(|(t, _)| *t == target).map_or(0.0, |i| self.hover[i])
    }

    fn redraw(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        self.time += dt;
        let follow = 1.0 - (-16.0 * dt).exp();
        for i in 0..self.hover.len() {
            let target = self.hover_target(i);
            self.hover[i] += (target - self.hover[i]) * follow;
        }
        let toggle_target = if self.cfg.copy_source { 1.0 } else { 0.0 };
        self.reject = (self.reject - dt * 2.5).max(0.0);
        self.toggle += (toggle_target - self.toggle) * (1.0 - (-18.0 * dt).exp());

        self.draw_layer();

        let progress = (self.time / OPEN_TIME).clamp(0.0, 1.0);
        let shown = 1.0 - (1.0 - progress).powi(3);
        self.pixmap.fill(Color::TRANSPARENT);
        let paint = PixmapPaint { opacity: shown, ..PixmapPaint::default() };
        let dy = ((1.0 - shown) * 14.0 * self.scale).round() as i32;
        self.pixmap.draw_pixmap(0, dy, self.layer.as_ref(), &paint, Transform::identity(), None);

        if let Ok(mut buffer) = self.surface.buffer_mut() {
            crate::render::blit(&self.pixmap, &mut buffer);
            let _ = buffer.present();
        }
    }

    fn draw_layer(&mut self) {
        let u = self.scale;
        let id = Transform::identity();
        let [label_px, small_px, title_px] = [self.px(13.0), self.px(11.0), self.px(20.0)];
        self.layer.fill(Color::TRANSPARENT);

        // Корпус окна.
        if let Some(body) = rrect(0.5 * u, 0.5 * u, (W - 1.0) * u, (H - 1.0) * u, 16.0 * u) {
            self.layer.fill_path(&body, &solid(rgba(INK, 0.985)), FillRule::Winding, id, None);
            let border = Stroke { width: u, ..Stroke::default() };
            self.layer.stroke_path(&body, &solid(rgba(WHITE, 0.09)), &border, id, None);
        }

        // Заголовок и кнопка закрытия.
        self.texts.draw(&mut self.layer, "Настройки", title_px, WEIGHT_BOLD, PAD * u, 32.0 * u, Align::Left, 1.0);
        let close = self.rect(Target::Close);
        let (cx, cy) = ((close[0] + close[2] / 2.0) * u, (close[1] + close[3] / 2.0) * u);
        let hc = self.hover_of(Target::Close);
        if hc > 0.01
            && let Some(bg) = rrect(close[0] * u, close[1] * u, close[2] * u, close[3] * u, 8.0 * u)
        {
            self.layer.fill_path(&bg, &solid(rgba(WHITE, 0.08 * hc)), FillRule::Winding, id, None);
        }
        self.cross(cx, cy, 5.0 * u, 0.45 + 0.55 * hc);

        // Папка назначения.
        self.texts.draw(&mut self.layer, "Папка назначения", label_px, WEIGHT_NORMAL, PAD * u, 98.0 * u, Align::Left, 0.62);
        self.field(Target::Destination, 0);

        // Сочетание клавиш.
        self.texts.draw(&mut self.layer, "Горячая клавиша", label_px, WEIGHT_NORMAL, PAD * u, 146.0 * u, Align::Left, 0.62);
        self.texts.draw(&mut self.layer, "клик и нажмите клавиши", small_px, WEIGHT_NORMAL, (PAD + 118.0) * u, 147.0 * u, Align::Left, 0.28);
        self.hotkey_field();

        // Переключатель копирования.
        let row = self.rect(Target::CopySource);
        self.texts.draw(&mut self.layer, "Копировать исходники", label_px, WEIGHT_NORMAL, PAD * u, 194.0 * u, Align::Left, 0.62);
        self.texts.draw(&mut self.layer, "иначе файлы переносятся", small_px, WEIGHT_NORMAL, (PAD + 150.0) * u, 195.0 * u, Align::Left, 0.28);
        self.switch((row[0] + row[2] - 40.0) * u, 183.0 * u, self.hover_of(Target::CopySource));

        // Таймаут.
        self.texts.draw(&mut self.layer, "Ожидание конвертера", label_px, WEIGHT_NORMAL, PAD * u, 242.0 * u, Align::Left, 0.62);
        for (target, sign) in [(Target::TimeoutDec, "−"), (Target::TimeoutInc, "+")] {
            let r = self.rect(target);
            let h = self.hover_of(target);
            if let Some(button) = rrect(r[0] * u, r[1] * u, r[2] * u, r[3] * u, 8.0 * u) {
                self.layer.fill_path(&button, &solid(rgba(mix(WHITE, ACCENT_B, h), 0.06 + 0.12 * h)), FillRule::Winding, id, None);
            }
            let sign_px = self.px(16.0);
            self.texts.draw(&mut self.layer, sign, sign_px, WEIGHT_NORMAL, (r[0] + r[2] / 2.0) * u, (r[1] + r[3] / 2.0 - 1.0) * u, Align::Center, 0.6 + 0.4 * h);
        }
        let dec = self.rect(Target::TimeoutDec);
        let value_x = (dec[0] + dec[2] + 8.0 + 38.0) * u;
        let value = format!("{} с", self.cfg.timeout_secs);
        self.texts.draw(&mut self.layer, &value, label_px, WEIGHT_BOLD, value_x, 242.0 * u, Align::Center, 0.95);

        // Разделитель и заголовки таблицы.
        if let Some(line) = rrect(PAD * u, 280.0 * u, (W - 2.0 * PAD) * u, u, 0.5 * u) {
            self.layer.fill_path(&line, &solid(rgba(WHITE, 0.08)), FillRule::Winding, id, None);
        }
        self.texts.draw(&mut self.layer, "КОНВЕРТЕРЫ", small_px, WEIGHT_BOLD, PAD * u, 302.0 * u, Align::Left, 0.38);
        self.texts.draw(&mut self.layer, "Вход", small_px, WEIGHT_NORMAL, (FIELD_X + 10.0) * u, 302.0 * u, Align::Left, 0.38);
        self.texts.draw(&mut self.layer, "Выход", small_px, WEIGHT_NORMAL, (FIELD_X + FIELD_W + 22.0) * u, 302.0 * u, Align::Left, 0.38);

        for (i, (from, to)) in routes().into_iter().enumerate() {
            let y = ROW_Y0 + i as f32 * ROW_STEP + FIELD_H / 2.0;
            let label = format!("{} → {}", from.label(), to.label());
            self.texts.draw(&mut self.layer, &label, label_px, WEIGHT_BOLD, PAD * u, y * u, Align::Left, 0.8);
            self.field(Target::Route(i, Side::Input), 1 + i * 2);
            self.field(Target::Route(i, Side::Output), 2 + i * 2);
        }
    }

    /// Поле с путём: рамка подсвечивается при наведении.
    fn field(&mut self, target: Target, text_index: usize) {
        let u = self.scale;
        let r = self.rect(target);
        let h = self.hover_of(target);
        let unset = self.shown[text_index] == "Не задано";
        let Some(shape) = rrect(r[0] * u, r[1] * u, r[2] * u, r[3] * u, 8.0 * u) else { return };
        self.layer.fill_path(&shape, &solid(rgba(WHITE, 0.045 + 0.05 * h)), FillRule::Winding, Transform::identity(), None);
        let border = Stroke { width: u, ..Stroke::default() };
        let border_color = rgba(mix(WHITE, ACCENT_B, h), 0.08 + 0.62 * h);
        self.layer.stroke_path(&shape, &solid(border_color), &border, Transform::identity(), None);
        let text = self.shown[text_index].clone();
        let px = self.px(12.0);
        let opacity = if unset { 0.3 } else { 0.86 };
        self.texts.draw(&mut self.layer, &text, px, WEIGHT_NORMAL, (r[0] + 11.0) * u, (r[1] + r[3] / 2.0) * u, Align::Left, opacity);
    }

    /// Поле сочетания: в режиме записи пульсирует и показывает зажатые модификаторы.
    fn hotkey_field(&mut self) {
        let u = self.scale;
        let r = self.rect(Target::Hotkey);
        let h = self.hover_of(Target::Hotkey);
        let Some(shape) = rrect(r[0] * u, r[1] * u, r[2] * u, r[3] * u, 8.0 * u) else { return };
        let id = Transform::identity();
        let flash = self.reject;
        let pulse = if self.capturing { 0.55 + 0.45 * (self.time * 6.0).sin() } else { 0.0 };
        let accent = if self.capturing { 1.0 } else { h };
        let base = if self.capturing { 0.10 } else { 0.045 + 0.05 * h };
        let fill = rgba(WHITE, base + 0.2 * flash);
        self.layer.fill_path(&shape, &solid(fill), FillRule::Winding, id, None);
        let border_color = mix(WHITE, ACCENT_B, accent);
        let border_alpha = 0.08 + 0.62 * accent.max(flash) * if self.capturing { 0.5 + 0.5 * pulse } else { 1.0 };
        let border = Stroke { width: u, ..Stroke::default() };
        self.layer.stroke_path(&shape, &solid(rgba(border_color, border_alpha)), &border, id, None);

        let text = if self.capturing {
            if self.mods == 0 { "Нажмите сочетание…".to_owned() } else { format!("{}…", hotkey::mods_prefix(self.mods)) }
        } else {
            self.cfg.hotkey().pretty()
        };
        let (weight, opacity) = if self.capturing { (WEIGHT_NORMAL, 0.6) } else { (WEIGHT_BOLD, 0.95) };
        let px = self.px(13.0);
        self.texts.draw(&mut self.layer, &text, px, weight, (r[0] + r[2] / 2.0) * u, (r[1] + r[3] / 2.0) * u, Align::Center, opacity);
    }

    fn switch(&mut self, x: f32, y: f32, hover: f32) {
        let u = self.scale;
        let (w, h) = (40.0 * u, 22.0 * u);
        let on = self.toggle;
        let Some(track) = rrect(x, y, w, h, h / 2.0) else { return };
        self.layer.fill_path(&track, &solid(rgba(WHITE, 0.12 + 0.05 * hover)), FillRule::Winding, Transform::identity(), None);
        if on > 0.01 {
            let paint = h_gradient_paint(x, x + w, mix(INK, ACCENT_A, on), mix(INK, ACCENT_B, on));
            self.layer.fill_path(&track, &paint, FillRule::Winding, Transform::identity(), None);
        }
        let knob_r = 8.0 * u;
        let knob_x = x + 3.0 * u + knob_r + (w - 6.0 * u - 2.0 * knob_r) * on;
        if let Some(knob) = PathBuilder::from_circle(knob_x, y + h / 2.0, knob_r) {
            self.layer.fill_path(&knob, &solid(rgba(mix(WHITE, INK, on), 0.95)), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn cross(&mut self, cx: f32, cy: f32, r: f32, alpha: f32) {
        let mut pb = PathBuilder::new();
        pb.move_to(cx - r, cy - r);
        pb.line_to(cx + r, cy + r);
        pb.move_to(cx + r, cy - r);
        pb.line_to(cx - r, cy + r);
        if let Some(path) = pb.finish() {
            let stroke = Stroke { width: 1.6 * self.scale, line_cap: LineCap::Round, ..Stroke::default() };
            self.layer.stroke_path(&path, &solid(rgba(WHITE, alpha)), &stroke, Transform::identity(), None);
        }
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        self.end_capture();
    }
}
