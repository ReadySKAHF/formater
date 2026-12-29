//! Окно кругового меню: выбор формата. Конвертацию показывает плашка (`hud.rs`).

use crate::config::Config;
use crate::format::{Format, petals_for};
use crate::render::{self, DESIGN_SIZE, Hit, PetalView, Scene};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::platform::windows::WindowAttributesExtWindows;
use winit::window::{Window, WindowLevel};

/// Что приложению нужно сделать по итогам события окна.
pub enum Action {
    None,
    /// Закрыть окно немедленно.
    Close,
    Convert(Vec<(PathBuf, Format)>, Format, Arc<Config>),
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Choosing,
    /// Время с начала схлопывания, с.
    Closing(f32),
}

const OPEN_TIME: f32 = 0.40;
const CLOSE_TIME: f32 = 0.26;
const STAGGER: f32 = 0.06;
/// Первые мгновения игнорируем потерю фокуса: система ещё передаёт его окну.
const FOCUS_GRACE: f32 = 0.4;

pub struct Menu {
    window: Arc<Window>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    pixmap: Pixmap,
    files: Vec<(PathBuf, Format)>,
    targets: Vec<Format>,
    cfg: Arc<Config>,
    phase: Phase,
    chosen: Option<usize>,
    last_frame: Instant,
    time: f32,
    cursor: (f32, f32),
    hovered: Option<usize>,
    /// Анимационное состояние лепестков: (появление, наведение).
    petals: Vec<(f32, f32)>,
    text: String,
}

impl Menu {
    pub fn open(
        event_loop: &ActiveEventLoop,
        files: Vec<(PathBuf, Format)>,
        cursor: (i32, i32),
        cfg: Arc<Config>,
    ) -> Option<Menu> {
        let sources: Vec<Format> = files.iter().map(|(_, f)| *f).collect();
        let targets = petals_for(&sources);

        let attrs = Window::default_attributes()
            .with_title("Formater")
            .with_inner_size(LogicalSize::new(DESIGN_SIZE, DESIGN_SIZE))
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_visible(false)
            .with_skip_taskbar(true)
            .with_window_level(WindowLevel::AlwaysOnTop);
        let window = Arc::new(event_loop.create_window(attrs).ok()?);

        let size = window.inner_size();
        window.set_outer_position(clamp_to_monitor(event_loop, cursor, size.width as i32, size.height as i32));

        let context = softbuffer::Context::new(window.clone()).ok()?;
        let mut surface = softbuffer::Surface::new(&context, window.clone()).ok()?;
        surface.resize(size.width.try_into().ok()?, size.height.try_into().ok()?).ok()?;
        let pixmap = Pixmap::new(size.width, size.height)?;

        window.set_visible(true);
        window.focus_window();
        window.request_redraw();

        let text = files.len().to_string();
        Some(Menu {
            window,
            surface,
            pixmap,
            files,
            petals: vec![(0.0, 0.0); targets.len()],
            targets,
            cfg,
            phase: Phase::Choosing,
            chosen: None,
            last_frame: Instant::now(),
            time: 0.0,
            cursor: (-1.0, -1.0),
            hovered: None,
            text,
        })
    }

    pub fn window_id(&self) -> winit::window::WindowId {
        self.window.id()
    }

    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    /// Нужно ли перерисовывать кадры: в покое окно не тратит CPU.
    pub fn animating(&self) -> bool {
        let opening = self.time < OPEN_TIME + STAGGER * self.targets.len() as f32 + 0.1;
        let settling = self.petals.iter().enumerate().any(|(i, &(_, h))| (h - self.hover_target(i)).abs() > 0.003);
        matches!(self.phase, Phase::Closing(_)) || opening || settling
    }

    /// Момент следующего кадра (~60 к/с).
    pub fn next_frame(&self) -> Instant {
        self.last_frame + Duration::from_millis(16)
    }

    /// Схлопывание закончилось — окно можно уничтожать.
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Closing(t) if t >= CLOSE_TIME)
    }

    pub fn handle_event(&mut self, event: &WindowEvent) -> Action {
        match event {
            WindowEvent::CloseRequested => Action::Close,
            WindowEvent::Focused(false) if self.time > FOCUS_GRACE => {
                self.begin_close(None);
                Action::None
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Escape) =>
            {
                self.begin_close(None);
                Action::None
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x as f32, position.y as f32);
                self.hovered = match self.hit() {
                    Hit::Petal(i) => Some(i),
                    _ => None,
                };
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

    fn hit(&self) -> Hit {
        render::hit_test(self.pixmap.width() as f32, self.targets.len(), self.cursor.0, self.cursor.1)
    }

    fn click(&mut self) -> Action {
        if self.phase != Phase::Choosing {
            return Action::None;
        }
        match self.hit() {
            Hit::Petal(i) => {
                self.begin_close(Some(i));
                Action::Convert(self.files.clone(), self.targets[i], self.cfg.clone())
            }
            _ => {
                self.begin_close(None);
                Action::None
            }
        }
    }

    fn begin_close(&mut self, chosen: Option<usize>) {
        if self.phase == Phase::Choosing {
            self.phase = Phase::Closing(0.0);
            self.chosen = chosen;
            self.window.request_redraw();
        }
    }

    fn hover_target(&self, i: usize) -> f32 {
        let active = match self.phase {
            Phase::Choosing => self.hovered,
            Phase::Closing(_) => self.chosen,
        };
        if active == Some(i) { 1.0 } else { 0.0 }
    }

    fn step(&mut self, dt: f32) {
        self.time += dt;
        let follow = |rate: f32| 1.0 - (-rate * dt).exp();
        let closing = matches!(self.phase, Phase::Closing(_));

        for i in 0..self.petals.len() {
            let hover_target = self.hover_target(i);
            let chosen = self.chosen == Some(i);
            let (appear, hover) = &mut self.petals[i];
            if closing {
                // Выбранный лепесток уходит чуть позже остальных.
                *appear += (0.0 - *appear) * follow(if chosen { 9.0 } else { 16.0 });
            } else {
                *appear = ease_out_back(((self.time - STAGGER * i as f32) / OPEN_TIME).clamp(0.0, 1.0));
            }
            *hover += (hover_target - *hover) * follow(15.0);
        }
        if let Phase::Closing(t) = &mut self.phase {
            *t += dt;
        }
    }

    fn redraw(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
        self.step(dt);

        let mut open = ease_out_back((self.time / OPEN_TIME).clamp(0.0, 1.0)).min(1.0);
        if let Phase::Closing(t) = self.phase {
            open *= 1.0 - (t / CLOSE_TIME).clamp(0.0, 1.0);
        }
        let views: Vec<PetalView> = self
            .targets
            .iter()
            .zip(&self.petals)
            .map(|(f, &(appear, hover))| PetalView { label: f.label(), appear, hover })
            .collect();
        render::draw_menu(&mut self.pixmap, &Scene { open, petals: &views, text: &self.text });

        if let Ok(mut buffer) = self.surface.buffer_mut() {
            render::blit(&self.pixmap, &mut buffer);
            let _ = buffer.present();
        }
    }
}

/// Позиция окна так, чтобы центр совпал с курсором, но окно осталось на мониторе.
fn clamp_to_monitor(event_loop: &ActiveEventLoop, cursor: (i32, i32), w: i32, h: i32) -> PhysicalPosition<i32> {
    let (mut x, mut y) = (cursor.0 - w / 2, cursor.1 - h / 2);
    let monitor = event_loop.available_monitors().find(|m| {
        let (p, s) = (m.position(), m.size());
        (p.x..p.x + s.width as i32).contains(&cursor.0) && (p.y..p.y + s.height as i32).contains(&cursor.1)
    });
    if let Some(m) = monitor {
        let (p, s) = (m.position(), m.size());
        x = x.clamp(p.x, (p.x + s.width as i32 - w).max(p.x));
        y = y.clamp(p.y, (p.y + s.height as i32 - h).max(p.y));
    }
    PhysicalPosition::new(x, y)
}

/// Пружинное «перелетающее» замедление.
pub fn ease_out_back(t: f32) -> f32 {
    const C1: f32 = 1.70158;
    const C3: f32 = C1 + 1.0;
    1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
}
