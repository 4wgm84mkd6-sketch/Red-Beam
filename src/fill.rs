//! Auto area ("click inside a room"): the sheet's line work is drawn into a
//! grid around the click, door openings are bridged by thickening the
//! lines, the room is flood-filled from the click, grown back out to the
//! wall faces, and its outline (plus any islands such as columns, as
//! cut-outs) traced into polygons. Pure logic, testable anywhere.

/// The outline of a filled region and its holes, page DIPs.
#[derive(Debug, Clone, PartialEq)]
pub struct Filled {
    pub outline: Vec<[f32; 2]>,
    pub holes: Vec<Vec<[f32; 2]>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillError {
    /// The click is on a line.
    OnLine,
    /// The region leaks out of the search window (not enclosed).
    NotEnclosed,
}

struct Grid {
    w: usize,
    h: usize,
    /// Top-left of the grid, page DIPs.
    x0: f32,
    y0: f32,
    /// Grid cells per DIP.
    res: f32,
}

impl Grid {
    fn to_cell(&self, p: [f32; 2]) -> (f32, f32) {
        ((p[0] - self.x0) * self.res, (p[1] - self.y0) * self.res)
    }
    fn to_dip(&self, x: f32, y: f32) -> [f32; 2] {
        [self.x0 + x / self.res, self.y0 + y / self.res]
    }
}

/// Draw a segment into `cells` (Bresenham, clipped to the grid).
fn draw(cells: &mut [bool], g: &Grid, a: [f32; 2], b: [f32; 2]) {
    let (ax, ay) = g.to_cell(a);
    let (bx, by) = g.to_cell(b);
    let n = ((bx - ax).abs().max((by - ay).abs()).ceil() as usize).max(1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let (x, y) = ((ax + (bx - ax) * t).floor(), (ay + (by - ay) * t).floor());
        if x >= 0.0 && y >= 0.0 && (x as usize) < g.w && (y as usize) < g.h {
            cells[y as usize * g.w + x as usize] = true;
        }
    }
}

/// Chamfer distance from every cell to the nearest `true` cell, with step
/// costs `orth` and `diag` (3-4: about a third of a cell, round; 1-1:
/// whole cells, square, so grown regions keep square corners).
fn distance(mask: &[bool], w: usize, h: usize, orth: u32, diag: u32) -> Vec<u32> {
    const INF: u32 = u32::MAX / 4;
    let mut d: Vec<u32> = mask.iter().map(|&m| if m { 0 } else { INF }).collect();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut v = d[i];
            if x > 0 {
                v = v.min(d[i - 1] + orth);
            }
            if y > 0 {
                v = v.min(d[i - w] + orth);
                if x > 0 {
                    v = v.min(d[i - w - 1] + diag);
                }
                if x + 1 < w {
                    v = v.min(d[i - w + 1] + diag);
                }
            }
            d[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut v = d[i];
            if x + 1 < w {
                v = v.min(d[i + 1] + orth);
            }
            if y + 1 < h {
                v = v.min(d[i + w] + orth);
                if x + 1 < w {
                    v = v.min(d[i + w + 1] + diag);
                }
                if x > 0 {
                    v = v.min(d[i + w - 1] + diag);
                }
            }
            d[i] = v;
        }
    }
    d
}

/// Flood fill (4-connected) over `open` cells from `seed`. Returns the
/// filled mask and whether it reached the grid's edge.
fn flood(open: &[bool], w: usize, h: usize, seed: usize) -> (Vec<bool>, bool) {
    let mut filled = vec![false; open.len()];
    let mut stack = vec![seed];
    let mut edge = false;
    filled[seed] = true;
    while let Some(i) = stack.pop() {
        let (x, y) = (i % w, i / w);
        if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
            edge = true;
        }
        let mut push = |j: usize| {
            if open[j] && !filled[j] {
                filled[j] = true;
                stack.push(j);
            }
        };
        if x > 0 {
            push(i - 1);
        }
        if x + 1 < w {
            push(i + 1);
        }
        if y > 0 {
            push(i - w);
        }
        if y + 1 < h {
            push(i + w);
        }
    }
    (filled, edge)
}

/// Label the 4-connected components of `mask` (0 = not in the mask).
/// Returns the labels and, per label (index = label - 1), its cell count,
/// whether it touches the grid edge, and its first cell in scan order.
fn label(mask: &[bool], w: usize, h: usize) -> (Vec<u32>, Vec<(usize, bool, usize)>) {
    let mut labels = vec![0u32; mask.len()];
    let mut info = Vec::new();
    let mut stack = Vec::new();
    for i in 0..mask.len() {
        if !mask[i] || labels[i] != 0 {
            continue;
        }
        let id = info.len() as u32 + 1;
        let (mut count, mut edge) = (0usize, false);
        labels[i] = id;
        stack.push(i);
        while let Some(c) = stack.pop() {
            count += 1;
            let (x, y) = (c % w, c / w);
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                edge = true;
            }
            for (ok, j) in [(x > 0, c.wrapping_sub(1)), (x + 1 < w, c + 1), (y > 0, c.wrapping_sub(w)), (y + 1 < h, c + w)] {
                if ok && mask[j] && labels[j] == 0 {
                    labels[j] = id;
                    stack.push(j);
                }
            }
        }
        info.push((count, edge, i));
    }
    (labels, info)
}

/// Trace the outer boundary of the 4-connected component of `mask` that
/// contains `start`, which must be its first cell in scan order. The
/// boundary runs along cell edges, clockwise (y down); only corners are
/// returned, in cell units.
fn trace(mask: &[bool], w: usize, h: usize, start: (usize, usize)) -> Vec<[f32; 2]> {
    trace_by(|i| mask[i], w, h, start)
}

/// `trace` over cells where `is_in(index)` holds.
fn trace_by(is_in: impl Fn(usize) -> bool, w: usize, h: usize, start: (usize, usize)) -> Vec<[f32; 2]> {
    let inside = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && is_in(y as usize * w + x as usize);
    // Direction of travel: 0 = +x, 1 = +y, 2 = -x, 3 = -y. Walking
    // clockwise, the region is on the right-hand side.
    let step = |p: (i64, i64), d: usize| match d {
        0 => (p.0 + 1, p.1),
        1 => (p.0, p.1 + 1),
        2 => (p.0 - 1, p.1),
        _ => (p.0, p.1 - 1),
    };
    // Is there a boundary edge leaving lattice point `p` in direction `d`
    // (region cell on its right, outside cell on its left)?
    let edge = |p: (i64, i64), d: usize| -> bool {
        let (x, y) = p;
        let (right, left) = match d {
            0 => ((x, y), (x, y - 1)),
            1 => ((x - 1, y), (x, y)),
            2 => ((x - 1, y - 1), (x - 1, y)),
            _ => ((x, y - 1), (x - 1, y - 1)),
        };
        inside(right.0, right.1) && !inside(left.0, left.1)
    };
    let p0 = (start.0 as i64, start.1 as i64);
    let (mut p, mut d) = (p0, 0usize); // along the top edge of the start cell
    let mut pts: Vec<[f32; 2]> = vec![[p.0 as f32, p.1 as f32]];
    let limit = 4 * (w + 1) * (h + 1);
    for _ in 0..limit {
        p = step(p, d);
        if p == p0 && d == 3 {
            break;
        }
        // Prefer turning right (keeps 4-connected cells together), then
        // straight, then left.
        let next = [(d + 1) % 4, d, (d + 3) % 4].into_iter().find(|&nd| edge(p, nd));
        let Some(nd) = next else { break };
        if nd != d {
            pts.push([p.0 as f32, p.1 as f32]);
        }
        d = nd;
        if p == p0 && d == 0 {
            break;
        }
    }
    pts
}

/// Douglas-Peucker simplification of a closed ring.
fn simplify(ring: &[[f32; 2]], tol: f32) -> Vec<[f32; 2]> {
    fn dp(pts: &[[f32; 2]], tol: f32, out: &mut Vec<[f32; 2]>) {
        let (a, b) = (pts[0], pts[pts.len() - 1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy).max(1e-6);
        let (mut best, mut ix) = (0.0f32, 0usize);
        for (i, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
            let d = ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len;
            if d > best {
                best = d;
                ix = i;
            }
        }
        if best > tol {
            dp(&pts[..=ix], tol, out);
            out.pop();
            dp(&pts[ix..], tol, out);
        } else {
            out.push(a);
            out.push(b);
        }
    }
    if ring.len() < 4 {
        return ring.to_vec();
    }
    // Split the ring at its farthest point from the start.
    let far = (1..ring.len())
        .max_by(|&i, &j| {
            let d = |k: usize| (ring[k][0] - ring[0][0]).hypot(ring[k][1] - ring[0][1]);
            d(i).total_cmp(&d(j))
        })
        .unwrap_or(ring.len() / 2);
    let mut first = Vec::new();
    dp(&ring[..=far], tol, &mut first);
    let mut second_src: Vec<[f32; 2]> = ring[far..].to_vec();
    second_src.push(ring[0]);
    let mut second = Vec::new();
    dp(&second_src, tol, &mut second);
    first.pop();
    second.pop();
    first.extend(second);
    first
}

fn seg_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// Where an outline leaves the drawn lines (a door opening that was
/// bridged) and comes back within `max_chord`, replace the detour by the
/// straight line across the opening.
fn bridge_openings(ring: &[[f32; 2]], segs: &[[[f32; 2]; 2]], tol: f32, max_chord: f32) -> Vec<[f32; 2]> {
    let n = ring.len();
    if n < 4 {
        return ring.to_vec();
    }
    let on: Vec<bool> = ring.iter().map(|p| segs.iter().any(|s| seg_dist(*p, s[0], s[1]) <= tol)).collect();
    if on.iter().all(|&v| !v) {
        return ring.to_vec();
    }
    let start = on.iter().position(|&v| v).unwrap();
    let mut keep = vec![true; n];
    let mut i = start;
    for _ in 0..n {
        // From an on-line vertex, look for a run of off-line vertices.
        let j = (i + 1) % n;
        if on[i] && !on[j] {
            let mut k = j;
            let mut steps = 0;
            while !on[k] && steps < n {
                k = (k + 1) % n;
                steps += 1;
            }
            let (a, b) = (ring[i], ring[k]);
            if on[k] && (a[0] - b[0]).hypot(a[1] - b[1]) <= max_chord {
                let mut m = j;
                while m != k {
                    keep[m] = false;
                    m = (m + 1) % n;
                }
            }
        }
        i = j;
    }
    let out: Vec<[f32; 2]> = ring.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect();
    if out.len() >= 3 { out } else { ring.to_vec() }
}

fn ring_area(r: &[[f32; 2]]) -> f32 {
    let mut a = 0.0;
    for i in 0..r.len() {
        let (p, q) = (r[i], r[(i + 1) % r.len()]);
        a += p[0] * q[1] - q[0] * p[1];
    }
    (a / 2.0).abs()
}

/// Fill the region around `seed` (page DIPs) bounded by `segments`.
/// `gap`: widest opening (door) to bridge, DIPs. `window`: size of the
/// square searched around the seed, DIPs. Grids are capped at ~1800² cells.
pub fn fill(segments: &[[[f32; 2]; 2]], seed: [f32; 2], gap: f32, window: f32) -> Result<Filled, FillError> {
    let res = (1800.0 / window).clamp(0.25, 4.0);
    let n = (window * res).ceil() as usize;
    let g = Grid { w: n, h: n, x0: seed[0] - window / 2.0, y0: seed[1] - window / 2.0, res };
    let mut lines = vec![false; n * n];
    let (lo, hi) = ([g.x0, g.y0], [g.x0 + window, g.y0 + window]);
    for s in segments {
        let (a, b) = (s[0], s[1]);
        if a[0].max(b[0]) < lo[0] || a[0].min(b[0]) > hi[0] || a[1].max(b[1]) < lo[1] || a[1].min(b[1]) > hi[1] {
            continue;
        }
        draw(&mut lines, &g, a, b);
    }
    // Thicken the lines by half the gap so door openings close, fill the
    // room from the click, then grow it back out to the wall faces (never
    // across a drawn line).
    let r_units = (gap * 0.5 * res * 3.0).round().max(0.0) as u32;
    let d_lines = distance(&lines, n, n, 3, 4);
    let open: Vec<bool> = d_lines.iter().map(|&d| d > r_units).collect();
    let (sx, sy) = g.to_cell(seed);
    let seed_ix = (sy as usize).min(n - 1) * n + (sx as usize).min(n - 1);
    if lines[seed_ix] || !open[seed_ix] {
        return Err(FillError::OnLine);
    }
    let (filled, leaked) = flood(&open, n, n, seed_ix);
    if leaked {
        return Err(FillError::NotEnclosed);
    }
    // Grow back out to the wall faces: a cell joins only if it is
    // strictly closer to a drawn line than the cell it is reached from, so
    // growth runs straight to the walls but can't turn back out through a
    // bridged opening.
    let mut region = filled;
    let mut frontier: Vec<usize> = (0..n * n).filter(|&i| region[i]).collect();
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for &i in &frontier {
            let (x, y) = (i % n, i / n);
            let di = d_lines[i];
            let mut visit = |j: usize| {
                if !region[j] && !lines[j] && d_lines[j] < di {
                    region[j] = true;
                    next.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < n {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - n);
            }
            if y + 1 < n {
                visit(i + n);
            }
        }
        frontier = next;
    }
    // Corner pockets the growth couldn't reach (cells as far from one wall
    // as the other): enclosed, next to the room and close to a wall. A
    // wall's hollow core isn't added: a drawn line separates it from the
    // room.
    {
        let free: Vec<bool> = (0..n * n).map(|i| !region[i] && !lines[i]).collect();
        let (labels, info) = label(&free, n, n);
        let mut near_walls = vec![true; info.len()];
        let mut touches_room = vec![false; info.len()];
        for i in 0..n * n {
            let l = labels[i] as usize;
            if l == 0 {
                continue;
            }
            if d_lines[i] > r_units {
                near_walls[l - 1] = false;
            }
            let (x, y) = (i % n, i / n);
            if (x > 0 && region[i - 1]) || (x + 1 < n && region[i + 1]) || (y > 0 && region[i - n]) || (y + 1 < n && region[i + n]) {
                touches_room[l - 1] = true;
            }
        }
        for i in 0..n * n {
            let l = labels[i] as usize;
            if l > 0 && !info[l - 1].1 && near_walls[l - 1] && touches_room[l - 1] {
                region[i] = true;
            }
        }
    }
    // Outer boundary: first region cell in scan order.
    let first = region.iter().position(|&v| v).ok_or(FillError::OnLine)?;
    let tol = 0.75; // cells
    let outline_cells = simplify(&trace(&region, n, n, (first % n, first / n)), tol);
    let near: Vec<[[f32; 2]; 2]> = segments
        .iter()
        .filter(|s| !(s[0][0].max(s[1][0]) < lo[0] || s[0][0].min(s[1][0]) > hi[0] || s[0][1].max(s[1][1]) < lo[1] || s[0][1].min(s[1][1]) > hi[1]))
        .copied()
        .collect();
    let on_tol = 2.5 / res + 1.0;
    let straighten = |ring: Vec<[f32; 2]>| bridge_openings(&ring, &near, on_tol, gap * 1.25);
    let outline: Vec<[f32; 2]> = straighten(outline_cells.iter().map(|p| g.to_dip(p[0], p[1])).collect());
    // Holes (columns, shafts): components of non-room cells that don't
    // touch the grid edge, i.e. are surrounded by the room.
    let outside: Vec<bool> = region.iter().map(|&v| !v).collect();
    let (labels, info) = label(&outside, n, n);
    let min_hole = (6.0 * res) * (6.0 * res); // ignore specks under ~6x6 DIP
    let mut holes = Vec::new();
    for (k, &(count, touches_edge, first)) in info.iter().enumerate() {
        if touches_edge || (count as f32) < min_hole {
            continue;
        }
        let id = k as u32 + 1;
        let ring = simplify(&trace_by(|i| labels[i] == id, n, n, (first % n, first / n)), tol);
        if ring.len() >= 3 && ring_area(&ring) >= min_hole {
            holes.push(straighten(ring.iter().map(|p| g.to_dip(p[0], p[1])).collect()));
        }
    }
    if outline.len() < 3 {
        return Err(FillError::NotEnclosed);
    }
    Ok(Filled { outline, holes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(l: f32, t: f32, r: f32, b: f32) -> Vec<[[f32; 2]; 2]> {
        vec![[[l, t], [r, t]], [[r, t], [r, b]], [[r, b], [l, b]], [[l, b], [l, t]]]
    }

    fn bbox(r: &[[f32; 2]]) -> [f32; 4] {
        r.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, p| [a[0].min(p[0]), a[1].min(p[1]), a[2].max(p[0]), a[3].max(p[1])])
    }

    #[test]
    fn fills_a_room_with_a_door_and_a_column() {
        // A 400 x 300 room; a 36-wide door gap in the bottom wall leading
        // to a corridor; a 20 x 20 column inside.
        let mut segs = vec![
            [[100.0, 100.0], [500.0, 100.0]],
            [[500.0, 100.0], [500.0, 400.0]],
            [[100.0, 400.0], [100.0, 100.0]],
            [[100.0, 400.0], [280.0, 400.0]],
            [[316.0, 400.0], [500.0, 400.0]],
        ];
        segs.extend(rect(290.0, 240.0, 310.0, 260.0));
        // Corridor below, open at both ends far away (would leak).
        segs.push([[-2000.0, 500.0], [3000.0, 500.0]]);
        let f = fill(&segs, [200.0, 200.0], 48.0, 1200.0).expect("room fills");
        let b = bbox(&f.outline);
        for (got, want) in b.iter().zip([100.0, 100.0, 500.0, 400.0]) {
            assert!((got - want).abs() < 3.0, "outline {b:?} {:?}", f.outline);
        }
        let area = ring_area(&f.outline);
        assert!((area - 120_000.0).abs() < 120_000.0 * 0.02, "area {area}");
        assert_eq!(f.holes.len(), 1, "{:?}", f.holes);
        let hb = bbox(&f.holes[0]);
        assert!((hb[0] - 290.0).abs() < 3.0 && (hb[2] - 310.0).abs() < 3.0, "hole {hb:?}");
        assert!(f.outline.len() <= 12, "simplified to {} points: {:?}", f.outline.len(), f.outline);
    }

    #[test]
    fn leaks_and_lines_are_reported() {
        let segs = vec![[[0.0, 0.0], [100.0, 0.0]]];
        assert_eq!(fill(&segs, [50.0, 50.0], 10.0, 400.0), Err(FillError::NotEnclosed));
        assert_eq!(fill(&segs, [50.0, 0.0], 10.0, 400.0), Err(FillError::OnLine));
    }
}
