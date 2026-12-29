//! Поддерживаемые аудиоформаты и правила конвертации.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Format {
    Mp3,
    Wav,
    Pcm,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Mp3, Format::Wav, Format::Pcm];

    pub fn from_path(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?;
        Self::ALL.into_iter().find(|f| f.ext().eq_ignore_ascii_case(ext))
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Mp3 => "mp3",
            Format::Wav => "wav",
            Format::Pcm => "pcm",
        }
    }

    /// Подпись для лепестка (рисуется векторным шрифтом, только заглавные).
    pub fn label(self) -> &'static str {
        match self {
            Format::Mp3 => "MP3",
            Format::Wav => "WAV",
            Format::Pcm => "PCM",
        }
    }

    /// Форматы, в которые можно сконвертировать данный.
    pub fn targets(self) -> [Format; 2] {
        match self {
            Format::Mp3 => [Format::Wav, Format::Pcm],
            Format::Wav => [Format::Mp3, Format::Pcm],
            Format::Pcm => [Format::Mp3, Format::Wav],
        }
    }
}

/// Лепестки для набора исходных форматов: все форматы, в которые
/// можно превратить хотя бы один файл выделения.
pub fn petals_for(sources: &[Format]) -> Vec<Format> {
    Format::ALL
        .into_iter()
        .filter(|target| sources.iter().any(|src| src != target))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_format_case_insensitively() {
        assert_eq!(Format::from_path(Path::new("a/b/Song.MP3")), Some(Format::Mp3));
        assert_eq!(Format::from_path(Path::new("x.wav")), Some(Format::Wav));
        assert_eq!(Format::from_path(Path::new("x.pcm")), Some(Format::Pcm));
        assert_eq!(Format::from_path(Path::new("x.txt")), None);
        assert_eq!(Format::from_path(Path::new("noext")), None);
    }

    #[test]
    fn targets_follow_the_spec() {
        assert_eq!(Format::Mp3.targets(), [Format::Wav, Format::Pcm]);
        assert_eq!(Format::Wav.targets(), [Format::Mp3, Format::Pcm]);
        assert_eq!(Format::Pcm.targets(), [Format::Mp3, Format::Wav]);
    }

    #[test]
    fn petals_for_single_and_mixed_selection() {
        assert_eq!(petals_for(&[Format::Mp3, Format::Mp3]), vec![Format::Wav, Format::Pcm]);
        assert_eq!(petals_for(&[Format::Mp3, Format::Wav]).len(), 3);
    }
}
