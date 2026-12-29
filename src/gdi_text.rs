//! Растеризация обычного текста (Segoe UI) средствами GDI в маску прозрачности.
//! Нужна окну настроек: пути и подписи содержат кириллицу и произвольные символы,
//! которых нет в миниатюрном векторном шрифте плашки.

use std::collections::HashMap;
use std::rc::Rc;
use tiny_skia::{Pixmap, PixmapPaint, Transform};
use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetTextExtentPoint32W, OUT_DEFAULT_PRECIS,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows::core::w;

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
}

#[derive(Hash, PartialEq, Eq)]
struct Key {
    text: String,
    px: i32,
    weight: i32,
}

/// Кэш растеризованных строк: белый текст с альфа-каналом, цвет задаётся прозрачностью.
#[derive(Default)]
pub struct TextCache {
    map: HashMap<Key, Option<Rc<Pixmap>>>,
}

impl TextCache {
    fn get(&mut self, text: &str, px: i32, weight: i32) -> Option<Rc<Pixmap>> {
        let key = Key { text: text.to_owned(), px, weight };
        self.map.entry(key).or_insert_with(|| rasterize(text, px, weight).map(Rc::new)).clone()
    }

    pub fn width(&mut self, text: &str, px: i32, weight: i32) -> f32 {
        self.get(text, px, weight).map_or(0.0, |p| p.width() as f32)
    }

    /// Рисует строку; `y` — вертикальный центр, `x` — левый край/центр/правый край по `align`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, target: &mut Pixmap, text: &str, px: i32, weight: i32, x: f32, y: f32, align: Align, opacity: f32) {
        let Some(bitmap) = self.get(text, px, weight) else { return };
        let (w, h) = (bitmap.width() as f32, bitmap.height() as f32);
        let left = match align {
            Align::Left => x,
            Align::Center => x - w / 2.0,
        };
        let paint = PixmapPaint { opacity: opacity.clamp(0.0, 1.0), ..PixmapPaint::default() };
        target.draw_pixmap(left.round() as i32, (y - h / 2.0).round() as i32, (*bitmap).as_ref(), &paint, Transform::identity(), None);
    }

    /// Обрезает строку слева с многоточием так, чтобы она влезла в `max_width` пикселей
    /// (в путях важнее конец).
    pub fn fit_left(&mut self, text: &str, px: i32, weight: i32, max_width: f32) -> String {
        if self.width(text, px, weight) <= max_width {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        let (mut lo, mut hi) = (0, chars.len());
        // Наименьшее смещение, при котором «…хвост» помещается.
        while lo < hi {
            let mid = (lo + hi) / 2;
            let candidate: String = std::iter::once('…').chain(chars[mid..].iter().copied()).collect();
            if self.width(&candidate, px, weight) <= max_width { hi = mid } else { lo = mid + 1 }
        }
        std::iter::once('…').chain(chars[lo..].iter().copied()).collect()
    }
}

fn rasterize(text: &str, px: i32, weight: i32) -> Option<Pixmap> {
    if text.is_empty() {
        return None;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let dc = CreateCompatibleDC(None);
        let font = CreateFontW(
            -px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, font.into());

        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
        let (width, height) = (size.cx + 2, size.cy);

        let result = (|| {
            if width <= 0 || height <= 0 {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let old_bitmap = SelectObject(dc, bitmap.into());
            let _ = SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            let _ = TextOutW(dc, 1, 0, &wide);

            let pixels = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
            let mut out = Pixmap::new(width as u32, height as u32);
            if let Some(out) = out.as_mut() {
                // Белый текст на чёрном: зелёный канал — это покрытие; цвет premultiplied = альфа.
                let (dst_px, _) = out.data_mut().as_chunks_mut::<4>();
                let (src_px, _) = pixels.as_chunks::<4>();
                for (dst, src) in dst_px.iter_mut().zip(src_px) {
                    dst.fill(src[1]);
                }
            }
            SelectObject(dc, old_bitmap);
            let _ = DeleteObject(bitmap.into());
            out
        })();

        SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        result
    }
}
