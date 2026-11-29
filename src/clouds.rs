//! Cloud check (build 3.3): finds the revision clouds and delta tags drawn
//! on a sheet's vector line work, and tells which drawing changes are
//! inside a cloud and which clouds hold no change. Pure logic, testable
//! anywhere. Coordinates are page units (1/96 in, y down).
//!
//! A revision cloud is a closed chain of small arcs (Bezier curves) of
//! similar size that meet at sharp cusps. A delta tag is a small,
//! roughly equilateral triangle, usually with the revision number inside.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// One segment of a vector path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Line([f32; 2], [f32; 2]),
    /// Start, control 1, control 2, end.
    Curve([f32; 2], [f32; 2], [f32; 2], [f32; 2]),
}

/// A revision cloud found on a sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cloud {
    pub rect: [f32; 4],
    /// Number in the delta tag next to it, if any.
    #[serde(default)]
    pub tag: Option<String>,
    /// The cloud's arcs, flattened (to erase its ink before comparing).
    #[serde(skip)]
    pub outline: Vec<[f32; 2]>,
}

/// A delta tag (triangle) found on a sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub rect: [f32; 4],
    pub number: Option<String>,
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn bezier(p: [[f32; 2]; 4], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    [a * p[0][0] + b * p[1][0] + c * p[2][0] + d * p[3][0], a * p[0][1] + b * p[1][1] + c * p[2][1] + d * p[3][1]]
}

/// Angle (degrees) between two direction vectors.
fn angle(a: [f32; 2], b: [f32; 2]) -> f32 {
    let (la, lb) = ((a[0] * a[0] + a[1] * a[1]).sqrt(), (b[0] * b[0] + b[1] * b[1]).sqrt());
    if la < 1e-6 || lb < 1e-6 {
        return 0.0;
    }
    ((a[0] * b[0] + a[1] * b[1]) / (la * lb)).clamp(-1.0, 1.0).acos().to_degrees()
}

fn union(r: &mut [f32; 4], p: [f32; 2]) {
    r[0] = r[0].min(p[0]);
    r[1] = r[1].min(p[1]);
    r[2] = r[2].max(p[0]);
    r[3] = r[3].max(p[1]);
}

const EMPTY: [f32; 4] = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];

/// Find the revision clouds among a sheet's paths.
pub fn find_clouds(paths: &[Vec<Seg>]) -> Vec<Cloud> {
    // Arcs of a plausible size (about 1/32" to 1 1/4" chord).
    let arcs: Vec<[[f32; 2]; 4]> = paths
        .iter()
        .flatten()
        .filter_map(|s| match *s {
            Seg::Curve(a, b, c, d) => {
                let ch = dist(a, d);
                (3.0..=120.0).contains(&ch).then_some([a, b, c, d])
            }
            Seg::Line(..) => None,
        })
        .collect();
    if arcs.len() < 8 {
        return Vec::new();
    }
    // Join arcs that share an end point (within ~1 unit).
    let mut parent: Vec<usize> = (0..arcs.len()).collect();
    fn find(p: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let key = |p: [f32; 2]| ((p[0]).round() as i64, (p[1]).round() as i64);
    let mut ends: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, a) in arcs.iter().enumerate() {
        ends.entry(key(a[0])).or_default().push(i);
        ends.entry(key(a[3])).or_default().push(i);
    }
    let mut degree: HashMap<(i64, i64), usize> = HashMap::new();
    for (i, a) in arcs.iter().enumerate() {
        for p in [a[0], a[3]] {
            let (kx, ky) = key(p);
            let mut n = 0;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(list) = ends.get(&(kx + dx, ky + dy)) {
                        for &j in list {
                            if j != i && (dist(arcs[j][0], p) < 1.0 || dist(arcs[j][3], p) < 1.0) {
                                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                                parent[ri] = rj;
                                n += 1;
                            }
                        }
                    }
                }
            }
            *degree.entry((kx, ky)).or_default() += n.min(1);
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..arcs.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut out = Vec::new();
    for (_, g) in groups {
        if g.len() < 8 {
            continue;
        }
        // Similar arc sizes.
        let mut chords: Vec<f32> = g.iter().map(|&i| dist(arcs[i][0], arcs[i][3])).collect();
        chords.sort_by(f32::total_cmp);
        let m = chords[chords.len() / 2];
        let similar = chords.iter().filter(|c| **c > m / 2.5 && **c < m * 2.5).count();
        if (similar as f32) < 0.7 * g.len() as f32 {
            continue;
        }
        // Bulging arcs (not a smooth curve drawn in pieces).
        let bulge = g
            .iter()
            .filter(|&&i| {
                let a = arcs[i];
                let mid = bezier(a, 0.5);
                let c = [(a[0][0] + a[3][0]) / 2.0, (a[0][1] + a[3][1]) / 2.0];
                dist(mid, c) > 0.12 * dist(a[0], a[3])
            })
            .count();
        if (bulge as f32) < 0.7 * g.len() as f32 {
            continue;
        }
        // Cusps where arcs meet: the end tangent of one and the start
        // tangent of the next differ sharply.
        let mut cusps = 0;
        let mut joints = 0;
        for &i in &g {
            let a = arcs[i];
            let t_end = [a[3][0] - a[2][0], a[3][1] - a[2][1]];
            for &j in &g {
                if j == i {
                    continue;
                }
                let b = arcs[j];
                let next = if dist(b[0], a[3]) < 1.0 {
                    Some([b[1][0] - b[0][0], b[1][1] - b[0][1]])
                } else if dist(b[3], a[3]) < 1.0 {
                    // The next arc runs the other way.
                    Some([b[2][0] - b[3][0], b[2][1] - b[3][1]])
                } else {
                    None
                };
                if let Some(t_next) = next {
                    joints += 1;
                    if angle(t_end, t_next) > 30.0 {
                        cusps += 1;
                    }
                    break;
                }
            }
        }
        if joints == 0 || (cusps as f32) < 0.6 * joints as f32 {
            continue;
        }
        // Closed (or very nearly): few loose ends.
        let loose = g
            .iter()
            .flat_map(|&i| [arcs[i][0], arcs[i][3]])
            .filter(|&p| {
                let n = g.iter().filter(|&&j| dist(arcs[j][0], p) < 1.0 || dist(arcs[j][3], p) < 1.0).count();
                n < 2
            })
            .count();
        if loose > 2 {
            continue;
        }
        let mut rect = EMPTY;
        let mut outline = Vec::with_capacity(g.len() * 9);
        for &i in &g {
            for k in 0..=8 {
                let p = bezier(arcs[i], k as f32 / 8.0);
                union(&mut rect, p);
                outline.push(p);
            }
        }
        // A cloud encloses an area; a scalloped line along a wall doesn't.
        let (w, h) = (rect[2] - rect[0], rect[3] - rect[1]);
        if w < 2.0 * m || h < 2.0 * m {
            continue;
        }
        out.push(Cloud { rect, tag: None, outline });
    }
    out.sort_by(|a, b| (a.rect[1], a.rect[0]).partial_cmp(&(b.rect[1], b.rect[0])).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// Find delta tags: small closed triangles. `words` (text and box) give
/// the revision number written inside.
pub fn find_tags(paths: &[Vec<Seg>], words: &[(String, [f32; 4])]) -> Vec<Tag> {
    let mut out = Vec::new();
    for path in paths {
        let lines: Vec<([f32; 2], [f32; 2])> = path
            .iter()
            .filter_map(|s| match *s {
                Seg::Line(a, b) if dist(a, b) > 0.01 => Some((a, b)),
                _ => None,
            })
            .collect();
        if lines.len() != 3 || path.len() != 3 {
            continue;
        }
        let sides: Vec<f32> = lines.iter().map(|(a, b)| dist(*a, *b)).collect();
        let (mn, mx) = (sides.iter().copied().fold(f32::MAX, f32::min), sides.iter().copied().fold(0.0, f32::max));
        if !(8.0..=60.0).contains(&mn) || mx > 1.5 * mn || dist(lines[2].1, lines[0].0) > 1.0 {
            continue;
        }
        let mut rect = EMPTY;
        for (a, b) in &lines {
            union(&mut rect, *a);
            union(&mut rect, *b);
        }
        let number = words
            .iter()
            .filter(|(_, r)| {
                let (cx, cy) = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                cx > rect[0] && cx < rect[2] && cy > rect[1] && cy < rect[3]
            })
            .map(|(t, _)| t.clone())
            .next();
        out.push(Tag { rect, number });
    }
    out
}

fn gap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let dx = (a[0] - b[2]).max(b[0] - a[2]).max(0.0);
    let dy = (a[1] - b[3]).max(b[1] - a[3]).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// Give each cloud the number of the nearest delta tag beside it.
pub fn attach_tags(clouds: &mut [Cloud], tags: &[Tag]) {
    for t in tags {
        let size = (t.rect[2] - t.rect[0]).max(t.rect[3] - t.rect[1]);
        let best = clouds.iter_mut().map(|c| (gap(&c.rect, &t.rect), c)).filter(|(d, _)| *d <= 3.0 * size).min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, c)) = best {
            if c.tag.is_none() {
                c.tag = t.number.clone();
            }
        }
    }
}

/// Paint white over the clouds' arcs and the tags in a BGRA render, so
/// the clouds themselves don't count as drawing changes.
pub fn erase(img: &mut [u8], w: u32, h: u32, scale: f32, clouds: &[Cloud], tags: &[Tag]) {
    let r = 3i32;
    let mut white = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            img[i..i + 3].copy_from_slice(&[255, 255, 255]);
        }
    };
    for c in clouds {
        for pair in c.outline.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let steps = (dist(a, b) * scale).ceil().max(1.0) as i32;
            if steps > 400 {
                continue; // the jump between two arcs of the chain
            }
            for k in 0..=steps {
                let t = k as f32 / steps as f32;
                let (x, y) = (((a[0] + (b[0] - a[0]) * t) * scale) as i32, ((a[1] + (b[1] - a[1]) * t) * scale) as i32);
                for dy in -r..=r {
                    for dx in -r..=r {
                        white(x + dx, y + dy);
                    }
                }
            }
        }
    }
    for t in tags {
        let (x0, y0, x1, y1) = ((t.rect[0] * scale) as i32 - r, (t.rect[1] * scale) as i32 - r, (t.rect[2] * scale) as i32 + r, (t.rect[3] * scale) as i32 + r);
        for y in y0..=y1 {
            for x in x0..=x1 {
                white(x, y);
            }
        }
    }
}

impl Cloud {
    /// The same cloud moved by (dx, dy).
    pub fn moved(&self, dx: f32, dy: f32) -> Cloud {
        Cloud {
            rect: [self.rect[0] + dx, self.rect[1] + dy, self.rect[2] + dx, self.rect[3] + dy],
            tag: self.tag.clone(),
            outline: self.outline.iter().map(|p| [p[0] + dx, p[1] + dy]).collect(),
        }
    }
}

impl Tag {
    pub fn moved(&self, dx: f32, dy: f32) -> Tag {
        Tag { rect: [self.rect[0] + dx, self.rect[1] + dy, self.rect[2] + dx, self.rect[3] + dy], number: self.number.clone() }
    }
}

/// Which changes lie in (or touch) a cloud, and which clouds hold a change.
pub fn check(changes: &[[f32; 4]], clouds: &[Cloud]) -> (Vec<bool>, Vec<bool>) {
    let margin = 6.0;
    let clouded = changes.iter().map(|c| clouds.iter().any(|k| gap(c, &k.rect) <= margin)).collect();
    let used = clouds.iter().map(|k| changes.iter().any(|c| gap(c, &k.rect) <= margin)).collect();
    (clouded, used)
}

/// Clouds of the new sheet that weren't on the old one (old clouds are
/// moved by `shift` first): earlier revisions' clouds are often left on.
pub fn new_clouds(new: &[Cloud], old: &[Cloud], shift: (f32, f32)) -> Vec<bool> {
    new.iter()
        .map(|n| {
            !old.iter().any(|o| {
                let r = [o.rect[0] + shift.0, o.rect[1] + shift.1, o.rect[2] + shift.0, o.rect[3] + shift.1];
                let ix = (n.rect[2].min(r[2]) - n.rect[0].max(r[0])).max(0.0) * (n.rect[3].min(r[3]) - n.rect[1].max(r[1])).max(0.0);
                let area = |q: &[f32; 4]| (q[2] - q[0]) * (q[3] - q[1]);
                ix > 0.7 * area(&n.rect).max(area(&r))
            })
        })
        .collect()
}

/// Changes at the same spot on most sheets of an issue (the title block's
/// date and revision fields): `true` for each such change. Needs at least
/// three sheets.
pub fn repeated(sheets: &[Vec<[f32; 4]>]) -> Vec<Vec<bool>> {
    let n = sheets.len();
    if n < 3 {
        return sheets.iter().map(|s| vec![false; s.len()]).collect();
    }
    let overlaps = |a: &[f32; 4], b: &[f32; 4]| {
        let ix = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) * (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
        let area = |q: &[f32; 4]| ((q[2] - q[0]) * (q[3] - q[1])).max(1e-3);
        ix > 0.5 * area(a).min(area(b))
    };
    sheets
        .iter()
        .enumerate()
        .map(|(i, s)| {
            s.iter()
                .map(|r| {
                    let others = sheets.iter().enumerate().filter(|(j, o)| *j != i && o.iter().any(|q| overlaps(r, q))).count();
                    (others + 1) as f32 >= 0.5 * n as f32
                })
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cloud like Revit draws: arcs bulging outward around a rectangle.
    fn cloud(x0: f32, y0: f32, x1: f32, y1: f32, arc: f32) -> Vec<Seg> {
        let mut segs = Vec::new();
        let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        for w in corners.windows(2) {
            let (a, b) = (w[0], w[1]);
            let n = (dist(a, b) / arc).round().max(1.0) as usize;
            for k in 0..n {
                let p = [a[0] + (b[0] - a[0]) * k as f32 / n as f32, a[1] + (b[1] - a[1]) * k as f32 / n as f32];
                let q = [a[0] + (b[0] - a[0]) * (k + 1) as f32 / n as f32, a[1] + (b[1] - a[1]) * (k + 1) as f32 / n as f32];
                // Outward normal.
                let m = [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0];
                let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                let len = (dx * dx + dy * dy).sqrt();
                let mut nrm = [dy / len, -dx / len];
                if (m[0] + nrm[0] - cx).powi(2) + (m[1] + nrm[1] - cy).powi(2) < (m[0] - cx).powi(2) + (m[1] - cy).powi(2) {
                    nrm = [-nrm[0], -nrm[1]];
                }
                let h = len * 0.55;
                let c1 = [p[0] + nrm[0] * h, p[1] + nrm[1] * h];
                let c2 = [q[0] + nrm[0] * h, q[1] + nrm[1] * h];
                segs.push(Seg::Curve(p, c1, c2, q));
            }
        }
        segs
    }

    #[test]
    fn finds_clouds_not_circles_or_lines() {
        let mut paths = vec![cloud(100.0, 100.0, 300.0, 200.0, 20.0)];
        // A circle drawn as 4 smooth curves, and a wall of lines.
        let k = 0.5523 * 50.0;
        paths.push(vec![
            Seg::Curve([550.0, 100.0], [550.0, 100.0 + k], [500.0 + k, 150.0], [500.0, 150.0]),
            Seg::Curve([500.0, 150.0], [500.0 - k, 150.0], [450.0, 100.0 + k], [450.0, 100.0]),
            Seg::Curve([450.0, 100.0], [450.0, 100.0 - k], [500.0 - k, 50.0], [500.0, 50.0]),
            Seg::Curve([500.0, 50.0], [500.0 + k, 50.0], [550.0, 100.0 - k], [550.0, 100.0]),
        ]);
        paths.push((0..20).map(|i| Seg::Line([i as f32 * 10.0, 400.0], [i as f32 * 10.0 + 10.0, 400.0])).collect());
        // A cloud split into one path per arc (as some exporters write it).
        paths.extend(cloud(600.0, 300.0, 700.0, 380.0, 15.0).into_iter().map(|s| vec![s]));
        let c = find_clouds(&paths);
        assert_eq!(c.len(), 2, "{:?}", c.iter().map(|c| c.rect).collect::<Vec<_>>());
        assert!(c[0].rect[0] < 100.0 && c[0].rect[2] > 300.0);
        assert!(c[1].rect[0] < 600.0 && c[1].rect[2] > 700.0);
    }

    #[test]
    fn tags_checks_and_title_blocks() {
        let tri = vec![Seg::Line([400.0, 230.0], [420.0, 230.0]), Seg::Line([420.0, 230.0], [410.0, 213.0]), Seg::Line([410.0, 213.0], [400.0, 230.0])];
        let words = vec![("2".to_string(), [407.0, 220.0, 413.0, 228.0])];
        let tags = find_tags(&[tri], &words);
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].number.as_deref(), Some("2"));
        let mut clouds = find_clouds(&[cloud(100.0, 100.0, 300.0, 200.0, 20.0), cloud(500.0, 500.0, 600.0, 560.0, 20.0)]);
        attach_tags(&mut clouds, &[Tag { rect: [305.0, 205.0, 325.0, 222.0], number: Some("3".into()) }]);
        assert_eq!(clouds[0].tag.as_deref(), Some("3"));
        // One change in the first cloud, one outside any cloud.
        let (clouded, used) = check(&[[150.0, 140.0, 180.0, 160.0], [800.0, 800.0, 820.0, 810.0]], &clouds);
        assert_eq!(clouded, vec![true, false]);
        assert_eq!(used, vec![true, false]);
        // The first cloud was already there (moved by the alignment shift).
        let old = vec![Cloud { rect: [90.0, 95.0, 290.0, 195.0], tag: None, outline: vec![] }];
        assert_eq!(new_clouds(&clouds, &old, (10.0, 5.0)), vec![false, true]);
        // The title block's date changes on every sheet; a wall on one.
        let tb = [2300.0, 1500.0, 2400.0, 1520.0];
        let rep = repeated(&[vec![tb, [100.0, 100.0, 200.0, 200.0]], vec![tb], vec![[2301.0, 1501.0, 2399.0, 1519.0]], vec![]]);
        assert_eq!(rep[0], vec![true, false]);
        assert_eq!(rep[1], vec![true]);
    }

    #[test]
    fn erases_cloud_ink() {
        let clouds = find_clouds(&[cloud(10.0, 10.0, 90.0, 60.0, 10.0)]);
        assert_eq!(clouds.len(), 1);
        let (w, h) = (100u32, 80u32);
        let mut img = vec![0u8; (w * h * 4) as usize];
        erase(&mut img, w, h, 1.0, &clouds, &[]);
        // The outline is white now; the middle isn't.
        let px = |x: u32, y: u32| img[((y * w + x) * 4) as usize];
        assert_eq!(px(50, 10), 255);
        assert_eq!(px(50, 35), 0);
    }
}
