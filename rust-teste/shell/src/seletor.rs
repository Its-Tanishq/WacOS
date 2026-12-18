//! seletor.cpp: o seletor de apps (Cmd+Tab do Mac) no Alt+Tab: um ícone por app, na ordem de uso, num painel de vidro
//! no meio da tela; o escolhido num quadrado com o nome embaixo. Segurando o Alt: Tab avança, Shift+Tab volta, setas
//! andam, Q encerra o escolhido, H oculta, Esc cancela; soltar o Alt troca. Sequoia (medidas das capturas), Tahoe (guia
//! seção 37 a ~78%), Leopard (painel preto translúcido do 10.5, ícones grandes).
#![allow(dead_code)]

use std::collections::HashMap;

use comum::windows::core::*;
use comum::windows::Win32::Foundation::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::windows::Win32::Graphics::Dwm::*;
use comum::windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT};
use comum::windows::Win32::UI::Input::KeyboardAndMouse::*;
use comum::windows::Win32::UI::WindowsAndMessaging::*;
use comum::*;

use crate::{anim, apps, backdrop, liquid, log, shell, ui};

const RADIUS: f32 = 15.0;
const T_SHOW: usize = 1;
const T_SHOWNOW: usize = 2;
const WM_SHOWNOW: u32 = WM_APP + 31; // o vidro já está na tela: mostra as janelas
const MAX_RECENT_WINDOWS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowFocus {
    hwnd: HWND,
    pid: u32,
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
    pid
}

fn record_focus(history: &mut Vec<WindowFocus>, focus: WindowFocus) {
    history.retain(|entry| entry.hwnd != focus.hwnd);
    history.insert(0, focus);
    history.truncate(MAX_RECENT_WINDOWS);
}

#[derive(Clone, Copy)]
struct M {
    icon: f32,
    pitch: f32,
    tile: f32,
    pad_x: f32,
    pad_top: f32,
    panel_h: f32,
    label_cy: f32,
}
fn metricas() -> M {
    if liquid::on() {
        // o usuário achou grande (16/11/2026): o guia em ~78%
        M { icon: 100.0 * 0.805, pitch: 105.0, tile: 100.0, pad_x: 19.0, pad_top: 19.0, panel_h: 138.0, label_cy: 129.0 }
    } else if liquid::leopard() {
        M { icon: 96.0, pitch: 118.0, tile: 114.0, pad_x: 16.0, pad_top: 14.0, panel_h: 160.0, label_cy: 143.0 }
    } else {
        M { icon: 78.0, pitch: 101.5, tile: 103.0, pad_x: 13.5, pad_top: 18.5, panel_h: 141.0, label_cy: 132.5 }
    }
}
struct Entry {
    id: String,
    hwnd: Option<HWND>,
    app_name: String,
    title: String,
    label: String,
    minimized: bool,
    multi: bool,
    bmp: Option<ID2D1Bitmap>,
    mac: bool,
}
#[derive(Clone)]
struct CollectedWin {
    id: String,
    hwnd: Option<HWND>,
    app_name: String,
    raw_title: String,
    minimized: bool,
    mac: bool,
}
struct S {
    wnd: HWND,
    back: HWND,
    glass: bool,
    s: ui::GpuSurface,
    list: Vec<Entry>,
    recent_windows: Vec<WindowFocus>,
    sel: usize,
    frente_na_lista: bool,
    active: bool,
    visible: bool,
    k: f32,
    m: M,
    /// ícone de cada app, guardado entre uma abertura e outra
    cache: HashMap<String, Option<ID2D1Bitmap>>,
    cache_rt: usize,
    foto: Option<(f32, f32)>,
}
static SS: Global<Option<S>> = Global::new(None);
fn s() -> &'static mut S {
    SS.get().get_or_insert_with(|| S { wnd: HWND::default(), back: HWND::default(), glass: false, s: ui::GpuSurface::default(), list: Vec::new(), recent_windows: Vec::new(), sel: 0, frente_na_lista: false, active: false, visible: false, k: 1.0, m: metricas(), cache: HashMap::new(), cache_rt: 0, foto: None })
}
fn sc() -> f32 {
    if s().foto.is_some() {
        ui::foto_scale()
    } else {
        ui::scale(s().wnd)
    }
}
fn panel_r() -> f32 {
    if liquid::on() {
        s().m.panel_h * 0.4 // Tahoe: cantos de ~40% da altura
    } else {
        RADIUS
    }
}
fn panel_w() -> f32 {
    let m = &s().m;
    m.pad_x * 2.0 + s().list.len() as f32 * m.pitch + (m.tile - m.pitch)
}
pub fn foreground(h: HWND) {
    if apps::is_app_window(h) {
        let pid = window_pid(h);
        if pid != 0 {
            record_focus(&mut s().recent_windows, WindowFocus { hwnd: h, pid });
        }
    }
}

fn find_app_win(hwnd: HWND) -> Option<CollectedWin> {
    apps::list().iter().find_map(|a| {
        a.wins.iter().find(|w| w.hwnd == hwnd).map(|w| CollectedWin {
            id: a.id.clone(),
            hwnd: Some(w.hwnd),
            app_name: a.name.clone(),
            raw_title: w.title.clone(),
            minimized: w.minimized,
            mac: a.mac,
        })
    })
}

fn is_frontmost_window(first_hwnd: Option<HWND>, fg: HWND, fg_root: HWND) -> bool {
    first_hwnd.is_some_and(|h| !fg.0.is_null() && (h == fg || (!fg_root.0.is_null() && h == fg_root)))
}

fn strip_trailing_app_name<'a>(title: &'a str, suffix: &str) -> Option<&'a str> {
    if suffix.is_empty() {
        return None;
    }
    let suffix_low = suffix.to_lowercase();
    for sep in [" - ", " — ", " – ", " | "] {
        let Some(pos) = title.rfind(sep) else { continue };
        let tail = title[pos + sep.len()..].trim();
        if tail.to_lowercase() == suffix_low {
            return Some(title[..pos].trim());
        }
    }
    None
}

/// Removes redundant trailing `" - <AppName>"` suffixes so multi-window pills show the page/document title.
fn clean_window_title(app_name: &str, raw_title: &str) -> String {
    let app = app_name.trim();
    let title = raw_title.trim();
    if title.is_empty() || (!app.is_empty() && title.to_lowercase() == app.to_lowercase()) {
        return String::new();
    }
    let mut candidates: Vec<&str> = Vec::new();
    if !app.is_empty() {
        candidates.push(app);
        if let Some(short) = app.strip_suffix(" Browser").map(str::trim).filter(|s| !s.is_empty()) {
            candidates.push(short);
        }
        if let Some(short) = app.strip_prefix("Google ").map(str::trim).filter(|s| !s.is_empty()) {
            candidates.push(short);
        }
        if let Some(short) = app.strip_prefix("Microsoft ").map(str::trim).filter(|s| !s.is_empty()) {
            candidates.push(short);
        }
    }
    for cand in candidates {
        if let Some(stripped) = strip_trailing_app_name(title, cand) {
            if !stripped.is_empty() && stripped.to_lowercase() != app.to_lowercase() {
                return stripped.to_string();
            }
            return String::new();
        }
    }
    title.to_string()
}

fn differentiate_entries(items: Vec<CollectedWin>) -> Vec<Entry> {
    let mut app_counts: HashMap<String, usize> = HashMap::new();
    for item in &items {
        *app_counts.entry(item.id.clone()).or_default() += 1;
    }

    let cleaned: Vec<String> = items
        .iter()
        .map(|item| {
            if app_counts.get(&item.id).copied().unwrap_or(0) > 1 {
                clean_window_title(&item.app_name, &item.raw_title)
            } else {
                String::new()
            }
        })
        .collect();

    let mut title_freq: HashMap<(String, String), usize> = HashMap::new();
    for (item, title) in items.iter().zip(&cleaned) {
        if app_counts.get(&item.id).copied().unwrap_or(0) > 1 && !title.is_empty() {
            *title_freq.entry((item.id.clone(), title.to_lowercase())).or_default() += 1;
        }
    }

    let mut app_occ: HashMap<String, usize> = HashMap::new();
    let mut dup_occ: HashMap<(String, String), usize> = HashMap::new();

    items
        .into_iter()
        .zip(cleaned)
        .map(|(item, base_title)| {
            let multi = app_counts.get(&item.id).copied().unwrap_or(0) > 1;
            if !multi {
                return Entry {
                    id: item.id,
                    hwnd: item.hwnd,
                    label: item.app_name.clone(),
                    app_name: item.app_name,
                    title: String::new(),
                    minimized: item.minimized,
                    multi: false,
                    bmp: None,
                    mac: item.mac,
                };
            }
            let occ = app_occ.entry(item.id.clone()).or_default();
            *occ += 1;
            let occ = *occ;

            let (title, label) = if base_title.is_empty() {
                let tag = format!("#{occ}");
                let lbl = format!("{} · {tag}", item.app_name);
                (tag, lbl)
            } else {
                let key = (item.id.clone(), base_title.to_lowercase());
                let is_dup = title_freq.get(&key).copied().unwrap_or(0) > 1;
                if is_dup {
                    let n = dup_occ.entry(key).or_default();
                    *n += 1;
                    let pill = format!("{} · {base_title}", *n);
                    let lbl = format!("{} — {pill}", item.app_name);
                    (pill, lbl)
                } else {
                    let lbl = format!("{} — {base_title}", item.app_name);
                    (base_title, lbl)
                }
            };

            Entry {
                id: item.id,
                hwnd: item.hwnd,
                app_name: item.app_name,
                title,
                label,
                minimized: item.minimized,
                multi: true,
                bmp: None,
                mac: item.mac,
            }
        })
        .collect()
}

/// List recently focused windows first, then windows without focus history and minimized apps.
fn collect() {
    if apps::refresh() {
        crate::dock::update();
    }
    let fg = unsafe { GetForegroundWindow() };
    foreground(fg);
    let st = s();
    st.list.clear();
    st.recent_windows.retain(|j| window_pid(j.hwnd) == j.pid);
    let mut order: Vec<CollectedWin> = Vec::new();
    let add_win = |order: &mut Vec<CollectedWin>, win: CollectedWin| {
        let already = match win.hwnd {
            Some(h) => order.iter().any(|x| x.hwnd == Some(h)),
            None => order.iter().any(|x| x.id == win.id && x.hwnd.is_none()),
        };
        if !already {
            order.push(win);
        }
    };
    // Minimizing a fullscreen game changes its Z order.
    for window in &st.recent_windows {
        if let Some(win) = find_app_win(window.hwnd) {
            add_win(&mut order, win);
        }
    }
    unsafe {
        let me = comum::windows::Win32::System::Threading::GetCurrentProcessId();
        let mut h = GetTopWindow(None).unwrap_or_default();
        while !h.0.is_null() {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() && pid != me {
                if let Some(win) = find_app_win(h) {
                    add_win(&mut order, win);
                }
            }
            h = GetWindow(h, GW_HWNDNEXT).unwrap_or_default();
        }
    }
    for a in apps::list().iter().filter(|a| !a.wins.is_empty()) {
        for w in &a.wins {
            add_win(
                &mut order,
                CollectedWin {
                    id: a.id.clone(),
                    hwnd: Some(w.hwnd),
                    app_name: a.name.clone(),
                    raw_title: w.title.clone(),
                    minimized: w.minimized,
                    mac: a.mac,
                },
            );
        }
    }
    // seletor_finder=1: o Finder está sempre na lista, como no Mac; padrão (0): só com janela aberta (issue #4)
    if shell::setting("seletor_finder", "0") == "1" {
        for a in apps::list().iter().filter(|a| a.finder && a.wins.is_empty()) {
            add_win(
                &mut order,
                CollectedWin {
                    id: a.id.clone(),
                    hwnd: None,
                    app_name: a.name.clone(),
                    raw_title: String::new(),
                    minimized: false,
                    mac: a.mac,
                },
            );
        }
    }
    // fechou a janela da frente: ninguém está "na frente" e a 1ª da lista já é a janela anterior (issue #4)
    let fg_root = if fg.0.is_null() { HWND::default() } else { unsafe { GetAncestor(fg, GA_ROOTOWNER) } };
    st.frente_na_lista = is_frontmost_window(order.first().and_then(|w| w.hwnd), fg, fg_root);
    fill(order);
}
fn fill(order: Vec<CollectedWin>) {
    let mut ensured: Vec<String> = Vec::new();
    for item in &order {
        if !ensured.iter().any(|id| id == &item.id) {
            if let Some(a) = apps::find_by_id(&item.id) {
                apps::ensure_icon(a, 128);
            }
            ensured.push(item.id.clone());
        }
    }
    s().list = differentiate_entries(order);
}
fn bmp_of(rt: &ID2D1RenderTarget, i: usize) -> Option<ID2D1Bitmap> {
    let st = s();
    let k = rt.as_raw() as usize;
    if st.cache_rt != k {
        st.cache.clear();
        st.cache_rt = k;
    }
    let id = st.list[i].id.clone();
    if let Some(b) = st.cache.get(&id) {
        return b.clone();
    }
    let a = apps::find_by_id(&id)?;
    let b = if a.icon.is_empty() { None } else { ui::bitmap(rt, a.iw, a.ih, &a.icon) };
    st.cache.insert(id, b.clone());
    b
}
unsafe fn draw_icon(dc: &ID2D1DeviceContext, i: usize, tile: RectF, div: f32, scale: f32, alpha: f32) {
    let rt: ID2D1RenderTarget = dc.cast().unwrap();
    let Some(b) = bmp_of(&rt, i) else { return };
    let m = s().m;
    let base = if s().list[i].mac { m.icon / div } else { m.icon };
    let k_ = base * scale;
    let (cx, cy) = ((tile.left + tile.right) / 2.0, (tile.top + tile.bottom) / 2.0);
    let sz = b.GetSize();
    let k = (k_ / sz.width).min(k_ / sz.height);
    dc.DrawBitmap(&b, Some(&rf(cx - sz.width * k / 2.0, cy - sz.height * k / 2.0, cx + sz.width * k / 2.0, cy + sz.height * k / 2.0)), alpha, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
}
fn format_with_ellipsis(face: Option<&str>, size: f32, wt: DWRITE_FONT_WEIGHT) -> IDWriteTextFormat {
    let tf = match face {
        Some(f) => ui::format_face(f, size, wt),
        None => ui::format(size, wt, false, DWRITE_TEXT_ALIGNMENT_CENTER),
    };
    unsafe {
        let _ = comum::cjk::alinhar(&tf, DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = comum::cjk::quebrar(&tf, DWRITE_WORD_WRAPPING_NO_WRAP);
        if let Ok(sign) = ui::dw().CreateEllipsisTrimmingSign(&tf) {
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = tf.SetTrimming(&trimming, &sign);
        }
    }
    tf
}
unsafe fn draw_title_pill(dc: &ID2D1DeviceContext, tile: RectF, title: &str, leopard: bool, tahoe: bool, dark: bool, selected: bool, br: &ID2D1SolidColorBrush, tf: &IDWriteTextFormat) {
    let pill_h = if leopard { 20.0 } else { 19.0 };
    let pill = rf(tile.left + 4.0, tile.bottom - 3.0 - pill_h, tile.right - 4.0, tile.bottom - 3.0);
    let r = if tahoe { pill_h * 0.5 } else { 6.0 };
    let (fill, border, text_col) = if leopard {
        (
            col(1.0, 1.0, 1.0, if selected { 0.24 } else { 0.14 }),
            col(1.0, 1.0, 1.0, if selected { 0.34 } else { 0.20 }),
            col(1.0, 1.0, 1.0, 0.96),
        )
    } else if tahoe {
        if dark {
            (col(0.0, 0.0, 0.0, if selected { 0.48 } else { 0.36 }), col(1.0, 1.0, 1.0, if selected { 0.22 } else { 0.14 }), col(1.0, 1.0, 1.0, 0.93))
        } else {
            (col(1.0, 1.0, 1.0, if selected { 0.72 } else { 0.54 }), col(0.0, 0.0, 0.0, if selected { 0.16 } else { 0.11 }), col(0.0, 0.0, 0.0, 0.86))
        }
    } else if dark {
        (col(0.07, 0.07, 0.08, if selected { 0.68 } else { 0.56 }), col(1.0, 1.0, 1.0, if selected { 0.20 } else { 0.14 }), col(1.0, 1.0, 1.0, 0.93))
    } else {
        (col(1.0, 1.0, 1.0, if selected { 0.78 } else { 0.66 }), col(0.0, 0.0, 0.0, if selected { 0.16 } else { 0.11 }), col(0.0, 0.0, 0.0, 0.86))
    };
    br.SetColor(&fill);
    dc.FillRoundedRectangle(&comum::rr(pill, r, r), br);
    br.SetColor(&border);
    dc.DrawRoundedRectangle(&comum::rr(rf(pill.left + 0.5, pill.top + 0.5, pill.right - 0.5, pill.bottom - 0.5), (r - 0.5).max(0.0), (r - 0.5).max(0.0)), br, 1.0, None);
    br.SetColor(&text_col);
    dc.DrawText(&w(title), tf, &rf(pill.left + 5.0, pill.top, pill.right - 5.0, pill.bottom), br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
}
unsafe fn draw_tile_entry(dc: &ID2D1DeviceContext, i: usize, tile: RectF, div: f32, leopard: bool, tahoe: bool, dark: bool, selected: bool, br: &ID2D1SolidColorBrush, pill_tf: &IDWriteTextFormat) {
    let e = &s().list[i];
    let alpha = if e.minimized { 0.58 } else { 1.0 };
    if e.multi {
        let pill_h = if leopard { 20.0 } else { 19.0 };
        let icon_rect = rf(tile.left, tile.top + 1.0, tile.right, tile.bottom - pill_h - 4.0);
        draw_icon(dc, i, icon_rect, div, 0.78, alpha);
        draw_title_pill(dc, tile, &e.title, leopard, tahoe, dark, selected, br, pill_tf);
    } else {
        draw_icon(dc, i, tile, div, 1.0, alpha);
    }
}
unsafe fn draw_selected_label(dc: &ID2D1DeviceContext, pw: f32, m: M, sel: usize, label: &str, tf: &IDWriteTextFormat, br: &ID2D1SolidColorBrush) {
    let cx = m.pad_x + sel as f32 * m.pitch + m.tile / 2.0;
    let pad = 10.0;
    let max_w = (pw - pad * 2.0).max(20.0);
    let w_ = (ui::text_width(tf, label) + 4.0).clamp(1.0, max_w);
    let left = (cx - w_ / 2.0).clamp(pad, (pw - pad - w_).max(pad));
    let rect = rf(left, m.label_cy - 10.0, (left + w_).min(pw - pad), m.label_cy + 10.0);
    dc.DrawText(&w(label), tf, &rect, br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
}
fn begin() -> Option<(ID2D1DeviceContext, f32, f32, i32, i32)> {
    let st = s();
    let (w, h) = (panel_w(), st.m.panel_h);
    let k = sc();
    let (wpx, hpx) = ((w * st.k * k).round() as i32, (h * st.k * k).round() as i32);
    if let Some(fp) = st.foto {
        st.s.foto_pos = fp;
    }
    let dc = ui::gpu_begin(&mut st.s, wpx, hpx, k * st.k)?;
    Some((dc, w, h, wpx, hpx))
}
/// Leopard: o seletor do 10.5 — painel preto translúcido de cantos 18 com o fio claro, o escolhido num quadrado cinza
fn paint_leopard() {
    let st = s();
    unsafe {
        if !st.back.0.is_null() && IsWindowVisible(st.back).as_bool() {
            let _ = ShowWindow(st.back, SW_HIDE); // sem o vidro desfocado: o 10.5 não desfocava
        }
    }
    let Some((dc, pw, ph, _, _)) = begin() else { return };
    let m = st.m;
    unsafe {
        let Ok(br) = dc.CreateSolidColorBrush(&col(0.0, 0.0, 0.0, 1.0), None) else {
            ui::gpu_end(&mut st.s);
            return;
        };
        let r = 18.0;
        if st.foto.is_some() {
            backdrop::foto_vidro(&dc, rf(0.0, 0.0, pw, ph), r, col(0.06, 0.06, 0.07, 0.0));
        }
        br.SetColor(&col(0.06, 0.06, 0.07, 0.66));
        dc.FillRoundedRectangle(&comum::rr(rf(0.0, 0.0, pw, ph), r, r), &br);
        br.SetColor(&col(1.0, 1.0, 1.0, 0.22));
        dc.DrawRoundedRectangle(&comum::rr(rf(0.5, 0.5, pw - 0.5, ph - 0.5), r - 0.5, r - 0.5), &br, 1.0, None);
        let pill_tf = format_with_ellipsis(Some("Lucida Sans Unicode"), 10.5, DWRITE_FONT_WEIGHT_BOLD);
        for i in 0..st.list.len() {
            let x = m.pad_x + i as f32 * m.pitch;
            let tile = rf(x, m.pad_top, x + m.tile, m.pad_top + m.tile);
            if i == st.sel {
                br.SetColor(&col(1.0, 1.0, 1.0, 0.20));
                dc.FillRoundedRectangle(&comum::rr(tile, 10.0, 10.0), &br);
                br.SetColor(&col(1.0, 1.0, 1.0, 0.30));
                dc.DrawRoundedRectangle(&comum::rr(rf(tile.left + 0.5, tile.top + 0.5, tile.right - 0.5, tile.bottom - 0.5), 9.5, 9.5), &br, 1.0, None);
            }
            draw_tile_entry(&dc, i, tile, 0.8, true, false, true, i == st.sel, &br, &pill_tf);
        }
        if let Some(e) = st.list.get(st.sel) {
            let tf = format_with_ellipsis(Some("Lucida Sans Unicode"), 13.0, DWRITE_FONT_WEIGHT_BOLD);
            br.SetColor(&col(1.0, 1.0, 1.0, 0.97));
            draw_selected_label(&dc, pw, m, st.sel, &e.label, &tf, &br);
        }
    }
    ui::gpu_end(&mut st.s);
}
fn paint() {
    let st = s();
    if !st.visible {
        return;
    }
    if liquid::leopard() {
        paint_leopard();
        return;
    }
    let Some((dc, pw, ph, wpx, hpx)) = begin() else { return };
    let m = st.m;
    let dark = ui::dark();
    let tahoe = liquid::on();
    let r = panel_r();
    let tint = if dark { col(0.15, 0.15, 0.16, if tahoe { 0.45 } else { 0.62 }) } else { col(0.96, 0.96, 0.95, if tahoe { 0.30 } else { 0.42 }) };
    unsafe {
        let Ok(br) = dc.CreateSolidColorBrush(&col(0.0, 0.0, 0.0, 1.0), None) else {
            ui::gpu_end(&mut st.s);
            return;
        };
        let rt: ID2D1RenderTarget = dc.cast().unwrap();
        if st.foto.is_some() {
            backdrop::foto_vidro(&dc, rf(0.0, 0.0, pw, ph), r, tint);
        } else if !st.glass {
            br.SetColor(&if dark { col(0.17, 0.17, 0.18, 0.96) } else { col(0.93, 0.93, 0.93, 0.96) });
            dc.FillRoundedRectangle(&comum::rr(rf(0.0, 0.0, pw, ph), r, r), &br);
        }
        if tahoe {
            if !backdrop::liquid() || st.foto.is_some() {
                liquid::rim0(&rt, rf(0.0, 0.0, pw, ph), r, dark); // com o Liquid Glass o vidro já tem o contorno
            }
        } else {
            br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.14) } else { col(1.0, 1.0, 1.0, 0.35) });
            dc.DrawRoundedRectangle(&comum::rr(rf(0.5, 0.5, pw - 0.5, ph - 0.5), r - 0.5, r - 0.5), &br, 1.0, None);
        }
        let pill_tf = format_with_ellipsis(None, 10.5, DWRITE_FONT_WEIGHT_MEDIUM);
        for i in 0..st.list.len() {
            let x = m.pad_x + i as f32 * m.pitch;
            let tile = rf(x, m.pad_top, x + m.tile, m.pad_top + m.tile);
            if i == st.sel && tahoe {
                // Tahoe: o escolhido num quadrado MAIS ESCURO e translúcido, cantos de ~26% e um fio claro
                let tr_ = (tile.right - tile.left) * 0.26;
                br.SetColor(&if dark { col(0.0, 0.0, 0.0, 0.34) } else { col(0.0, 0.0, 0.0, 0.14) });
                dc.FillRoundedRectangle(&comum::rr(tile, tr_, tr_), &br);
                br.SetColor(&col(1.0, 1.0, 1.0, if dark { 0.18 } else { 0.40 }));
                dc.DrawRoundedRectangle(&comum::rr(rf(tile.left + 0.5, tile.top + 0.5, tile.right - 0.5, tile.bottom - 0.5), tr_, tr_), &br, 1.0, None);
            } else if i == st.sel {
                br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.14) } else { col(0.0, 0.0, 0.0, 0.22) });
                dc.FillRoundedRectangle(&comum::rr(tile, 5.0, 5.0), &br);
            }
            // o desenho visível do ícone tem 78: os do Mac têm margem transparente (corpo = 80,5% da imagem)
            draw_tile_entry(&dc, i, tile, 0.805, false, tahoe, dark, i == st.sel, &br, &pill_tf);
        }
        if let Some(e) = st.list.get(st.sel) {
            let tf = format_with_ellipsis(None, 12.0, DWRITE_FONT_WEIGHT_NORMAL);
            br.SetColor(&if dark { col(1.0, 1.0, 1.0, 0.80) } else { col(0.0, 0.0, 0.0, 0.70) });
            draw_selected_label(&dc, pw, m, st.sel, &e.label, &tf, &br);
        }
    }
    ui::gpu_end(&mut st.s);
    if st.glass && st.foto.is_none() {
        backdrop::set(st.back, wpx as f32, hpx as f32, r * st.k * sc(), tint);
    }
}
fn show_now() {
    let st = s();
    unsafe {
        let _ = KillTimer(st.wnd, T_SHOWNOW);
        if !st.visible || IsWindowVisible(st.wnd).as_bool() {
            return;
        }
        if !liquid::leopard() {
            let _ = SetWindowPos(st.back, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
        let _ = SetWindowPos(st.wnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}
static CURSOR_REF: Global<POINT> = Global::new(POINT { x: 0, y: 0 });
fn show() {
    let st = s();
    if st.visible || !st.active {
        return;
    }
    st.m = metricas();
    unsafe {
        let mut c = POINT::default();
        let _ = GetCursorPos(&mut c);
        *CURSOR_REF.get() = c; // issue #324: só mexer o mouse muda a seleção
        // Ajustes > Teclado > "Alt+Tab: seletor só na tela principal" (seletor_tela_principal=1): o seletor abre sempre
        // no meio da tela principal, mesmo com o ponteiro em outra tela. Desligado, abre na tela do ponteiro
        let travado = shell::setting("seletor_tela_principal", "0") == "1";
        let tela = if travado { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) } else { MonitorFromPoint(c, MONITOR_DEFAULTTOPRIMARY) };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(tela, &mut mi);
        let mon = mi.rcMonitor;
        let k = ui::scale_mon(tela); // a da janela ainda é a do monitor onde abriu da última vez
        st.k = 1f32.min((mon.right - mon.left) as f32 * 0.94 / k / panel_w()); // encolhe quando não cabe
        let (wpx, hpx) = ((panel_w() * st.k * k).round() as i32, (st.m.panel_h * st.k * k).round() as i32);
        let (x, y) = ((mon.left + mon.right - wpx) / 2, (mon.top + mon.bottom - hpx) / 2);
        // desenha antes de aparecer: o primeiro quadro já vem com os ícones
        let _ = SetWindowPos(st.wnd, HWND_TOPMOST, x, y, wpx, hpx, SWP_NOACTIVATE);
        st.visible = true;
        paint();
        let _ = SetWindowPos(st.back, HWND_TOPMOST, x, y, wpx, hpx, SWP_NOACTIVATE);
        // mostra só depois que o vidro redesenhado chegou à tela (senão a janela antiga aparecia por um quadro)
        if st.glass {
            backdrop::after_commit(st.wnd, WM_SHOWNOW);
            SetTimer(st.wnd, T_SHOWNOW, 50, None);
        } else {
            show_now();
        }
    }
}
fn hide() {
    let st = s();
    unsafe {
        let _ = KillTimer(st.wnd, T_SHOW);
        let _ = KillTimer(st.wnd, T_SHOWNOW);
        let _ = ShowWindow(st.wnd, SW_HIDE);
        let _ = ShowWindow(st.back, SW_HIDE);
    }
    st.visible = false;
    st.active = false;
}
fn selected_entry() -> Option<(String, Option<HWND>)> {
    s().list.get(s().sel).map(|e| (e.id.clone(), e.hwnd))
}
fn selected_id() -> Option<String> {
    selected_entry().map(|(id, _)| id)
}
fn hit_icon(l: LPARAM) -> Option<usize> {
    let st = s();
    let k = sc() * st.k;
    let (x, y) = (get_x_lparam(l) as f32 / k, get_y_lparam(l) as f32 / k);
    if y < st.m.pad_top || y > st.m.pad_top + st.m.tile {
        return None;
    }
    let i = ((x - st.m.pad_x) / st.m.pitch).floor();
    (i >= 0.0 && (i as usize) < st.list.len()).then_some(i as usize)
}
fn commit() {
    let sel = selected_entry();
    hide();
    let Some((id, hwnd)) = sel else { return };
    let Some(a) = apps::find_by_id(&id) else { return };
    log!("seletor: {}", a.name);
    if let Some(h) = hwnd.filter(|h| unsafe { IsWindow(*h).as_bool() }) {
        apps::activate_window(a, h);
    } else if a.wins.is_empty() {
        apps::launch(a, ""); // o Finder sem janela: abre uma
    } else {
        apps::activate(a);
    }
}
unsafe extern "system" fn proc_(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    let st = s();
    match m {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            paint();
            return LRESULT(0);
        }
        WM_TIMER => {
            if w_.0 == T_SHOW {
                let _ = KillTimer(h, T_SHOW);
                show();
            } else if w_.0 == T_SHOWNOW {
                show_now(); // segurança: o aviso não veio
            }
            return LRESULT(0);
        }
        WM_SHOWNOW => {
            show_now();
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize), // o app de baixo continua com o teclado
        WM_CLOSE => {
            if st.active {
                hide(); // nunca destrói
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            // issue #324: o Windows manda WM_MOUSEMOVE para a janela que aparece debaixo de um cursor parado (jogo que
            // prende o mouse no centro): sem mexer o mouse, a seleção do teclado não é trocada pelo ícone embaixo dele
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let r = CURSOR_REF.get();
            if p.x == r.x && p.y == r.y {
                return LRESULT(0);
            }
            *r = p;
            if let Some(i) = hit_icon(l) {
                if i != st.sel {
                    st.sel = i;
                    paint();
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if let Some(i) = hit_icon(l) {
                st.sel = i;
                commit();
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(h, m, w_, l)
}
unsafe extern "system" fn back_proc(h: HWND, m: u32, w_: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    DefWindowProcW(h, m, w_, l)
}
pub fn icons_changed() {
    let st = s();
    st.cache.clear();
    for e in st.list.iter_mut() {
        e.bmp = None;
    }
}
pub fn create(hi: HINSTANCE) -> bool {
    let st = s();
    unsafe {
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(back_proc), hInstance: hi, lpszClassName: w!("ShellSeletorFundo"), ..Default::default() });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hi, lpszClassName: w!("ShellSeletor"), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() });
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        st.back = CreateWindowExW(ex | WS_EX_NOREDIRECTIONBITMAP, w!("ShellSeletorFundo"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
        st.wnd = CreateWindowExW(ex | WS_EX_NOREDIRECTIONBITMAP, w!("ShellSeletor"), w!("Seletor de Apps"), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
        if st.wnd.0.is_null() || st.back.0.is_null() {
            return false;
        }
        st.glass = backdrop::attach(st.back);
        let corner: u32 = if st.glass { 1 } else { 2 };
        if !st.glass {
            let _ = DestroyWindow(st.back);
            st.back = CreateWindowExW(ex, w!("ShellSeletorFundo"), w!(""), WS_POPUP, 0, 0, 10, 10, None, None, hi, None).unwrap_or_default();
            ui::acrylic(st.back, if ui::dark() { 0xC020_1E1E } else { 0xC0F6_F6F6 });
        }
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(33), &corner as *const _ as *const _, 4);
        let none: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(st.back, DWMWINDOWATTRIBUTE(34), &none as *const _ as *const _, 4);
    }
    apps::ours().push(st.wnd);
    apps::ours().push(st.back);
    st.s.hwnd = st.wnd;
    true
}
pub fn is_active() -> bool {
    s().active
}
/// Tab/Shift+Tab com o Alt seguro (vem do gancho de teclado)
pub fn step(dir: i32) {
    if !s().active {
        let t0 = anim::now();
        collect();
        log!("seletor: lista em {:.1} ms", anim::now() - t0);
        let st = s();
        if st.list.is_empty() {
            return;
        }
        st.active = true;
        let n = st.list.len();
        st.sel = if n > 1 {
            if dir > 0 {
                st.frente_na_lista as usize // o app anterior
            } else {
                n - 1
            }
        } else {
            0
        };
        show(); // aparece junto com o Tab, como o Cmd+Tab do Mac
        return;
    }
    let st = s();
    let n = st.list.len() as i32;
    st.sel = (((st.sel as i32 + dir) % n + n) % n) as usize;
    if !st.visible {
        unsafe {
            let _ = KillTimer(st.wnd, T_SHOW);
        }
        show();
    } else {
        paint();
    }
}
pub fn key(vk: u32) {
    let st = s();
    if !st.active {
        return;
    }
    match vk {
        x if x == VK_ESCAPE.0 as u32 => hide(),
        x if x == VK_LEFT.0 as u32 => step(-1),
        x if x == VK_RIGHT.0 as u32 => step(1),
        x if x == 'Q' as u32 => {
            // encerra o escolhido e continua no seletor (como no Mac)
            let Some(id) = selected_id() else { return };
            let Some(a) = apps::find_by_id(&id) else { return };
            apps::quit(a);
            st.list.retain(|e| e.id != id);
            if st.list.is_empty() {
                hide();
                return;
            }
            st.sel = st.sel.min(st.list.len() - 1);
            st.visible = false; // o painel encolhe: mostra de novo, recentrado
            show();
        }
        x if x == 'H' as u32 => {
            if let Some(a) = selected_id().and_then(|i| apps::find_by_id(&i)) {
                apps::hide(a);
            }
        }
        _ => {}
    }
}
pub fn release() {
    if s().active {
        commit();
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    #[test]
    fn previous_window_comes_before_less_recent_apps() {
        let window = |id: usize| WindowFocus { hwnd: HWND(id as *mut _), pid: id as u32 };
        let discord = window(1);
        let game = window(2);
        let blitz = window(3);
        let mut history = Vec::new();
        for focus in [discord, game, blitz] {
            record_focus(&mut history, focus);
        }
        assert_eq!(history, [blitz, game, discord]);
        record_focus(&mut history, game);
        assert_eq!(history, [game, blitz, discord]);
    }

    #[test]
    fn clean_window_title_strips_redundant_app_and_browser_suffixes() {
        assert_eq!(clean_window_title("Brave", "YouTube - Brave"), "YouTube");
        assert_eq!(clean_window_title("Brave Browser", "GitHub · Rust - Brave"), "GitHub · Rust");
        assert_eq!(clean_window_title("Google Chrome", "Docs - Google Chrome"), "Docs");
        assert_eq!(clean_window_title("Google Chrome", "Docs - Chrome"), "Docs");
        assert_eq!(clean_window_title("Visual Studio Code", "seletor.rs - WacOS-dev - Visual Studio Code"), "seletor.rs - WacOS-dev");
        assert_eq!(clean_window_title("Brave", "Brave"), "");
        assert_eq!(clean_window_title("Brave", "   "), "");
    }

    #[test]
    fn differentiate_entries_shows_both_brave_windows_with_distinct_titles_and_keeps_single_apps_clean() {
        let win = |id: &str, hwnd_id: usize, app_name: &str, raw_title: &str, minimized: bool| CollectedWin {
            id: id.to_string(),
            hwnd: Some(HWND(hwnd_id as *mut _)),
            app_name: app_name.to_string(),
            raw_title: raw_title.to_string(),
            minimized,
            mac: false,
        };
        let entries = differentiate_entries(vec![
            win("brave.exe", 1, "Brave", "YouTube - Brave", false),
            win("discord.exe", 2, "Discord", "Discord", false),
            win("brave.exe", 3, "Brave", "GitHub - Brave", true),
        ]);

        assert_eq!(entries.len(), 3);

        assert!(entries[0].multi);
        assert_eq!(entries[0].title, "YouTube");
        assert_eq!(entries[0].label, "Brave — YouTube");
        assert!(!entries[0].minimized);

        assert!(!entries[1].multi);
        assert_eq!(entries[1].title, "");
        assert_eq!(entries[1].label, "Discord");

        assert!(entries[2].multi);
        assert_eq!(entries[2].title, "GitHub");
        assert_eq!(entries[2].label, "Brave — GitHub");
        assert!(entries[2].minimized);
    }

    #[test]
    fn differentiate_entries_disambiguates_identical_or_empty_titles_within_same_app() {
        let win = |hwnd_id: usize, raw_title: &str| CollectedWin {
            id: "brave.exe".to_string(),
            hwnd: Some(HWND(hwnd_id as *mut _)),
            app_name: "Brave".to_string(),
            raw_title: raw_title.to_string(),
            minimized: false,
            mac: false,
        };
        let entries = differentiate_entries(vec![
            win(10, "New Tab - Brave"),
            win(11, "New Tab - Brave"),
            win(12, "Brave"),
            win(13, ""),
        ]);

        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].title, "1 · New Tab");
        assert_eq!(entries[0].label, "Brave — 1 · New Tab");
        assert_eq!(entries[1].title, "2 · New Tab");
        assert_eq!(entries[1].label, "Brave — 2 · New Tab");
        assert_eq!(entries[2].title, "#3");
        assert_eq!(entries[2].label, "Brave · #3");
        assert_eq!(entries[3].title, "#4");
        assert_eq!(entries[3].label, "Brave · #4");
    }

    #[test]
    fn frontmost_window_check_distinguishes_windows_of_same_app() {
        let brave_w1 = HWND(101 as *mut _);
        let brave_w2 = HWND(102 as *mut _);
        let dialog = HWND(201 as *mut _);
        assert!(is_frontmost_window(Some(brave_w1), brave_w1, brave_w1));
        assert!(is_frontmost_window(Some(brave_w1), dialog, brave_w1));
        assert!(!is_frontmost_window(Some(brave_w2), brave_w1, brave_w1));
        assert!(!is_frontmost_window(None, brave_w1, brave_w1));
    }
}
/// modo foto: o seletor no meio da tela com os apps fixos do Dock (o 2º escolhido, como num Alt+Tab)
pub fn foto(tela_w: f32, tela_h: f32) {
    let st = s();
    st.m = metricas();
    let order: Vec<CollectedWin> = apps::list()
        .iter()
        .filter(|a| a.pinned || a.finder)
        .take(8)
        .map(|a| CollectedWin {
            id: a.id.clone(),
            hwnd: None,
            app_name: a.name.clone(),
            raw_title: String::new(),
            minimized: false,
            mac: a.mac,
        })
        .collect();
    fill(order);
    st.sel = 1.min(st.list.len().saturating_sub(1));
    st.active = true;
    st.visible = true;
    st.k = 1f32.min(tela_w * 0.94 / panel_w());
    let k = ui::foto_scale();
    st.foto = Some(((tela_w - panel_w() * st.k) / 2.0 * k, (tela_h - st.m.panel_h * st.k) / 2.0 * k));
    paint();
}
