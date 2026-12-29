//! Передача файлов сторонним конвертерам и ожидание результата.
//!
//! Каждый запуск конвертации живёт в собственном коротком потоке: в простое
//! программа не держит ни потоков, ни таймеров.

use crate::config::Config;
use crate::format::Format;
use crate::{shell, UserEvent};
use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use winit::event_loop::EventLoopProxy;

const POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub ok: usize,
    pub failed: usize,
    pub errors: Vec<String>,
    /// Пользователь отменил конвертацию (Esc).
    pub cancelled: bool,
}

/// Файл, результат которого мы ждём в выходной папке конвертера.
struct Pending {
    /// Исходный файл и его копия во входной папке конвертера (для отмены).
    source: PathBuf,
    input: PathBuf,
    expected: PathBuf,
    /// Состояние выходного файла до отправки (остаток прошлого запуска): `(время изменения, размер)`.
    /// Сравнение с самим файлом, а не с часами этого ПК, — часы сетевой машины могут расходиться.
    baseline: Option<(Option<SystemTime>, u64)>,
    last_size: Option<u64>,
}

/// Запускает конвертацию в фоне; прогресс и итог уходят в UI и в трей.
pub fn spawn(
    job: u64,
    cfg: Arc<Config>,
    files: Vec<(PathBuf, Format)>,
    target: Format,
    cancel: Arc<AtomicBool>,
    proxy: EventLoopProxy<UserEvent>,
) {
    std::thread::spawn(move || {
        let report = run(&cfg, &files, target, &cancel, |done, total| {
            let _ = proxy.send_event(UserEvent::Progress { job, done, total });
        });
        if report.cancelled {
            return;
        }
        let _ = proxy.send_event(UserEvent::Done { job, failed: report.failed });
        shell::balloon("Formater", &summary(&report, target));
    });
}

fn summary(report: &Report, target: Format) -> String {
    let mut text = format!("Готово в {}: {}", target.label(), report.ok);
    if report.failed > 0 {
        text += &format!(", ошибок: {}", report.failed);
        if let Some(first) = report.errors.first() {
            text += &format!("\n{first}");
        }
    }
    text
}

/// Основная логика: положить файлы в конвертер, дождаться результатов,
/// перенести их в папку назначения. `progress(done, total)` вызывается по мере готовности.
pub fn run(
    cfg: &Config,
    files: &[(PathBuf, Format)],
    target: Format,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Report {
    let mut report = Report::default();
    let mut pending: Vec<Pending> = Vec::new();

    for (path, from) in files.iter().filter(|(_, from)| *from != target) {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        match submit(cfg, path, *from, target) {
            Ok(item) => pending.push(item),
            Err(e) => {
                report.failed += 1;
                report.errors.push(e);
            }
        }
    }

    let total = pending.len() + report.failed;
    let deadline = Instant::now() + Duration::from_secs(cfg.timeout_secs);
    progress(report.ok + report.failed, total);

    while !pending.is_empty() && Instant::now() < deadline && !cancel.load(Ordering::Acquire) {
        std::thread::sleep(POLL_INTERVAL);
        let mut i = 0;
        while i < pending.len() {
            if !is_ready(&mut pending[i]) {
                i += 1;
                continue;
            }
            let item = pending.swap_remove(i);
            match move_into(&item.expected, &cfg.destination) {
                Ok(()) => report.ok += 1,
                Err(e) => {
                    report.failed += 1;
                    report.errors.push(format!("{}: {e}", file_name(&item.expected)));
                }
            }
            progress(report.ok + report.failed, total);
        }
    }

    if cancel.load(Ordering::Acquire) {
        for item in &pending {
            withdraw(cfg, item);
        }
        report.cancelled = true;
        return report;
    }

    for item in pending {
        report.failed += 1;
        report.errors.push(format!("{}: конвертер не успел за {} с", file_name(&item.expected), cfg.timeout_secs));
    }
    report
}

/// Отмена: забираем файл обратно, если конвертер ещё не успел его взять.
/// Уже перенесённые в папку назначения результаты не трогаем.
fn withdraw(cfg: &Config, item: &Pending) {
    if !item.input.exists() {
        return;
    }
    let _ = if cfg.copy_source { fs::remove_file(&item.input) } else { move_file(&item.input, &item.source) };
}

/// Кладёт файл во вход конвертера и описывает, какой результат ждать.
fn submit(cfg: &Config, path: &Path, from: Format, to: Format) -> Result<Pending, String> {
    let route = cfg
        .route(from, to)
        .ok_or_else(|| format!("нет маршрута {}->{} в config.toml", from.ext(), to.ext()))?;
    let name = path.file_name().ok_or("некорректное имя файла")?;
    fs::create_dir_all(&route.input).map_err(|e| format!("{}: {e}", route.input.display()))?;
    fs::create_dir_all(&route.output).map_err(|e| format!("{}: {e}", route.output.display()))?;

    // Снимок выхода — до того, как конвертер получил файл.
    let expected = route.output.join(path.with_extension(to.ext()).file_name().ok_or("некорректное имя")?);
    let baseline = fs::metadata(&expected).ok().map(|m| (m.modified().ok(), m.len()));

    let dst = route.input.join(name);
    let copied = if cfg.copy_source { fs::copy(path, &dst).map(|_| ()) } else { move_file(path, &dst) };
    copied.map_err(|e| format!("{}: {e}", file_name(path)))?;

    Ok(Pending { source: path.to_path_buf(), input: dst, expected, baseline, last_size: None })
}

/// Файл готов, если он новый или изменился по сравнению с состоянием до отправки, не пустой,
/// его размер стабилен между опросами и он открывается эксклюзивно (конвертер закончил запись).
fn is_ready(item: &mut Pending) -> bool {
    let Ok(meta) = fs::metadata(&item.expected) else { return false };
    if item.baseline == Some((meta.modified().ok(), meta.len())) || meta.len() == 0 {
        return false;
    }
    let stable = item.last_size == Some(meta.len());
    item.last_size = Some(meta.len());
    stable && OpenOptions::new().read(true).share_mode(0).open(&item.expected).is_ok()
}

fn move_into(src: &Path, dest_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest_dir)?;
    let dst = unique_path(dest_dir, src.file_name().unwrap_or_default());
    move_file(src, &dst)
}

fn move_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::rename(src, dst).or_else(|_| {
        fs::copy(src, dst)?;
        fs::remove_file(src)
    })
}

/// `name.wav` → `name (1).wav` → `name (2).wav`, если файл уже существует.
pub fn unique_path(dir: &Path, file_name: &std::ffi::OsStr) -> PathBuf {
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }
    let base = Path::new(file_name);
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let ext = base.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("бесконечный итератор")
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Route;
    use std::collections::BTreeMap;
    use std::ffi::OsStr;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("formater-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unique_path_avoids_collisions() {
        let dir = temp_dir("unique");
        assert_eq!(unique_path(&dir, OsStr::new("a.wav")), dir.join("a.wav"));
        fs::write(dir.join("a.wav"), b"x").unwrap();
        assert_eq!(unique_path(&dir, OsStr::new("a.wav")), dir.join("a (1).wav"));
        fs::write(dir.join("a (1).wav"), b"x").unwrap();
        assert_eq!(unique_path(&dir, OsStr::new("a.wav")), dir.join("a (2).wav"));
    }

    #[test]
    fn full_cycle_with_fake_converter() {
        let root = temp_dir("cycle");
        let (input, output, dest) = (root.join("in"), root.join("out"), root.join("dest"));
        let source = root.join("song.mp3");
        fs::write(&source, b"mp3-data").unwrap();
        // Остаток прошлого запуска с тем же именем не должен приниматься за результат.
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("song.wav"), b"stale").unwrap();

        let mut routes = BTreeMap::new();
        routes.insert("mp3->wav".to_string(), Route { input: input.clone(), output: output.clone() });
        let cfg = Config { destination: dest.clone(), hotkey: crate::config::default_hotkey(), timeout_secs: 10, copy_source: true, routes };

        // «Конвертер»: через 600 мс кладёт song.wav в выходную папку.
        let (fake_in, fake_out) = (input.clone(), output.clone());
        let fake = std::thread::spawn(move || {
            while !fake_in.join("song.mp3").exists() {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(600));
            fs::create_dir_all(&fake_out).unwrap();
            fs::write(fake_out.join("song.wav"), b"wav-data").unwrap();
        });

        let mut last = (0, 0);
        let report = run(&cfg, &[(source.clone(), Format::Mp3)], Format::Wav, &AtomicBool::new(false), |d, t| last = (d, t));
        fake.join().unwrap();

        assert_eq!(report, Report { ok: 1, ..Report::default() });
        assert_eq!(last, (1, 1));
        assert_eq!(fs::read(dest.join("song.wav")).unwrap(), b"wav-data");
        assert!(source.exists(), "исходник должен остаться на месте");
        assert!(!output.join("song.wav").exists(), "результат должен быть перенесён");
    }

    #[test]
    fn cancel_stops_waiting_and_withdraws_input() {
        let root = temp_dir("cancel");
        let (input, output) = (root.join("in"), root.join("out"));
        let source = root.join("a.mp3");
        fs::write(&source, b"x").unwrap();
        let mut routes = BTreeMap::new();
        routes.insert("mp3->wav".to_string(), Route { input: input.clone(), output });
        let cfg = Config { destination: root.join("d"), hotkey: crate::config::default_hotkey(), timeout_secs: 30, copy_source: true, routes };

        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(600));
            flag.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let report = run(&cfg, &[(source.clone(), Format::Mp3)], Format::Wav, &cancel, |_, _| {});
        canceller.join().unwrap();

        assert!(report.cancelled);
        assert!(started.elapsed() < Duration::from_secs(5), "ожидание должно прерваться сразу");
        assert!(!input.join("a.mp3").exists(), "копия во входе конвертера должна быть убрана");
        assert!(source.exists());
    }

    #[test]
    fn missing_route_is_reported_as_failure() {
        let root = temp_dir("noroute");
        let source = root.join("a.wav");
        fs::write(&source, b"x").unwrap();
        let cfg = Config { destination: root.join("d"), hotkey: crate::config::default_hotkey(), timeout_secs: 1, copy_source: true, routes: BTreeMap::new() };
        let report = run(&cfg, &[(source, Format::Wav)], Format::Mp3, &AtomicBool::new(false), |_, _| {});
        assert_eq!((report.ok, report.failed), (0, 1));
    }
}
