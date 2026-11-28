//! Auto count ("find this symbol everywhere"): the line work inside a box
//! drawn around one symbol becomes a template, and every place on the
//! sheet where the same lines appear (moved, and turned by 90°, 180° or
//! 270°) is a match. Works on the drawing's vector line work, so it's
//! exact for symbols drawn by CAD/Revit. Pure logic, testable anywhere.

use crate::snap::SnapIndex;

type Seg = [[f32; 2]; 2];

fn len(s: &Seg) -> f32 {
    (s[1][0] - s[0][0]).hypot(s[1][1] - s[0][1])
}

fn rot(p: [f32; 2], c: [f32; 2], k: u8) -> [f32; 2] {
    let (x, y) = (p[0] - c[0], p[1] - c[1]);
    let (x, y) = match k % 4 {
        0 => (x, y),
        1 => (-y, x),
        2 => (-x, -y),
        _ => (y, -x),
    };
    [c[0] + x, c[1] + y]
}

fn close(a: [f32; 2], b: [f32; 2], tol: f32) -> bool {
    (a[0] - b[0]).abs() <= tol && (a[1] - b[1]).abs() <= tol
}

/// Does the sheet have a segment matching `t` (either direction)?
fn has_segment(index: &SnapIndex, t: &Seg, tol: f32) -> bool {
    let mid = [(t[0][0] + t[1][0]) / 2.0, (t[0][1] + t[1][1]) / 2.0];
    let segs = index.segments();
    index.segments_near(mid, tol.max(1.0)).into_iter().any(|id| {
        let s = &segs[id as usize];
        (close(s[0], t[0], tol) && close(s[1], t[1], tol)) || (close(s[0], t[1], tol) && close(s[1], t[0], tol))
    })
}

/// Centres of every copy of the symbol inside `bx` [l, t, r, b] on the
/// sheet, including the one drawn around. `rotations`: also find copies
/// turned by 90/180/270°. Empty if the box holds too little line work.
pub fn find(index: &SnapIndex, bx: [f32; 4], rotations: bool) -> Vec<[f32; 2]> {
    let tol = 1.0;
    let m = 0.5;
    let inside = |p: [f32; 2]| p[0] >= bx[0] - m && p[0] <= bx[2] + m && p[1] >= bx[1] - m && p[1] <= bx[3] + m;
    // The template: segments entirely in the box, longest first.
    let mut tpl: Vec<Seg> = Vec::new();
    for id in index.segments_near([(bx[0] + bx[2]) / 2.0, (bx[1] + bx[3]) / 2.0], ((bx[2] - bx[0]).max(bx[3] - bx[1])) / 2.0 + 2.0) {
        let s = index.segments()[id as usize];
        if inside(s[0]) && inside(s[1]) && len(&s) > 0.5 && !tpl.iter().any(|t| (close(t[0], s[0], 0.05) && close(t[1], s[1], 0.05)) || (close(t[0], s[1], 0.05) && close(t[1], s[0], 0.05))) {
            tpl.push(s);
        }
    }
    if tpl.len() < 2 {
        return Vec::new();
    }
    tpl.sort_by(|a, b| len(b).total_cmp(&len(a)));
    let c0 = [(bx[0] + bx[2]) / 2.0, (bx[1] + bx[3]) / 2.0];
    let need = ((tpl.len() as f32) * 0.9).ceil() as usize;
    let mut found: Vec<[f32; 2]> = Vec::new();
    let spacing = ((bx[2] - bx[0]).min(bx[3] - bx[1]) / 2.0).max(2.0);
    for k in 0..(if rotations { 4 } else { 1 }) {
        let t: Vec<Seg> = tpl.iter().map(|s| [rot(s[0], c0, k), rot(s[1], c0, k)]).collect();
        let a = t[0];
        let (la, ax, ay) = (len(&a), a[1][0] - a[0][0], a[1][1] - a[0][1]);
        for s in index.segments() {
            if (len(s) - la).abs() > tol * 2.0 {
                continue;
            }
            // Same direction as the anchor (or reversed).
            let (sx, sy) = (s[1][0] - s[0][0], s[1][1] - s[0][1]);
            let cross = (ax * sy - ay * sx).abs() / (la * la).max(1e-6);
            if cross > 0.02 {
                continue;
            }
            let start = if ax * sx + ay * sy >= 0.0 { s[0] } else { s[1] };
            let off = [start[0] - a[0][0], start[1] - a[0][1]];
            let centre = [c0[0] + off[0], c0[1] + off[1]];
            if found.iter().any(|f| close(*f, centre, spacing)) {
                continue;
            }
            let mut hits = 0usize;
            for (i, ts) in t.iter().enumerate() {
                let moved = [[ts[0][0] + off[0], ts[0][1] + off[1]], [ts[1][0] + off[0], ts[1][1] + off[1]]];
                if has_segment(index, &moved, tol) {
                    hits += 1;
                }
                // Give up early once a match is impossible.
                if hits + (t.len() - i - 1) < need {
                    break;
                }
            }
            if hits >= need {
                found.push(centre);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A duplex-receptacle-like symbol: a circle (as an octagon) with two
    /// short lines, centred at `c`, turned by `k` quarter turns.
    fn symbol(c: [f32; 2], k: u8) -> Vec<Seg> {
        let mut v = Vec::new();
        let r = 8.0;
        let pts: Vec<[f32; 2]> = (0..8)
            .map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                [c[0] + r * a.cos(), c[1] + r * a.sin()]
            })
            .collect();
        for i in 0..8 {
            v.push([pts[i], pts[(i + 1) % 8]]);
        }
        v.push([[c[0] - 3.0, c[1] - 12.0], [c[0] - 3.0, c[1] - 8.0]]);
        v.push([[c[0] + 3.0, c[1] - 12.0], [c[0] + 3.0, c[1] - 8.0]]);
        v.push([[c[0], c[1] + 8.0], [c[0], c[1] + 20.0]]);
        v.into_iter().map(|s| [rot(s[0], c, k), rot(s[1], c, k)]).collect()
    }

    #[test]
    fn finds_copies_including_rotated_ones() {
        let mut segs: Vec<Seg> = Vec::new();
        let at = [[100.0, 100.0], [300.0, 140.0], [520.0, 400.0], [800.0, 90.0]];
        for (i, c) in at.iter().enumerate() {
            segs.extend(symbol(*c, if i == 3 { 1 } else { 0 }));
        }
        // Clutter: walls, and a lookalike missing its tail line.
        segs.push([[0.0, 0.0], [1000.0, 0.0]]);
        segs.push([[0.0, 600.0], [1000.0, 600.0]]);
        segs.extend(symbol([650.0, 300.0], 0).into_iter().take(10));
        let idx = SnapIndex::build(&segs, 8.0);
        let bx = [100.0 - 14.0, 100.0 - 16.0, 100.0 + 14.0, 100.0 + 24.0];
        let plain = find(&idx, bx, false);
        assert_eq!(plain.len(), 3, "{plain:?}");
        let all = find(&idx, bx, true);
        assert_eq!(all.len(), 4, "{all:?}");
        assert!(all.iter().any(|p| close(*p, [800.0, 92.0], 3.0) || close(*p, [800.0, 90.0], 6.0)), "{all:?}");
        // An empty box finds nothing.
        assert!(find(&idx, [400.0, 500.0, 420.0, 520.0], true).is_empty());
    }
}
