//! Carry forward (build 3.5): takeoffs and markups of a sheet move to its
//! version in the next issue. Everything is moved by the alignment shift
//! the compare found; points that sat on a corner of the old line work
//! snap to the matching corner of the new line work; items on a changed
//! area are flagged for review. Pure logic, testable anywhere.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::markup::Markup;
use crate::takeoff::{Column, Group, Layer, Measure, Scale, Takeoff, Units, Viewport};

/// What one sheet brings to its next version (ids are the old ones).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Carried {
    pub measures: Vec<Measure>,
    pub markups: Vec<Markup>,
    /// Old ids (measures) on a changed area.
    pub review_measures: BTreeSet<u64>,
    /// Old ids (markups) on a changed area.
    pub review_markups: BTreeSet<u64>,
    pub scale: Option<Scale>,
    pub viewports: Vec<Viewport>,
    pub groups: Vec<Group>,
    pub layers: Vec<Layer>,
    pub columns: Vec<Column>,
    pub units: Units,
    /// Points moved onto the new line work.
    pub resnapped: usize,
}

impl Carried {
    pub fn is_empty(&self) -> bool {
        self.measures.is_empty() && self.markups.is_empty()
    }
}

/// What applying a carry added.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarryCount {
    pub measures: usize,
    pub markups: usize,
    pub review: usize,
}

impl CarryCount {
    pub fn add(&mut self, o: CarryCount) {
        self.measures += o.measures;
        self.markups += o.markups;
        self.review += o.review;
    }
}

fn bbox(pts: &[[f32; 2]]) -> [f32; 4] {
    pts.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |r, p| [r[0].min(p[0]), r[1].min(p[1]), r[2].max(p[0]), r[3].max(p[1])])
}

fn touches(a: &[f32; 4], b: &[f32; 4], margin: f32) -> bool {
    a[0] - margin <= b[2] && b[0] <= a[2] + margin && a[1] - margin <= b[3] && b[1] <= a[3] + margin
}

/// Plan the carry of sheet `old_page` of `old` onto the next version.
/// `shift` moves old page units onto the new sheet; `changes` are the
/// changed areas on the new sheet; `resnap` maps a moved point to a
/// corner of the new line work when the old point sat on one.
pub fn plan(old: &Takeoff, old_page: u32, shift: (f32, f32), changes: &[[f32; 4]], resnap: &dyn Fn([f32; 2], [f32; 2]) -> Option<[f32; 2]>) -> Carried {
    let mut c = Carried { units: old.units, ..Default::default() };
    let mv = |p: [f32; 2]| [p[0] + shift.0, p[1] + shift.1];
    let mut resnapped = 0;
    let mut place = |p: [f32; 2]| {
        let q = mv(p);
        match resnap(p, q) {
            Some(s) => {
                resnapped += 1;
                s
            }
            None => q,
        }
    };
    for m in old.items.iter().filter(|m| m.sheet == old_page) {
        let mut n = m.clone();
        n.points = m.points.iter().map(|p| place(*p)).collect();
        n.holes = m.holes.iter().map(|h| h.iter().map(|p| place(*p)).collect()).collect();
        if changes.iter().any(|r| touches(&bbox(&n.points), r, 12.0)) {
            c.review_measures.insert(m.id);
        }
        c.measures.push(n);
    }
    for m in old.markups.iter().filter(|m| m.sheet == old_page) {
        let mut n = m.clone();
        // Markups follow the drawing but don't snap (they're annotations).
        n.points = m.points.iter().map(|p| mv(*p)).collect();
        if changes.iter().any(|r| touches(&bbox(&n.points), r, 12.0)) {
            c.review_markups.insert(m.id);
        }
        c.markups.push(n);
    }
    c.resnapped = resnapped;
    c.scale = old.scale(old_page).cloned();
    c.viewports = old
        .viewports
        .iter()
        .filter(|v| v.sheet == old_page)
        .map(|v| Viewport { rect: [v.rect[0] + shift.0, v.rect[1] + shift.1, v.rect[2] + shift.0, v.rect[3] + shift.1], ..v.clone() })
        .collect();
    let used: BTreeSet<&str> = c.measures.iter().map(|m| m.group.as_str()).collect();
    c.groups = old.groups.iter().filter(|g| used.contains(g.name.as_str())).cloned().collect();
    let layers: BTreeSet<&str> = c.measures.iter().map(|m| m.layer.as_str()).collect();
    c.layers = old.layers.iter().filter(|l| layers.contains(l.name.as_str())).cloned().collect();
    c.columns = old.columns.clone();
    c
}

/// Source tag of a carried item: where it came from, so carrying again
/// doesn't add it twice.
pub fn source_tag(from: &str, kind: char, id: u64) -> String {
    format!("carried:{from}:{kind}{id}")
}

/// Add a planned carry to the new version's takeoff, onto sheet
/// `new_page`. `from` names the old sheet (file and page). Items carried
/// before are skipped. A fresh takeoff takes the old one's units.
pub fn apply(new: &mut Takeoff, new_page: u32, c: &Carried, from: &str) -> CarryCount {
    let mut n = CarryCount::default();
    if c.is_empty() {
        return n;
    }
    if new.items.is_empty() && new.markups.is_empty() && new.scales.is_empty() {
        new.units = c.units;
    }
    let known: BTreeSet<String> = new.items.iter().filter_map(|m| m.source.clone()).chain(new.markups.iter().filter_map(|m| m.source.clone())).collect();
    for m in &c.measures {
        let tag = source_tag(from, 'm', m.id);
        if known.contains(&tag) {
            continue;
        }
        new.next_id += 1;
        let id = new.next_id;
        if c.review_measures.contains(&m.id) {
            new.review_items.insert(id);
            n.review += 1;
        }
        new.items.push(Measure { id, sheet: new_page, source: Some(tag), ..m.clone() });
        n.measures += 1;
    }
    for m in &c.markups {
        let tag = source_tag(from, 'k', m.id);
        if known.contains(&tag) {
            continue;
        }
        new.next_id += 1;
        let id = new.next_id;
        if c.review_markups.contains(&m.id) {
            new.review_markups.insert(id);
            n.review += 1;
        }
        new.markups.push(Markup { id, sheet: new_page, source: Some(tag), ..m.clone() });
        n.markups += 1;
    }
    if n.measures + n.markups == 0 {
        return n;
    }
    if let Some(s) = &c.scale {
        new.scales.entry(new_page).or_insert_with(|| s.clone());
    }
    if !new.viewports.iter().any(|v| v.sheet == new_page) {
        new.viewports.extend(c.viewports.iter().map(|v| Viewport { sheet: new_page, ..v.clone() }));
    }
    for g in &c.groups {
        if !new.groups.iter().any(|x| x.name == g.name) {
            new.groups.push(g.clone());
        }
    }
    for l in &c.layers {
        if !new.layers.iter().any(|x| x.name == l.name) {
            new.layers.push(l.clone());
        }
    }
    if new.columns.is_empty() {
        new.columns = c.columns.clone();
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::takeoff::Kind;

    fn measure(id: u64, sheet: u32, kind: Kind, points: Vec<[f32; 2]>) -> Measure {
        let mut t = Takeoff::new();
        t.items.push(Measure {
            id,
            sheet,
            kind,
            points,
            group: "Walls".into(),
            layer: crate::takeoff::DEFAULT_LAYER.into(),
            ends: Default::default(),
            label_offset: None,
            leader: Default::default(),
            holes: vec![],
            depth_in: None,
            slope: None,
            height_in: None,
            source: None,
        });
        t.items.pop().unwrap()
    }

    #[test]
    fn carries_moves_flags_and_dedupes() {
        let mut old = Takeoff::new();
        old.units = Units::Metric;
        old.scales.insert(2, Scale { real_in_per_dip: 1.0, label: "1/8\" = 1'-0\"".into() });
        old.groups.push(Group { name: "Walls".into(), color: 0xff0000, prices: Default::default(), vars: Default::default() });
        // On sheet 2: a wall in a changed area and one away from it; one on sheet 3.
        old.items.push(measure(1, 2, Kind::Length, vec![[100.0, 100.0], [200.0, 100.0]]));
        old.items.push(measure(2, 2, Kind::Length, vec![[800.0, 800.0], [900.0, 800.0]]));
        old.items.push(measure(3, 3, Kind::Length, vec![[0.0, 0.0], [10.0, 0.0]]));
        // Corner (100,100) of the old line work is at (141,121) in the new.
        let resnap = |old_p: [f32; 2], _moved: [f32; 2]| (old_p == [100.0, 100.0]).then_some([141.0, 121.0]);
        let c = plan(&old, 2, (40.0, 20.0), &[[150.0, 90.0, 260.0, 130.0]], &resnap);
        assert_eq!(c.measures.len(), 2);
        assert_eq!(c.measures[0].points, vec![[141.0, 121.0], [240.0, 120.0]]);
        assert_eq!(c.resnapped, 1);
        assert!(c.review_measures.contains(&1) && !c.review_measures.contains(&2));
        let mut new = Takeoff::new();
        let n = apply(&mut new, 5, &c, "dd.pdf#3");
        assert_eq!(n, CarryCount { measures: 2, markups: 0, review: 1 });
        assert_eq!(new.units, Units::Metric);
        assert!(new.items.iter().all(|m| m.sheet == 5));
        assert!(new.scale(5).is_some());
        assert_eq!(new.groups.len(), 1);
        assert_eq!(new.review_items.len(), 1);
        // Carrying again adds nothing.
        assert_eq!(apply(&mut new, 5, &c, "dd.pdf#3"), CarryCount::default());
        assert_eq!(new.items.len(), 2);
    }
}
