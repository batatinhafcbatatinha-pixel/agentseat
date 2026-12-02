use agentseat::geom::Rect;
use agentseat::image::{crop, diff_score, is_blank, scale_to_max, to_jpeg, Frame};
use std::sync::Arc;

fn solid(w: u32, h: u32, v: u8) -> Frame {
    Frame { t_ms: 0, w, h, bgra: Arc::new([v, v, v, 255].repeat((w * h) as usize)) }
}

fn noise(w: u32, h: u32) -> Frame {
    let mut state: u32 = 12345;
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..w * h {
        for _ in 0..3 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            data.push((state >> 16) as u8);
        }
        data.push(255);
    }
    Frame { t_ms: 0, w, h, bgra: Arc::new(data) }
}

#[test]
fn scale_keeps_aspect() {
    let f = scale_to_max(&solid(5120, 1440, 10), 1280);
    assert_eq!((f.w, f.h), (1280, 360));
    assert_eq!(f.bgra.len(), 1280 * 360 * 4);
    assert_eq!(&f.bgra[0..4], &[10, 10, 10, 255]);
    let tall = scale_to_max(&solid(300, 1200, 0), 600);
    assert_eq!((tall.w, tall.h), (150, 600));
}

#[test]
fn no_upscale() {
    let f = scale_to_max(&solid(640, 480, 0), 1280);
    assert_eq!((f.w, f.h), (640, 480));
}

#[test]
fn crop_clamps() {
    let f = solid(100, 50, 7);
    let c = crop(&f, Rect { x: 80, y: 40, w: 50, h: 50 });
    assert_eq!((c.w, c.h), (20, 10));
    assert_eq!(c.bgra.len(), 20 * 10 * 4);
    let c = crop(&f, Rect { x: -10, y: -10, w: 30, h: 20 });
    assert_eq!((c.w, c.h), (20, 10));
    let e = crop(&f, Rect { x: 200, y: 200, w: 10, h: 10 });
    assert_eq!((e.w, e.h), (1, 1));
    assert_eq!(e.bgra.len(), 4);
}

#[test]
fn jpeg_starts_with_ffd8_and_ultrawide_under_1mb() {
    let f = scale_to_max(&noise(5120, 1440), 1280);
    let jpeg = to_jpeg(&f, 70);
    assert_eq!(&jpeg[0..2], &[0xFF, 0xD8]);
    assert!(jpeg.len() < 1_000_000, "jpeg is {} bytes", jpeg.len());
}

#[test]
fn diff_identical_zero() {
    let f = noise(320, 200);
    assert_eq!(diff_score(&f, &f.clone()), 0.0);
}

#[test]
fn diff_black_white_one() {
    let s = diff_score(&solid(640, 360, 0), &solid(640, 360, 255));
    assert!((s - 1.0).abs() < 1e-6, "score {s}");
    assert_eq!(diff_score(&solid(640, 360, 0), &solid(320, 360, 0)), 1.0);
}

#[test]
fn diff_small_change_small() {
    let a = solid(1280, 720, 0);
    let mut data = (*a.bgra).clone();
    for y in 100..110 {
        for x in 200..210 {
            let i = (y * 1280 + x) * 4;
            data[i..i + 3].copy_from_slice(&[255, 255, 255]);
        }
    }
    let b = Frame { bgra: Arc::new(data), ..a.clone() };
    let s = diff_score(&a, &b);
    assert!(s > 0.0 && s < 0.02, "score {s}");
}

#[test]
fn blank_detected() {
    assert!(is_blank(&solid(64, 64, 30)));
    assert!(!is_blank(&noise(64, 64)));
}
