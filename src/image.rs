//! Captured frames and the pure operations on them: crop, downscale, JPEG, change score.
use crate::geom::Rect;
use std::sync::Arc;

/// One captured frame, 32-bit BGRA rows without padding.
#[derive(Clone)]
pub struct Frame {
    /// Capture time, ms since daemon start.
    pub t_ms: u64,
    pub w: u32,
    pub h: u32,
    pub bgra: Arc<Vec<u8>>,
}

/// Cuts `r` out of the frame, clamped to its bounds; an empty intersection gives a 1x1 frame.
pub fn crop(f: &Frame, r: Rect) -> Frame {
    let x0 = (r.x as i64).clamp(0, f.w as i64);
    let y0 = (r.y as i64).clamp(0, f.h as i64);
    let x1 = (r.x as i64 + r.w.max(0) as i64).clamp(0, f.w as i64);
    let y1 = (r.y as i64 + r.h.max(0) as i64).clamp(0, f.h as i64);
    if x1 <= x0 || y1 <= y0 {
        let px = if f.bgra.len() >= 4 { f.bgra[0..4].to_vec() } else { vec![0, 0, 0, 255] };
        return Frame { t_ms: f.t_ms, w: 1, h: 1, bgra: Arc::new(px) };
    }
    let (x0, y0, x1, y1) = (x0 as usize, y0 as usize, x1 as usize, y1 as usize);
    let stride = f.w as usize * 4;
    let mut out = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        out.extend_from_slice(&f.bgra[y * stride + x0 * 4..y * stride + x1 * 4]);
    }
    Frame { t_ms: f.t_ms, w: (x1 - x0) as u32, h: (y1 - y0) as u32, bgra: Arc::new(out) }
}

/// Source span `[start, end)` covered by destination index `i` when mapping `src` to `dst` cells.
fn span(i: usize, src: usize, dst: usize) -> (usize, usize) {
    let start = i * src / dst;
    let end = ((i + 1) * src).div_ceil(dst).min(src).max(start + 1);
    (start, end)
}

/// Box-filter resample of BGRA data to `dw` x `dh`.
fn resample(f: &Frame, dw: usize, dh: usize) -> Vec<u8> {
    let (sw, sh) = (f.w as usize, f.h as usize);
    let src = &f.bgra;
    let xs: Vec<(usize, usize)> = (0..dw).map(|x| span(x, sw, dw)).collect();
    let mut out = Vec::with_capacity(dw * dh * 4);
    let mut row_sums = vec![0u32; sw * 4];
    for dy in 0..dh {
        let (y0, y1) = span(dy, sh, dh);
        row_sums.iter_mut().for_each(|v| *v = 0);
        for y in y0..y1 {
            let row = &src[y * sw * 4..(y + 1) * sw * 4];
            for (acc, &v) in row_sums.iter_mut().zip(row) {
                *acc += v as u32;
            }
        }
        let rows = (y1 - y0) as u32;
        for &(x0, x1) in &xs {
            let n = rows * (x1 - x0) as u32;
            for c in 0..4 {
                let sum: u32 = (x0..x1).map(|x| row_sums[x * 4 + c]).sum();
                out.push(((sum + n / 2) / n) as u8);
            }
        }
    }
    out
}

/// Downscales so the longest side is at most `max_px`, keeping the aspect ratio; never upscales.
pub fn scale_to_max(f: &Frame, max_px: u32) -> Frame {
    let max_px = max_px.max(1);
    let long = f.w.max(f.h);
    if long <= max_px || f.w == 0 || f.h == 0 {
        return f.clone();
    }
    let (dw, dh) = if f.w >= f.h {
        (max_px, ((f.h as u64 * max_px as u64 + f.w as u64 / 2) / f.w as u64).max(1) as u32)
    } else {
        (((f.w as u64 * max_px as u64 + f.h as u64 / 2) / f.h as u64).max(1) as u32, max_px)
    };
    Frame { t_ms: f.t_ms, w: dw, h: dh, bgra: Arc::new(resample(f, dw as usize, dh as usize)) }
}

/// Encodes the frame as baseline JPEG (`quality` 1–100). Empty on encoder failure.
pub fn to_jpeg(f: &Frame, quality: u8) -> Vec<u8> {
    let f = scale_to_max(f, u16::MAX as u32);
    let mut out = Vec::new();
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    if encoder.encode(&f.bgra, f.w as u16, f.h as u16, jpeg_encoder::ColorType::Bgra).is_err() {
        return Vec::new();
    }
    out
}

const DIFF_W: usize = 64;
const DIFF_H: usize = 36;

/// Frame reduced to a `DIFF_W` x `DIFF_H` grayscale thumbnail.
fn gray_thumb(f: &Frame) -> Vec<u8> {
    resample(f, DIFF_W, DIFF_H)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| ((p[2] as u32 * 77 + p[1] as u32 * 150 + p[0] as u32 * 29) >> 8) as u8)
        .collect()
}

/// How different two frames are, 0.0 (same) to 1.0: mean absolute difference of 64x36
/// grayscale thumbnails. Frames of different sizes score 1.0.
pub fn diff_score(a: &Frame, b: &Frame) -> f32 {
    if a.w != b.w || a.h != b.h || a.w == 0 || a.h == 0 {
        return 1.0;
    }
    let (ta, tb) = (gray_thumb(a), gray_thumb(b));
    let total: u64 = ta.iter().zip(&tb).map(|(&x, &y)| x.abs_diff(y) as u64).sum();
    total as f32 / (255.0 * (DIFF_W * DIFF_H) as f32)
}

/// True when every pixel is within 2 (per color channel) of the first one: a minimized
/// window or protected content captures as a flat frame.
pub fn is_blank(f: &Frame) -> bool {
    let Some(first) = f.bgra.get(0..3) else { return true };
    f.bgra.as_chunks::<4>().0.iter().all(|p| (0..3).all(|c| p[c].abs_diff(first[c]) <= 2))
}
