//! Snap index over a sheet's line work (page DIPs): finds the nearest line
//! end / corner, or else the nearest point on a line, within a tolerance.
//! Pure logic so it can be unit-tested anywhere.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapKind {
    /// End of a line or corner of a shape.
    Endpoint,
    /// Where two lines cross.
    Intersection,
    /// Somewhere along a line.
    OnLine,
}

/// Grid buckets of vertices and segments.
pub struct SnapIndex {
    cell: f32,
    verts: HashMap<(i32, i32), Vec<[f32; 2]>>,
    segs: HashMap<(i32, i32), Vec<u32>>,
    seg_list: Vec<[[f32; 2]; 2]>,
    /// Per indexed segment: drawn dashed (grid lines, hidden lines).
    dashed: Vec<bool>,
    pub vertex_count: usize,
    /// Segments were skipped because the sheet was too dense.
    pub truncated: bool,
}

/// Segment budget: beyond this only endpoints are indexed (keeps memory
/// and build time bounded on extremely dense sheets).
const MAX_SEGMENTS: usize = 3_000_000;
/// A segment spanning more cells than this is indexed by endpoints only.
const MAX_CELLS_PER_SEG: usize = 4096;

impl SnapIndex {
    /// `segments` in page DIPs. `cell` ~ a few times the snap tolerance.
    #[cfg(test)]
    pub fn build(segments: &[[[f32; 2]; 2]], cell: f32) -> SnapIndex {
        Self::build_flagged(segments, &[], cell)
    }

    /// Like `build`, with a dashed flag per segment (missing = solid).
    pub fn build_flagged(segments: &[[[f32; 2]; 2]], dashed: &[bool], cell: f32) -> SnapIndex {
        let mut idx = SnapIndex {
            cell,
            verts: HashMap::new(),
            segs: HashMap::new(),
            seg_list: Vec::new(),
            dashed: Vec::new(),
            vertex_count: 0,
            truncated: segments.len() > MAX_SEGMENTS,
        };
        for s in segments {
            for p in s {
                idx.add_vertex(*p);
            }
        }
        if !idx.truncated {
            for (i, s) in segments.iter().enumerate() {
                idx.add_segment(*s, dashed.get(i).copied().unwrap_or(false));
            }
        }
        idx
    }

    fn key(&self, p: [f32; 2]) -> (i32, i32) {
        ((p[0] / self.cell).floor() as i32, (p[1] / self.cell).floor() as i32)
    }

    fn add_vertex(&mut self, p: [f32; 2]) {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return;
        }
        let k = self.key(p);
        let v = self.verts.entry(k).or_default();
        // Shared corners appear many times; keep one.
        if !v.iter().any(|q| (q[0] - p[0]).abs() < 0.01 && (q[1] - p[1]).abs() < 0.01) {
            v.push(p);
            self.vertex_count += 1;
        }
    }

    fn add_segment(&mut self, s: [[f32; 2]; 2], dashed: bool) {
        let (a, b) = (s[0], s[1]);
        if !(a[0].is_finite() && a[1].is_finite() && b[0].is_finite() && b[1].is_finite()) {
            return;
        }
        if (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3 {
            return;
        }
        let id = self.seg_list.len() as u32;
        self.seg_list.push(s);
        self.dashed.push(dashed);
        // Walk the cells along the segment (sampled at half-cell steps).
        let len = ((b[0] - a[0]).hypot(b[1] - a[1]) / (self.cell * 0.5)).ceil() as usize;
        if len > MAX_CELLS_PER_SEG {
            return;
        }
        let mut last = None;
        for i in 0..=len.max(1) {
            let t = i as f32 / len.max(1) as f32;
            let k = self.key([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            if last != Some(k) {
                let v = self.segs.entry(k).or_default();
                if v.last() != Some(&id) {
                    v.push(id);
                }
                last = Some(k);
            }
        }
    }

    /// Every indexed segment (page DIPs).
    pub fn segments(&self) -> &[[[f32; 2]; 2]] {
        &self.seg_list
    }

    /// Segments drawn solid (walls, edges): what auto area fills up to.
    pub fn solid_segments(&self) -> impl Iterator<Item = &[[f32; 2]; 2]> {
        self.seg_list.iter().zip(&self.dashed).filter(|(_, d)| !**d).map(|(s, _)| s)
    }

    /// Indices of segments passing through the cells within `r` of `p`.
    pub fn segments_near(&self, p: [f32; 2], r: f32) -> Vec<u32> {
        let (k0, k1) = (self.key([p[0] - r, p[1] - r]), self.key([p[0] + r, p[1] + r]));
        let mut out = Vec::new();
        for x in k0.0..=k1.0 {
            for y in k0.1..=k1.1 {
                if let Some(v) = self.segs.get(&(x, y)) {
                    out.extend_from_slice(v);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Nearest endpoint within `tol`, else nearest point on a line within
    /// `tol` (page DIPs).
    pub fn snap(&self, p: [f32; 2], tol: f32) -> Option<([f32; 2], SnapKind)> {
        let r = (tol / self.cell).ceil() as i32;
        let (cx, cy) = self.key(p);
        let tol2 = tol * tol;
        let mut best: Option<([f32; 2], f32)> = None;
        for dx in -r..=r {
            for dy in -r..=r {
                for q in self.verts.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    let d2 = (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
                    if d2 <= tol2 && best.is_none_or(|(_, b)| d2 < b) {
                        best = Some((*q, d2));
                    }
                }
            }
        }
        if let Some((q, _)) = best {
            return Some((q, SnapKind::Endpoint));
        }
        // Crossings of the lines near the cursor.
        let mut ids: Vec<u32> = Vec::new();
        for dx in -r..=r {
            for dy in -r..=r {
                ids.extend(self.segs.get(&(cx + dx, cy + dy)).into_iter().flatten());
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids.truncate(400);
        let mut best: Option<([f32; 2], f32)> = None;
        for (i, &a) in ids.iter().enumerate() {
            for &b in &ids[i + 1..] {
                if let Some(q) = crossing(self.seg_list[a as usize], self.seg_list[b as usize]) {
                    let d2 = (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
                    if d2 <= tol2 && best.is_none_or(|(_, bd)| d2 < bd) {
                        best = Some((q, d2));
                    }
                }
            }
        }
        if let Some((q, _)) = best {
            return Some((q, SnapKind::Intersection));
        }
        let mut best: Option<([f32; 2], f32)> = None;
        for dx in -r..=r {
            for dy in -r..=r {
                for &id in self.segs.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    let [a, b] = self.seg_list[id as usize];
                    let (vx, vy) = (b[0] - a[0], b[1] - a[1]);
                    let l2 = vx * vx + vy * vy;
                    let t = (((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / l2).clamp(0.0, 1.0);
                    let q = [a[0] + t * vx, a[1] + t * vy];
                    let d2 = (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
                    if d2 <= tol2 && best.is_none_or(|(_, b)| d2 < b) {
                        best = Some((q, d2));
                    }
                }
            }
        }
        best.map(|(q, _)| (q, SnapKind::OnLine))
    }
}

/// Where two segments cross (not just touch at an end), if they do.
fn crossing(s: [[f32; 2]; 2], t: [[f32; 2]; 2]) -> Option<[f32; 2]> {
    let (p, r) = (s[0], [s[1][0] - s[0][0], s[1][1] - s[0][1]]);
    let (q, u) = (t[0], [t[1][0] - t[0][0], t[1][1] - t[0][1]]);
    let den = r[0] * u[1] - r[1] * u[0];
    if den.abs() < 1e-9 {
        return None;
    }
    let qp = [q[0] - p[0], q[1] - p[1]];
    let a = (qp[0] * u[1] - qp[1] * u[0]) / den;
    let b = (qp[0] * r[1] - qp[1] * r[0]) / den;
    let eps = 1e-4;
    (a > eps && a < 1.0 - eps && b > eps && b < 1.0 - eps).then(|| [p[0] + a * r[0], p[1] + a * r[1]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_to_crossings() {
        // Two grid lines crossing at (50, 50), far from any end.
        let segs = [[[0.0, 50.0], [100.0, 50.0]], [[50.0, 0.0], [50.0, 100.0]]];
        let idx = SnapIndex::build(&segs, 8.0);
        let (q, k) = idx.snap([53.0, 47.5], 6.0).unwrap();
        assert_eq!(k, SnapKind::Intersection);
        assert!((q[0] - 50.0).abs() < 1e-3 && (q[1] - 50.0).abs() < 1e-3, "{q:?}");
        // Farther along a line: on the line, not the crossing.
        assert_eq!(idx.snap([80.0, 52.0], 6.0).unwrap().1, SnapKind::OnLine);
    }

    #[test]
    fn snaps_to_corners_then_lines() {
        // A 100 x 50 rectangle plus a long diagonal.
        let segs = [
            [[0.0, 0.0], [100.0, 0.0]],
            [[100.0, 0.0], [100.0, 50.0]],
            [[100.0, 50.0], [0.0, 50.0]],
            [[0.0, 50.0], [0.0, 0.0]],
            [[0.0, 0.0], [1000.0, 1000.0]],
        ];
        let idx = SnapIndex::build(&segs, 8.0);
        assert_eq!(idx.vertex_count, 5); // shared corners de-duplicated
        assert_eq!(idx.snap([98.0, 2.5], 4.0), Some(([100.0, 0.0], SnapKind::Endpoint)));
        assert_eq!(idx.snap([50.0, 2.0], 4.0), Some(([50.0, 0.0], SnapKind::OnLine)));
        let (q, k) = idx.snap([502.0, 498.0], 4.0).unwrap();
        assert_eq!(k, SnapKind::OnLine);
        assert!((q[0] - 500.0).abs() < 1e-3 && (q[1] - 500.0).abs() < 1e-3);
        assert_eq!(idx.snap([50.0, 25.0], 4.0), None);
        // Corner beats a nearer point on a line.
        assert_eq!(idx.snap([3.0, 0.5], 4.0).unwrap().1, SnapKind::Endpoint);
    }
}
