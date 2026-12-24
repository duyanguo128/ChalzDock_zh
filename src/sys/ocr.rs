use std::borrow::Cow;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

const MAX_OCR_PIXELS: u64 = 8192 * 8192;
const MAX_OCR_PREVIEW_CHARS: usize = 48;

struct WinRtApartmentGuard {
    should_uninit: bool,
}

impl WinRtApartmentGuard {
    fn enter_mta() -> Result<Self, String> {
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self {
                should_uninit: true,
            }),
            Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self {
                should_uninit: false,
            }),
            Err(err) => Err(format!("WinRT initialization failed: {err}")),
        }
    }
}

impl Drop for WinRtApartmentGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                RoUninitialize();
            }
        }
    }
}

/// Trims each line, skips empty lines, and joins non-empty lines with `\r\n`.
pub fn format_ocr_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\r\n");
        }
        out.push_str(trimmed);
    }
    out
}

/// Returns `(word_count, single_line_preview_up_to_48_chars)`.
pub fn ocr_preview_summary(text: &str) -> (usize, String) {
    let mut word_count = 0usize;
    let mut collapsed = String::new();

    for word in text.split_whitespace() {
        if word_count > 0 {
            collapsed.push(' ');
        }
        collapsed.push_str(word);
        word_count += 1;
    }

    if collapsed.chars().count() <= MAX_OCR_PREVIEW_CHARS {
        return (word_count, collapsed);
    }

    let mut preview: String = collapsed.chars().take(MAX_OCR_PREVIEW_CHARS - 1).collect();
    let trimmed_len = preview.trim_end().len();
    preview.truncate(trimmed_len);
    preview.push('…');
    (word_count, preview)
}

fn downscale_bgra_box_filter(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    max_dim: u32,
) -> (u32, u32, Vec<u8>) {
    let max_edge = src_w.max(src_h);
    let scale = (max_dim as f64) / (max_edge as f64);
    let out_w = ((src_w as f64) * scale).floor().clamp(1.0, max_dim as f64) as u32;
    let out_h = ((src_h as f64) * scale).floor().clamp(1.0, max_dim as f64) as u32;

    let mut out = Vec::with_capacity((out_w as usize) * (out_h as usize) * 4);
    let stride = src_w as usize;

    for dst_y in 0..out_h {
        let sy0 = (u64::from(dst_y) * u64::from(src_h) / u64::from(out_h)) as u32;
        let sy1 = ((u64::from(dst_y + 1) * u64::from(src_h)).div_ceil(u64::from(out_h)) as u32)
            .max(sy0 + 1)
            .min(src_h);

        for dst_x in 0..out_w {
            let sx0 = (u64::from(dst_x) * u64::from(src_w) / u64::from(out_w)) as u32;
            let sx1 = ((u64::from(dst_x + 1) * u64::from(src_w)).div_ceil(u64::from(out_w))
                as u32)
                .max(sx0 + 1)
                .min(src_w);

            let mut sum_b = 0u64;
            let mut sum_g = 0u64;
            let mut sum_r = 0u64;
            let mut sum_a = 0u64;
            let mut count = 0u64;

            for sy in sy0..sy1 {
                let row_base = (sy as usize) * stride * 4;
                for sx in sx0..sx1 {
                    let idx = row_base + (sx as usize) * 4;
                    sum_b += u64::from(bgra[idx]);
                    sum_g += u64::from(bgra[idx + 1]);
                    sum_r += u64::from(bgra[idx + 2]);
                    sum_a += u64::from(bgra[idx + 3]);
                    count += 1;
                }
            }

            let half = count / 2;
            out.push(((sum_b + half) / count) as u8);
            out.push(((sum_g + half) / count) as u8);
            out.push(((sum_r + half) / count) as u8);
            out.push(((sum_a + half) / count) as u8);
        }
    }

    (out_w, out_h, out)
}

fn format_ocr_engine_init_error(err_code: i32, available_lang_count: Option<u32>) -> String {
    if available_lang_count == Some(0) {
        "No Windows OCR language pack installed".to_string()
    } else {
        format!("Windows OCR engine unavailable (0x{:08X})", err_code as u32)
    }
}

/// Extracts recognized text offline from a top-down 32-bit BGRA buffer using Windows WinRT OCR.
pub fn extract_text_from_bgra(width: u32, height: u32, bgra: &[u8]) -> Result<String, String> {
    if width == 0 || height == 0 {
        return Err("OCR image dimensions must be non-zero".to_string());
    }
    let pixel_count = u64::from(width) * u64::from(height);
    if pixel_count > MAX_OCR_PIXELS {
        return Err("OCR image exceeds maximum supported pixel budget".to_string());
    }
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "OCR image dimensions overflow buffer size".to_string())?;
    if bgra.len() != expected_len {
        return Err(format!(
            "OCR BGRA buffer length mismatch: expected {expected_len}, got {}",
            bgra.len()
        ));
    }

    let _apartment = WinRtApartmentGuard::enter_mta()?;

    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|err| {
        let lang_count = OcrEngine::AvailableRecognizerLanguages()
            .and_then(|langs| langs.Size())
            .ok();
        format_ocr_engine_init_error(err.code().0, lang_count)
    })?;

    let max_dim = OcrEngine::MaxImageDimension()
        .map_err(|err| format!("Failed to query OCR max dimension: {err}"))?;

    let (ocr_w, ocr_h, ocr_pixels): (u32, u32, Cow<'_, [u8]>) =
        if max_dim > 0 && (width > max_dim || height > max_dim) {
            let (dw, dh, scaled) = downscale_bgra_box_filter(bgra, width, height, max_dim);
            (dw, dh, Cow::Owned(scaled))
        } else {
            (width, height, Cow::Borrowed(bgra))
        };

    let ocr_w_i32 =
        i32::try_from(ocr_w).map_err(|_| "OCR image width exceeds i32 range".to_string())?;
    let ocr_h_i32 =
        i32::try_from(ocr_h).map_err(|_| "OCR image height exceeds i32 range".to_string())?;

    let writer =
        DataWriter::new().map_err(|err| format!("Failed to create WinRT DataWriter: {err}"))?;
    writer
        .WriteBytes(&ocr_pixels)
        .map_err(|err| format!("Failed to write BGRA bytes to DataWriter: {err}"))?;
    let buffer = writer
        .DetachBuffer()
        .map_err(|err| format!("Failed to detach WinRT buffer: {err}"))?;

    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        ocr_w_i32,
        ocr_h_i32,
        BitmapAlphaMode::Premultiplied,
    )
    .map_err(|err| format!("Failed to create SoftwareBitmap for OCR: {err}"))?;

    let result = engine
        .RecognizeAsync(&bitmap)
        .map_err(|err| format!("Failed to start WinRT OCR recognition: {err}"))?
        .get()
        .map_err(|err| format!("WinRT OCR recognition failed: {err}"))?;

    let lines = result
        .Lines()
        .map_err(|err| format!("Failed to read OCR lines: {err}"))?;
    let mut collected = Vec::with_capacity(lines.Size().unwrap_or(0) as usize);
    for line in &lines {
        if let Ok(text) = line.Text() {
            collected.push(text.to_string());
        }
    }

    Ok(format_ocr_lines(collected.iter().map(String::as_str)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_ocr_lines_trims_skips_empty_and_joins_crlf() {
        let lines = ["  Hello world  ", "", "   \t ", "Second line", "  Third  "];
        assert_eq!(
            format_ocr_lines(lines),
            "Hello world\r\nSecond line\r\nThird"
        );
        assert_eq!(format_ocr_lines(["", "   "]), "");
        assert_eq!(format_ocr_lines(std::iter::empty::<&str>()), "");
    }

    #[test]
    fn ocr_preview_summary_counts_words_and_caps_at_48_chars() {
        assert_eq!(ocr_preview_summary("   \n\t  "), (0, String::new()));
        assert_eq!(
            ocr_preview_summary("Hello\r\n  world   from\tOCR"),
            (4, "Hello world from OCR".to_string())
        );

        let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda";
        let (words, preview) = ocr_preview_summary(long);
        assert_eq!(words, 11);
        assert!(preview.chars().count() <= 48);
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn extract_text_from_bgra_validates_dimensions_and_buffer_len() {
        assert!(extract_text_from_bgra(0, 10, &[]).is_err());
        assert!(extract_text_from_bgra(10, 0, &[]).is_err());
        assert!(extract_text_from_bgra(4, 4, &[]).is_err());
        assert!(extract_text_from_bgra(4, 4, &[0u8; 4 * 4 * 4 - 1]).is_err());
        assert!(extract_text_from_bgra(4, 4, &[0u8; 4 * 4 * 4 + 4]).is_err());
        assert!(extract_text_from_bgra(8193, 8193, &[]).is_err());
    }

    #[test]
    fn downscale_bgra_box_filter_respects_max_dim() {
        let src = vec![120u8; 10 * 4 * 4];
        let (w, h, out) = downscale_bgra_box_filter(&src, 10, 4, 5);
        assert_eq!((w, h), (5, 2));
        assert_eq!(out.len(), 5 * 2 * 4);
        assert!(out.iter().all(|&b| b == 120));
    }

    #[test]
    fn ocr_engine_init_error_distinguishes_missing_packs_from_hresult_failures() {
        assert_eq!(
            format_ocr_engine_init_error(-2147467259, Some(0)),
            "No Windows OCR language pack installed"
        );
        assert_eq!(
            format_ocr_engine_init_error(-2147467259, Some(2)),
            "Windows OCR engine unavailable (0x80004005)"
        );
        assert_eq!(
            format_ocr_engine_init_error(-2147024891, None),
            "Windows OCR engine unavailable (0x80070005)"
        );
    }
}
