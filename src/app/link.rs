//! Live link to the user's estimate workbook (see `xlsxlink`): Export >
//! Link my estimate workbook, then Update (Ctrl+Shift+E) whenever the
//! quantities should flow into it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::App;
use crate::xlsxlink::{name_part, Cell};

impl App {
    /// The quantities table and the named-cell values for the workbook.
    fn link_data(&self) -> (Vec<Vec<Cell>>, BTreeMap<String, f64>) {
        let t = &self.takeoff;
        let u = t.export_units();
        let quantity_names = ["LF", "SF", "PERIM", "WALL", "CY", "EA", "COST"];
        let mut header = vec![
            Cell::Text("Group".into()),
            Cell::Text(format!("Length ({})", u.len_unit)),
            Cell::Text(format!("Area ({})", u.area_unit)),
            Cell::Text(format!("Perimeter ({})", u.len_unit)),
            Cell::Text(format!("Wall area ({})", u.area_unit)),
            Cell::Text(format!("Volume ({})", u.vol_unit)),
            Cell::Text("Count (EA)".into()),
            Cell::Text("Cost".into()),
        ];
        header.extend(t.columns.iter().map(|c| Cell::Text(c.name.clone())));
        let mut table = vec![header];
        let mut named = BTreeMap::new();
        let mut totals = vec![0.0f64; quantity_names.len() + t.columns.len()];
        for (g, tot) in t.group_totals() {
            let mut row = vec![Cell::Text(g.name.clone())];
            let gp = name_part(&g.name);
            for (i, q) in quantity_names.iter().enumerate() {
                let v = t.builtin_value(q, &tot).unwrap_or(0.0);
                row.push(Cell::Num(v));
                named.insert(format!("RB_{gp}_{q}"), v);
                totals[i] += v;
            }
            for (i, (name, v)) in t.column_values(g, &tot).into_iter().enumerate() {
                match v {
                    Ok(v) => {
                        row.push(Cell::Num(v));
                        named.insert(format!("RB_{gp}_{}", name_part(&name)), v);
                        totals[quantity_names.len() + i] += v;
                    }
                    Err(_) => row.push(Cell::Empty),
                }
            }
            table.push(row);
        }
        let mut total_row = vec![Cell::Text("TOTAL".into())];
        for (i, v) in totals.iter().enumerate() {
            total_row.push(Cell::Num(*v));
            let key = if i < quantity_names.len() { quantity_names[i].to_string() } else { name_part(&t.columns[i - quantity_names.len()].name) };
            named.insert(format!("RB_Total_{key}"), *v);
        }
        table.push(total_row);
        table.push(Vec::new());
        let drawing = self.doc.as_ref().map(|d| d.name.clone()).unwrap_or_default();
        let when = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        table.push(vec![Cell::Text(format!("Updated by Red-Beam from {drawing} (visible layers only). Unix time {when}."))]);
        table.push(vec![Cell::Text("Named cells RB_<Group>_<LF|SF|PERIM|WALL|CY|EA|COST|column> and RB_Total_<...> are filled too.".into())]);
        (table, named)
    }

    /// Export > Link: remember the workbook and update it now.
    pub fn link_workbook(&mut self, path: PathBuf) {
        self.takeoff.excel_link = Some(path);
        self.save_takeoff();
        self.update_link();
    }

    /// Push the current quantities into the linked workbook (background).
    pub(super) fn update_link(&mut self) {
        let Some(path) = self.takeoff.excel_link.clone() else {
            self.status = Some("No estimate workbook linked \u{2014} Export \u{25BE} \u{2192} Link my estimate workbook".into());
            return;
        };
        let (table, named) = self.link_data();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.status = Some(format!("Updating {name}\u{2026}"));
        self.run_bg_open(move || match crate::xlsxlink::update(&path, "Red-Beam", &table, &named) {
            Ok(r) => {
                let mut msg = format!(
                    "Updated {name}: the \u{201C}Red-Beam\u{201D} sheet ({}) and {} named cell(s).",
                    if r.sheet_created { "added" } else { "refreshed" },
                    r.filled.len()
                );
                if !r.unknown.is_empty() {
                    msg.push_str(&format!("\n\nNo value for: {} (check the group or column name).", r.unknown.join(", ")));
                }
                msg.push_str("\n\nExcel recalculates your formulas when you open it.");
                Ok((msg, None))
            }
            Err(e) => Err(format!("Could not update {name}:\n{e}")),
        });
    }
}
