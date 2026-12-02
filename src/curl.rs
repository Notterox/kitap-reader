//! Book-like page turn: the page folds from its bottom outer corner and is
//! laid over onto the other side, revealing the next page underneath.
//!
//! Both spreads are painted into a scratch layer, tessellated, and then cut up
//! with exact triangle clipping: the flat part of the old page, the revealed
//! new page, and the folded flap (reflected across the fold line). In a
//! two-page spread the flap carries the real next left page (rotated into
//! place); with a single page it shows the paper with the text faintly
//! showing through, as on a real leaf.

use std::f32::consts::PI;

use egui::epaint::{ClippedPrimitive, Primitive, Vertex, WHITE_UV};
use egui::{Color32, Context, Id, LayerId, Mesh, Order, Painter, Pos2, Rect, Shape, TextureId, Vec2, pos2, vec2};

/// Turn length in seconds.
pub const SECS: f64 = 0.55;

/// Dev hook: `BOOK_READER_CURL_AT=0.4` freezes every turn at that point of
/// its timeline, for screenshots.
pub fn frozen() -> Option<f64> {
    static AT: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| std::env::var("BOOK_READER_CURL_AT").ok()?.parse::<f64>().ok().map(|v| v.clamp(0.0, 0.999)))
}

/// Eases a linear 0..1 time into the turn's progress.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Paints with `f` into a scratch layer and returns the tessellated result
/// instead of showing it.
pub fn capture(ctx: &Context, clip: Rect, f: impl FnOnce(&Painter)) -> Vec<ClippedPrimitive> {
    let layer = LayerId::new(Order::Background, Id::unique("page-curl-capture"));
    let painter = Painter::new(ctx.clone(), layer, clip);
    f(&painter);
    let list = ctx.graphics_mut(|g| std::mem::take(g.entry(layer)));
    let shapes = list.all_entries().cloned().collect();
    ctx.tessellate(shapes, ctx.pixels_per_point())
}

/// Half-plane keeping the points with `n · p >= c`.
#[derive(Clone, Copy, Debug)]
struct Plane {
    n: Vec2,
    c: f32,
}

impl Plane {
    fn dist(&self, p: Pos2) -> f32 {
        self.n.dot(p.to_vec2()) - self.c
    }

    fn flipped(self) -> Self {
        Plane { n: -self.n, c: -self.c }
    }
}

fn rect_planes(r: Rect) -> [Plane; 4] {
    [
        Plane { n: vec2(1.0, 0.0), c: r.min.x },
        Plane { n: vec2(-1.0, 0.0), c: -r.max.x },
        Plane { n: vec2(0.0, 1.0), c: r.min.y },
        Plane { n: vec2(0.0, -1.0), c: -r.max.y },
    ]
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

fn lerp_vertex(a: &Vertex, b: &Vertex, t: f32) -> Vertex {
    Vertex { pos: a.pos + (b.pos - a.pos) * t, uv: a.uv + (b.uv - a.uv) * t, color: lerp_color(a.color, b.color, t) }
}

/// Sutherland–Hodgman against one plane.
fn clip_poly(poly: &mut Vec<Vertex>, plane: Plane, tmp: &mut Vec<Vertex>) {
    tmp.clear();
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (&poly[i], &poly[(i + 1) % n]);
        let (da, db) = (plane.dist(a.pos), plane.dist(b.pos));
        if da >= 0.0 {
            tmp.push(*a);
        }
        // Only a strict crossing adds a point; a vertex on the line is kept as is.
        if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
            tmp.push(lerp_vertex(a, b, da / (da - db)));
        }
    }
    std::mem::swap(poly, tmp);
}

/// Accumulates meshes in paint order, merging runs that share a texture.
#[derive(Default)]
struct Out {
    meshes: Vec<Mesh>,
}

impl Out {
    fn mesh(&mut self, texture: TextureId) -> &mut Mesh {
        if self.meshes.last().is_none_or(|m| m.texture_id != texture || m.vertices.len() > 60_000) {
            self.meshes.push(Mesh::with_texture(texture));
        }
        self.meshes.last_mut().unwrap()
    }

    /// Adds a convex polygon as a triangle fan.
    fn poly(&mut self, texture: TextureId, poly: &[Vertex]) {
        if poly.len() < 3 {
            return;
        }
        let mesh = self.mesh(texture);
        let base = mesh.vertices.len() as u32;
        mesh.vertices.extend_from_slice(poly);
        for i in 1..poly.len() as u32 - 1 {
            mesh.add_triangle(base, base + i, base + i + 1);
        }
    }

    /// Clips every triangle of `prims` to its own clip rect and `planes`,
    /// moves it with `map` and scales its colour by `alpha`.
    fn prims(&mut self, prims: &[ClippedPrimitive], planes: &[Plane], map: &dyn Fn(Pos2) -> Pos2, alpha: f32) {
        let mut poly = Vec::with_capacity(8);
        let mut tmp = Vec::with_capacity(8);
        for prim in prims {
            let Primitive::Mesh(mesh) = &prim.primitive else { continue };
            let all: Vec<Plane> = rect_planes(prim.clip_rect).into_iter().chain(planes.iter().copied()).collect();
            for tri in mesh.indices.chunks_exact(3) {
                let v = [mesh.vertices[tri[0] as usize], mesh.vertices[tri[1] as usize], mesh.vertices[tri[2] as usize]];
                let mut inside = true;
                let mut outside = false;
                for p in &all {
                    let d = [p.dist(v[0].pos), p.dist(v[1].pos), p.dist(v[2].pos)];
                    if d.iter().all(|&d| d < 0.0) {
                        outside = true;
                        break;
                    }
                    if d.iter().any(|&d| d < 0.0) {
                        inside = false;
                    }
                }
                if outside {
                    continue;
                }
                poly.clear();
                poly.extend_from_slice(&v);
                if !inside {
                    for p in &all {
                        clip_poly(&mut poly, *p, &mut tmp);
                        if poly.len() < 3 {
                            break;
                        }
                    }
                }
                for vx in &mut poly {
                    vx.pos = map(vx.pos);
                    if alpha < 1.0 {
                        vx.color = vx.color.gamma_multiply(alpha);
                    }
                }
                self.poly(mesh.texture_id, &poly);
            }
        }
    }

    fn paint(self, painter: &Painter) {
        for m in self.meshes {
            if !m.is_empty() {
                painter.add(Shape::mesh(m));
            }
        }
    }
}

/// A plain-coloured polygon: `rect` cut by `planes`.
fn solid(rect: Rect, planes: &[Plane]) -> Vec<Vertex> {
    let v = |p: Pos2| Vertex { pos: p, uv: WHITE_UV, color: Color32::WHITE };
    let mut poly = vec![v(rect.left_top()), v(rect.right_top()), v(rect.right_bottom()), v(rect.left_bottom())];
    let mut tmp = Vec::new();
    for p in planes {
        clip_poly(&mut poly, *p, &mut tmp);
    }
    poly
}

// ----- geometry ---------------------------------------------------------------
//
// `sheets` are the page rects left to right (one or two). The right one is the
// leaf that turns over the spine: the left edge of a single page, or the gap
// between two. A backward turn is a forward one played in reverse with the
// spreads swapped, so all geometry is in terms of that right-hand leaf.

fn spine(sheets: &[Rect]) -> f32 {
    match sheets {
        [l, r] => (l.right() + r.left()) / 2.0,
        [.., r] => r.left(),
        [] => 0.0,
    }
}

fn leaf_width(sheets: &[Rect]) -> f32 {
    sheets.last().map_or(0.0, |r| r.right() - spine(sheets))
}

/// The leaf's free corner when lying flat on the right (`top` or bottom).
pub fn corner(sheets: &[Rect], top: bool) -> Pos2 {
    let r = sheets.last().copied().unwrap_or(Rect::NOTHING);
    if top { r.right_top() } else { r.right_bottom() }
}

/// The same corner once the leaf lies on the left of the spine.
pub fn turned_corner(sheets: &[Rect], top: bool) -> Pos2 {
    let c = corner(sheets, top);
    pos2(2.0 * spine(sheets) - c.x, c.y)
}

/// How far the leaf is turned (0 = flat on the right, 1 = on the left).
fn progress(sheets: &[Rect], p: Pos2, top: bool) -> f32 {
    let w = leaf_width(sheets).max(1.0);
    ((corner(sheets, top).x - p.x) / (2.0 * w)).clamp(0.0, 1.0)
}

/// Keeps the corner where a leaf bound at the spine can reach: within a
/// leaf's width of the spine end on its own edge, and within the diagonal
/// of the other end.
fn clamp_corner(sheets: &[Rect], p: Pos2, top: bool) -> Pos2 {
    let Some(r) = sheets.last() else { return p };
    let x = spine(sheets);
    let w = leaf_width(sheets);
    let (near, far) = if top { (pos2(x, r.top()), pos2(x, r.bottom())) } else { (pos2(x, r.bottom()), pos2(x, r.top())) };
    let mut p = p;
    for (hinge, reach) in [(near, w), (far, (w * w + r.height() * r.height()).sqrt())] {
        let d = p - hinge;
        if d.length() > reach {
            p = hinge + d * (reach / d.length());
        }
    }
    p
}

/// Paints a turn in progress. `front` is the spread being turned away,
/// `back` the one being revealed; `s` runs 0 → 1 for a forward turn (play it
/// 1 → 0 with the spreads swapped for a backward one).
pub fn paint(painter: &Painter, view: Rect, front: &[ClippedPrimitive], back: &[ClippedPrimitive], sheets: &[Rect], s: f32, paper: Color32) {
    let s = s.clamp(0.0, 1.0);
    let c = corner(sheets, false);
    let (w, h) = (leaf_width(sheets), sheets.last().map_or(0.0, |r| r.height()));
    // The corner travels over the spine to its mirror position, lifting a
    // little on the way so the fold starts diagonal and ends upright.
    let p = pos2(c.x - 2.0 * w * s, c.y - 0.14 * h.min(1.6 * w) * (PI * s).sin());
    paint_at(painter, view, front, back, sheets, p, false, paper);
}

/// Paints the leaf with its free corner (`top` or bottom) moved to `p`.
#[allow(clippy::too_many_arguments)]
pub fn paint_at(painter: &Painter, view: Rect, front: &[ClippedPrimitive], back: &[ClippedPrimitive], sheets: &[Rect], p: Pos2, top: bool, paper: Color32) {
    let id = |p: Pos2| p;
    let view_planes = rect_planes(view);
    let mut out = Out::default();
    let Some(&turning) = sheets.last() else { return };
    let two = sheets.len() == 2;
    let spine = spine(sheets);
    let w = leaf_width(sheets);
    let corner = corner(sheets, top);
    let s = progress(sheets, p, top);
    let d = corner - p;
    if d.length() < 0.5 || w <= 1.0 {
        out.prims(front, &view_planes, &id, 1.0);
        out.paint(painter);
        return;
    }
    let n = d.normalized();
    let m = p + d * 0.5;
    // Points on the corner's side of the fold are folded over.
    let corner_side = Plane { n, c: n.dot(m.to_vec2()) };
    let spine_side = corner_side.flipped();
    let reflect = move |q: Pos2| q - 2.0 * n.dot(q - m) * n;

    // 1. The new spread underneath.
    out.prims(back, &view_planes, &id, 1.0);

    // 2. The old spread: its left page whole, the turning page up to the fold.
    let mut planes: Vec<Plane> = view_planes.to_vec();
    if two {
        planes.extend(rect_planes(sheets[0]));
        out.prims(front, &planes, &id, 1.0);
    }
    planes.clear();
    planes.extend(view_planes);
    planes.extend(rect_planes(turning));
    planes.push(spine_side);
    out.prims(front, &planes, &id, 1.0);

    // 3. Shadow cast by the lifted page onto the revealed one.
    let lift = (PI * s).sin();
    let shadow_w = (0.04 + 0.12 * lift) * w;
    let mut shadow = solid(turning, &[corner_side, Plane { n: -n, c: -(corner_side.c + shadow_w) }]);
    for v in &mut shadow {
        let k = 1.0 - (corner_side.dist(v.pos) / shadow_w).clamp(0.0, 1.0);
        v.color = Color32::from_black_alpha((60.0 * k * k * (0.4 + 0.6 * lift)) as u8);
    }
    out.poly(TextureId::default(), &shadow);

    // 4. The flap: the folded part, reflected across the fold.
    let mut flap = solid(turning, &[corner_side]);
    if flap.len() >= 3 {
        // A single page vanishes behind the spine at the end of the turn.
        let fade = if two { 1.0 } else { 1.0 - ((s - 0.8) / 0.2).clamp(0.0, 1.0) };
        let reach = flap.iter().map(|v| corner_side.dist(v.pos)).fold(1.0, f32::max);
        let flap_shadow = |dist: f32| {
            let k = (dist / reach).clamp(0.0, 1.0);
            Color32::from_black_alpha(((8.0 + 30.0 * (1.0 - k)) * fade) as u8)
        };
        // Soft shadow of the flap on the page below it.
        let mut drop = flap.clone();
        for v in &mut drop {
            let toward_spine = (spine - v.pos.x).signum();
            v.pos = reflect(v.pos) + vec2(toward_spine * 3.0, if top { -3.0 } else { 3.0 });
            v.color = Color32::from_black_alpha((40.0 * fade * lift.max(0.3)) as u8);
        }
        out.poly(TextureId::default(), &drop);

        for v in &mut flap {
            v.pos = reflect(v.pos);
            v.color = paper.gamma_multiply(fade);
        }
        out.poly(TextureId::default(), &flap);

        if two {
            // The back of the leaf is the next left page: mirror it over the
            // spine onto the leaf, then fold it with the leaf.
            let mirror = move |q: Pos2| pos2(2.0 * spine - q.x, q.y);
            let mirrored_side = Plane { n: vec2(-n.x, n.y), c: corner_side.c - 2.0 * spine * n.x };
            let mirrored_sheet = Rect::from_x_y_ranges(2.0 * spine - turning.right()..=2.0 * spine - turning.left(), turning.y_range());
            let mut planes: Vec<Plane> = rect_planes(mirrored_sheet).to_vec();
            planes.push(mirrored_side);
            out.prims(back, &planes, &move |q| reflect(mirror(q)), 1.0);
        } else {
            // Ink showing through the paper, mirrored.
            let mut planes: Vec<Plane> = rect_planes(turning).to_vec();
            planes.push(corner_side);
            out.prims(front, &planes, &reflect, 0.06 * fade);
        }

        // Shading: darker near the fold, where the paper curves away...
        let mut shade = solid(turning, &[corner_side]);
        for v in &mut shade {
            let dist = corner_side.dist(v.pos);
            v.pos = reflect(v.pos);
            v.color = flap_shadow(dist);
        }
        out.poly(TextureId::default(), &shade);
        // ...with a thin light edge where it catches the light (keeps the
        // fold visible on a dark page too).
        let edge = 2.0 + 0.02 * w;
        let mut hl = solid(turning, &[corner_side, Plane { n: -n, c: -(corner_side.c + edge) }]);
        for v in &mut hl {
            let k = 1.0 - (corner_side.dist(v.pos) / edge).clamp(0.0, 1.0);
            v.pos = reflect(v.pos);
            v.color = Color32::from_white_alpha((34.0 * k * fade) as u8);
        }
        out.poly(TextureId::default(), &hl);
    }

    // Keep everything inside the reader.
    let mut clipped = Out::default();
    let prims: Vec<ClippedPrimitive> = out.meshes.into_iter().map(|m| ClippedPrimitive { clip_rect: view, primitive: Primitive::Mesh(m) }).collect();
    clipped.prims(&prims, &[], &id, 1.0);
    clipped.paint(painter);
}

// ----- dragging -----------------------------------------------------------

/// Width of the strip along a page's outer edge where a press grabs the leaf.
fn grab_strip(sheets: &[Rect]) -> f32 {
    (leaf_width(sheets) * 0.14).clamp(36.0, 110.0)
}

/// Whether `pos` is in a grab strip: `(forward, top corner)`. The right
/// page's outer edge turns forward; the left page's (or a single page's left
/// edge) turns back.
pub fn grab_zone(sheets: &[Rect], pos: Pos2) -> Option<(bool, bool)> {
    let (first, last) = (sheets.first()?, sheets.last()?);
    let strip = grab_strip(sheets);
    let top = pos.y < last.center().y;
    if !last.y_range().contains(pos.y) {
        return None;
    }
    if (last.right() - strip..=last.right() + 24.0).contains(&pos.x) {
        Some((true, top))
    } else if (first.left() - 24.0..=first.left() + strip).contains(&pos.x) {
        Some((false, top))
    } else {
        None
    }
}

/// Near enough to a corner to show it lifting a little.
pub fn corner_zone(sheets: &[Rect], pos: Pos2) -> Option<(bool, bool)> {
    let (forward, top) = grab_zone(sheets, pos)?;
    let first = sheets.first()?;
    let c = if forward { corner(sheets, top) } else if top { first.left_top() } else { first.left_bottom() };
    ((pos - c).length() < 90.0).then_some((forward, top))
}

/// Where the free corner sits when a grab starts.
fn start_point(sheets: &[Rect], forward: bool, top: bool) -> Pos2 {
    if forward { corner(sheets, top) } else { turned_corner(sheets, top) }
}

/// The corner lifted by `amount` (0..1) for the hover peek.
pub fn peek_point(sheets: &[Rect], forward: bool, top: bool, amount: f32) -> Pos2 {
    let dir = vec2(if forward { -1.0 } else { 1.0 }, if top { 1.0 } else { -1.0 }).normalized();
    start_point(sheets, forward, top) + dir * (34.0 * amount)
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Pressed,
    Dragging,
    Settling { from: Pos2, to: Pos2, t0: f64, dur: f64, complete: bool },
}

/// A page held by the mouse. `T` names the spread being turned to.
pub struct Grab<T> {
    pub forward: bool,
    pub top: bool,
    /// The spread on the other side, if there is one.
    pub target: Option<T>,
    pointer0: Pos2,
    p0: Pos2,
    /// Current position of the free corner.
    pub p: Pos2,
    phase: Phase,
}

impl<T> Grab<T> {
    /// True once the leaf is visibly moving (dragged or settling).
    pub fn active(&self) -> bool {
        !matches!(self.phase, Phase::Pressed) && self.target.is_some()
    }
}

pub enum GrabEvent<T> {
    None,
    /// Pressed and released without dragging: an ordinary click on the edge.
    Tap(bool),
    /// The turn was completed: show this spread.
    Done(T),
}

/// Drives the grab from this frame's pointer input. `hovered` and `enabled`
/// gate new presses; `neighbor(forward)` finds the spread to turn to.
pub fn update_grab<T: Copy>(
    ctx: &Context,
    grab: &mut Option<Grab<T>>,
    sheets: &[Rect],
    hovered: bool,
    enabled: bool,
    neighbor: impl FnOnce(bool) -> Option<T>,
) -> GrabEvent<T> {
    let (pressed, down, pos, vel, now) =
        ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos(), i.pointer.velocity(), i.time));
    let Some(g) = grab else {
        if pressed && hovered && enabled {
            if let Some((forward, top)) = pos.and_then(|p| grab_zone(sheets, p)) {
                let p0 = start_point(sheets, forward, top);
                *grab = Some(Grab { forward, top, target: neighbor(forward), pointer0: pos.unwrap_or(p0), p0, p: p0, phase: Phase::Pressed });
            }
        }
        return GrabEvent::None;
    };
    ctx.request_repaint();
    match g.phase {
        Phase::Pressed => {
            if !down {
                let forward = g.forward;
                *grab = None;
                return GrabEvent::Tap(forward);
            }
            if pos.is_some_and(|p| (p - g.pointer0).length() > 5.0) && g.target.is_some() {
                g.phase = Phase::Dragging;
            }
        }
        Phase::Dragging => {
            if down {
                if let Some(pos) = pos {
                    g.p = clamp_corner(sheets, g.p0 + (pos - g.pointer0), g.top);
                }
            } else {
                // Finish the turn when pulled far enough or flicked that way.
                let s = progress(sheets, g.p, g.top);
                let flick = 350.0;
                let complete = if g.forward { (s > 0.3 && vel.x < flick) || vel.x < -flick } else { (s < 0.7 && vel.x > -flick) || vel.x > flick };
                let to = if g.forward == complete { turned_corner(sheets, g.top) } else { corner(sheets, g.top) };
                let dist = (to - g.p).length() / (2.0 * leaf_width(sheets)).max(1.0);
                g.phase = Phase::Settling { from: g.p, to, t0: now, dur: 0.12 + 0.38 * dist as f64, complete };
            }
        }
        Phase::Settling { from, to, t0, dur, complete } => {
            let t = ((now - t0) / dur) as f32;
            if t >= 1.0 {
                let target = g.target;
                *grab = None;
                return match (complete, target) {
                    (true, Some(t)) => GrabEvent::Done(t),
                    _ => GrabEvent::None,
                };
            }
            let e = 1.0 - (1.0 - t).powi(3);
            g.p = from + (to - from) * e;
        }
    }
    GrabEvent::None
}

/// Dev hook: `BOOK_READER_CURL_DRAG=x,y` (fractions of the leaf) paints a
/// forward drag with the bottom corner held there, for screenshots.
pub fn frozen_drag(sheets: &[Rect]) -> Option<Pos2> {
    static AT: std::sync::OnceLock<Option<(f32, f32)>> = std::sync::OnceLock::new();
    let (fx, fy) = (*AT.get_or_init(|| {
        let v = std::env::var("BOOK_READER_CURL_DRAG").ok()?;
        let (x, y) = v.split_once(',')?;
        Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
    }))?;
    let r = sheets.last()?;
    Some(clamp_corner(sheets, pos2(r.left() + fx * r.width(), r.top() + fy * r.height()), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32) -> Vertex {
        Vertex { pos: pos2(x, y), uv: WHITE_UV, color: Color32::WHITE }
    }

    #[test]
    fn clipping_a_square_by_a_diagonal_gives_a_triangle() {
        let mut poly = vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0), v(0.0, 10.0)];
        let mut tmp = Vec::new();
        // Keep x + y >= 10 (the lower-right half).
        clip_poly(&mut poly, Plane { n: vec2(1.0, 1.0).normalized(), c: 10.0 / 2f32.sqrt() }, &mut tmp);
        assert_eq!(poly.len(), 3);
        let area: f32 = (0..poly.len())
            .map(|i| {
                let (a, b) = (poly[i].pos, poly[(i + 1) % poly.len()].pos);
                a.x * b.y - b.x * a.y
            })
            .sum::<f32>()
            .abs()
            / 2.0;
        assert!((area - 50.0).abs() < 0.01);
    }

    #[test]
    fn corner_stays_bound_to_the_spine() {
        let sheets = [Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 600.0)), Rect::from_min_size(pos2(400.0, 0.0), vec2(400.0, 600.0))];
        assert_eq!(spine(&sheets), 400.0);
        assert_eq!(turned_corner(&sheets, false), pos2(0.0, 600.0));
        // Dragged far up-left: pulled back within reach of both spine ends.
        let p = clamp_corner(&sheets, pos2(-500.0, -400.0), false);
        assert!((p - pos2(400.0, 600.0)).length() <= 400.0 + 1e-3);
        assert!((p - pos2(400.0, 0.0)).length() <= (400.0f32 * 400.0 + 600.0 * 600.0).sqrt() + 1e-3);
        // Zones: right outer edge turns forward, left outer edge back.
        assert_eq!(grab_zone(&sheets, pos2(790.0, 500.0)), Some((true, false)));
        assert_eq!(grab_zone(&sheets, pos2(10.0, 100.0)), Some((false, true)));
        assert_eq!(grab_zone(&sheets, pos2(400.0, 300.0)), None);
    }

    /// Runs one egui frame with `events` and drives the grab.
    fn frame(ctx: &Context, grab: &mut Option<Grab<u32>>, t: f64, events: Vec<egui::Event>) -> Option<u32> {
        let sheets = [Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 600.0)), Rect::from_min_size(pos2(400.0, 0.0), vec2(400.0, 600.0))];
        let raw = egui::RawInput {
            time: Some(t),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0))),
            events,
            ..Default::default()
        };
        let mut done = None;
        let mut output = ctx.run_ui(raw, |ui| {
            if let GrabEvent::Done(t) = update_grab(ui.ctx(), grab, &sheets, true, true, |_| Some(7)) {
                done = Some(t);
            }
        });
        output.textures_delta.clear();
        done
    }

    fn button(x: f32, y: f32, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    #[test]
    fn dragging_past_the_middle_turns_the_page() {
        let ctx = Context::default();
        let mut grab = None;
        frame(&ctx, &mut grab, 0.0, vec![egui::Event::PointerMoved(pos2(790.0, 500.0)), button(790.0, 500.0, true)]);
        assert!(grab.is_some());
        frame(&ctx, &mut grab, 0.05, vec![egui::Event::PointerMoved(pos2(600.0, 510.0))]);
        frame(&ctx, &mut grab, 0.10, vec![egui::Event::PointerMoved(pos2(350.0, 520.0))]);
        assert!(grab.as_ref().is_some_and(|g| g.active() && g.p.x < 400.0));
        let mut done = frame(&ctx, &mut grab, 0.15, vec![button(350.0, 520.0, false)]);
        let mut t = 0.2;
        while done.is_none() && t < 2.0 {
            done = frame(&ctx, &mut grab, t, vec![]);
            t += 0.05;
        }
        assert_eq!(done, Some(7));
        assert!(grab.is_none());
    }

    #[test]
    fn a_small_slow_drag_falls_back() {
        let ctx = Context::default();
        let mut grab = None;
        frame(&ctx, &mut grab, 0.0, vec![egui::Event::PointerMoved(pos2(790.0, 500.0)), button(790.0, 500.0, true)]);
        frame(&ctx, &mut grab, 0.5, vec![egui::Event::PointerMoved(pos2(770.0, 500.0))]);
        frame(&ctx, &mut grab, 1.0, vec![egui::Event::PointerMoved(pos2(760.0, 500.0))]);
        let mut done = frame(&ctx, &mut grab, 1.5, vec![button(760.0, 500.0, false)]);
        let mut t = 1.55;
        while grab.is_some() && t < 4.0 {
            done = done.or(frame(&ctx, &mut grab, t, vec![]));
            t += 0.05;
        }
        assert_eq!(done, None);
        assert!(grab.is_none());
    }

    #[test]
    fn fold_reflection_maps_corner_to_drag_point() {
        let corner = pos2(100.0, 200.0);
        let p = pos2(40.0, 170.0);
        let d = corner - p;
        let (n, m) = (d.normalized(), p + d * 0.5);
        let reflect = |q: Pos2| q - 2.0 * n.dot(q - m) * n;
        let r = reflect(corner);
        assert!((r - p).length() < 1e-3);
    }
}
