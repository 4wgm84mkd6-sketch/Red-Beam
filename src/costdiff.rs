//! Cost of change (build 3.6): quantities and cost per group for the whole
//! drawing set as it stood at two issues, and the difference, e.g.
//! "Bulletin 4: Drywall +1,240 SF, +$18,600". Pure logic, testable.

use crate::takeoff::{fmt_area, fmt_len, fmt_money, fmt_volume, Takeoff, Totals, Units};

/// A group's totals in one set.
#[derive(Clone, Debug, Default)]
pub struct GroupQty {
    pub group: String,
    pub color: u32,
    pub t: Totals,
}

/// Totals per group over the given sheets: (takeoff of the sheet's PDF,
/// sheet index). Groups keep the order they're first seen.
pub fn set_totals(sheets: &[(&Takeoff, u32)]) -> Vec<GroupQty> {
    let mut out: Vec<GroupQty> = Vec::new();
    for (t, page) in sheets {
        for m in t.items.iter().filter(|m| m.sheet == *page) {
            let ix = match out.iter().position(|g| g.group == m.group) {
                Some(i) => i,
                None => {
                    out.push(GroupQty { group: m.group.clone(), color: t.group_color(&m.group), t: Totals::default() });
                    out.len() - 1
                }
            };
            t.accumulate(&mut out[ix].t, m);
        }
    }
    out
}

/// One group in both sets.
#[derive(Clone, Debug)]
pub struct GroupDelta {
    pub group: String,
    pub color: u32,
    pub a: Totals,
    pub b: Totals,
}

impl GroupDelta {
    pub fn d_len(&self) -> f64 {
        self.b.len - self.a.len
    }
    pub fn d_area(&self) -> f64 {
        self.b.area - self.a.area
    }
    pub fn d_vol(&self) -> f64 {
        self.b.vol - self.a.vol
    }
    pub fn d_count(&self) -> i64 {
        self.b.count as i64 - self.a.count as i64
    }
    pub fn d_wall(&self) -> f64 {
        self.b.wall - self.a.wall
    }
    pub fn d_cost(&self) -> f64 {
        self.b.cost - self.a.cost
    }
    pub fn priced(&self) -> bool {
        self.a.priced || self.b.priced
    }
    /// Nothing changed (to rounding).
    pub fn unchanged(&self) -> bool {
        self.d_len().abs() < 0.5 && self.d_area().abs() < 72.0 && self.d_vol().abs() < 100.0 && self.d_count() == 0 && self.d_wall().abs() < 72.0 && self.d_cost().abs() < 0.005
    }
    /// The changes as short signed text, e.g. "+1,240.0 SF  +12 ea".
    pub fn describe(&self, units: Units) -> String {
        let mut parts = Vec::new();
        let sign = |v: f64| if v < 0.0 { "\u{2212}" } else { "+" };
        if self.d_len().abs() >= 0.5 {
            parts.push(format!("{}{}", sign(self.d_len()), fmt_len(self.d_len().abs(), units)));
        }
        if self.d_area().abs() >= 72.0 {
            parts.push(format!("{}{}", sign(self.d_area()), fmt_area(self.d_area().abs(), units)));
        }
        if self.d_wall().abs() >= 72.0 {
            parts.push(format!("{}{} wall", sign(self.d_wall()), fmt_area(self.d_wall().abs(), units)));
        }
        if self.d_vol().abs() >= 100.0 {
            parts.push(format!("{}{}", sign(self.d_vol()), fmt_volume(self.d_vol().abs(), units)));
        }
        if self.d_count() != 0 {
            parts.push(format!("{}{} ea", sign(self.d_count() as f64), self.d_count().abs()));
        }
        parts.join("  ")
    }
}

/// Signed money, e.g. "+$18,600.00" / "−$250.00".
pub fn fmt_delta_money(v: f64) -> String {
    format!("{}{}", if v < 0.0 { "\u{2212}" } else { "+" }, fmt_money(v.abs()))
}

/// Line up two sets' groups (the earlier set's order, then new groups).
pub fn compare(a: &[GroupQty], b: &[GroupQty]) -> Vec<GroupDelta> {
    let mut out: Vec<GroupDelta> = a
        .iter()
        .map(|g| GroupDelta { group: g.group.clone(), color: g.color, a: g.t.clone(), b: b.iter().find(|x| x.group == g.group).map(|x| x.t.clone()).unwrap_or_default() })
        .collect();
    for g in b {
        if !a.iter().any(|x| x.group == g.group) {
            out.push(GroupDelta { group: g.group.clone(), color: g.color, a: Totals::default(), b: g.t.clone() });
        }
    }
    out
}

/// Write the comparison as an Excel sheet: both issues' quantities and
/// cost per group, with the differences and totals as live formulas.
pub fn write_xlsx(path: &std::path::Path, title: &str, a_name: &str, b_name: &str, rows: &[GroupDelta], units: Units) -> Result<(), rust_xlsxwriter::XlsxError> {
    use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, Formula, Workbook};
    let metric = units == Units::Metric;
    let (lu, au, vu) = if metric { ("m", "m\u{00B2}", "m\u{00B3}") } else { ("LF", "SF", "CY") };
    let len = |t: &Totals| if metric { t.len * 0.0254 } else { t.len / 12.0 };
    let area = |v: f64| if metric { v * 0.0254 * 0.0254 } else { v / 144.0 };
    let vol = |t: &Totals| if metric { t.vol * 0.0254f64.powi(3) } else { t.vol / 46_656.0 };
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet().set_name("Cost of change")?;
    let header = Format::new().set_bold().set_font_color(Color::White).set_background_color(Color::RGB(0xC62828)).set_align(FormatAlign::Center).set_text_wrap().set_border(FormatBorder::Thin);
    let num = Format::new().set_num_format("#,##0.00");
    let delta = Format::new().set_num_format("+#,##0.00;[Red]-#,##0.00;0").set_bold();
    let money = Format::new().set_num_format("$#,##0.00");
    let dmoney = Format::new().set_num_format("+$#,##0.00;[Red]-$#,##0.00;$0").set_bold();
    let total = Format::new().set_bold().set_border_top(FormatBorder::Double);
    ws.write_with_format(0, 0, title, &Format::new().set_bold().set_font_size(14))?;
    ws.write(1, 0, format!("From {a_name} to {b_name}"))?;
    // Columns: Group, then (A, B, change) for each quantity and cost.
    let quantities = [lu.to_string(), au.to_string(), format!("Wall {au}"), vu.to_string(), "EA".to_string(), "Cost".to_string()];
    ws.write_with_format(3, 0, "Group", &header)?;
    for (q, name) in quantities.iter().enumerate() {
        let c = 1 + q as u16 * 3;
        ws.write_with_format(3, c, format!("{name}\n{a_name}"), &header)?;
        ws.write_with_format(3, c + 1, format!("{name}\n{b_name}"), &header)?;
        ws.write_with_format(3, c + 2, format!("{name}\nchange"), &header)?;
    }
    ws.set_row_height(3, 32)?;
    let col = |c: u16| -> String {
        let mut c = c as u32 + 1;
        let mut s = String::new();
        while c > 0 {
            let r = (c - 1) % 26;
            s.insert(0, (b'A' + r as u8) as char);
            c = (c - 1) / 26;
        }
        s
    };
    let first = 4u32;
    for (i, g) in rows.iter().enumerate() {
        let r = first + i as u32;
        ws.write(r, 0, &g.group)?;
        let vals = [
            (len(&g.a), len(&g.b)),
            (area(g.a.area), area(g.b.area)),
            (area(g.a.wall), area(g.b.wall)),
            (vol(&g.a), vol(&g.b)),
            (g.a.count as f64, g.b.count as f64),
            (g.a.cost, g.b.cost),
        ];
        for (q, (va, vb)) in vals.iter().enumerate() {
            let c = 1 + q as u16 * 3;
            let (f, fd) = if q == 5 { (&money, &dmoney) } else { (&num, &delta) };
            ws.write_with_format(r, c, *va, f)?;
            ws.write_with_format(r, c + 1, *vb, f)?;
            let formula = format!("={}{}-{}{}", col(c + 1), r + 1, col(c), r + 1);
            ws.write_formula_with_format(r, c + 2, Formula::new(formula).set_result(format!("{}", vb - va)), fd)?;
        }
    }
    let tr = first + rows.len() as u32;
    ws.write_with_format(tr, 0, "Total cost", &total)?;
    let sums = [rows.iter().map(|g| g.a.cost).sum::<f64>(), rows.iter().map(|g| g.b.cost).sum::<f64>(), rows.iter().map(|g| g.d_cost()).sum::<f64>()];
    for (k, c) in [16u16, 17, 18].into_iter().enumerate() {
        let formula = Formula::new(format!("=SUM({}{}:{}{})", col(c), first + 1, col(c), tr.max(first + 1))).set_result(format!("{}", sums[k]));
        let f = total.clone().set_num_format(if c == 18 { "+$#,##0.00;[Red]-$#,##0.00;$0" } else { "$#,##0.00" });
        ws.write_formula_with_format(tr, c, formula, &f)?;
    }
    ws.set_column_width(0, 24)?;
    for c in 1..=18u16 {
        ws.set_column_width(c, 12)?;
    }
    ws.set_freeze_panes(4, 1)?;
    wb.save(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::takeoff::{Group, Kind, Measure, Prices, Scale};

    fn take(walls_ft: &[f32], board_sf_side: f32) -> Takeoff {
        let mut t = Takeoff::new();
        t.scales.insert(0, Scale { real_in_per_dip: 1.0, label: "1/8\" = 1'-0\"".into() });
        t.groups.push(Group { name: "Walls".into(), color: 1, prices: Prices { per_lf: Some(10.0), ..Default::default() }, vars: Default::default() });
        t.groups.push(Group { name: "Drywall".into(), color: 2, prices: Prices { per_sf: Some(15.0), ..Default::default() }, vars: Default::default() });
        let mut id = 0;
        let mut add = |t: &mut Takeoff, kind: Kind, group: &str, points: Vec<[f32; 2]>| {
            id += 1;
            t.items.push(Measure {
                id,
                sheet: 0,
                kind,
                points,
                group: group.into(),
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
        };
        // 1 DIP = 1 real inch.
        for w in walls_ft {
            add(&mut t, Kind::Length, "Walls", vec![[0.0, 0.0], [w * 12.0, 0.0]]);
        }
        let s = board_sf_side * 12.0;
        add(&mut t, Kind::Area, "Drywall", vec![[0.0, 0.0], [s, 0.0], [s, s], [0.0, s]]);
        t
    }

    #[test]
    fn differences_per_group() {
        let (a, b) = (take(&[10.0, 20.0], 10.0), take(&[10.0, 20.0, 5.0], 20.0));
        let d = compare(&set_totals(&[(&a, 0)]), &set_totals(&[(&b, 0)]));
        assert_eq!(d.len(), 2);
        let walls = d.iter().find(|g| g.group == "Walls").unwrap();
        assert!((walls.d_len() - 60.0).abs() < 1e-6); // +5'
        assert!((walls.d_cost() - 50.0).abs() < 1e-6);
        let dry = d.iter().find(|g| g.group == "Drywall").unwrap();
        assert!((dry.d_area() / 144.0 - 300.0).abs() < 1e-6); // 100 -> 400 SF
        assert!((dry.d_cost() - 4500.0).abs() < 1e-6);
        assert_eq!(dry.describe(Units::DecimalFeet), "+300.0 SF");
        assert_eq!(fmt_delta_money(-250.0), "\u{2212}$250.00");
        let out = std::env::temp_dir().join("redbeam-cost-test.xlsx");
        write_xlsx(&out, "Job", "DD", "CD", &d, Units::FeetInches).unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 1000);
        // Same set: nothing changed.
        assert!(compare(&set_totals(&[(&a, 0)]), &set_totals(&[(&a, 0)])).iter().all(|g| g.unchanged()));
    }
}
