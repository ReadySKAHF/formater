#![cfg_attr(not(test), windows_subsystem = "windows")]

mod config;
mod format;
mod gdi_text;
mod hotkey;
mod hud;
mod jobs;
mod menu;
mod render;
mod settings;
mod shell;

use config::Config;
use format::Format;
use hud::Hud;
use menu::{Action, Menu};
use settings::Settings;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

/// События, которые потоки оболочки и конвертации шлют главному циклу.
pub enum UserEvent {
    Show { files: Vec<(PathBuf, Format)>, cursor: (i32, i32) },
    Progress { job: u64, done: usize, total: usize },
    Done { job: u64, failed: usize },
    OpenSettings,
    Quit,
}

struct App {
    proxy: winit::event_loop::EventLoopProxy<UserEvent>,
    menu: Option<Menu>,
    hud: Option<Hud>,
    settings: Option<Settings>,
    next_job: u64,
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Show { files, cursor } => {
                self.menu = None;
                // Конфиг читается при каждом показе: правки действуют без перезапуска.
                match Config::load_or_create() {
                    Ok(cfg) => self.menu = Menu::open(event_loop, files, cursor, cfg.into()),
                    Err(e) => shell::balloon("Formater: ошибка config.toml", &e),
                }
            }
            UserEvent::Progress { job, done, total } => {
                if let Some(hud) = self.hud.as_mut().filter(|h| h.job == job) {
                    hud.set_progress(done, total);
                }
            }
            UserEvent::Done { job, failed } => {
                if let Some(hud) = self.hud.as_mut().filter(|h| h.job == job) {
                    hud.finish(failed > 0);
                }
            }
            UserEvent::OpenSettings => match &self.settings {
                Some(settings) => settings.focus(),
                None => match Config::load_or_create() {
                    Ok(cfg) => self.settings = Settings::open(event_loop, cfg),
                    Err(e) => shell::balloon("Formater: ошибка config.toml", &e),
                },
            },
            UserEvent::Quit => event_loop.exit(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(hud) = self.hud.as_mut().filter(|h| h.window_id() == id) {
            if matches!(event, WindowEvent::RedrawRequested) {
                hud.redraw();
            }
            if hud.is_finished() {
                self.hud = None;
            }
            return;
        }

        if let Some(settings) = self.settings.as_mut().filter(|s| s.window_id() == id) {
            if matches!(settings.handle_event(&event), settings::Action::Close) {
                self.settings = None;
            }
            return;
        }

        let Some(menu) = self.menu.as_mut().filter(|m| m.window_id() == id) else { return };
        match menu.handle_event(&event) {
            Action::None => {}
            Action::Close => self.menu = None,
            Action::Convert(files, target, cfg) => {
                let job = self.next_job;
                self.next_job += 1;
                let total = files.iter().filter(|(_, from)| *from != target).count();
                // Новая конвертация вытесняет старую плашку — её задание отменяем.
                if let Some(old) = self.hud.take() {
                    old.cancel();
                }
                let cancel = Arc::new(AtomicBool::new(false));
                self.hud = Hud::open(event_loop, job, cancel.clone(), target, total);
                jobs::spawn(job, cfg, files, target, cancel, self.proxy.clone());
            }
        }
        if self.menu.as_ref().is_some_and(Menu::is_finished) {
            self.menu = None;
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        // Кадр по таймеру: перерисовка запрашивается только здесь, а не в about_to_wait,
        // иначе цикл redraw → about_to_wait → redraw крутился бы без пауз.
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            if let Some(menu) = &self.menu {
                menu.request_redraw();
            }
            if let Some(hud) = self.hud.as_mut() {
                hud.poll_escape();
                hud.request_redraw();
            }
            if let Some(settings) = &self.settings {
                settings.request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let menu = self.menu.as_ref().filter(|m| m.animating()).map(Menu::next_frame);
        let hud = self.hud.as_ref().map(Hud::next_frame);
        let settings = self.settings.as_ref().filter(|s| s.animating()).map(Settings::next_frame);
        match menu.into_iter().chain(hud).chain(settings).min() {
            Some(next) => event_loop.set_control_flow(ControlFlow::WaitUntil(next)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    // Одна копия на пользователя.
    let _guard = unsafe { CreateMutexW(None, true, w!("Local\\FormaterSingleInstance")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }

    let Ok(event_loop) = EventLoop::<UserEvent>::with_user_event().build() else { return };
    let hotkey = Config::load_or_create().map(|c| c.hotkey()).unwrap_or_default();
    shell::start(event_loop.create_proxy(), hotkey);
    if std::env::args().any(|a| a == "--settings") {
        let _ = event_loop.create_proxy().send_event(UserEvent::OpenSettings);
    }
    let mut app = App { proxy: event_loop.create_proxy(), menu: None, hud: None, settings: None, next_job: 0 };
    let _ = event_loop.run_app(&mut app);
    shell::remove_tray();
}
