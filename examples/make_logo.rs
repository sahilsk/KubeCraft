//! Turns the logo picture into a transparent, tightly cropped PNG.
//! cargo run --release --example make_logo -- assets/logo-source.png assets/logo.png
use image::{Rgba, RgbaImage};
use std::collections::VecDeque;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let src = args.get(1).map(String::as_str).unwrap_or("assets/logo-source.png");
    let dst = args.get(2).map(String::as_str).unwrap_or("assets/logo.png");
    let mut img = image::open(src).expect("open logo").to_rgba8();
    let (w, h) = img.dimensions();

    // Background colour: average of the four corners.
    let corners = [img.get_pixel(2, 2), img.get_pixel(w - 3, 2), img.get_pixel(2, h - 3), img.get_pixel(w - 3, h - 3)];
    let bg: [f32; 3] = [0, 1, 2].map(|c| corners.iter().map(|p| p[c] as f32).sum::<f32>() / 4.0);
    let dist = |p: &Rgba<u8>| ((p[0] as f32 - bg[0]).powi(2) + (p[1] as f32 - bg[1]).powi(2) + (p[2] as f32 - bg[2]).powi(2)).sqrt();

    // Flood fill from the edges through background-coloured pixels.
    let mut is_bg = vec![false; (w * h) as usize];
    let mut q = VecDeque::new();
    for x in 0..w {
        q.push_back((x, 0));
        q.push_back((x, h - 1));
    }
    for y in 0..h {
        q.push_back((0, y));
        q.push_back((w - 1, y));
    }
    while let Some((x, y)) = q.pop_front() {
        let i = (y * w + x) as usize;
        if is_bg[i] || dist(img.get_pixel(x, y)) > 34.0 {
            continue;
        }
        is_bg[i] = true;
        if x > 0 { q.push_back((x - 1, y)); }
        if x + 1 < w { q.push_back((x + 1, y)); }
        if y > 0 { q.push_back((x, y - 1)); }
        if y + 1 < h { q.push_back((x, y + 1)); }
    }

    // Grey pockets enclosed by the circuit lines are background too.
    for y in 0..h {
        for x in 0..w {
            if dist(img.get_pixel(x, y)) <= 30.0 {
                is_bg[(y * w + x) as usize] = true;
            }
        }
    }

    // Clear the background; soften pixels that touch it (anti-aliased edges).
    let mut out = img.clone();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if is_bg[i] {
                out.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            } else {
                let near_bg = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)].iter().any(|(dx, dy)| {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    nx >= 0 && ny >= 0 && nx < w as i32 && ny < h as i32 && is_bg[(ny as u32 * w + nx as u32) as usize]
                });
                if near_bg {
                    let d = dist(img.get_pixel(x, y));
                    let a = ((d - 20.0) / 60.0).clamp(0.25, 1.0);
                    let p = img.get_pixel_mut(x, y);
                    p[3] = (a * 255.0) as u8;
                    out.put_pixel(x, y, *p);
                }
            }
        }
    }

    // Crop to what's left, then pad to a square with a small margin.
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if out.get_pixel(x, y)[3] > 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    let cw = x1 - x0 + 1;
    let ch = y1 - y0 + 1;
    let side = cw.max(ch) + 8;
    let mut sq = RgbaImage::new(side, side);
    let ox = (side - cw) / 2;
    let oy = (side - ch) / 2;
    for y in 0..ch {
        for x in 0..cw {
            sq.put_pixel(ox + x, oy + y, *out.get_pixel(x0 + x, y0 + y));
        }
    }
    let big = image::imageops::resize(&sq, 512, 512, image::imageops::FilterType::Lanczos3);
    big.save(dst).expect("save logo");
    let icon = image::imageops::resize(&sq, 256, 256, image::imageops::FilterType::Lanczos3);
    icon.save(dst.replace(".png", "-256.png")).expect("save icon");
    println!("cropped {}x{} → {} (512px) and 256px icon", cw, ch, dst);
}
