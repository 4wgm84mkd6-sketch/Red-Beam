//! Red-Beam: a GPU-accelerated PDF viewer for large construction drawing sets.
#![windows_subsystem = "windows"]

#[cfg(not(windows))]
compile_error!("Red-Beam is a Windows application (it uses Direct2D and Windows.Data.Pdf).");

mod app;
mod carry;
mod clouds;
mod costdiff;
mod crash;
mod diff;
mod fill;
mod formula;
mod gfx;
mod import;
mod install;
mod markup;
mod ocr;
mod pdfium;
mod profile;
mod project;
mod png;
mod settings;
mod sheetlog;
mod sheetscan;
mod sheets;
mod snap;
mod symbols;
mod takeoff;
mod update;
mod xlsx;
mod xlsxlink;
mod view;
mod worker;

use std::cell::RefCell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use app::{App, WM_APP_COMPARE, WM_APP_OPEN};

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` against the app unless it is already borrowed (re-entrant message).
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|c| c.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn error_box(hwnd: HWND, text: &str) {
    unsafe {
        MessageBoxW(Some(hwnd), &HSTRING::from(text), w!("Red-Beam"), MB_OK | MB_ICONERROR);
    }
}

/// New project: pick its folder. Open: pick a .redbeam-project.json.
fn project_dialog(hwnd: HWND, open: bool) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        if open {
            let filters = [COMDLG_FILTERSPEC { pszName: w!("Red-Beam projects"), pszSpec: w!("*.redbeam-project.json") }];
            dlg.SetFileTypes(&filters).ok()?;
            dlg.SetTitle(w!("Open a Red-Beam project")).ok()?;
        } else {
            let opts = dlg.GetOptions().ok()?;
            dlg.SetOptions(opts | FOS_PICKFOLDERS).ok()?;
            dlg.SetTitle(w!("Choose the project's folder (where its drawings live)")).ok()?;
        }
        dlg.Show(Some(hwnd)).ok()?;
        let p = dlg.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Open or save a presets file (.json).
fn json_dialog(hwnd: HWND, save: bool, default_name: &str) -> Option<PathBuf> {
    unsafe {
        let filters = [COMDLG_FILTERSPEC { pszName: w!("Red-Beam presets"), pszSpec: w!("*.json") }];
        let item = if save {
            let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            dlg.SetFileTypes(&filters).ok()?;
            dlg.SetDefaultExtension(w!("json")).ok()?;
            dlg.SetFileName(&HSTRING::from(default_name)).ok()?;
            dlg.SetTitle(w!("Export presets")).ok()?;
            dlg.Show(Some(hwnd)).ok()?;
            dlg.GetResult().ok()?
        } else {
            let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            dlg.SetFileTypes(&filters).ok()?;
            dlg.SetTitle(w!("Import presets")).ok()?;
            dlg.Show(Some(hwnd)).ok()?;
            dlg.GetResult().ok()?
        };
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Pick an Excel workbook to link.
fn open_xlsx_dialog(hwnd: HWND) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [COMDLG_FILTERSPEC { pszName: w!("Excel workbooks"), pszSpec: w!("*.xlsx;*.xlsm") }];
        dlg.SetFileTypes(&filters).ok()?;
        dlg.SetTitle(w!("Link an estimate workbook")).ok()?;
        dlg.Show(Some(hwnd)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn open_dialog(hwnd: HWND, title: PCWSTR) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC { pszName: w!("PDF drawings"), pszSpec: w!("*.pdf") },
            COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
        ];
        dlg.SetFileTypes(&filters).ok()?;
        dlg.SetTitle(title).ok()?;
        dlg.Show(Some(hwnd)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Tear down and rebuild every GPU resource after a device-removed event
/// (driver update, TDR, GPU switch), then reopen the same file and view.
fn rebuild(hwnd: HWND) {
    let restore = APP.with(|c| c.borrow_mut().take().and_then(|a| a.restore_info()));
    match App::new(hwnd) {
        Ok(mut a) => {
            a.mark_running();
            if let Some(r) = restore {
                a.open_restore(r);
            }
            APP.with(|c| *c.borrow_mut() = Some(a));
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
            }
        }
        Err(e) => {
            error_box(hwnd, &format!("The graphics device was lost and could not be recreated:\n{e}"));
            unsafe { PostQuitMessage(1) };
        }
    }
}

/// Repaint and re-drain render results after a modal loop (messages that
/// arrived while the App was busy may have been dropped).
fn repaint(hwnd: HWND) {
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
        let _ = PostMessageW(Some(hwnd), worker::WM_APP_RESULT, WPARAM(0), LPARAM(0));
    }
}

/// Work that must run outside the `App` borrow (modal UI, device rebuild).
/// Fill a native menu (recursively for submenus).
unsafe fn build_menu(menu: HMENU, items: &[app::MenuItem]) {
    for it in items {
        let _ = if it.separator {
            AppendMenuW(menu, MF_SEPARATOR, 0, None)
        } else if !it.children.is_empty() {
            match CreatePopupMenu() {
                Ok(sub) => {
                    build_menu(sub, &it.children);
                    let flags = if it.checked { MF_POPUP | MF_STRING | MF_CHECKED } else { MF_POPUP | MF_STRING };
                    AppendMenuW(menu, flags, sub.0 as usize, &HSTRING::from(it.label.as_str()))
                }
                Err(e) => Err(e),
            }
        } else {
            let flags = if it.checked { MF_STRING | MF_CHECKED } else { MF_STRING };
            AppendMenuW(menu, flags, it.id, &HSTRING::from(it.label.as_str()))
        };
    }
}

/// Native popup menu at the cursor; returns the chosen command id (0 = none).
fn popup_menu(hwnd: HWND, items: &[app::MenuItem]) -> usize {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        build_menu(menu, items);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, hwnd, None);
        // Destroys submenus too.
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    }
}

fn save_dialog(hwnd: HWND, default_name: &str, kind: app::ExportKind) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let (filters, ext) = match kind {
            app::ExportKind::Excel | app::ExportKind::MarkupsExcel | app::ExportKind::CostOfChange(_) | app::ExportKind::SheetLog => ([COMDLG_FILTERSPEC { pszName: w!("Excel workbook"), pszSpec: w!("*.xlsx") }], w!("xlsx")),
            app::ExportKind::Csv | app::ExportKind::MarkupsCsv => ([COMDLG_FILTERSPEC { pszName: w!("CSV (opens in Excel)"), pszSpec: w!("*.csv") }], w!("csv")),
            app::ExportKind::MarkupsPdf | app::ExportKind::IssueReport(_) => ([COMDLG_FILTERSPEC { pszName: w!("PDF"), pszSpec: w!("*.pdf") }], w!("pdf")),
        };
        dlg.SetFileTypes(&filters).ok()?;
        dlg.SetDefaultExtension(ext).ok()?;
        dlg.SetFileName(&HSTRING::from(default_name)).ok()?;
        dlg.SetTitle(w!("Export takeoff")).ok()?;
        dlg.Show(Some(hwnd)).ok()?;
        let p = dlg.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn save_pdf_dialog(hwnd: HWND, default_name: &str) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [COMDLG_FILTERSPEC { pszName: w!("PDF"), pszSpec: w!("*.pdf") }];
        dlg.SetFileTypes(&filters).ok()?;
        dlg.SetDefaultExtension(w!("pdf")).ok()?;
        dlg.SetFileName(&HSTRING::from(default_name)).ok()?;
        dlg.SetTitle(w!("Save a copy with markups")).ok()?;
        dlg.Show(Some(hwnd)).ok()?;
        let p = dlg.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Windows print dialog. Returns the printer DC and 0-based sheets.
fn print_dialog(hwnd: HWND, count: u32, current: u32) -> Option<(isize, Vec<u32>)> {
    use windows::Win32::UI::Controls::Dialogs::*;
    unsafe {
        let mut pd = PRINTDLGW {
            lStructSize: size_of::<PRINTDLGW>() as u32,
            hwndOwner: hwnd,
            Flags: PD_RETURNDC | PD_USEDEVMODECOPIESANDCOLLATE | PD_NOSELECTION,
            nFromPage: (current + 1) as u16,
            nToPage: (current + 1) as u16,
            nMinPage: 1,
            nMaxPage: count.min(u16::MAX as u32) as u16,
            nCopies: 1,
            ..Default::default()
        };
        let ok = PrintDlgW(&mut pd).as_bool();
        let _ = windows::Win32::Foundation::GlobalFree(Some(pd.hDevMode));
        let _ = windows::Win32::Foundation::GlobalFree(Some(pd.hDevNames));
        if !ok || pd.hDC.is_invalid() {
            return None;
        }
        let pages: Vec<u32> = if (pd.Flags & PD_PAGENUMS).0 != 0 {
            (pd.nFromPage.max(1) as u32 - 1..pd.nToPage.min(count as u16) as u32).collect()
        } else {
            (0..count).collect()
        };
        Some((pd.hDC.0 as isize, pages))
    }
}

/// Pick several PDFs (Combine) or a folder (Folder as set).
fn pick_sheets(hwnd: HWND, pick: app::SheetPick) -> Option<(Vec<PathBuf>, Option<PathBuf>)> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        let path_of = |item: &IShellItem| -> Option<PathBuf> {
            let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s.map(PathBuf::from)
        };
        match pick {
            app::SheetPick::Combine | app::SheetPick::IssueFiles => {
                let filters = [COMDLG_FILTERSPEC { pszName: w!("PDF drawings"), pszSpec: w!("*.pdf") }];
                dlg.SetFileTypes(&filters).ok()?;
                dlg.SetOptions(opts | FOS_ALLOWMULTISELECT).ok()?;
                dlg.SetTitle(if pick == app::SheetPick::Combine { w!("Choose the PDFs to combine (Ctrl+click for several)") } else { w!("Choose this issue's PDFs (Ctrl+click for several)") }).ok()?;
                dlg.Show(Some(hwnd)).ok()?;
                let items = dlg.GetResults().ok()?;
                let n = items.GetCount().ok()?;
                let files = (0..n).filter_map(|i| items.GetItemAt(i).ok().and_then(|it| path_of(&it))).collect();
                Some((files, None))
            }
            app::SheetPick::Folder | app::SheetPick::IssueFolder => {
                dlg.SetOptions(opts | FOS_PICKFOLDERS).ok()?;
                dlg.SetTitle(w!("Choose a folder of PDF drawings")).ok()?;
                dlg.Show(Some(hwnd)).ok()?;
                let folder = path_of(&dlg.GetResult().ok()?)?;
                let files = std::fs::read_dir(&folder).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
                Some((files, Some(folder)))
            }
        }
    }
}

/// Save dialog for a new PDF, starting in `dir`.
fn save_new_pdf(hwnd: HWND, name: &str, dir: Option<&std::path::Path>, title: &str) -> Option<PathBuf> {
    unsafe {
        let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [COMDLG_FILTERSPEC { pszName: w!("PDF"), pszSpec: w!("*.pdf") }];
        dlg.SetFileTypes(&filters).ok()?;
        dlg.SetDefaultExtension(w!("pdf")).ok()?;
        dlg.SetFileName(&HSTRING::from(name)).ok()?;
        dlg.SetTitle(&HSTRING::from(title)).ok()?;
        if let Some(d) = dir {
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(d.as_os_str()), None) {
                let _ = dlg.SetFolder(&item);
            }
        }
        dlg.Show(Some(hwnd)).ok()?;
        let p = dlg.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Install for this user, then continue in the installed copy (same tabs).
fn do_install(hwnd: HWND) {
    match install::install() {
        Ok(exe) => {
            if install::running_installed() {
                info_box(hwnd, "Red-Beam is installed and registered for PDFs.");
                return;
            }
            with_app(|a| a.save_session_now());
            let started = std::process::Command::new(&exe).arg("--restore-session").spawn().is_ok();
            let msg = format!(
                "Red-Beam is installed in\n{}\n\nIt's in the Start menu and in \u{201C}Open with\u{201D} for PDFs. To make it the default PDF app, use Settings \u{2192} Default PDF app in the side panel.{}",
                exe.parent().map(|p| p.display().to_string()).unwrap_or_default(),
                if started { "\n\nRed-Beam now restarts from its installed copy." } else { "" }
            );
            info_box(hwnd, &msg);
            if started {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        Err(e) => error_box(hwnd, &format!("Could not install Red-Beam:\n{e}")),
    }
}

fn info_box(hwnd: HWND, text: &str) {
    unsafe {
        MessageBoxW(Some(hwnd), &HSTRING::from(text), w!("Red-Beam"), MB_OK | MB_ICONINFORMATION);
    }
}

fn after(hwnd: HWND) {
    // Smoke test: no dialogs or menus (they would block the run).
    if with_app(|a| a.smoke_absorb()).unwrap_or(false) {
        if with_app(|a| a.device_lost).unwrap_or(false) {
            rebuild(hwnd);
        }
        return;
    }
    // Menus and dialogs run their own message loops, so they are shown here,
    // outside the App borrow.
    if let Some((kind, items)) = with_app(|a| a.pending_menu.take().map(|k| (k, a.menu_items(k)))).flatten() {
        let cmd = popup_menu(hwnd, &items);
        with_app(|a| a.menu_result(kind, cmd));
        repaint(hwnd);
    }
    if let Some((kind, name)) = with_app(|a| a.pending_export.take().map(|k| (k, a.export_default_name(k)))).flatten() {
        if let Some(p) = save_dialog(hwnd, &name, kind) {
            with_app(|a| a.export(kind, p));
        }
        repaint(hwnd);
    }
    if let Some(((with, flat), name)) = with_app(|a| a.pending_pdf_save.take().map(|w| (w, a.pdf_default_name()))).flatten() {
        let name = if flat { name.replace(" - marked up.pdf", " - issued.pdf") } else { name };
        if let Some(p) = save_pdf_dialog(hwnd, &name) {
            with_app(|a| a.start_pdf_export(p, with, flat));
        }
        repaint(hwnd);
    }
    if let Some(pick) = with_app(|a| a.pending_sheet_pick.take()).flatten() {
        if let Some((files, folder)) = pick_sheets(hwnd, pick) {
            with_app(|a| a.sheets_picked(pick, files, folder));
        }
        repaint(hwnd);
    }
    if let Some(job) = with_app(|a| a.pending_sheet_save.take()).flatten() {
        if let Some(dst) = save_new_pdf(hwnd, &job.default_name, job.default_dir.as_deref(), &job.title) {
            with_app(|a| a.run_sheet_job(job, dst));
        }
        repaint(hwnd);
    }
    if let Some((count, current)) = with_app(|a| std::mem::take(&mut a.pending_print).then(|| a.print_request()).flatten()).flatten() {
        if let Some((hdc, pages)) = print_dialog(hwnd, count, current) {
            with_app(|a| a.start_print(hdc, pages));
        }
        repaint(hwnd);
    }
    let Some((err, lost, info, prompt, quit)) = with_app(|a| {
        (
            a.pending_error.take(),
            a.device_lost,
            a.pending_info.take(),
            a.pending_update_prompt.take(),
            a.quit_for_update,
        )
    }) else {
        return;
    };
    if quit {
        // The updated copy has been launched; close this one.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }
    if lost {
        rebuild(hwnd);
    }
    if let Some(e) = err {
        error_box(hwnd, &e);
    }
    if let Some(i) = info {
        unsafe {
            MessageBoxW(Some(hwnd), &HSTRING::from(i), w!("Red-Beam"), MB_OK | MB_ICONINFORMATION);
        }
    }
    if let Some(open) = with_app(|a| a.pending_project_dialog.take()).flatten() {
        if let Some(p) = project_dialog(hwnd, open) {
            with_app(|a| if open { a.open_project(p) } else { a.new_project_in(p) });
        }
        repaint(hwnd);
    }
    if let Some(import) = with_app(|a| a.pending_preset_file.take()).flatten() {
        if import {
            if let Some(p) = json_dialog(hwnd, false, "") {
                with_app(|a| a.import_presets(p));
            }
        } else if let Some(p) = json_dialog(hwnd, true, "Red-Beam presets.json") {
            with_app(|a| a.export_presets(p));
        }
        repaint(hwnd);
    }
    if with_app(|a| std::mem::take(&mut a.pending_link_pick)).unwrap_or(false) {
        if let Some(p) = open_xlsx_dialog(hwnd) {
            with_app(|a| a.link_workbook(p));
        }
        repaint(hwnd);
    }
    if with_app(|a| std::mem::take(&mut a.pending_install)).unwrap_or(false) {
        do_install(hwnd);
        return;
    }
    if let Some(q) = with_app(|a| a.pending_import_prompt.take()).flatten() {
        let r = unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(q), w!("Import markups"), MB_YESNO | MB_ICONQUESTION) };
        with_app(|a| if r == IDYES { a.accept_import() } else { a.decline_import() });
        repaint(hwnd);
    }
    if let Some(b) = prompt {
        let text = format!(
            "Red-Beam build {b} is available (you have {}).\n\nDownload and restart now? Your open drawing will reopen on the same sheet.",
            update::build_label()
        );
        let r = unsafe { MessageBoxW(Some(hwnd), &HSTRING::from(text), w!("Update Red-Beam"), MB_YESNO | MB_ICONQUESTION) };
        if r == IDYES {
            with_app(|a| a.start_download(b));
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_APP_OPEN => {
                if let Some(p) = open_dialog(hwnd, w!("Open PDF")) {
                    with_app(|a| a.open(p));
                }
                after(hwnd);
                return LRESULT(0);
            }
            WM_APP_COMPARE => {
                if let Some(p) = open_dialog(hwnd, w!("Choose the EARLIER revision to compare against")) {
                    with_app(|a| a.start_compare(p));
                }
                after(hwnd);
                return LRESULT(0);
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wp.0 as *mut _);
                let mut buf = vec![0u16; 32768];
                let n = DragQueryFileW(hdrop, 0, Some(&mut buf));
                DragFinish(hdrop);
                if n > 0 {
                    let p = PathBuf::from(OsString::from_wide(&buf[..n as usize]));
                    with_app(|a| a.open(p));
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                with_app(|a| a.set_dpi((wp.0 & 0xffff) as u32));
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_DESTROY => {
                APP.with(|c| {
                    if let Ok(mut g) = c.try_borrow_mut() {
                        g.take();
                    }
                });
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        let r = with_app(|a| a.handle(hwnd, msg, wp, lp)).flatten();
        after(hwnd);
        match r {
            Some(v) => LRESULT(v),
            None => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn main() -> Result<()> {
    // Second half of a self-update (see update.rs): no window, just install.
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--finish-update") {
        update::finish_update(&args[1..]);
        return Ok(());
    }
    crash::install();
    update::clean_old_copies();
    // RedBeam.exe --install / --uninstall [--quiet]: per-user setup.
    let quiet = args.iter().any(|a| a == "--quiet");
    if let Some(cmd) = args.first().and_then(|a| a.to_str()).filter(|a| *a == "--install" || *a == "--uninstall") {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let result = if cmd == "--install" {
            install::install().map(|p| format!("Red-Beam is installed:\n{}\n\nIt's in the Start menu and in \u{201C}Open with\u{201D} for PDFs.", p.display()))
        } else {
            let go = quiet
                || unsafe {
                    MessageBoxW(None, w!("Remove Red-Beam from this PC?\n\nYour settings and takeoff files are kept."), w!("Uninstall Red-Beam"), MB_YESNO | MB_ICONQUESTION)
                } == IDYES;
            if !go {
                return Ok(());
            }
            install::uninstall().map(|_| "Red-Beam was removed. Your drawings, takeoffs and settings were not touched.".to_string())
        };
        match result {
            Ok(msg) if !quiet => unsafe {
                MessageBoxW(None, &HSTRING::from(msg), w!("Red-Beam"), MB_OK | MB_ICONINFORMATION);
            },
            Ok(_) => {}
            Err(e) => {
                if !quiet {
                    error_box(HWND::default(), &e);
                }
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    // RedBeam.exe --profile <pdf or folder>... [--out <folder>] [--quiet]:
    // DATUM Phase 0 sheet profile (CSV + summary), no window.
    if args.first().is_some_and(|a| a == "--profile") {
        let mut inputs = Vec::new();
        let mut out = None;
        let mut pages = None;
        let mut it = args[1..].iter();
        while let Some(a) = it.next() {
            if a == "--out" {
                out = it.next().map(PathBuf::from);
            } else if a == "--pages" {
                // "30" or "25-35"
                pages = it.next().and_then(|p| p.to_str()).and_then(|p| {
                    let (a, b) = p.split_once('-').unwrap_or((p, p));
                    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
                });
            } else if a != "--quiet" {
                inputs.push(PathBuf::from(a));
            }
        }
        if inputs.is_empty() {
            if !quiet {
                error_box(HWND::default(), "Usage: RedBeam.exe --profile <PDF or folder of PDFs>... [--pages 25-35] [--out <folder>]");
            }
            std::process::exit(2);
        }
        let out = out.unwrap_or_else(|| {
            let base = if inputs[0].is_dir() { inputs[0].clone() } else { inputs[0].parent().map(PathBuf::from).unwrap_or_default() };
            base.join("Red-Beam sheet profile")
        });
        let rows = profile::run(&inputs, pages, &mut |_| {});
        let report = profile::summary(&rows, &inputs, &update::build_label());
        let written = std::fs::create_dir_all(&out)
            .and_then(|_| std::fs::write(out.join("profile.csv"), profile::csv(&rows)))
            .and_then(|_| std::fs::write(out.join("profile.md"), &report));
        match written {
            Ok(()) if !quiet => unsafe {
                let msg = format!("Profiled {} sheets.\n\nThe report is in\n{}\n\n(profile.md is the summary; profile.csv has every number per sheet.)", rows.len(), out.display());
                MessageBoxW(None, &HSTRING::from(msg), w!("Red-Beam sheet profile"), MB_OK | MB_ICONINFORMATION);
                let _ = std::process::Command::new("explorer").arg(&out).spawn();
            },
            Ok(()) => {}
            Err(e) => {
                if !quiet {
                    error_box(HWND::default(), &format!("Could not write the report to {}:\n{e}", out.display()));
                }
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    // RedBeam.exe --smoke <pdf> <out dir>: CI screenshot run.
    let smoke = match (args.first().and_then(|a| a.to_str()), args.get(1), args.get(2)) {
        (Some("--smoke"), Some(pdf), Some(out)) => Some((PathBuf::from(pdf), PathBuf::from(out))),
        _ => None,
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;

        let hinst = GetModuleHandleW(None)?;
        let class = w!("RedBeamWindow");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            // Icon resource 1 (assets/redbeam.ico, embedded by build.rs).
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default(),
            hIconSm: LoadImageW(
                Some(hinst.into()),
                PCWSTR(std::ptr::without_provenance(1)),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            )
            .map(|h| HICON(h.0))
            .unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            style: CS_DBLCLKS,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class,
            w!("Red-Beam"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;

        match App::new(hwnd) {
            Ok(a) => APP.with(|c| *c.borrow_mut() = Some(a)),
            Err(e) => {
                error_box(hwnd, &format!("Could not initialise the GPU renderer:\n{e}"));
                return Err(e);
            }
        }
        if let Some((pdf, out)) = smoke {
            // A fixed size, so screenshots are comparable between runs.
            let _ = SetWindowPos(hwnd, None, 0, 0, 1600, 1000, SWP_NOZORDER);
            let _ = ShowWindow(hwnd, SW_SHOW);
            with_app(|a| a.start_smoke(pdf, out));
        } else {
            let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
            // RedBeam.exe [--restore-session] [file.pdf] [--page=N]
            let mut file = None;
            let mut page = 0u32;
            let mut restore = false;
            for a in std::env::args_os().skip(1) {
                if a == "--restore-session" {
                    restore = true;
                    continue;
                }
                match a.to_str().and_then(|s| s.strip_prefix("--page=")) {
                    Some(n) => page = n.parse::<u32>().unwrap_or(1).saturating_sub(1),
                    None => file = Some(PathBuf::from(a)),
                }
            }
            let recovery = with_app(|a| a.begin_session()).flatten();
            if restore {
                // Restarting after an update: every tab comes back.
                with_app(|a| a.restore_session());
            } else if let Some(p) = file {
                with_app(|a| a.open_at(p, page));
            } else if let Some(r) = recovery {
                let flags = if r.files > 0 { MB_YESNO | MB_ICONWARNING } else { MB_OK | MB_ICONWARNING };
                let answer = MessageBoxW(Some(hwnd), &HSTRING::from(r.message), w!("Red-Beam"), flags);
                if r.files > 0 && answer == IDYES {
                    with_app(|a| a.restore_session());
                }
            } else {
                with_app(|a| a.reopen_last());
            }
            // Running a downloaded copy: offer, once, to install it.
            let ask = !install::is_installed() && with_app(|a| a.first_install_offer()).unwrap_or(false);
            if ask {
                let q = "Install Red-Beam on this PC?\n\n\u{2022} Start menu shortcut\n\u{2022} \u{201C}Open with Red-Beam\u{201D} for PDFs\n\u{2022} Listed in Settings \u{2192} Apps, with an uninstaller\n\nNo administrator rights needed. Updates keep coming through the Update button. You can also do this later in the side panel\u{2019}s Settings tab.";
                if MessageBoxW(Some(hwnd), &HSTRING::from(q), w!("Install Red-Beam"), MB_YESNO | MB_ICONQUESTION) == IDYES {
                    do_install(hwnd);
                }
            }
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        APP.with(|c| drop(c.borrow_mut().take()));
        CoUninitialize();
    }
    Ok(())
}
