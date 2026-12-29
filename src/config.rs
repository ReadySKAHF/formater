//! Конфигурация: `config.toml` рядом с exe.

use crate::format::Format;
use crate::hotkey::Hotkey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Route {
    /// Папка, из которой сторонний конвертер забирает файлы.
    pub input: PathBuf,
    /// Папка, куда конвертер кладёт результат.
    pub output: PathBuf,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Config {
    /// Куда переносить готовые файлы.
    pub destination: PathBuf,
    /// Сочетание клавиш вызова меню, например "Alt+F" или "Ctrl+Shift+F9".
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// true — копировать исходник в конвертер, false — перемещать.
    #[serde(default = "default_copy")]
    pub copy_source: bool,
    #[serde(default)]
    pub routes: BTreeMap<String, Route>,
}

pub fn default_hotkey() -> String {
    Hotkey::default().to_string()
}

fn default_timeout() -> u64 {
    600
}

fn default_copy() -> bool {
    true
}

impl Config {
    pub fn route(&self, from: Format, to: Format) -> Option<&Route> {
        self.routes.get(&Self::route_key(from, to))
    }

    /// Сохраняет конфиг рядом с exe (комментарии шаблона при этом не сохраняются).
    pub fn save(&self) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(Self::path(), text).map_err(|e| e.to_string())
    }

    /// Сочетание из конфига; при ошибке в записи — Alt+F.
    pub fn hotkey(&self) -> Hotkey {
        Hotkey::parse(&self.hotkey).unwrap_or_default()
    }

    /// Ключ маршрута в таблице `routes`.
    pub fn route_key(from: Format, to: Format) -> String {
        format!("{}->{}", from.ext(), to.ext())
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// Путь к config.toml рядом с exe.
    pub fn path() -> PathBuf {
        let exe = std::env::current_exe().unwrap_or_default();
        exe.parent().unwrap_or(Path::new(".")).join("config.toml")
    }

    /// Читает конфиг; если файла нет — создаёт шаблон с рабочими путями по умолчанию.
    pub fn load_or_create() -> Result<Config, String> {
        let path = Self::path();
        if !path.exists() {
            let dir = path.parent().unwrap_or(Path::new("."));
            std::fs::write(&path, default_text(dir)).map_err(|e| e.to_string())?;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Self::parse(&text)
    }
}

fn default_text(base: &Path) -> String {
    let base = base.to_string_lossy().replace('\\', "/");
    let mut text = format!(
        "# Папка, куда переносятся готовые файлы\n\
         destination = \"{base}/converted\"\n\
         # Сочетание клавиш вызова меню: Ctrl, Alt, Shift, Win + клавиша\n\
         hotkey = \"Alt+F\"\n\
         # Сколько секунд ждать результат от конвертера\n\
         timeout_secs = 600\n\
         # true — копировать исходник во вход конвертера, false — перемещать\n\
         copy_source = true\n\n\
         # Для каждой пары: input — вход конвертера, output — его выход\n"
    );
    for from in Format::ALL {
        for to in from.targets() {
            let (f, t) = (from.ext(), to.ext());
            text.push_str(&format!(
                "[routes.\"{f}->{t}\"]\ninput  = \"{base}/converter/{f}_{t}/in\"\n\
                 output = \"{base}/converter/{f}_{t}/out\"\n\n"
            ));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_and_has_all_routes() {
        let cfg = Config::parse(&default_text(Path::new("C:/app"))).unwrap();
        assert_eq!(cfg.timeout_secs, 600);
        assert_eq!(cfg.hotkey(), Hotkey::default());
        assert!(cfg.copy_source);
        for from in Format::ALL {
            for to in from.targets() {
                assert!(cfg.route(from, to).is_some(), "{from:?}->{to:?}");
            }
        }
        assert!(cfg.route(Format::Mp3, Format::Mp3).is_none());
    }

    #[test]
    fn minimal_config_uses_defaults() {
        let cfg = Config::parse("destination = \"D:/out\"").unwrap();
        assert_eq!(cfg.timeout_secs, 600);
        assert_eq!(cfg.hotkey, "Alt+F");
        assert!(cfg.routes.is_empty());
    }
}
