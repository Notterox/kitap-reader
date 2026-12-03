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

/// Dev hook: `KITAP_CURL_AT=0.4` freezes every turn at that point of
/// its timeline, for screenshots.
pub fn frozen() -> Option<f64> {
    static AT: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| std::env::var("KITAP_CURL_AT").ok()?.parse::<f64>().ok().map(|v| v.clamp(0.0, 0.999)))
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

/// Where the free (bottom) corner is on an automatic turn at progress `s`:
/// it travels over the spine to its mirror position, lifting a little on the
/// way so the fold starts diagonal and ends upright.
pub fn auto_point(sheets: &[Rect], s: f32) -> Pos2 {
    let s = s.clamp(0.0, 1.0);
    let c = corner(sheets, false);
    let (w, h) = (leaf_width(sheets), sheets.last().map_or(0.0, |r| r.height()));
    pos2(c.x - 2.0 * w * s, c.y - 0.14 * h.min(1.6 * w) * (PI * s).sin())
}

/// Paints one leaf turning from spread `front` to `back`, its free corner
/// (`top` or bottom) moved to `p`.
#[allow(clippy::too_many_arguments)]
pub fn paint_at(painter: &Painter, view: Rect, front: &[ClippedPrimitive], back: &[ClippedPrimitive], sheets: &[Rect], p: Pos2, top: bool, paper: Color32) {
    paint_stack(painter, view, &[front, back], &[(p, top)], sheets, paper);
}

/// Paints several leaves in flight: leaf `i` turns from `spreads[i]` to
/// `spreads[i + 1]`, with its free corner at `leaves[i]`.
///
/// Layering: the parts still lying on the right go first, earlier leaves on
/// top (they came off the pile first); then the folded parts, later leaves on
/// top (they land on the left pile last). So when a leaf lands, the ones
/// still in the air are already drawn above it and nothing pops.
pub fn paint_stack(painter: &Painter, view: Rect, spreads: &[&[ClippedPrimitive]], leaves: &[(Pos2, bool)], sheets: &[Rect], paper: Color32) {
    let id = |p: Pos2| p;
    let view_planes = rect_planes(view);
    let mut out = Out::default();
    let (Some(first), Some(last)) = (spreads.first(), spreads.last()) else { return };
    // The pages under all the leaves: the newest spread, and on the left the
    // page the first leaf started from.
    out.prims(last, &view_planes, &id, 1.0);
    if sheets.len() == 2 && leaves.len() + 1 == spreads.len() && !leaves.is_empty() {
        let mut planes = view_planes.to_vec();
        planes.extend(rect_planes(sheets[0]));
        out.prims(first, &planes, &id, 1.0);
    }
    for flat in [true, false] {
        let order: Vec<usize> = if flat { (0..leaves.len()).rev().collect() } else { (0..leaves.len()).collect() };
        for i in order {
            let (p, top) = leaves[i];
            if let (Some(front), Some(back)) = (spreads.get(i), spreads.get(i + 1)) {
                leaf(&mut out, &view_planes, front, back, sheets, p, top, paper, flat);
            }
        }
    }
    // Keep everything inside the reader.
    let mut clipped = Out::default();
    let prims: Vec<ClippedPrimitive> = out.meshes.into_iter().map(|m| ClippedPrimitive { clip_rect: view, primitive: Primitive::Mesh(m) }).collect();
    clipped.prims(&prims, &[], &id, 1.0);
    clipped.paint(painter);
}

/// One leaf: with `flat`, the part still lying on the right and the shadow
/// it casts; otherwise the folded flap.
#[allow(clippy::too_many_arguments)]
fn leaf(out: &mut Out, view_planes: &[Plane; 4], front: &[ClippedPrimitive], back: &[ClippedPrimitive], sheets: &[Rect], p: Pos2, top: bool, paper: Color32, flat: bool) {
    let id = |p: Pos2| p;
    let Some(&turning) = sheets.last() else { return };
    let two = sheets.len() == 2;
    let spine = spine(sheets);
    let w = leaf_width(sheets);
    let corner = corner(sheets, top);
    let s = progress(sheets, p, top);
    let d = corner - p;
    let mut planes: Vec<Plane> = view_planes.to_vec();
    planes.extend(rect_planes(turning));
    if d.length() < 0.5 || w <= 1.0 {
        // Still flat on the right.
        if flat {
            out.prims(front, &planes, &id, 1.0);
        }
        return;
    }
    let n = d.normalized();
    let m = p + d * 0.5;
    // Points on the corner's side of the fold are folded over.
    let corner_side = Plane { n, c: n.dot(m.to_vec2()) };
    let spine_side = corner_side.flipped();
    let reflect = move |q: Pos2| q - 2.0 * n.dot(q - m) * n;
    let lift = (PI * s).sin();

    if flat {
        // The part of the leaf still lying flat, up to the fold...
        planes.push(spine_side);
        out.prims(front, &planes, &id, 1.0);
        // ...and the shadow the lifted part casts on the page it reveals.
        let shadow_w = (0.04 + 0.12 * lift) * w;
        let mut shadow = solid(turning, &[corner_side, Plane { n: -n, c: -(corner_side.c + shadow_w) }]);
        for v in &mut shadow {
            let k = 1.0 - (corner_side.dist(v.pos) / shadow_w).clamp(0.0, 1.0);
            v.color = Color32::from_black_alpha((60.0 * k * k * (0.4 + 0.6 * lift)) as u8);
        }
        out.poly(TextureId::default(), &shadow);
        return;
    }

    // The flap: the folded part, reflected across the fold.
    let mut flap = solid(turning, &[corner_side]);
    if flap.len() >= 3 {
        // A single page vanishes behind the spine at the end of the turn.
        let fade = if two { 1.0 } else { 1.0 - ((s - 0.8) / 0.2).clamp(0.0, 1.0) };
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

        // Shading near the fold only, where the paper curves away; the rest
        // of the back is the same paper as the page. Colours blend between a
        // polygon's corners, so the falloff is drawn as strips along the fold
        // (one polygon over the whole flap greyed all of it).
        let band = (0.16 * w).max(12.0);
        let alpha_at = |dist: f32| {
            let k = 1.0 - (dist / band).clamp(0.0, 1.0);
            34.0 * k * k * fade
        };
        for (a, b) in [(0.0, 0.25), (0.25, 0.5), (0.5, 1.0)] {
            let (da, db) = (a * band, b * band);
            let near = Plane { n, c: corner_side.c + da };
            let far = Plane { n: -n, c: -(corner_side.c + db) };
            let mut strip = solid(turning, &[near, far]);
            for v in &mut strip {
                let dist = corner_side.dist(v.pos);
                v.pos = reflect(v.pos);
                v.color = Color32::from_black_alpha(alpha_at(dist) as u8);
            }
            out.poly(TextureId::default(), &strip);
        }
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
}

// ----- several turns in flight --------------------------------------------

/// At most this many leaves in the air; further turns ride on the newest.
pub const MAX_LEAVES: usize = 4;

#[derive(Clone, Copy, Debug)]
struct Leaf<T> {
    from: T,
    to: T,
    /// Linear time along the turn, 0 (flat on the right) to 1 (on the left).
    t: f32,
    /// Moving towards the left (a forward turn) or back to the right.
    forward: bool,
}

/// Page turns in flight, like flipping through a book: every turn launches
/// its own leaf, a quick turn back catches the leaf still in the air, and the
/// leaves speed up when several are moving.
///
/// Leaf `i` turns from spread `from` to `to`, and `leaves[i].to ==
/// leaves[i + 1].from`. Leaves heading left always come before the ones
/// heading back right, so the spread shown once they all settle is the
/// boundary between the two groups.
pub struct Flips<T> {
    leaves: std::collections::VecDeque<Leaf<T>>,
    last: Option<f64>,
}

impl<T> Default for Flips<T> {
    fn default() -> Self {
        Self { leaves: Default::default(), last: None }
    }
}

impl<T: Copy + PartialEq> Flips<T> {
    pub fn is_empty(&self) -> bool {
        self.leaves.is_empty()
    }

    pub fn clear(&mut self) {
        self.leaves.clear();
        self.last = None;
    }

    /// The spread shown once every leaf has settled.
    fn settles_on(&self) -> Option<T> {
        let k = self.leaves.iter().take_while(|l| l.forward).count();
        if k > 0 { Some(self.leaves[k - 1].to) } else { self.leaves.front().map(|l| l.from) }
    }

    /// A turn from spread `from` to `to` has just been made.
    pub fn turn(&mut self, from: T, to: T, forward: bool) {
        if self.settles_on().is_some_and(|c| c != from) {
            // Something else moved the page (a jump): start afresh.
            self.clear();
        }
        let k = self.leaves.iter().take_while(|l| l.forward).count();
        let len = self.leaves.len();
        // Dev hook: when frozen, stagger the leaves so they all show.
        let frozen = frozen().map(|a| a as f32);
        if forward {
            if let Some(l) = self.leaves.get_mut(k) {
                // Catch the leaf that is on its way back.
                l.forward = true;
            } else if len >= MAX_LEAVES {
                // Too many in the air: the newest leaf carries this turn too.
                if let Some(l) = self.leaves.back_mut() {
                    l.to = to;
                }
            } else {
                let t = frozen.map_or(0.0, |a| (a - 0.2 * len as f32).max(0.02));
                self.leaves.push_back(Leaf { from, to, t, forward: true });
            }
        } else if k > 0 {
            // Send the last leaf that is still going left back again.
            self.leaves[k - 1].forward = false;
        } else if len >= MAX_LEAVES {
            if let Some(l) = self.leaves.front_mut() {
                l.from = to;
            }
        } else {
            let t = frozen.map_or(1.0, |a| 1.0 - (a - 0.2 * len as f32).max(0.02));
            self.leaves.push_front(Leaf { from: to, to: from, t, forward: false });
        }
    }

    /// Moves the leaves on to `now`; false once they have all settled.
    /// `current` is the spread the view shows; if it isn't where the leaves
    /// are heading, the page was moved some other way and they are dropped.
    pub fn tick(&mut self, now: f64, current: T) -> bool {
        if self.settles_on() != Some(current) {
            self.clear();
            return false;
        }
        let dt = if frozen().is_some() { 0.0 } else { self.last.map_or(0.0, |l| (now - l).clamp(0.0, 0.1)) as f32 };
        self.last = Some(now);
        let speed = (1.0 + 0.5 * (self.leaves.len() as f32 - 1.0)) / SECS as f32;
        for l in &mut self.leaves {
            let step = dt * speed;
            l.t = (l.t + if l.forward { step } else { -step }).clamp(0.0, 1.0);
        }
        while self.leaves.front().is_some_and(|l| l.forward && l.t >= 1.0) {
            self.leaves.pop_front();
        }
        while self.leaves.back().is_some_and(|l| !l.forward && l.t <= 0.0) {
            self.leaves.pop_back();
        }
        if self.leaves.is_empty() {
            self.last = None;
        }
        !self.leaves.is_empty()
    }

    /// The spreads involved, in order: where the first leaf starts, then
    /// where each leaf ends.
    pub fn spreads(&self) -> Vec<T> {
        self.leaves.front().map(|l| l.from).into_iter().chain(self.leaves.iter().map(|l| l.to)).collect()
    }

    /// Each leaf's eased progress (0 = flat on the right, 1 = on the left).
    pub fn progress(&self) -> Vec<f32> {
        self.leaves.iter().map(|l| ease(l.t)).collect()
    }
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
    /// Touch: pressed anywhere on the page; a sideways swipe will turn it.
    Swipe,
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
        !matches!(self.phase, Phase::Pressed | Phase::Swipe) && self.target.is_some()
    }

    /// Whether the page has the pointer to itself. A touch that may still
    /// become a swipe doesn't, so it can also be a tap or a long press.
    pub fn holds(&self) -> bool {
        !matches!(self.phase, Phase::Swipe)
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
/// gate new presses; `neighbor(forward)` finds the spread to turn to. With
/// `swipe` (touch), a press anywhere on the page can turn it: dragged
/// sideways, the leaf follows the finger.
pub fn update_grab<T: Copy>(
    ctx: &Context,
    grab: &mut Option<Grab<T>>,
    sheets: &[Rect],
    hovered: bool,
    enabled: bool,
    swipe: bool,
    neighbor: impl FnOnce(bool) -> Option<T>,
) -> GrabEvent<T> {
    let (pressed, down, pos, vel, now) =
        ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos(), i.pointer.velocity(), i.time));
    let Some(g) = grab else {
        if pressed && hovered && enabled {
            if swipe {
                if let Some(p) = pos.filter(|p| sheets.iter().any(|s| s.contains(*p))) {
                    *grab = Some(Grab {
                        forward: true,
                        top: false,
                        target: None,
                        pointer0: p,
                        p0: p,
                        p,
                        phase: Phase::Swipe,
                    });
                }
            } else if let Some((forward, top)) = pos.and_then(|p| grab_zone(sheets, p)) {
                let p0 = start_point(sheets, forward, top);
                *grab = Some(Grab { forward, top, target: neighbor(forward), pointer0: pos.unwrap_or(p0), p0, p: p0, phase: Phase::Pressed });
            }
        }
        return GrabEvent::None;
    };
    if !enabled && matches!(g.phase, Phase::Swipe) {
        *grab = None;
        return GrabEvent::None;
    }
    if matches!(g.phase, Phase::Swipe) {
        // Undecided touches cost no frames: they wait for the pointer to move.
        let d = pos.map_or(Vec2::ZERO, |p| p - g.pointer0);
        if !down {
            *grab = None;
        } else if d.length() > 12.0 {
            if d.x.abs() > 1.2 * d.y.abs() {
                // The leaf's corner on the finger's side starts following it.
                let (forward, top) = (
                    d.x < 0.0,
                    g.pointer0.y < sheets.last().map_or(0.0, |r| r.center().y),
                );
                let target = neighbor(forward);
                if target.is_some() {
                    let p0 = start_point(sheets, forward, top);
                    *g = Grab {
                        forward,
                        top,
                        target,
                        pointer0: g.pointer0,
                        p0,
                        p: clamp_corner(sheets, p0 + d, top),
                        phase: Phase::Dragging,
                    };
                    ctx.request_repaint();
                    return GrabEvent::None;
                }
            }
            *grab = None;
        }
        return GrabEvent::None;
    }
    ctx.request_repaint();
    match g.phase {
        Phase::Swipe => {}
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

/// Dev hook: `KITAP_CURL_DRAG=x,y` (fractions of the leaf) paints a
/// forward drag with the bottom corner held there, for screenshots.
pub fn frozen_drag(sheets: &[Rect]) -> Option<Pos2> {
    static AT: std::sync::OnceLock<Option<(f32, f32)>> = std::sync::OnceLock::new();
    let (fx, fy) = (*AT.get_or_init(|| {
        let v = std::env::var("KITAP_CURL_DRAG").ok()?;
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
        frame_with(ctx, grab, t, events, false)
    }

    fn frame_with(ctx: &Context, grab: &mut Option<Grab<u32>>, t: f64, events: Vec<egui::Event>, swipe: bool) -> Option<u32> {
        let sheets = [Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 600.0)), Rect::from_min_size(pos2(400.0, 0.0), vec2(400.0, 600.0))];
        let raw = egui::RawInput {
            time: Some(t),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0))),
            events,
            ..Default::default()
        };
        let mut done = None;
        let mut output = ctx.run_ui(raw, |ui| {
            if let GrabEvent::Done(t) = update_grab(ui.ctx(), grab, &sheets, true, true, swipe, |_| Some(7)) {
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
    fn a_swipe_from_the_middle_turns_the_page() {
        let ctx = Context::default();
        let mut grab = None;
        frame_with(
            &ctx,
            &mut grab,
            0.0,
            vec![
                egui::Event::PointerMoved(pos2(600.0, 300.0)),
                button(600.0, 300.0, true),
            ],
            true,
        );
        assert!(grab.as_ref().is_some_and(|g| !g.holds() && !g.active()));
        frame_with(
            &ctx,
            &mut grab,
            0.05,
            vec![egui::Event::PointerMoved(pos2(500.0, 305.0))],
            true,
        );
        assert!(grab.as_ref().is_some_and(|g| g.active() && g.forward));
        frame_with(
            &ctx,
            &mut grab,
            0.10,
            vec![egui::Event::PointerMoved(pos2(250.0, 310.0))],
            true,
        );
        let mut done = frame_with(
            &ctx,
            &mut grab,
            0.15,
            vec![button(250.0, 310.0, false)],
            true,
        );
        let mut t = 0.2;
        while done.is_none() && t < 2.0 {
            done = frame_with(&ctx, &mut grab, t, vec![], true);
            t += 0.05;
        }
        assert_eq!(done, Some(7));
    }

    #[test]
    fn a_vertical_drag_or_a_tap_is_not_a_swipe() {
        let ctx = Context::default();
        let mut grab = None;
        frame_with(
            &ctx,
            &mut grab,
            0.0,
            vec![
                egui::Event::PointerMoved(pos2(600.0, 300.0)),
                button(600.0, 300.0, true),
            ],
            true,
        );
        frame_with(
            &ctx,
            &mut grab,
            0.05,
            vec![egui::Event::PointerMoved(pos2(605.0, 400.0))],
            true,
        );
        assert!(grab.is_none());
        frame_with(
            &ctx,
            &mut grab,
            0.5,
            vec![button(605.0, 400.0, false)],
            true,
        );
        frame_with(
            &ctx,
            &mut grab,
            1.0,
            vec![
                egui::Event::PointerMoved(pos2(600.0, 300.0)),
                button(600.0, 300.0, true),
            ],
            true,
        );
        frame_with(
            &ctx,
            &mut grab,
            1.1,
            vec![button(600.0, 300.0, false)],
            true,
        );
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

    fn settle(f: &mut Flips<u32>, current: u32) -> f64 {
        let mut t = 0.0;
        while f.tick(t, current) && t < 10.0 {
            t += 0.016;
        }
        t
    }

    #[test]
    fn quick_turns_fly_together_and_settle() {
        let mut f = Flips::default();
        for p in 0..3 {
            f.turn(p, p + 1, true);
        }
        assert_eq!(f.spreads(), vec![0, 1, 2, 3]);
        assert_eq!(f.settles_on(), Some(3));
        let t = settle(&mut f, 3);
        assert!(f.is_empty());
        // Three leaves together finish sooner than three turns one by one.
        assert!(t < 3.0 * SECS, "took {t}");
    }

    #[test]
    fn turning_back_catches_the_leaf_in_the_air() {
        let mut f = Flips::default();
        f.turn(4, 5, true);
        f.tick(0.0, 5);
        f.tick(0.2, 5);
        f.turn(5, 4, false);
        assert_eq!(f.leaves.len(), 1, "the same leaf goes back");
        assert_eq!(f.settles_on(), Some(4));
        settle(&mut f, 4);
        assert!(f.is_empty());
        // Back with nothing in the air: a new leaf comes in from the left.
        f.turn(4, 3, false);
        assert_eq!(f.spreads(), vec![3, 4]);
        assert_eq!(f.progress(), vec![1.0]);
    }

    #[test]
    fn beyond_the_cap_the_newest_leaf_carries_the_turns() {
        let mut f = Flips::default();
        for p in 0..7 {
            f.turn(p, p + 1, true);
        }
        assert_eq!(f.leaves.len(), MAX_LEAVES);
        assert_eq!(f.spreads(), vec![0, 1, 2, 3, 7]);
        // A jump elsewhere drops the leaves.
        assert!(!f.tick(0.0, 42));
        assert!(f.is_empty());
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
