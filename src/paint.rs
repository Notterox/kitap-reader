//! Rounded rectangles with a gamma-corrected anti-aliased edge.
//!
//! egui feathers shapes with a 1-pixel alpha ramp and blends in sRGB (gamma)
//! space. For a light fill on a dark background, a half-covered edge pixel
//! comes out much darker than it should, so curves look eroded and jagged.
//! Here the ramp's alpha is chosen per coverage step so the gamma-space blend
//! matches a linear-light blend against the known background.

use egui::{Color32, Mesh, Painter, Pos2, Rect, Vec2, vec2};

fn to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn to_gamma(l: f32) -> f32 {
    let g = if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    g * 255.0
}

/// Alpha for painting `fg` over `bg` so a pixel with geometric coverage `c`
/// looks like the linear-light mix of the two.
fn corrected_alpha(fg: Color32, bg: Color32, c: f32) -> f32 {
    let pairs = [(fg.r(), bg.r()), (fg.g(), bg.g()), (fg.b(), bg.b())];
    let (f, b) = pairs.into_iter().max_by_key(|(f, b)| (*f as i32 - *b as i32).abs()).unwrap_or((0, 0));
    if (f as i32 - b as i32).abs() < 6 {
        return c;
    }
    let target = to_gamma(c * to_linear(f) + (1.0 - c) * to_linear(b));
    ((target - b as f32) / (f as f32 - b as f32)).clamp(0.0, 1.0)
}

/// Snaps a rect to physical pixels so straight edges are crisp.
fn snap(rect: Rect, ppp: f32) -> Rect {
    let s = |p: Pos2| Pos2::new((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp);
    Rect::from_min_max(s(rect.min), s(rect.max))
}

/// A rounded rectangle with a border of `width` points, drawn as two smooth
/// fills (border colour, then `fill` inset). `fill` may be transparent to
/// show `bg` through, as for an outline around an image.
pub fn bordered_rect(painter: &Painter, rect: Rect, radius: f32, width: f32, border: Color32, fill: Color32, bg: Color32) {
    let ppp = painter.ctx().pixels_per_point();
    let rect = snap(rect, ppp);
    let w = ((width * ppp).round().max(1.0)) / ppp;
    rounded_rect(painter, rect, radius, border, bg);
    let inner_fill = if fill.a() == 0 { bg } else { fill };
    rounded_rect(painter, rect.shrink(w), (radius - w).max(0.0), inner_fill, border);
}

/// Fills a rounded rectangle; `bg` is the colour behind it (used only to
/// shape the edge ramp). `radius` is clamped to a full pill.
pub fn rounded_rect(painter: &Painter, rect: Rect, radius: f32, fill: Color32, bg: Color32) {
    if !rect.is_positive() || fill.a() == 0 {
        return;
    }
    let ppp = painter.ctx().pixels_per_point();
    let px = 1.0 / ppp;
    let rect = snap(rect, ppp);
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    // Segments per corner: about one per 1.5 px of arc.
    let seg = ((r * ppp * std::f32::consts::FRAC_PI_2) / 1.5).ceil().clamp(2.0, 64.0) as usize;
    let corners = [
        (rect.right_top() + vec2(-r, r), -90.0f32),
        (rect.right_bottom() + vec2(-r, -r), 0.0),
        (rect.left_bottom() + vec2(r, -r), 90.0),
        (rect.left_top() + vec2(r, r), 180.0),
    ];
    let mut boundary: Vec<(Pos2, Vec2)> = Vec::with_capacity(4 * (seg + 1));
    for (centre, start) in corners {
        for i in 0..=seg {
            let a = (start + 90.0 * i as f32 / seg as f32).to_radians();
            let n = vec2(a.cos(), a.sin());
            boundary.push((centre + n * r, n));
        }
    }

    // Rings from inside (full coverage) to outside (none), 1 px wide in total.
    const RINGS: [(f32, f32); 5] = [(-0.5, 1.0), (-0.25, 0.75), (0.0, 0.5), (0.25, 0.25), (0.5, 0.0)];
    let colors: Vec<Color32> = RINGS.iter().map(|&(_, c)| fill.gamma_multiply(corrected_alpha(fill, bg, c))).collect();

    let mut mesh = Mesh::default();
    let n = boundary.len() as u32;
    let k = RINGS.len() as u32;
    for &(p, normal) in &boundary {
        for (j, &(d, _)) in RINGS.iter().enumerate() {
            mesh.colored_vertex(p + normal * (d * px), colors[j]);
        }
    }
    // Strips between neighbouring rings.
    for i in 0..n {
        let next = (i + 1) % n;
        for j in 0..k - 1 {
            let (a, b) = (i * k + j, i * k + j + 1);
            let (c, d) = (next * k + j, next * k + j + 1);
            mesh.add_triangle(a, b, d);
            mesh.add_triangle(a, d, c);
        }
    }
    // Solid interior: a fan from the centre over the innermost ring.
    let centre = mesh.vertices.len() as u32;
    mesh.colored_vertex(rect.center(), fill);
    for i in 0..n {
        let next = (i + 1) % n;
        mesh.add_triangle(centre, i * k, next * k);
    }
    painter.add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_ramp_is_gamma_corrected() {
        let (light, dark) = (Color32::from_gray(232), Color32::from_gray(18));
        assert_eq!(corrected_alpha(light, dark, 0.0), 0.0);
        assert!((corrected_alpha(light, dark, 1.0) - 1.0).abs() < 1e-4);
        // Light over dark needs more alpha at half coverage, dark over light less.
        assert!(corrected_alpha(light, dark, 0.5) > 0.65);
        assert!(corrected_alpha(dark, light, 0.5) < 0.35);
        // Nearly equal colours: plain coverage.
        assert_eq!(corrected_alpha(dark, Color32::from_gray(20), 0.5), 0.5);
    }
}
