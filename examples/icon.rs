//! 在项目根目录用 cargo run --example icon 生成 Windows 多尺寸应用图标。
//! 32 位 BGRA，四倍子像素采样。小号尺寸保留高对比度外圈，兼容深浅色托盘。
fn sample(x: f32, y: f32) -> Option<u8> {
    let dx = ((x - 32.).abs() - 16.).max(0.);
    let dy = ((y - 32.).abs() - 16.).max(0.);
    let d = dx.hypot(dy);
    if d > 15. {
        return None;
    }
    if d > 13. {
        return Some(208);
    }
    for mid in [21., 43.] {
        if (x - x.clamp(31., 49.)).hypot(y - mid) < 2.8 {
            return Some(250);
        }
        let ring = (x - 17.).hypot(y - mid);
        if ring < 7. && (mid < 30. || ring > 4.) {
            if mid < 30. {
                let check = if x < 16. {
                    y - 22. - (x - 16.)
                } else {
                    y - 22. + (x - 16.)
                };
                if (13.0..=21.0).contains(&x) && (check - 0.7).abs() < 1.5 {
                    return Some(20);
                }
            }
            return Some(250);
        }
    }
    Some((43. - y * 0.45) as u8)
}

fn bitmap(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [40, size, size * 2, 0x200001, 0, 4 * size * size, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    for y in (0..size).rev() {
        for x in 0..size {
            let (mut sum, mut n) = (0u32, 0u32);
            for j in 0..4 {
                for i in 0..4 {
                    let pos = |p: u32| (p as f32 + 0.5) * 16. / size as f32;
                    if let Some(v) = sample(pos(4 * x + i), pos(4 * y + j)) {
                        sum += v as u32;
                        n += 1;
                    }
                }
            }
            let c = (sum / n.max(1)) as u8;
            out.extend([c, c, c, (n * 255 / 16) as u8]);
        }
    }
    out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    out
}

fn main() -> std::io::Result<()> {
    let sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128];
    let mut file = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut pixels = Vec::new();
    for n in sizes {
        let data = bitmap(n);
        file.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        file.extend((data.len() as u32).to_le_bytes());
        file.extend(((6 + 16 * sizes.len() + pixels.len()) as u32).to_le_bytes());
        pixels.extend(data);
    }
    file.extend(pixels);
    std::fs::write("icon.ico", file)
}
