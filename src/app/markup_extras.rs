//! More markup tools: polygon, polyline, dimension, symbols, legend,
//! snapshot (copy a region to the clipboard as a picture) and hyperlinks.

use windows::core::HSTRING;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::tools::{item, MenuItem, Prompt, PromptFor, Tool, Undo};
use super::App;
use crate::markup::{MKind, Markup, Prim, SYMBOLS};
use crate::view::RectF;

const CMD_MORE: usize = 33_000;
const CMD_SYMBOL: usize = 33_100;
pub const CMD_LINK_SET: usize = 33_200;
pub const CMD_LINK_OPEN: usize = 33_201;

impl App {
    pub(super) fn markup_more_items(&self) -> Vec<MenuItem> {
        let t = self.tool;
        vec![
            item(CMD_MORE, "Polygon: click the corners, then Enter", t == Tool::Markup(MKind::Polygon)),
            item(CMD_MORE + 1, "Polyline: click the points, then Enter", t == Tool::Markup(MKind::Polyline)),
            item(CMD_MORE + 2, "Dimension: two points; shows the measured length", t == Tool::Markup(MKind::Dimension)),
            item(CMD_MORE + 3, "Legend: drag a box; lists this sheet's markups", t == Tool::Markup(MKind::Legend)),
            item(CMD_MORE + 4, "Snapshot: drag a box to copy that area as a picture", t == Tool::Snapshot),
        ]
    }

    pub(super) fn markup_more_result(&mut self, cmd: usize) {
        let (tool, hint) = match cmd.checked_sub(CMD_MORE) {
            Some(0) => (Tool::Markup(MKind::Polygon), "Polygon: click the corners, then Enter or double-click"),
            Some(1) => (Tool::Markup(MKind::Polyline), "Polyline: click the points, then Enter or double-click"),
            Some(2) => (Tool::Markup(MKind::Dimension), "Dimension: drag, or click the two ends"),
            Some(3) => (Tool::Markup(MKind::Legend), "Legend: drag a box where it goes"),
            Some(4) => (Tool::Snapshot, "Snapshot: drag a box around what to copy (zoom in first for detail)"),
            _ => return,
        };
        self.set_tool(tool);
        self.status = Some(hint.into());
    }

    pub(super) fn symbol_items(&self) -> Vec<MenuItem> {
        SYMBOLS.iter().enumerate().map(|(i, s)| item(CMD_SYMBOL + i, symbol_label(s), false)).collect()
    }

    pub(super) fn symbol_result(&mut self, cmd: usize) {
        let Some(name) = cmd.checked_sub(CMD_SYMBOL).and_then(|i| SYMBOLS.get(i)) else { return };
        let Some(p) = self.stamp_at else { return };
        if *name == "Revision" {
            let next = self.takeoff.markups.iter().filter(|m| m.kind == MKind::Symbol && m.text.starts_with("Revision")).count() + 1;
            self.prompt = Some(Prompt {
                title: "Revision number".into(),
                hint: "Shown in the triangle, e.g. 3".into(),
                text: next.to_string(),
                purpose: PromptFor::RevisionNumber,
            });
            return;
        }
        self.place_symbol(p, name.to_string());
    }

    pub(super) fn place_symbol(&mut self, p: [f32; 2], text: String) {
        self.stamp_at = None;
        let r = (self.settings.markup_font * 1.6).max(18.0);
        self.add_markup(MKind::Symbol, vec![[p[0] - r, p[1] - r], [p[0] + r, p[1] + r]], text);
    }

    /// What a legend shows: one line per kind of markup on its sheet.
    pub(super) fn legend_prims(&self, legend: &Markup) -> Vec<Prim> {
        let b = legend.bounds();
        let size = legend.font.max(8.0);
        let mut v = legend.prims();
        let mut rows: Vec<(String, u32, usize)> = Vec::new();
        for m in self.takeoff.markups.iter().filter(|m| m.sheet == legend.sheet && m.kind != MKind::Legend) {
            let name = if m.kind == MKind::Symbol { m.text.split('|').next().unwrap_or("Symbol").to_string() } else { m.kind.name().to_string() };
            match rows.iter_mut().find(|r| r.0 == name && r.1 == m.color) {
                Some(r) => r.2 += 1,
                None => rows.push((name, m.color, 1)),
            }
        }
        let pad = size * 0.6;
        v.push(Prim::Text {
            rect: [b[0] + pad, b[1] + pad, b[2] - pad, b[1] + pad + size * 1.4],
            text: "LEGEND".into(),
            size,
            color: legend.color,
            bold: true,
            italic: false,
            center: false,
        });
        let mut y = b[1] + pad + size * 1.8;
        for (name, color, n) in rows {
            if y + size * 1.3 > b[3] {
                break;
            }
            let sw = [b[0] + pad, y + size * 0.2, b[0] + pad + size, y + size * 1.1];
            v.push(Prim::Path { rings: vec![vec![[sw[0], sw[1]], [sw[2], sw[1]], [sw[2], sw[3]], [sw[0], sw[3]]]], closed: true, stroke: None, fill: Some((color, 1.0)) });
            v.push(Prim::Text {
                rect: [sw[2] + pad * 0.8, y, b[2] - pad, y + size * 1.3],
                text: format!("{name}  ({n})"),
                size: size * 0.9,
                color: 0x212121,
                bold: false,
                italic: false,
                center: false,
            });
            y += size * 1.4;
        }
        v
    }

    /// Drawing primitives of any markup (legends need the sheet's list).
    pub(super) fn markup_prims(&self, m: &Markup) -> Vec<Prim> {
        if m.kind == MKind::Legend { self.legend_prims(m) } else { m.prims() }
    }

    // ------------------------------------------------------------ links

    pub(super) fn ask_link(&mut self, id: u64) {
        let cur = self.takeoff.markups.iter().find(|m| m.id == id).and_then(|m| m.link.clone()).unwrap_or_default();
        self.prompt = Some(Prompt {
            title: "Link".into(),
            hint: "A web address, a file path, or a sheet number of this set (e.g. A-501). Blank removes it.".into(),
            text: cur,
            purpose: PromptFor::Link { id },
        });
    }

    pub(super) fn set_link(&mut self, id: u64, text: String) {
        let Some(before) = self.takeoff.markups.iter().find(|m| m.id == id).cloned() else { return };
        let t = text.trim().to_string();
        if let Some(m) = self.takeoff.markups.iter_mut().find(|m| m.id == id) {
            m.link = (!t.is_empty()).then_some(t);
        }
        self.undo.push(Undo::MarkupModified(before));
        self.save_takeoff();
        self.invalidate();
    }

    /// Follow a markup's link: a sheet of this set, else open it in Windows.
    pub(super) fn follow_link(&mut self, id: u64) {
        let Some(link) = self.takeoff.markups.iter().find(|m| m.id == id).and_then(|m| m.link.clone()) else { return };
        if let Some(p) = self.doc.as_ref().and_then(|d| d.names.iter().position(|n| n.number.as_deref().is_some_and(|num| crate::sheets::normalize(num) == crate::sheets::normalize(&link)))) {
            self.go_to_page(p as i64);
            return;
        }
        let target = if link.contains("://") || link.starts_with("mailto:") || std::path::Path::new(&link).exists() { link.clone() } else { format!("https://{link}") };
        unsafe {
            ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL);
        }
    }

    /// The small link badge at a markup's top-right corner (screen).
    pub(super) fn link_badge(&self, m: &Markup) -> Option<RectF> {
        m.link.as_ref()?;
        let b = m.bounds();
        let p = self.to_screen([b[2], b[1]]);
        let s = self.s();
        Some(RectF::new(p[0] + 2.0 * s, p[1] - 20.0 * s, p[0] + 22.0 * s, p[1]))
    }

    /// Markup whose link badge is under (x, y).
    pub(super) fn link_badge_at(&self, x: f32, y: f32) -> Option<u64> {
        let sheet = self.takeoff_sheet()?;
        self.takeoff.markups.iter().filter(|m| m.sheet == sheet).find(|m| self.link_badge(m).is_some_and(|r| r.contains_pt(x, y))).map(|m| m.id)
    }

    // --------------------------------------------------------- snapshot

    /// Box drawn with Snapshot: copy it on the next frame.
    pub(super) fn snapshot_box(&mut self, b: [f32; 4]) {
        let (tl, br) = (self.to_screen([b[0], b[1]]), self.to_screen([b[2], b[3]]));
        self.set_sel_markup(None);
        self.selected = None;
        self.pending_snapshot = Some(RectF::new(tl[0].min(br[0]), tl[1].min(br[1]), tl[0].max(br[0]), tl[1].max(br[1])));
        self.invalidate();
    }

    /// Between EndDraw and Present: copy the snapshot area to the clipboard.
    pub(super) fn take_snapshot(&mut self) {
        let Some(r) = self.pending_snapshot.take() else { return };
        let result = self.gfx.capture().map_err(|e| e.message().to_string()).and_then(|(w, h, rgba)| {
            let (x0, y0) = (r.l.max(0.0) as u32, r.t.max(0.0) as u32);
            let (x1, y1) = ((r.r as u32).min(w), (r.b as u32).min(h));
            if x1 <= x0 + 2 || y1 <= y0 + 2 {
                return Err("the box is too small".to_string());
            }
            let (cw, ch) = (x1 - x0, y1 - y0);
            let mut crop = Vec::with_capacity((cw * ch * 4) as usize);
            for y in y0..y1 {
                let s = ((y * w + x0) * 4) as usize;
                crop.extend_from_slice(&rgba[s..s + (cw * 4) as usize]);
            }
            super::copy_image_to_clipboard(self.hwnd, cw, ch, &crop).map(|_| (cw, ch))
        });
        self.status = Some(match result {
            Ok((w, h)) => format!("Copied a {w}\u{00D7}{h} picture \u{2014} paste it into an email, Word or Excel (Ctrl+V)"),
            Err(e) => format!("Snapshot failed: {e}"),
        });
        self.set_tool(Tool::Select);
    }
}

fn symbol_label(name: &str) -> &'static str {
    match name {
        "Revision" => "Revision triangle (numbered)\u{2026}",
        "Check" => "Check mark \u{2713}",
        "Cross" => "Cross \u{2717}",
        "North" => "North arrow",
        "Question" => "Question \u{2753}",
        _ => "HOLD tag",
    }
}
