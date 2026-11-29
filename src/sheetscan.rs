//! What a sheet's drawing marks give away (DATUM Phase 0): grid bubbles
//! (a short label in a circle at the end of a long grid line), detail and
//! section callouts (a circle split by a line), and tags in the text (room
//! and unit numbers, areas, scales). Pure logic, testable anywhere.
//! Coordinates are page units (1/96 in, y down).

use crate::clouds::Seg;

/// A grid bubble: its label, centre and radius.
#[derive(Clone, Debug, PartialEq)]
pub struct Bubble {
    pub label: String,
    pub center: [f32; 2],
    pub radius: f32,
    /// A long straight line starts at the bubble (the grid line itself).
    pub has_line: bool,
}

/// What the scan found on one sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    pub bubbles: Vec<Bubble>,
    /// Circles split by a line with text in them: detail / section callouts.
    pub callouts: usize,
    /// "850 SF", "1,240 S.F.", "79 m²".
    pub area_tags: Vec<String>,
    /// Room, unit and door numbers: 101, B204, 101A, "UNIT 101".
    pub number_tags: Vec<String>,
    /// Scale notes: 1/8" = 1'-0", 1:100.
    pub scales: Vec<String>,
}

impl Scan {
    /// Grid labels, sorted, e.g. "1-6, A-D" style list ("1 2 3 … A B").
    pub fn grid_labels(&self) -> String {
        let mut v: Vec<&str> = self.bubbles.iter().filter(|b| b.has_line).map(|b| b.label.as_str()).collect();
        v.sort_by_key(|s| crate::sheets::natural_key(s));
        v.dedup();
        v.join(" ")
    }
    pub fn grid_count(&self) -> usize {
        self.bubbles.iter().filter(|b| b.has_line).count()
    }
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Closed paths made of curves that form a circle: (centre, radius).
fn circles(paths: &[Vec<Seg>]) -> Vec<([f32; 2], f32)> {
    let mut out = Vec::new();
    for p in paths {
        let curves: Vec<[[f32; 2]; 4]> = p
            .iter()
            .filter_map(|s| match *s {
                Seg::Curve(a, b, c, d) => Some([a, b, c, d]),
                _ => None,
            })
            .collect();
        if curves.len() < 4 || curves.len() > 16 || curves.len() + 1 < p.len() {
            continue;
        }
        if dist(curves[0][0], curves[curves.len() - 1][3]) > 1.5 {
            continue;
        }
        let pts: Vec<[f32; 2]> = curves.iter().map(|c| c[0]).collect();
        let (l, t, r, b) = pts.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(l, t, r, b), p| (l.min(p[0]), t.min(p[1]), r.max(p[0]), b.max(p[1])));
        let (w, h) = (r - l, b - t);
        if !(8.0..=160.0).contains(&w) || (w - h).abs() > 0.15 * w {
            continue;
        }
        let c = [(l + r) / 2.0, (t + b) / 2.0];
        let rad = (w + h) / 4.0;
        // Every on-curve point on the circle.
        if pts.iter().any(|p| (dist(*p, c) - rad).abs() > 0.15 * rad) {
            continue;
        }
        out.push((c, rad));
    }
    out
}

/// A short grid-style label: 1-4 characters, letters / digits / . -
fn grid_label(t: &str) -> bool {
    let n = t.chars().count();
    (1..=4).contains(&n) && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && t.chars().any(|c| c.is_ascii_alphanumeric())
}

/// Scan a sheet's paths and words (text, box).
pub fn scan(paths: &[Vec<Seg>], words: &[(String, [f32; 4])]) -> Scan {
    let mut s = Scan::default();
    let lines: Vec<([f32; 2], [f32; 2])> = paths
        .iter()
        .flatten()
        .filter_map(|g| match *g {
            Seg::Line(a, b) => Some((a, b)),
            _ => None,
        })
        .collect();
    for (c, r) in circles(paths) {
        let inside: Vec<&(String, [f32; 4])> = words
            .iter()
            .filter(|(_, b)| {
                let wc = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
                dist(wc, c) < r * 0.85
            })
            .collect();
        if inside.is_empty() {
            continue;
        }
        // A line across the middle: a detail / section callout.
        let split = lines.iter().any(|(a, b)| {
            let len = dist(*a, *b);
            len > 1.4 * r && len < 3.0 * r && {
                let m = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
                dist(m, c) < 0.3 * r
            }
        });
        if split || inside.len() > 1 {
            s.callouts += 1;
            continue;
        }
        let label = inside[0].0.trim().to_string();
        if !grid_label(&label) {
            continue;
        }
        let has_line = lines.iter().any(|(a, b)| {
            let len = dist(*a, *b);
            len > 8.0 * r && (dist(*a, c) < 1.8 * r || dist(*b, c) < 1.8 * r)
        });
        s.bubbles.push(Bubble { label, center: c, radius: r, has_line });
    }
    // Tags in the text.
    let toks: Vec<&str> = words.iter().map(|(t, _)| t.trim()).collect();
    let number = |t: &str| {
        let t = t.trim_end_matches([',', '.']);
        !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.') && t.chars().any(|c| c.is_ascii_digit())
    };
    let area_unit = |t: &str| matches!(t.to_ascii_uppercase().trim_end_matches('.'), "SF" | "S.F" | "SQ.FT" | "SQFT" | "GSF" | "NSF" | "RSF") || t == "m²" || t == "m2";
    for (i, t) in toks.iter().enumerate() {
        // "850 SF" (two words) or "850SF" (one).
        if area_unit(t) && i > 0 && number(toks[i - 1]) {
            s.area_tags.push(format!("{} {t}", toks[i - 1]));
        } else if let Some(k) = t.find(|c: char| c.is_ascii_alphabetic() || c == 'm') {
            if k > 0 && number(&t[..k]) && area_unit(&t[k..]) {
                s.area_tags.push(t.to_string());
            }
        }
        // Room / unit / door numbers: 3-4 digits, an optional letter before
        // or after (sheet numbers have a dash or dot, so they're left out).
        let core = t.trim_start_matches(|c: char| c.is_ascii_uppercase());
        let pre = t.len() - core.len();
        let core = core.trim_end_matches(|c: char| c.is_ascii_uppercase());
        let post = t.len() - pre - core.len();
        if pre <= 1 && post <= 1 && (3..=4).contains(&core.len()) && core.chars().all(|c| c.is_ascii_digit()) {
            let prev = if i > 0 { toks[i - 1].to_ascii_uppercase() } else { String::new() };
            let named = matches!(prev.as_str(), "UNIT" | "ROOM" | "RM" | "APT" | "SUITE" | "DOOR");
            s.number_tags.push(if named { format!("{} {t}", toks[i - 1]) } else { t.to_string() });
        }
        // Ratio scales: 1:100.
        if let Some((a, b)) = t.split_once(':') {
            if a == "1" && b.len() >= 2 && b.chars().all(|c| c.is_ascii_digit()) {
                s.scales.push(t.to_string());
            }
        }
    }
    // Architectural scales, however the words were split: 1/8" = 1'-0",
    // 1/8"=1'-0", 3/4 " = 1' - 0 ". Work on the text with spaces removed.
    // Words break at "/" (and drop it), so "1/8\"" arrives as "1", "8\"":
    // put the slash back between a number and the digits after it.
    let mut glued = String::new();
    for (k, t) in toks.iter().enumerate() {
        if k > 0 && toks[k - 1].chars().all(|c| c.is_ascii_digit()) && !toks[k - 1].is_empty() && t.starts_with(|c: char| c.is_ascii_digit()) && t.contains('"') {
            glued.push('/');
        }
        glued.push_str(t);
    }
    let joined: String = glued.chars().filter(|c| !c.is_whitespace()).collect::<String>().replace(['\u{201D}', '\u{2033}'], "\"").replace(['\u{2019}', '\u{2032}'], "'");
    let b = joined.as_bytes();
    let mut i = 0;
    while let Some(k) = joined[i..].find("\"=") {
        let eq = i + k + 1;
        // Left: digits, '/', digits (and maybe a whole number before).
        let mut l = eq - 1;
        while l > 0 && (b[l - 1].is_ascii_digit() || b[l - 1] == b'/' || b[l - 1] == b'-') {
            l -= 1;
        }
        let left = &joined[l..eq - 1];
        // Right: feet, apostrophe, optional -inches".
        let mut r = eq + 1;
        while r < b.len() && (b[r].is_ascii_digit() || matches!(b[r], b'\'' | b'-' | b'"')) && r - eq < 10 {
            r += 1;
            if b[r - 1] == b'"' {
                break; // the inch mark closes it
            }
        }
        let right = &joined[eq + 1..r];
        if left.contains('/') && right.contains('\'') {
            s.scales.push(format!("{left}\" = {right}"));
        }
        i = eq;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn circle(cx: f32, cy: f32, r: f32) -> Vec<Seg> {
        let k = 0.5523 * r;
        vec![
            Seg::Curve([cx + r, cy], [cx + r, cy + k], [cx + k, cy + r], [cx, cy + r]),
            Seg::Curve([cx, cy + r], [cx - k, cy + r], [cx - r, cy + k], [cx - r, cy]),
            Seg::Curve([cx - r, cy], [cx - r, cy - k], [cx - k, cy - r], [cx, cy - r]),
            Seg::Curve([cx, cy - r], [cx + k, cy - r], [cx + r, cy - k], [cx + r, cy]),
        ]
    }
    fn word(t: &str, x: f32, y: f32) -> (String, [f32; 4]) {
        (t.to_string(), [x - 5.0, y - 6.0, x + 5.0, y + 6.0])
    }

    #[test]
    fn finds_grid_bubbles_callouts_and_tags() {
        let mut paths = vec![];
        let mut words = vec![];
        // Grid 1 and A: bubbles with grid lines running from them.
        paths.push(circle(100.0, 50.0, 30.0));
        paths.push(vec![Seg::Line([100.0, 85.0], [100.0, 900.0])]);
        words.push(word("1", 100.0, 50.0));
        paths.push(circle(40.0, 200.0, 30.0));
        paths.push(vec![Seg::Line([75.0, 200.0], [900.0, 200.0])]);
        words.push(word("A", 40.0, 200.0));
        // A loose circled note (no line): a bubble but not a grid.
        paths.push(circle(600.0, 600.0, 20.0));
        words.push(word("7", 600.0, 600.0));
        // A detail callout: split circle with "5" over "A-501".
        paths.push(circle(400.0, 400.0, 40.0));
        paths.push(vec![Seg::Line([362.0, 400.0], [438.0, 400.0])]);
        words.push(word("5", 400.0, 385.0));
        words.push(word("A-501", 400.0, 415.0));
        // Text tags.
        for t in ["UNIT", "101", "850", "SF", "1,240SF", "B204", "A-101", "SCALE:", "1/8\"", "=", "1'-0\"", "1:100"] {
            words.push((t.to_string(), [800.0, 800.0, 810.0, 810.0]));
        }
        let s = scan(&paths, &words);
        assert_eq!(s.grid_count(), 2, "{:?}", s.bubbles);
        assert_eq!(s.grid_labels(), "1 A");
        assert_eq!(s.bubbles.len(), 3);
        assert_eq!(s.callouts, 1);
        assert_eq!(s.area_tags, vec!["850 SF".to_string(), "1,240SF".to_string()]);
        assert_eq!(s.number_tags, vec!["UNIT 101".to_string(), "850".to_string(), "B204".to_string()]);
        assert_eq!(s.scales, vec!["1:100".to_string(), "1/8\" = 1'-0\"".to_string()]);
        // Split differently by the text extraction.
        let w2: Vec<(String, [f32; 4])> = ["SCALE:", "3", "4\"", "=", "1'", "-", "0\""].iter().map(|t| (t.to_string(), [0.0; 4])).collect();
        assert_eq!(scan(&[], &w2).scales, vec!["3/4\" = 1'-0\"".to_string()]);
    }
}
