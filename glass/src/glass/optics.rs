//! 光学层先于字形绘制。分组与输入框采样较柔和的背景，外壳和小按钮保留锐利的折射细节。
use super::{ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11ShaderResourceView, Surface};
use crate::{
    app::App,
    gfx,
    theme::{self, argb, over, GlassMode, ACCENT},
};
use glass_core::{Material, RoundedRect, Shape};
use glass_d3d11::{GlassControl, GlassItem};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::GdiFlush};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Window,
    Group,
    Primary,
    Secondary,
    Editor,
    Menu,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pane {
    rect: RoundedRect,
    kind: Kind,
}

#[derive(PartialEq)]
pub(super) struct Scene {
    panes: Vec<Pane>,
    mode: GlassMode,
    light: bool,
    frost: u8,
    transparency: u8,
}

impl Scene {
    pub(super) fn new(app: &App) -> Self {
        let mut panes = Vec::with_capacity(6);
        let mut add = |kind, r: RECT, radius: i32| {
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w > 0 && h > 0 {
                panes.push(Pane {
                    kind,
                    rect: RoundedRect::from_rect(
                        r.left as f32,
                        r.top as f32,
                        w as f32,
                        h as f32,
                        radius as f32,
                    ),
                });
            }
        };
        add(
            Kind::Window,
            RECT {
                left: 0,
                top: 0,
                right: app.width,
                bottom: app.height,
            },
            app.s(28),
        );
        add(
            if app.composer.open {
                Kind::Secondary
            } else {
                Kind::Primary
            },
            app.add_button_rect(),
            app.s(24),
        );
        if app.anim_input.value() > 0.001 {
            add(Kind::Editor, app.animated_input_rect(), app.s(30));
        } else {
            let mut r = app.more_rect();
            let inset = app.s(2);
            r.left += inset;
            r.right -= inset;
            r.top += inset;
            r.bottom -= inset;
            add(Kind::Secondary, r, app.s(22));
            if app.tasks.is_empty() {
                add(Kind::Primary, app.empty_plus_rect(), app.s(34));
            }
        }
        for (rc, radius) in app.card_rects() {
            add(Kind::Group, rc, radius);
        }
        if let Some(menu) = app.menu.as_ref() {
            add(Kind::Menu, menu.rect, app.s(21));
        }
        let a = app.appearance;
        Self {
            panes,
            mode: a.glass,
            light: a.palette.light,
            frost: a.frost,
            transparency: a.transparency,
        }
    }
}

pub(super) fn draw_panels(
    app: &App,
    scene: &Scene,
    control: &GlassControl,
    context: &ID3D11DeviceContext,
    source: &ID3D11ShaderResourceView,
    target: &ID3D11RenderTargetView,
) {
    let blur = theme::frost_blur(
        if scene.mode == GlassMode::Clear {
            8.
        } else {
            11.
        },
        scene.frost,
    );
    let scale = app.sf(1.);
    // 两组半径独立。每组调用一次 draw_batch，让库合并相交的模糊采样区域。
    let window = Material {
        bevel: 20.,
        thickness: 22.,
        ior: 1.51,
        dispersion: 0.08,
        blur: blur * 0.55,
        saturation: 1.09,
        exposure: 1.02,
        rim_light: 0.98,
        rim_shadow: 0.42,
        light_dir: [-0.55, -0.84],
        shadow_alpha: 0.,
        ..Material::clear()
    };
    let button = Material {
        bevel: 12.,
        thickness: 20.,
        ior: 1.58,
        dispersion: 0.10,
        shadow_alpha: 0.22,
        shadow_blur: 5.,
        shadow_offset: [0., 3.],
        rim_light: 1.1,
        rim_shadow: 0.58,
        ..window
    };
    let group = Material {
        bevel: 15.,
        thickness: 23.,
        ior: 1.49,
        dispersion: 0.065,
        blur,
        saturation: 1.13,
        exposure: if scene.light { 1.09 } else { 0.92 },
        rim_light: 0.74,
        rim_shadow: 0.40,
        shadow_alpha: 0.20,
        shadow_blur: 7.,
        shadow_offset: [0., 3.],
        light_dir: window.light_dir,
        ..Material::regular()
    };
    let (window, button, group) = (
        window.scaled(scale),
        button.scaled(scale),
        group.scaled(scale),
    );
    let menu = Material {
        shadow_alpha: 0.36,
        shadow_offset: [0., app.sf(5.)],
        shadow_blur: app.sf(10.),
        ..group
    };
    let mut clear = Vec::with_capacity(4);
    let mut frosted = Vec::with_capacity(3);
    for pane in &scene.panes {
        match pane.kind {
            Kind::Menu => frosted.push(GlassItem::new(pane.rect, &menu)),
            Kind::Window => clear.push(GlassItem::new(pane.rect, &window)),
            Kind::Primary | Kind::Secondary => clear.push(GlassItem::new(pane.rect, &button)),
            Kind::Group | Kind::Editor => frosted.push(GlassItem::new(pane.rect, &group)),
        }
    }
    control.draw_batch(context, source, target, control.size(), window.blur, &clear);
    if !frosted.is_empty() {
        control.draw_batch(
            context,
            source,
            target,
            control.size(),
            group.blur,
            &frosted,
        );
    }
}

// 明暗补偿只照顾阅读区。在倒角的窄带内逐渐恢复真实的着色器结果，避免高光被衬底压平。
// 跳过圆角矩形内部的大块像素；像素中心和半径与着色器共享同一 SDF。
fn transmit_rim(pane: Pane, rgba: &[u8], bgra: &mut [u8], width: usize, scale: f32) {
    let shape = pane.rect;
    let [x0, y0, x1, y1] = shape.bbox();
    let band = scale
        * match pane.kind {
            Kind::Window => 5.,
            Kind::Group => 4.5,
            _ => 3.5,
        };
    let margin = band + shape.r;
    let top = y0.max(0.) as usize;
    let bottom = (y1 as usize).min(bgra.len() / (4 * width));
    let left = x0.max(0.) as usize;
    let right = (x1 as usize).min(width);
    if right <= left {
        return;
    }
    for y in top..bottom {
        let py = y as f32 + 0.5;
        let skip = py - y0 > band && y1 - py > band;
        let a = if skip {
            ((x0 + margin).ceil() as usize).min(right)
        } else {
            right
        };
        let b = if skip {
            ((x1 - margin) as usize).max(a)
        } else {
            right
        };
        for x in (left..a).chain(b..right) {
            let depth = -shape.sdf(x as f32 + 0.5, py);
            if depth <= -0.5 || depth >= band {
                continue;
            }
            let i = (y * width + x) * 4;
            let t = 1. - depth.max(0.) / band;
            let weight = t * t * (3. - 2. * t) * (depth + 0.5).min(1.);
            let k = match pane.kind {
                Kind::Primary => 0.49,
                Kind::Window => 0.65,
                _ => 0.58,
            };
            let src = (rgba[i], rgba[i + 1], rgba[i + 2]);
            let base = (bgra[i + 2], bgra[i + 1], bgra[i]);
            let color = over(src, (weight * k * 255.) as u8, base);
            // 对侧环境光在背光边形成窄反射。使用库中的曲面法线和菲涅耳项，
            // 而不是在矩形外沿额外描一圈实线。
            let (r, g, b) = if depth < 1.6 * scale {
                let px = x as f32 + 0.5;
                let dx = shape.sdf(px + 0.5, py) - shape.sdf(px - 0.5, py);
                let dy = shape.sdf(px, py + 0.5) - shape.sdf(px, py - 0.5);
                let n = glass_core::normal_at(depth.max(0.), scale * 12., [dx, dy]);
                let facing = (0.74 * n.normal[0] + 0.67 * n.normal[1]).max(0.);
                let reflection = glass_core::rim_strength(n.cos_i) * facing * weight;
                over((231, 246, 255), (reflection * 137.) as u8, color)
            } else {
                color
            };
            bgra[i..i + 3].copy_from_slice(&[b, g, r]);
        }
    }
}

pub(super) unsafe fn finish_material(app: &App, scene: &Scene, rgba: &[u8], surface: &mut Surface) {
    let pal = app.appearance.palette;
    let width = surface.width as usize;
    for (dst, src) in surface
        .pixels_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(rgba.as_chunks::<4>().0)
    {
        let (r, g, b) =
            pal.glass_color_level(scene.mode, (src[0], src[1], src[2]), scene.transparency);
        *dst = [b, g, r, 255];
    }
    for pane in &scene.panes {
        let (color, alpha) = match pane.kind {
            Kind::Window | Kind::Menu => continue,
            Kind::Group => (
                pal.card,
                pal.card_opacity_level(scene.mode, scene.transparency),
            ),
            Kind::Editor => (pal.card, 186),
            Kind::Secondary => (pal.card, 121),
            Kind::Primary => (ACCENT, 216),
        };
        let [l, t, r, b] = pane.rect.bbox();
        let rc = RECT {
            left: l as i32,
            top: t as i32,
            right: r as i32,
            bottom: b as i32,
        };
        gfx::round_fill(
            surface.dc,
            rc,
            pane.rect.r as i32,
            Some(argb(color, alpha)),
            None,
            0,
        );
    }
    GdiFlush();
    let data = surface.pixels_mut();
    for &pane in &scene.panes {
        if pane.kind == Kind::Menu {
            // 菜单位于最上层，替换其下已经叠加的分组颜色。
            let [l, t, r, b] = pane.rect.bbox();
            for y in t.max(0.) as usize..(b as usize).min(data.len() / 4 / width) {
                for x in l.max(0.) as usize..(r as usize).min(width) {
                    if pane.rect.sdf(x as f32 + 0.5, y as f32 + 0.5) > 0. {
                        continue;
                    }
                    let i = 4 * (y * width + x);
                    let bg = pal.glass_color_level(
                        scene.mode,
                        (rgba[i], rgba[i + 1], rgba[i + 2]),
                        scene.transparency,
                    );
                    let (red, green, blue) = over(pal.card, 177, bg);
                    data[i..i + 4].copy_from_slice(&[blue, green, red, 255]);
                }
            }
        }
        transmit_rim(pane, rgba, data, width, app.sf(1.));
    }
}

pub(super) unsafe fn restore_menu(app: &App, rect: RECT, background: &[u8], surface: &mut Surface) {
    let width = surface.width as usize;
    let height = surface.height as usize;
    let dst = surface.pixels_mut();
    let r = app.s(21);
    let shape = RoundedRect::from_rect(
        rect.left as f32,
        rect.top as f32,
        (rect.right - rect.left) as f32,
        (rect.bottom - rect.top) as f32,
        r as f32,
    );
    let opacity = app.anim_menu.value();
    let left = rect.left.max(0) as usize;
    let right = (rect.right.max(0) as usize).min(width);
    if right <= left {
        return;
    }
    for y in rect.top.max(0) as usize..(rect.bottom.max(0) as usize).min(height) {
        let i = 4 * (y * width + left);
        let end = 4 * (y * width + right);
        if opacity >= 1. && (rect.top + r..rect.bottom - r).contains(&(y as i32)) {
            dst[i..end].copy_from_slice(&background[i..end]);
            continue;
        }
        for x in left..right {
            let a = (0.5 - shape.sdf(x as f32 + 0.5, y as f32 + 0.5)).clamp(0., 1.) * opacity;
            let i = 4 * (y * width + x);
            for k in i..i + 3 {
                dst[k] = (dst[k] as f32 * (1. - a) + background[k] as f32 * a).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optical_rim_keeps_the_type_area_untouched() {
        let pane = Pane {
            kind: Kind::Group,
            rect: RoundedRect::from_rect(4., 4., 100., 56., 16.),
        };
        let mut bgra = [20, 30, 40, 255].repeat(108 * 64);
        let raw = [240, 225, 190, 255].repeat(108 * 64);
        transmit_rim(pane, &raw, &mut bgra, 108, 1.);
        let px = bgra.as_chunks::<4>().0;
        assert_eq!(px[4 * 108 + 4], [20, 30, 40, 255]);
        assert!(px[4 * 108 + 54][2] > 100);
        assert_eq!(px[32 * 108 + 54], [20, 30, 40, 255]);
        assert!(px.iter().all(|p| p[3] == 255));
    }

    #[test]
    fn clipped_slivers_never_sample_outside_the_surface() {
        for height in [1., 2., 9.] {
            let mut bgra = vec![0u8; 24 * 4 * 4];
            let raw = vec![255u8; bgra.len()];
            transmit_rim(
                Pane {
                    kind: Kind::Group,
                    rect: RoundedRect::from_rect(-3., 1., 30., height, 18.),
                },
                &raw,
                &mut bgra,
                24,
                2.,
            );
            assert!(bgra.iter().any(|&v| v != 0));
        }
    }
}
