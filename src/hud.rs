//! Компактная плашка прогресса в левом верхнем углу экрана.
//!
//! Не забирает фокус и пропускает клики сквозь себя; после завершения
//! задержится на секунду и уедет обратно за край.

use crate::format::Format;
use crate::render::{self, HUD_H, HUD_W, HudScene};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use std::time::{Duration, Instant};
use tiny_skia::{Pixmap, PixmapPaint, Transform};
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowLevel};

const MARGIN: f32 = 16.0;
/// На сколько логических пикселей плашка «подъезжает» слева при появлении.
const SLIDE: f32 = 36.0;
const IN_TIME: f32 = 0.40;
const OUT_TIME: f32 = 0.32;
const HOLD_TIME: f32 = 1.4;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Running,
    /// Время с момента завершения, с.
    Finished(f32),
    /// Время с начала ухода, с.
    Leaving(f32),
}

pub struct Hud {
    pub job: u64,
    cancel: Arc<AtomicBool>,
    esc_down: bool,
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    pixmap: Pixmap,
    layer: Pixmap,
    scale: f32,
    origin: PhysicalPosition<i32>,
    last_pos: PhysicalPosition<i32>,
    label: &'static str,
    phase: Phase,
    last_frame: Instant,
    time: f32,
    done: usize,
    total: usize,
    fraction: f32,
    shown_done: f32,
    shimmer: f32,
    failed: bool,
}

impl Hud {
    pub fn open(event_loop: &ActiveEventLoop, job: u64, cancel: Arc<AtomicBool>, target: Format, total: usize) -> Option<Hud> {
        let attrs = Window::default_attributes()
            .with_title("Formater — прогресс")
            .with_inner_size(LogicalSize::new(HUD_W, HUD_H))
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_visible(false)
            .with_active(false)
            .with_window_level(WindowLevel::AlwaysOnTop);
        let attrs = winit::platform::windows::WindowAttributesExtWindows::with_skip_taskbar(attrs, true);
        let window = Arc::new(event_loop.create_window(attrs).ok()?);
        make_click_through(&window);

        let scale = window.scale_factor() as f32;
        let size = window.inner_size();
        let monitor = event_loop.primary_monitor().map(|m| m.position()).unwrap_or_default();
        let margin = (MARGIN * scale).round() as i32;
        let origin = PhysicalPosition::new(monitor.x + margin, monitor.y + margin);

        let context = softbuffer::Context::new(window.clone()).ok()?;
        let mut surface = softbuffer::Surface::new(&context, window.clone()).ok()?;
        surface.resize(size.width.try_into().ok()?, size.height.try_into().ok()?).ok()?;
        let pixmap = Pixmap::new(size.width, size.height)?;
        let layer = Pixmap::new(size.width, size.height)?;

        let start = Self::slide_position(origin, scale, 0.0);
        window.set_outer_position(start);
        window.set_visible(true);
        window.request_redraw();

        Some(Hud {
            job,
            cancel,
            esc_down: escape_down(),
            window,
            surface,
            pixmap,
            layer,
            scale,
            origin,
            last_pos: start,
            label: target.label(),
            phase: Phase::Running,
            last_frame: Instant::now(),
            time: 0.0,
            done: 0,
            total,
            fraction: 0.0,
            shown_done: 0.0,
            shimmer: 0.0,
            failed: false,
        })
    }

    pub fn window_id(&self) -> winit::window::WindowId {
        self.window.id()
    }

    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    pub fn set_progress(&mut self, done: usize, total: usize) {
        self.done = done;
        self.total = total;
    }

    /// Esc (в любом окне): отменяет конвертацию и убирает плашку; после завершения просто закрывает её.
    /// Срабатывает по нажатию, а не по удержанию.
    pub fn poll_escape(&mut self) {
        let down = escape_down();
        let pressed = down && !self.esc_down;
        self.esc_down = down;
        if !pressed {
            return;
        }
        match self.phase {
            Phase::Running => {
                self.cancel.store(true, Ordering::Release);
                self.phase = Phase::Leaving(0.0);
            }
            Phase::Finished(_) => self.phase = Phase::Leaving(0.0),
            Phase::Leaving(_) => {}
        }
    }

    /// Отменяет задание (при вытеснении плашки новой конвертацией).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn finish(&mut self, failed: bool) {
        self.failed = failed;
        if self.phase == Phase::Running {
            self.phase = Phase::Finished(0.0);
        }
    }

    /// Уехала за край — окно можно уничтожать.
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Leaving(t) if t >= OUT_TIME)
    }

    /// Момент следующего кадра: плавно при движении, реже пока идёт работа.
    pub fn next_frame(&self) -> Instant {
        let moving = self.time < IN_TIME || matches!(self.phase, Phase::Leaving(_));
        self.last_frame + Duration::from_millis(if moving { 16 } else { 33 })
    }

    /// Положение при `progress` 0..1 (0 — сдвинуто влево, 1 — на месте).
    fn slide_position(origin: PhysicalPosition<i32>, scale: f32, progress: f32) -> PhysicalPosition<i32> {
        let offset = ((1.0 - progress) * SLIDE * scale).round() as i32;
        PhysicalPosition::new(origin.x - offset, origin.y)
    }

    fn step(&mut self, dt: f32) {
        self.time += dt;
        self.shimmer = (self.shimmer + dt * 0.8).fract();
        let target = if self.total == 0 { 1.0 } else { self.done as f32 / self.total as f32 };
        self.fraction += (target - self.fraction) * (1.0 - (-8.0 * dt).exp());

        match &mut self.phase {
            Phase::Running => {}
            Phase::Finished(t) => {
                *t += dt;
                self.shown_done = (self.shown_done + dt * 4.0).min(1.0);
                self.fraction += (1.0 - self.fraction) * (1.0 - (-14.0 * dt).exp());
                if *t >= HOLD_TIME {
                    self.phase = Phase::Leaving(0.0);
                }
            }
            Phase::Leaving(t) => *t += dt,
        }
    }

    pub fn redraw(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        self.step(dt);

        // Появление и уход: смещение + прозрачность.
        let shown = match self.phase {
            Phase::Leaving(t) => 1.0 - ease_in((t / OUT_TIME).clamp(0.0, 1.0)),
            _ => ease_out((self.time / IN_TIME).clamp(0.0, 1.0)),
        };
        let pos = Self::slide_position(self.origin, self.scale, shown);
        if pos != self.last_pos {
            self.window.set_outer_position(pos);
            self.last_pos = pos;
        }

        let count = format!("{}/{}", self.done, self.total);
        let scene = HudScene {
            fraction: self.fraction,
            shimmer: self.shimmer,
            done: self.shown_done,
            failed: self.failed,
            count: &count,
            label: self.label,
        };
        render::draw_hud(&mut self.layer, self.scale, &scene);

        self.pixmap.fill(tiny_skia::Color::TRANSPARENT);
        let paint = PixmapPaint { opacity: shown, ..PixmapPaint::default() };
        self.pixmap.draw_pixmap(0, 0, self.layer.as_ref(), &paint, Transform::identity(), None);

        if let Ok(mut buffer) = self.surface.buffer_mut() {
            render::blit(&self.pixmap, &mut buffer);
            let _ = buffer.present();
        }
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_in(t: f32) -> f32 {
    t * t
}

/// Плашка не должна перехватывать мышь: пропускаем клики сквозь неё.
/// Окно с прозрачностью DWM становится «слоистым», поэтому задаём полную непрозрачность
/// слоя явно — иначе Windows ничего не нарисует.
fn make_click_through(window: &Window) {
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::UI::WindowsAndMessaging::{LWA_ALPHA, SetLayeredWindowAttributes};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let _ = window.set_cursor_hittest(false);
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(h) = handle.as_raw()
    {
        let hwnd = HWND(h.hwnd.get() as *mut _);
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }
    }
}

fn escape_down() -> bool {
    unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) < 0 }
}
