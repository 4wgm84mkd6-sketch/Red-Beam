//! Revision change detection: compares two renders of a sheet (old and
//! new, same scale and origin) and returns the regions that changed.
//! Pure logic, testable anywhere.

/// A changed region in image pixels, with how much ink was added/removed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub added: u32,
    pub removed: u32,
}

/// Grid cell size (px) used to group changed pixels.
const CELL: u32 = 8;
/// Changed pixels needed for a cell to count (filters render noise).
const MIN_CELL_PX: u32 = 3;
/// Cells this close are merged into one region.
const MERGE_CELLS: i32 = 5;

/// Ink mask from a BGRA image: dark-ish pixels (lines, text, fills).
pub fn ink_mask(bgra: &[u8], w: u32, h: u32) -> Vec<bool> {
    (0..(w * h) as usize)
        .map(|i| {
            let p = &bgra[i * 4..i * 4 + 3];
            // Luma of B, G, R.
            let l = 0.114 * p[0] as f32 + 0.587 * p[1] as f32 + 0.299 * p[2] as f32;
            l < 200.0
        })
        .collect()
}

/// Dilate a mask by one pixel (3x3), so tiny shifts don't count as changes.
fn dilate(m: &[bool], w: u32, h: u32) -> Vec<bool> {
    let (w, h) = (w as usize, h as usize);
    // Separable: horizontal then vertical.
    let mut hz = vec![false; w * h];
    for y in 0..h {
        let row = &m[y * w..(y + 1) * w];
        for x in 0..w {
            hz[y * w + x] = row[x] || (x > 0 && row[x - 1]) || (x + 1 < w && row[x + 1]);
        }
    }
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            out[i] = hz[i] || (y > 0 && hz[i - w]) || (y + 1 < h && hz[i + w]);
        }
    }
    out
}

/// Compare two same-size renders and return changed regions, sorted in
/// reading order (top to bottom, then left to right).
pub fn find_changes(old: &[u8], new: &[u8], w: u32, h: u32) -> Vec<Region> {
    let a = ink_mask(old, w, h);
    let b = ink_mask(new, w, h);
    let (da, db) = (dilate(&a, w, h), dilate(&b, w, h));
    let (gw, gh) = (w.div_ceil(CELL), h.div_ceil(CELL));
    // Per cell: (added px, removed px).
    let mut cells = vec![(0u32, 0u32); (gw * gh) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let c = ((y / CELL) * gw + x / CELL) as usize;
            if b[i] && !da[i] {
                cells[c].0 += 1;
            } else if a[i] && !db[i] {
                cells[c].1 += 1;
            }
        }
    }
    let changed: Vec<bool> = cells.iter().map(|(ad, rm)| ad + rm >= MIN_CELL_PX).collect();

    // Group changed cells: flood fill with a merge radius.
    let mut label = vec![usize::MAX; changed.len()];
    let mut regions = Vec::new();
    for start in 0..changed.len() {
        if !changed[start] || label[start] != usize::MAX {
            continue;
        }
        let id = regions.len();
        let mut r = Region { x0: u32::MAX, y0: u32::MAX, x1: 0, y1: 0, added: 0, removed: 0 };
        let mut stack = vec![start];
        label[start] = id;
        while let Some(c) = stack.pop() {
            let (cx, cy) = ((c as u32 % gw) as i32, (c as u32 / gw) as i32);
            r.x0 = r.x0.min(cx as u32);
            r.y0 = r.y0.min(cy as u32);
            r.x1 = r.x1.max(cx as u32 + 1);
            r.y1 = r.y1.max(cy as u32 + 1);
            r.added += cells[c].0;
            r.removed += cells[c].1;
            for dy in -MERGE_CELLS..=MERGE_CELLS {
                for dx in -MERGE_CELLS..=MERGE_CELLS {
                    let (nx, ny) = (cx + dx, cy + dy);
                    if nx < 0 || ny < 0 || nx >= gw as i32 || ny >= gh as i32 {
                        continue;
                    }
                    let n = (ny as u32 * gw + nx as u32) as usize;
                    if changed[n] && label[n] == usize::MAX {
                        label[n] = id;
                        stack.push(n);
                    }
                }
            }
        }
        regions.push(r);
    }
    // Cells -> pixels.
    let mut out: Vec<Region> = regions
        .into_iter()
        .map(|r| Region {
            x0: r.x0 * CELL,
            y0: r.y0 * CELL,
            x1: (r.x1 * CELL).min(w),
            y1: (r.y1 * CELL).min(h),
            ..r
        })
        .collect();
    // Merge regions whose boxes overlap (after grouping some can).
    loop {
        let mut merged = false;
        'outer: for i in 0..out.len() {
            for j in i + 1..out.len() {
                let (a, b) = (out[i], out[j]);
                if a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1 {
                    out[i] = Region {
                        x0: a.x0.min(b.x0),
                        y0: a.y0.min(b.y0),
                        x1: a.x1.max(b.x1),
                        y1: a.y1.max(b.y1),
                        added: a.added + b.added,
                        removed: a.removed + b.removed,
                    };
                    out.remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            break;
        }
    }
    // Reading order on a coarse row grid.
    let band = (h / 12).max(1);
    out.sort_by_key(|r| (r.y0 / band, r.x0));
    out
}

/// Downsample a mask by `f` (a block has ink if any pixel in it does).
fn shrink(m: &[bool], w: u32, h: u32, f: u32) -> (Vec<bool>, u32, u32) {
    let (sw, sh) = (w.div_ceil(f), h.div_ceil(f));
    let mut out = vec![false; (sw * sh) as usize];
    for y in 0..h {
        for x in 0..w {
            if m[(y * w + x) as usize] {
                out[((y / f) * sw + x / f) as usize] = true;
            }
        }
    }
    (out, sw, sh)
}

/// How many ink pixels of `new` land on ink of `old` when `old` is moved
/// by (dx, dy). `pts` are the ink pixels of `new`.
fn overlap(old: &[bool], w: u32, h: u32, pts: &[(u32, u32)], dx: i32, dy: i32) -> usize {
    pts.iter()
        .filter(|&&(x, y)| {
            let (ox, oy) = (x as i32 - dx, y as i32 - dy);
            ox >= 0 && oy >= 0 && (ox as u32) < w && (oy as u32) < h && old[(oy as u32 * w + ox as u32) as usize]
        })
        .count()
}

fn ink_points(m: &[bool], w: u32) -> Vec<(u32, u32)> {
    m.iter().enumerate().filter(|(_, &b)| b).map(|(i, _)| (i as u32 % w, i as u32 / w)).collect()
}

/// Best shift (dx, dy) in pixels that moves the old sheet onto the new one
/// (old content at (x, y) shows at (x + dx, y + dy) in the new sheet),
/// searched up to `max` pixels each way, coarse to fine. Sheets that
/// already line up give (0, 0): a shift is only taken when it matches
/// clearly better.
pub fn align(old: &[bool], new: &[bool], w: u32, h: u32, max: u32) -> (i32, i32) {
    let mut best = (0i32, 0i32);
    // Levels: 16x, 4x, 1x. At each level search around the previous best.
    let mut first = true;
    for f in [16u32, 4, 1] {
        // Coarse levels match loosely (dilated); the last one exactly.
        let (o, sw, sh) = if f == 1 { (old.to_vec(), w, h) } else { shrink(&dilate(old, w, h), w, h, f) };
        let (n, _, _) = shrink(new, w, h, f);
        let mut pts = ink_points(&n, sw);
        if pts.is_empty() {
            return (0, 0);
        }
        // Enough points for a stable score, without scanning millions.
        if pts.len() > 400_000 {
            let step = pts.len() / 400_000 + 1;
            pts = pts.into_iter().step_by(step).collect();
        }
        let r = if first { (max / f).max(1) as i32 } else { 5 };
        let (cx, cy) = if first { (0, 0) } else { (best.0 / f as i32, best.1 / f as i32) };
        let zero = overlap(&o, sw, sh, &pts, cx, cy);
        let mut top = (zero, cx, cy);
        for dy in cy - r..=cy + r {
            for dx in cx - r..=cx + r {
                let v = overlap(&o, sw, sh, &pts, dx, dy);
                // Prefer the smaller shift on ties.
                if v > top.0 || (v == top.0 && dx.abs() + dy.abs() < top.1.abs() + top.2.abs()) {
                    top = (v, dx, dy);
                }
            }
        }
        best = (top.1 * f as i32, top.2 * f as i32);
        first = false;
    }
    // Keep (0, 0) unless the shift is clearly better at full resolution.
    if best != (0, 0) {
        let d = dilate(old, w, h);
        let pts = ink_points(new, w);
        let (a, b) = (overlap(&d, w, h, &pts, 0, 0), overlap(&d, w, h, &pts, best.0, best.1));
        if (b as f64) < a as f64 * 1.05 + 20.0 {
            return (0, 0);
        }
    }
    best
}

/// Move a BGRA image by (dx, dy) pixels, filling with white.
pub fn shift_image(img: &[u8], w: u32, h: u32, dx: i32, dy: i32) -> Vec<u8> {
    if (dx, dy) == (0, 0) {
        return img.to_vec();
    }
    let mut out = vec![255u8; img.len()];
    for y in 0..h as i32 {
        let sy = y - dy;
        if sy < 0 || sy >= h as i32 {
            continue;
        }
        let (x0, x1) = (dx.max(0), (w as i32 + dx).min(w as i32));
        if x0 >= x1 {
            continue;
        }
        let (d, s) = ((y as u32 * w + x0 as u32) as usize * 4, (sy as u32 * w + (x0 - dx) as u32) as usize * 4);
        let n = (x1 - x0) as usize * 4;
        out[d..d + n].copy_from_slice(&img[s..s + n]);
    }
    out
}

/// The shift (pixels, old -> new) that lines two renders up, searched up
/// to 1/16 of the long edge.
pub fn align_images(old: &[u8], new: &[u8], w: u32, h: u32) -> (i32, i32) {
    align(&ink_mask(old, w, h), &ink_mask(new, w, h), w, h, (w.max(h) / 16).max(8))
}

/// Line the old render up with the new one, then find the changes.
/// Returns the shift used (pixels, old -> new) and the changed regions.
#[allow(dead_code)] // the app erases clouds between the two steps
pub fn find_changes_aligned(old: &[u8], new: &[u8], w: u32, h: u32) -> ((i32, i32), Vec<Region>) {
    let (dx, dy) = align_images(old, new, w, h);
    let moved = shift_image(old, w, h, dx, dy);
    ((dx, dy), find_changes(&moved, new, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: u32, h: u32) -> Vec<u8> {
        vec![255u8; (w * h * 4) as usize]
    }
    fn rect(img: &mut [u8], w: u32, x0: u32, y0: u32, x1: u32, y1: u32) {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * w + x) * 4) as usize;
                img[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
    }

    #[test]
    fn finds_added_removed_and_ignores_noise() {
        let (w, h) = (400u32, 300u32);
        let mut old = canvas(w, h);
        let mut new = canvas(w, h);
        // Unchanged wall in both.
        rect(&mut old, w, 10, 10, 390, 14);
        rect(&mut new, w, 10, 10, 390, 14);
        // A 1 px shift of a line must not count.
        rect(&mut old, w, 50, 100, 51, 200);
        rect(&mut new, w, 51, 100, 52, 200);
        // A door removed at the left, a new wall added at the right.
        rect(&mut old, w, 40, 220, 70, 250);
        rect(&mut new, w, 300, 150, 360, 156);
        let r = find_changes(&old, &new, w, h);
        assert_eq!(r.len(), 2, "{r:?}");
        // Reading order: the added wall (y=150) comes before the door (y=220).
        assert!(r[0].added > 0 && r[0].removed == 0 && r[0].x0 <= 300 && r[0].x1 >= 360);
        assert!(r[1].removed > 0 && r[1].added == 0 && r[1].x0 <= 40 && r[1].x1 >= 70);
        // Identical images: nothing.
        assert!(find_changes(&old, &old, w, h).is_empty());
    }

    #[test]
    fn nearby_changes_merge() {
        let (w, h) = (200u32, 200u32);
        let old = canvas(w, h);
        let mut new = canvas(w, h);
        // Three words of a note, a few px apart: one region.
        rect(&mut new, w, 20, 20, 40, 28);
        rect(&mut new, w, 46, 20, 66, 28);
        rect(&mut new, w, 72, 20, 92, 28);
        let r = find_changes(&old, &new, w, h);
        assert_eq!(r.len(), 1, "{r:?}");
    }

    #[test]
    fn aligns_a_shifted_replot() {
        let (w, h) = (640u32, 420u32);
        let mut old = canvas(w, h);
        // Grid lines, a wall, some text-like blocks.
        for i in 0..6 {
            rect(&mut old, w, 40 + i * 90, 30, 42 + i * 90, 380);
        }
        for j in 0..4 {
            rect(&mut old, w, 30, 40 + j * 100, 520, 42 + j * 100);
        }
        rect(&mut old, w, 100, 150, 300, 156);
        rect(&mut old, w, 400, 300, 470, 310);
        // New = old moved by (+23, -11), plus one added note.
        let mut new = shift_image(&old, w, h, 23, -11);
        rect(&mut new, w, 560, 60, 600, 70);
        let ((dx, dy), r) = find_changes_aligned(&old, &new, w, h);
        assert_eq!((dx, dy), (23, -11));
        assert_eq!(r.len(), 1, "{r:?}");
        assert!(r[0].added > 0 && r[0].x0 <= 560 && r[0].x1 >= 600);
        // Unshifted identical sheets stay at (0, 0).
        let ((dx, dy), r) = find_changes_aligned(&old, &old, w, h);
        assert_eq!((dx, dy, r.len()), (0, 0, 0));
    }
}
