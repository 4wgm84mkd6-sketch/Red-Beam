//! DATUM Phase 0: profile real drawing sheets with the PDFium build the app
//! uses. `RedBeam.exe --profile <pdf or folder>... [--out <folder>]`
//! For every sheet: file size, open and parse time, render time at four
//! zoom levels, object counts, PDF layers, grid bubbles and tags. Writes
//! profile.csv (one row per sheet) and profile.md (the summary that
//! decides how far PDF-only linking can go). Nothing is modified.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use crate::pdfium::{Document, ObjStats};
use crate::sheetscan::{scan, Scan};
use crate::view::RectF;
use crate::worker::{Job, JobKind};

/// The renders timed per sheet: (name, long edge in px or 0, px per DIP or 0).
/// thumb / fit / base are whole-sheet renders; "detail" is a 1920×1080
/// window at 300 dpi in the middle of the sheet (zoomed right in).
const RENDERS: [(&str, f32); 3] = [("thumb", 360.0), ("fit", 1920.0), ("base", 4096.0)];
const DETAIL_SCALE: f32 = 300.0 / 96.0;

#[derive(Default, Clone)]
pub struct SheetRow {
    pub file: String,
    pub file_mb: f64,
    pub page: u32,
    pub number: String,
    pub title: String,
    pub size_in: (f32, f32),
    pub open_ms: f64,
    pub parse_ms: f64,
    pub render_ms: [f64; 4],
    pub stats: ObjStats,
    pub words: usize,
    pub layers: Vec<String>,
    pub scan: Scan,
    pub error: String,
}

fn pdfs_in(p: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if p.is_dir() {
        if depth > 4 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(p) else { return };
        let mut items: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        items.sort();
        for i in items {
            pdfs_in(&i, out, depth + 1);
        }
    } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        out.push(p.to_path_buf());
    }
}

fn render(doc: &mut Document, page: u32, size: (f32, f32), src: RectF, w: u32, h: u32, scale: f32) -> Result<f64, String> {
    let cancel = AtomicBool::new(false);
    let job = Job { doc_id: 0, page, kind: JobKind::Base, prefetch: false, src, w, h, scale, pair: None };
    let t = Instant::now();
    doc.render(&job, size, &cancel)?.ok_or("cancelled")?;
    Ok(t.elapsed().as_secs_f64() * 1000.0)
}

/// Profile one sheet of an open document.
fn profile_sheet(doc: &mut Document, page: u32, size: (f32, f32), label: &str) -> SheetRow {
    let mut r = SheetRow { page, size_in: (size.0 / 96.0, size.1 / 96.0), ..Default::default() };
    let n = crate::sheets::parse_label(label);
    r.number = n.number.unwrap_or_default();
    r.title = n.title.unwrap_or_default();
    let cancel = AtomicBool::new(false);
    match doc.object_stats(page) {
        Ok((st, ms)) => {
            r.stats = st;
            r.parse_ms = ms;
        }
        Err(e) => {
            r.error = e;
            return r;
        }
    }
    for (k, (_, long)) in RENDERS.iter().enumerate() {
        let scale = long / size.0.max(size.1);
        let (w, h) = ((size.0 * scale).ceil().max(1.0) as u32, (size.1 * scale).ceil().max(1.0) as u32);
        match render(doc, page, size, RectF::new(0.0, 0.0, size.0, size.1), w, h, scale) {
            Ok(ms) => r.render_ms[k] = ms,
            Err(e) => r.error = format!("render {}: {e}", RENDERS[k].0),
        }
    }
    let (w, h) = (1920u32, 1080u32);
    let (cw, ch) = (w as f32 / DETAIL_SCALE, h as f32 / DETAIL_SCALE);
    let src = RectF::new(size.0 / 2.0 - cw / 2.0, size.1 / 2.0 - ch / 2.0, size.0 / 2.0 + cw / 2.0, size.1 / 2.0 + ch / 2.0);
    match render(doc, page, size, src, w, h, DETAIL_SCALE) {
        Ok(ms) => r.render_ms[3] = ms,
        Err(e) => r.error = format!("render detail: {e}"),
    }
    let words = doc.words(page, size, &cancel).ok().flatten().unwrap_or_default();
    r.words = words.len();
    if r.number.is_empty() {
        r.number = crate::sheets::guess_number(&words, size).unwrap_or_default();
    }
    let paths = doc.vector_paths(page, size, &cancel).ok().flatten().unwrap_or_default();
    let w: Vec<(String, [f32; 4])> = words.into_iter().map(|w| (w.text, w.rect)).collect();
    r.scan = scan(&paths, &w);
    r.layers = doc.layer_names(page, &cancel);
    r
}

/// Profile every sheet of every PDF under `inputs`.
/// `pages`: only these sheets of each file (1-based, inclusive).
pub fn run(inputs: &[PathBuf], pages: Option<(u32, u32)>, progress: &mut dyn FnMut(&str)) -> Vec<SheetRow> {
    let mut files = Vec::new();
    for i in inputs {
        pdfs_in(i, &mut files, 0);
    }
    let mut rows = Vec::new();
    for f in &files {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        progress(&name);
        let mb = std::fs::metadata(f).map(|m| m.len() as f64 / 1_048_576.0).unwrap_or(0.0);
        let t = Instant::now();
        let (mut doc, sizes) = match Document::open(f) {
            Ok(d) => d,
            Err(e) => {
                rows.push(SheetRow { file: name, file_mb: mb, error: e, ..Default::default() });
                continue;
            }
        };
        let open_ms = t.elapsed().as_secs_f64() * 1000.0;
        let labels = doc.labels(sizes.len());
        for (i, size) in sizes.iter().enumerate() {
            if pages.is_some_and(|(a, b)| (i as u32 + 1) < a || (i as u32 + 1) > b) {
                continue;
            }
            let label = labels.get(i).cloned().unwrap_or_default();
            let mut r = profile_sheet(&mut doc, i as u32, *size, &label);
            r.file = name.clone();
            r.file_mb = mb;
            r.open_ms = if rows.last().is_none_or(|l: &SheetRow| l.file != name) { open_ms } else { 0.0 };
            rows.push(r);
        }
    }
    rows
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn csv(rows: &[SheetRow]) -> String {
    let mut out = String::from(
        "file,file_mb,page,sheet,title,width_in,height_in,open_ms,parse_ms,render_thumb_ms,render_fit_ms,render_base_ms,render_detail_ms,paths,path_segments,text_objects,images,shadings,forms,words,pdf_layers,grid_bubbles,grid_labels,callouts,area_tags,number_tags,scales,error\n",
    );
    for r in rows {
        let f = [
            csv_field(&r.file),
            format!("{:.2}", r.file_mb),
            format!("{}", r.page + 1),
            csv_field(&r.number),
            csv_field(&r.title),
            format!("{:.1}", r.size_in.0),
            format!("{:.1}", r.size_in.1),
            format!("{:.0}", r.open_ms),
            format!("{:.0}", r.parse_ms),
            format!("{:.0}", r.render_ms[0]),
            format!("{:.0}", r.render_ms[1]),
            format!("{:.0}", r.render_ms[2]),
            format!("{:.0}", r.render_ms[3]),
            r.stats.paths.to_string(),
            r.stats.segments.to_string(),
            r.stats.text.to_string(),
            r.stats.images.to_string(),
            r.stats.shadings.to_string(),
            r.stats.forms.to_string(),
            r.words.to_string(),
            csv_field(&r.layers.join("; ")),
            r.scan.grid_count().to_string(),
            csv_field(&r.scan.grid_labels()),
            r.scan.callouts.to_string(),
            r.scan.area_tags.len().to_string(),
            r.scan.number_tags.len().to_string(),
            csv_field(&r.scan.scales.join("; ")),
            csv_field(&r.error),
        ];
        out.push_str(&f.join(","));
        out.push('\n');
    }
    out
}

/// A number read off each sheet's row.
type Metric = Box<dyn Fn(&SheetRow) -> f64>;

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * p).round() as usize]
}

/// The summary report (Markdown).
pub fn summary(rows: &[SheetRow], inputs: &[PathBuf], build: &str) -> String {
    let ok: Vec<&SheetRow> = rows.iter().filter(|r| r.error.is_empty()).collect();
    let mut files: Vec<&str> = rows.iter().map(|r| r.file.as_str()).collect();
    files.dedup();
    let total_mb: f64 = {
        let mut seen = Vec::new();
        rows.iter().filter(|r| if seen.contains(&r.file) { false } else { seen.push(r.file.clone()); true }).map(|r| r.file_mb).sum()
    };
    let mut s = format!("# Sheet profile\n\nRed-Beam {build}, PDFium engine. {} sheets in {} files ({total_mb:.1} MB) from {}.\n\n", rows.len(), files.len(), inputs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "));
    let worst = |f: &dyn Fn(&SheetRow) -> f64| -> String {
        ok.iter().max_by(|a, b| f(a).total_cmp(&f(b))).map(|r| format!("{} p{} {}", r.file, r.page + 1, r.number)).unwrap_or_default()
    };
    s.push_str("## Timings (ms)\n\n| Step | Median | 90% of sheets under | Worst | Worst sheet |\n|---|---:|---:|---:|---|\n");
    let lines: [(&str, Metric); 6] = [
        ("Open file (read + load)", Box::new(|r| r.open_ms)),
        ("Parse sheet", Box::new(|r| r.parse_ms)),
        ("Render thumbnail (360 px)", Box::new(|r| r.render_ms[0])),
        ("Render fit to screen (1920 px)", Box::new(|r| r.render_ms[1])),
        ("Render base image (4096 px)", Box::new(|r| r.render_ms[2])),
        ("Render zoomed in (1920×1080 @ 300 dpi)", Box::new(|r| r.render_ms[3])),
    ];
    for (name, f) in &lines {
        let mut v: Vec<f64> = ok.iter().map(|r| f(r)).filter(|x| *x > 0.0).collect();
        let (m, p9, mx) = (pct(&mut v, 0.5), pct(&mut v, 0.9), pct(&mut v, 1.0));
        s.push_str(&format!("| {name} | {m:.0} | {p9:.0} | {mx:.0} | {} |\n", worst(&**f)));
    }
    let mut first: Vec<f64> = ok.iter().map(|r| r.parse_ms + r.render_ms[1]).collect();
    let first_med = pct(&mut first, 0.5);
    s.push_str(&format!(
        "\nFirst view of a sheet today (parse + fit render): median {first_med:.0} ms. DATUM's target for reopening is under 100 ms, which {}.\n\n",
        if first_med < 100.0 { "these sheets already meet" } else { "needs the disk tile cache in Phase 1 (a cached tile shows without parsing or rendering)" }
    ));
    s.push_str("## What's in the sheets\n\n| | Median | Most |\n|---|---:|---:|\n");
    let counts: [(&str, Metric); 5] = [
        ("Path objects", Box::new(|r| r.stats.paths as f64)),
        ("Path segments", Box::new(|r| r.stats.segments as f64)),
        ("Text objects", Box::new(|r| r.stats.text as f64)),
        ("Images", Box::new(|r| r.stats.images as f64)),
        ("Words", Box::new(|r| r.words as f64)),
    ];
    for (name, f) in &counts {
        let mut v: Vec<f64> = ok.iter().map(|r| f(r)).collect();
        s.push_str(&format!("| {name} | {:.0} | {:.0} |\n", pct(&mut v, 0.5), pct(&mut v, 1.0)));
    }
    let n = ok.len().max(1);
    let with = |f: &dyn Fn(&SheetRow) -> bool| ok.iter().filter(|r| f(r)).count();
    let layered = with(&|r| !r.layers.is_empty());
    let gridded = with(&|r| r.scan.grid_count() >= 2);
    let tagged = with(&|r| !r.scan.number_tags.is_empty());
    let areas = with(&|r| !r.scan.area_tags.is_empty());
    let scaled = with(&|r| !r.scan.scales.is_empty());
    let numbered = with(&|r| !r.number.is_empty());
    s.push_str("\n## What PDF-only linking can use\n\n| Signal | Sheets | Share |\n|---|---:|---:|\n");
    for (name, k) in [
        ("Sheet number found", numbered),
        ("PDF layers present", layered),
        ("Grid bubbles with grid lines (2 or more)", gridded),
        ("Room / unit / door number tags", tagged),
        ("Area tags (SF, m²)", areas),
        ("Scale notes", scaled),
    ] {
        s.push_str(&format!("| {name} | {k} | {:.0}% |\n", k as f64 * 100.0 / n as f64));
    }
    let mut layer_names: Vec<&str> = ok.iter().flat_map(|r| r.layers.iter().map(String::as_str)).collect();
    layer_names.sort();
    layer_names.dedup();
    if !layer_names.is_empty() {
        s.push_str(&format!("\nLayer names seen: {}{}\n", layer_names.iter().take(30).copied().collect::<Vec<_>>().join(", "), if layer_names.len() > 30 { ", …" } else { "" }));
    }
    s.push_str("\n### Grids per sheet\n\n");
    for r in ok.iter().filter(|r| r.scan.grid_count() > 0) {
        s.push_str(&format!("- {} p{} {}: {}\n", r.file, r.page + 1, r.number, r.scan.grid_labels()));
    }
    s.push_str("\n### What it means\n\n");
    s.push_str(&format!(
        "- **Grids as a shared coordinate system:** {}\n",
        if gridded * 2 >= n { "found on most sheets, so plans can be lined up across disciplines by grid." } else { "found on few sheets. Plans may need lining up by title block and sheet outline instead, or the bubbles are drawn in a way the scan doesn't see yet (send a sheet)." }
    ));
    s.push_str(&format!(
        "- **PDF layers:** {}\n",
        if layered == 0 { "none. Components can't come from layers; they come from tags, geometry or a model export (IFC)." } else { "present, which helps separate walls, doors and equipment." }
    ));
    s.push_str(&format!(
        "- **Program metrics from tags:** {}\n",
        if areas > 0 { "area tags are printed on some sheets, so areas can be read directly and checked against filled room boundaries." } else { "no area tags found; areas would come from filled room boundaries at the sheet's scale." }
    ));
    let failed: Vec<&SheetRow> = rows.iter().filter(|r| !r.error.is_empty()).collect();
    if !failed.is_empty() {
        s.push_str("\n## Problems\n\n");
        for r in failed {
            s.push_str(&format!("- {} p{}: {}\n", r.file, r.page + 1, r.error));
        }
    }
    s.push_str("\nEvery number per sheet is in profile.csv next to this file.\n");
    s
}
