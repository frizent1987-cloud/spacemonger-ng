#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cache;
mod model;
mod platform;
mod treemap;
#[cfg(windows)]
mod mft;
#[cfg(windows)]
mod usn;

use eframe::egui;
use egui::{vec2, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind};
use model::{Stats, StatsSnap, Tree};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Instant;

const MAX_CHILDREN_DRAWN: usize = 1200;
const MAX_DEPTH: usize = 7;
const MIN_CELL_AREA: f32 = 900.0;

fn main() -> eframe::Result<()> {
    // CLI-режим для проверок: spacemonger-ng.exe --scan C:\ --json-out out.json
    let args: Vec<String> = std::env::args().collect();

    if let Some(pos) = args.iter().position(|a| a == "--cache-load") {
        if let Some(drive) = args.get(pos + 1) {
            let t0 = Instant::now();
            let res = cache::load(drive);
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let json = match res {
                Some((t, m)) => format!(
                    "{{\"loaded\": true, \"nodes\": {}, \"bytes\": {}, \"journal_id\": {}, \"base_usn\": {}, \"root\": \"{}\", \"ms\": {:.1}}}\n",
                    m.nodes,
                    m.bytes,
                    m.journal_id,
                    m.base_usn,
                    esc(&t.nodes[t.root].name),
                    ms
                ),
                None => format!("{{\"loaded\": false, \"ms\": {:.1}}}\n", ms),
            };
            match args
                .iter()
                .position(|a| a == "--json-out")
                .and_then(|i| args.get(i + 1))
            {
                Some(pth) => {
                    let _ = std::fs::write(pth, &json);
                }
                None => println!("{json}"),
            }
            return Ok(());
        }
    }

    #[cfg(windows)]
    if let Some(pos) = args.iter().position(|a| a == "--reveal") {
        if let Some(pth) = args.get(pos + 1) {
            let ok = reveal_in_explorer(pth);
            let json = format!("{{\"path\": \"{}\", \"spawned\": {}}}\n", esc(pth), ok);
            match args
                .iter()
                .position(|a| a == "--json-out")
                .and_then(|i| args.get(i + 1))
            {
                Some(out) => {
                    let _ = std::fs::write(out, &json);
                }
                None => println!("{json}"),
            }
            return Ok(());
        }
    }

    #[cfg(windows)]
    if let Some(pos) = args.iter().position(|a| a == "--usn-selftest") {
        if let Some(drive) = args.get(pos + 1) {
            let out = args
                .iter()
                .position(|a| a == "--json-out")
                .and_then(|i| args.get(i + 1))
                .cloned();
            let report = usn_selftest(drive);
            match out {
                Some(pth) => {
                    let _ = std::fs::write(pth, &report);
                }
                None => println!("{report}"),
            }
            return Ok(());
        }
    }
    #[cfg(windows)]
    if let Some(pos) = args.iter().position(|a| a == "--mft") {
        if let Some(p) = args.get(pos + 1) {
            let out = args
                .iter()
                .position(|a| a == "--json-out")
                .and_then(|i| args.get(i + 1))
                .cloned();
            let t0 = Instant::now();
            let res = mft::scan(p);
            let json = match res {
                Some((tree, sum)) => format!(
                    "{{\n  \"engine\": \"mft\",\n  \"root\": \"{}\",\n  \"total_bytes\": {},\n  \"files_below_root\": {},\n  \"nodes\": {},\n  \"records\": {},\n  \"records_in_use\": {},\n  \"orphans\": {},\n  \"elapsed_sec\": {:.3}\n}}\n",
                    esc(p),
                    sum.bytes,
                    tree.nodes[tree.root].files_below,
                    tree.nodes.len(),
                    sum.records,
                    sum.used,
                    sum.orphans,
                    t0.elapsed().as_secs_f64()
                )
                .replace("}\n", &format!(
                    ",\n  \"top\": {}\n}}\n",
                    {{
                        let t = &tree;
                        let mut v: Vec<String> = t.nodes[t.root]
                            .children
                            .iter()
                            .take(8)
                            .map(|c| format!("{{\"name\": \"{}\", \"bytes\": {}}}", esc(t.name(*c)), t.size(*c)))
                            .collect();
                        let mut flat: Vec<(u64, String)> = t.nodes.iter().filter(|n| !n.is_dir).map(|n| (n.size, n.name.clone())).collect();
                        flat.sort_by(|a, b| b.0.cmp(&a.0));
                        for (s, n) in flat.iter().take(5) {
                            v.push(format!("{{\"biggest_file\": \"{}\", \"bytes\": {}}}", esc(n), s));
                        }
                        format!("[{}]", v.join(", "))
                    }}
                )),
                None => format!("{{\n  \"engine\": \"mft\",\n  \"error\": \"volume not readable\"\n}}\n"),
            };
            match out {
                Some(path) => {
                    let _ = std::fs::write(&path, json);
                }
                None => println!("{json}"),
            }
            return Ok(());
        }
    }

    if let Some(pos) = args.iter().position(|a| a == "--scan") {
        if let Some(p) = args.get(pos + 1) {
            let out = args
                .iter()
                .position(|a| a == "--json-out")
                .and_then(|i| args.get(i + 1))
                .cloned();
            let t0 = Instant::now();
            let stats = Stats::default();
            let cancel = AtomicBool::new(false);
            let tree = model::scan(std::path::Path::new(p), &stats, &cancel);
            let s = stats.snapshot();
            let total = tree.size(tree.root);
            let top: Vec<(String, u64)> = tree.nodes[tree.root]
                .children
                .iter()
                .take(10)
                .map(|c| (tree.name(*c).to_string(), tree.size(*c)))
                .collect();
            let mut json = format!(
                "{{\n  \"root\": \"{}\",\n  \"total_bytes\": {},\n  \"files\": {},\n  \"dirs\": {},\n  \"errors\": {},\n  \"nodes\": {},\n  \"elapsed_sec\": {:.3},\n  \"top\": [\n",
                esc(p),
                total,
                s.files,
                s.dirs,
                s.errors,
                tree.nodes.len(),
                t0.elapsed().as_secs_f64()
            );
            for (i, (n, sz)) in top.iter().enumerate() {
                json.push_str(&format!(
                    "    {{\"name\": \"{}\", \"bytes\": {}}}{}\n",
                    esc(n),
                    sz,
                    if i + 1 == top.len() { "" } else { "," }
                ));
            }
            json.push_str("  ]\n}\n");
            match out {
                Some(path) => {
                    let _ = std::fs::write(&path, json);
                }
                None => println!("{json}"),
            }
            return Ok(());
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([700.0, 440.0])
            .with_title("SpaceMonger NG"),
        ..Default::default()
    };
    eframe::run_native(
        "SpaceMonger NG",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " ")
}

pub fn fmt_size(b: u64) -> String {
    const U: [&str; 6] = ["Б", "КБ", "МБ", "ГБ", "ТБ", "ПБ"];
    let mut v = b as f64;
    let mut i = 0usize;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", b, U[0])
    } else if v >= 100.0 {
        format!("{:.0} {}", v, U[i])
    } else {
        format!("{:.1} {}", v, U[i])
    }
}

fn shade(c: Color32, f: f32) -> Color32 {
    let m = |v: u8| ((v as f32 * f).clamp(0.0, 255.0)) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

fn ink_on(c: Color32) -> Color32 {
    let l = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    if l > 140.0 {
        Color32::from_rgb(24, 26, 30)
    } else {
        Color32::from_rgb(236, 239, 244)
    }
}

fn hash(s: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in s.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    h
}

fn color_for(name: &str, is_dir: bool) -> Color32 {
    let h = hash(name);
    let hue = (h % 360) as f32 / 360.0;
    if is_dir {
        let sub = h.rotate_right(9) % 100;
        let base = egui::ecolor::HsvaGamma {
            h: 0.575 + (sub as f32) * 0.0010,
            s: 0.20 + (sub % 13) as f32 * 0.006,
            v: 0.34 + (sub % 7) as f32 * 0.022,
            a: 1.0,
        };
        let c: Color32 = base.into();
        c
    } else {
        let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let hue = match ext.as_str() {
            "exe" | "dll" | "sys" => 0.02,
            "zip" | "7z" | "rar" | "gz" | "iso" => 0.09,
            "mp4" | "mkv" | "avi" | "mov" => 0.75,
            "jpg" | "jpeg" | "png" | "gif" | "webp" => 0.12,
            "mp3" | "flac" | "wav" => 0.83,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" => 0.35,
            "rs" | "py" | "js" | "c" | "cpp" | "h" => 0.55,
            _ => hue,
        };
        let base = egui::ecolor::HsvaGamma { h: hue, s: 0.55, v: 0.58, a: 1.0 };
        let c: Color32 = base.into();
        c
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Size,
    Name,
    Ext,
}

struct ScanJob {
    rx: Receiver<(Tree, Option<String>, Option<(usn::Journal, i64)>)>,
    stats: Arc<Stats>,
    cancel: Arc<AtomicBool>,
}

struct App {
    path_input: String,
    tree: Option<Tree>,
    current: usize,
    hover: Option<usize>,
    job: Option<ScanJob>,
    error: Option<String>,
    elapsed: Option<f64>,
    drives: Vec<String>,
    free_space: Option<u64>,
    started: Option<Instant>,
    final_stats: Option<StatsSnap>,
    pending_start: Option<String>,
    engine: Option<String>,
    journal: Option<usn::Journal>,
    sort_key: SortKey,
    sort_asc: bool,
    base_usn: i64,
    refresh_msg: Option<String>,
    dir_count: u64,
    shot_path: Option<PathBuf>,
    frames: u32,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        let drives = platform::drives();
        let first = drives.first().cloned().unwrap_or_else(|| "C:\\".to_string());
        App {
            path_input: first,
            tree: None,
            current: 0,
            hover: None,
            job: None,
            error: None,
            elapsed: None,
            drives,
            free_space: None,
            started: None,
            final_stats: None,
            pending_start: std::env::args().nth(1).filter(|a| !a.starts_with('-')),
            engine: None,
            journal: None,
            sort_key: match std::env::var("SMT_SORT").unwrap_or_default().as_str() {
                s if s.starts_with("name") => SortKey::Name,
                s if s.starts_with("ext") => SortKey::Ext,
                _ => SortKey::Size,
            },
            sort_asc: std::env::var("SMT_SORT").map(|s| s.ends_with("asc")).unwrap_or(false),
            base_usn: 0,
            refresh_msg: None,
            dir_count: 0,
            shot_path: std::env::var("SMT_UI_SHOT").ok().map(PathBuf::from),
            frames: 0,
        }
    }

    fn start_scan(&mut self) {
        let path = PathBuf::from(self.path_input.clone());
        if !path.exists() {
            self.error = Some(format!("Путь не найден: {}", self.path_input));
            return;
        }
        let stats = Arc::new(Stats::default());
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let st = stats.clone();
        let cn = cancel.clone();
        let root_path = path.clone();
        std::thread::spawn(move || {
            #[cfg(windows)]
            {
                let is_root = {
                    let s = root_path.to_string_lossy();
                    let t = s.trim_end_matches('\\');
                    t.len() == 2 && t.as_bytes()[1] == b':'
                };
                if is_root {
                    let drive = root_path.to_string_lossy().to_string();
                    // 1) кэш прошлого скана + догонка по USN
                    if let Some((mut tree, meta)) = cache::load(&drive) {
                        if let Some(j) = usn::Journal::open(&drive) {
                            if j.id == meta.journal_id && j.first_usn <= meta.base_usn {
                                let (next, ch) = j.read_since(meta.base_usn);
                                let mut rd = mft::open_volume(&drive);
                                let (c, u, d, _tr) = apply_changes(&mut tree, &ch, rd.as_mut());
                                let label = format!(
                                    "кэш {} узлов + USN {} записей (+{} ~{} −{})",
                                    meta.nodes,
                                    ch.len(),
                                    c,
                                    u,
                                    d
                                );
                                let bytes = cache::to_bytes(&tree, &drive, j.id, next);
                                let _ = tx.send((tree, Some(label), Some((j, next))));
                                // запись кэша — уже после отправки, чтобы не держать UI
                                let _ = cache::write_bytes(&drive, &bytes);
                                return;
                            }
                        }
                    }
                    // 2) полный скан
                    let journal = usn::Journal::open(&drive);
                    let base = journal.as_ref().map(|j| j.next_usn).unwrap_or(0);
                    if let Some((tree, sum)) = mft::scan(&drive) {
                        let label = format!(
                            "$MFT: {} записей, {} занятых, {} осиротевших",
                            sum.records, sum.used, sum.orphans
                        );
                        let bytes = journal
                            .as_ref()
                            .map(|j| cache::to_bytes(&tree, &drive, j.id, base));
                        let _ = tx.send((tree, Some(label), journal.map(|j| (j, base))));
                        if let Some(b) = bytes {
                            let _ = cache::write_bytes(&drive, &b);
                        }
                        return;
                    }
                }
            }
            let tree = model::scan(&root_path, &st, &cn);
            let _ = tx.send((tree, None, None));
        });
        self.free_space = platform::free_space(&self.path_input);
        self.job = Some(ScanJob { rx, stats, cancel });
        self.tree = None;
        self.current = 0;
        self.hover = None;
        self.error = None;
        self.elapsed = None;
        self.final_stats = None;
        self.started = Some(Instant::now());
    }

    fn poll_job(&mut self, ctx: &egui::Context) {
        let done = if let Some(job) = &self.job {
            if let Ok((tree, engine, journal)) = job.rx.try_recv() {
                if let Some((j, base)) = journal {
                    self.base_usn = base;
                    self.journal = Some(j);
                } else {
                    self.journal = None;
                }
                self.refresh_msg = None;
                self.current = tree.root;
                self.elapsed = self.started.map(|t| t.elapsed().as_secs_f64());
                self.final_stats = Some(job.stats.snapshot());
                self.engine = engine;
                self.dir_count = tree.nodes.iter().filter(|n| n.is_dir).count() as u64;
                self.tree = Some(tree);
                true
            } else {
                false
            }
        } else {
            false
        };
        if done {
            self.job = None;
            return;
        }
        if self.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    fn go_up(&mut self) {
        if let Some(tree) = &self.tree {
            let p = tree.nodes[self.current].parent;
            if p != self.current {
                self.current = p;
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("SpaceMonger NG").strong().size(16.0));
            ui.separator();
            for d in self.drives.clone() {
                if ui.small_button(d.as_str()).clicked() {
                    self.path_input = d.clone();
                    self.start_scan();
                }
            }
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.path_input)
                    .desired_width(360.0)
                    .hint_text("C:\\Users\\..."),
            );
            let idle = self.job.is_none();
            if ui
                .add_enabled(idle, egui::Button::new("Сканировать"))
                .clicked()
            {
                self.start_scan();
            }
            let can_refresh = idle && self.journal.is_some() && self.tree.is_some();
            if ui
                .add_enabled(can_refresh, egui::Button::new("Обновить (USN)"))
                .clicked()
            {
                self.refresh_usn();
            }
            if !idle && ui.button("Отмена").clicked() {
                if let Some(job) = &self.job {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            }
        });

        // breadcrumb
        if let Some(tree) = &self.tree {
            let path = tree.path_to(self.current);
            let mut jump: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                for (i, node) in path.iter().enumerate() {
                    let label = if tree.nodes[*node].name.is_empty() {
                        self.path_input.clone()
                    } else {
                        tree.nodes[*node].name.clone()
                    };
                    let text = egui::RichText::new(label).size(13.0);
                    let resp = if i + 1 == path.len() {
                        ui.label(text.strong())
                    } else {
                        ui.link(text)
                    };
                    if resp.clicked() {
                        jump = Some(*node);
                    }
                    if i + 1 < path.len() {
                        ui.label(egui::RichText::new("›").weak());
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(f) = self.free_space {
                        ui.label(egui::RichText::new(format!("свободно {}", fmt_size(f))).weak());
                    }
                });
            });
            if let Some(j) = jump {
                self.current = j;
            }
        }
        ui.add_space(4.0);
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            if let Some(job) = &self.job {
                let s = job.stats.snapshot();
                ui.spinner();
                ui.label(format!(
                    "Сканирование: {} папок, {} файлов, ошибок {}",
                    s.files.min(u64::MAX) + s.dirs,
                    s.files,
                    s.errors
                ));
                let cur = s.current;
                if cur.len() > 70 {
                    ui.label(egui::RichText::new(format!("…{}", &cur[cur.len() - 70..])).weak());
                } else {
                    ui.label(egui::RichText::new(cur).weak());
                }
            } else if let Some(tree) = &self.tree {
                let n = &tree.nodes[self.current];
                let s = self.final_stats.clone().unwrap_or_default();
                if let Some(m) = &self.refresh_msg {
                    ui.label(egui::RichText::new(m).strong());
                    ui.separator();
                }
                if let Some(e) = &self.engine {
                    ui.label(egui::RichText::new(e).weak());
                    ui.separator();
                }
                ui.label(
                    egui::RichText::new(format!(
                        "{} · {} файлов · {} папок · ошибок {} · {:.1} с",
                        fmt_size(n.size),
                        n.files_below,
                        if self.dir_count > 0 { self.dir_count } else { s.dirs },
                        s.errors,
                        self.elapsed.unwrap_or(0.0)
                    ))
                    .weak(),
                );
            } else if let Some(e) = &self.error {
                ui.colored_label(Color32::from_rgb(230, 120, 120), e);
            } else {
                ui.label(egui::RichText::new("Выберите диск и нажмите «Сканировать»").weak());
            }
        });
        ui.add_space(3.0);
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        let Some(tree) = &self.tree else {
            ui.label(egui::RichText::new("Нет данных").weak());
            return;
        };
        let shown = self.hover.unwrap_or(self.current);
        let node = &tree.nodes[shown];
        ui.label(egui::RichText::new(&node.name).strong().size(15.0));
        ui.label(egui::RichText::new(fmt_size(node.size)).size(20.0));
        if node.is_dir {
            ui.label(
                egui::RichText::new(format!("{} файлов внутри", node.files_below)).weak(),
            );
        }
        let parent = tree.nodes[node.parent].size.max(1);
        ui.label(
            egui::RichText::new(format!(
                "{:.1}% от родителя",
                node.size as f64 * 100.0 / parent as f64
            ))
            .weak(),
        );
        ui.separator();
        ui.add_space(2.0);
        let mut go_up_requested = false;
        #[cfg(windows)]
        {
            let target = node_path(tree, shown, &self.path_input);
            if ui
                .add_sized(
                    [ui.available_width(), 24.0],
                    egui::Button::new("Показать в проводнике"),
                )
                .on_hover_text(target.clone())
                .clicked()
            {
                reveal_in_explorer(&target);
            }
        }
        ui.add_space(4.0);
        if ui
            .add_sized(
                [ui.available_width(), 24.0],
                egui::Button::new("На уровень выше"),
            )
            .clicked()
        {
            go_up_requested = true;
        }
        ui.separator();

        let mut drill: Option<usize> = None;
        if node.is_dir && !node.children.is_empty() {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Сортировка:").weak().size(11.0));
                for (key, label) in [
                    (SortKey::Size, "размер"),
                    (SortKey::Name, "имя"),
                    (SortKey::Ext, "тип"),
                ] {
                    let active = self.sort_key == key;
                    // символы ▲▼ в шрифте egui отсутствуют — пишем словами
                    let arrow = if active {
                        if self.sort_asc {
                            " (возр.)"
                        } else {
                            " (убыв.)"
                        }
                    } else {
                        ""
                    };
                    if ui
                        .selectable_label(active, format!("{label}{arrow}"))
                        .clicked()
                    {
                        if self.sort_key == key {
                            self.sort_asc = !self.sort_asc;
                        } else {
                            self.sort_key = key;
                            self.sort_asc = key == SortKey::Name;
                        }
                    }
                }
            });
            let mut childs = node.children.clone();
            childs.retain(|c| tree.nodes[*c].alive);
            let key = self.sort_key;
            let asc = self.sort_asc;
            childs.sort_by(|a, b| {
                let na = &tree.nodes[*a];
                let nb = &tree.nodes[*b];
                let ord = match key {
                    SortKey::Size => na.size.cmp(&nb.size),
                    SortKey::Name => na.name.to_lowercase().cmp(&nb.name.to_lowercase()),
                    SortKey::Ext => ext_of(&na.name, na.is_dir).cmp(&ext_of(&nb.name, nb.is_dir)),
                };
                if asc {
                    ord
                } else {
                    ord.reverse()
                }
            });
            ui.label(egui::RichText::new("Содержимое").strong());
            let show_ext = self.sort_key == SortKey::Ext;
            egui::ScrollArea::vertical().show(ui, |ui| {
                for c in childs.iter().take(200) {
                    let (name, size, is_dir) = (
                        tree.nodes[*c].name.clone(),
                        tree.nodes[*c].size,
                        tree.nodes[*c].is_dir,
                    );
                    let share = size as f64 * 100.0 / node.size.max(1) as f64;
                    let row = ui.horizontal(|ui| {
                        let t = if name.chars().count() > 26 {
                            let cut: String = name.chars().take(26).collect();
                            format!("{cut}…")
                        } else {
                            name.clone()
                        };
                        let mut rt = egui::RichText::new(t);
                        if is_dir {
                            rt = rt.strong();
                        }
                        let r = ui
                            .add(egui::Label::new(rt).sense(Sense::click()))
                            .on_hover_text(&name);
                        if r.clicked() && is_dir {
                            drill = Some(*c);
                        }
                        let mut right = format!("{:.0}% · {}", share, fmt_size(size));
                        if show_ext {
                            let e = if is_dir {
                                "папка".to_string()
                            } else {
                                ext_of(&name, false)
                            };
                            right = format!("{e} · {right}");
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(egui::RichText::new(right).weak().size(11.5));
                        });
                    });
                }
            });
        }
        if let Some(d) = drill {
            self.current = d;
        }
        if go_up_requested {
            self.go_up();
        }
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
        let rect = resp.rect;
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(22, 24, 28));

        let Some(tree) = &self.tree else {
            let msg = if self.job.is_some() {
                "Сканирование…"
            } else {
                "Выберите диск или введите путь и нажмите «Сканировать»"
            };
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(16.0),
                Color32::from_gray(150),
            );
            return;
        };

        let hover_pos = resp.hover_pos();
        let mut hits: Vec<(Rect, usize)> = Vec::new();
        let inner = rect.shrink(2.0);
        draw_cells(tree, self.current, inner, 0, &painter, &mut hits);

        // подсветка под курсором: самая маленькая ячейка, содержащая точку
        let mut hovered: Option<usize> = None;
        if let Some(p) = hover_pos {
            let mut best: Option<(f32, usize)> = None;
            for (r, n) in &hits {
                if r.contains(p) {
                    let a = r.area();
                    if best.map(|(ba, _)| a < ba).unwrap_or(true) {
                        best = Some((a, *n));
                    }
                }
            }
            if let Some((a, n)) = best {
                hovered = Some(n);
                let r = hits
                    .iter()
                    .find(|(rr, nn)| *nn == n && (rr.area() - a).abs() < 0.5)
                    .map(|(rr, _)| *rr);
                if let Some(r) = r {
                    painter.rect_stroke(
                        r.shrink(0.5),
                        CornerRadius::ZERO,
                        Stroke::new(1.5, Color32::from_rgb(255, 255, 255)),
                        StrokeKind::Inside,
                    );
                }
            }
        }
        self.hover = hovered;

        if resp.clicked() {
            if let Some(n) = hovered {
                if tree.nodes[n].is_dir && !tree.nodes[n].children.is_empty() {
                    self.current = n;
                }
            }
        }
    }

    #[cfg(windows)]
    fn refresh_usn(&mut self) {
        let Some(j) = &self.journal else {
            return;
        };
        // журнал мог быть перезаписан: тогда дельта неполная — только полный пересчёт
        if j.first_usn > self.base_usn {
            self.refresh_msg = Some("USN-журнал перезаписан — нужен полный пересчёт".to_string());
            self.start_scan();
            return;
        }
        let t0 = Instant::now();
        let (next, changes) = j.read_since(self.base_usn);
        self.base_usn = next;
        let mut reader = mft::open_volume(&self.path_input);
        if let Some(tree) = &mut self.tree {
            let (c, u, d, _tr) = apply_changes(tree, &changes, reader.as_mut());
            self.dir_count = tree.nodes.iter().filter(|n| n.is_dir && n.alive).count() as u64;
            if let Some(j) = &self.journal {
                let _ = cache::save(tree, &self.path_input, j.id, next);
            }
            self.refresh_msg = Some(format!(
                "USN: {} записей (+{} ~{} −{}) за {:.0} мс",
                changes.len(),
                c,
                u,
                d,
                t0.elapsed().as_secs_f64() * 1000.0
            ));
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.key_pressed(egui::Key::Backspace) || i.key_pressed(egui::Key::Escape))
        {
            self.go_up();
        }
    }
}

fn draw_cells(
    tree: &Tree,
    node: usize,
    rect: Rect,
    depth: usize,
    painter: &egui::Painter,
    hits: &mut Vec<(Rect, usize)>,
) {
    let kids = &tree.nodes[node].children;
    if kids.is_empty() || depth >= MAX_DEPTH || rect.width() < 4.0 || rect.height() < 4.0 {
        return;
    }
    let list: Vec<(usize, u64)> = kids
        .iter()
        .take(MAX_CHILDREN_DRAWN)
        .map(|c| (*c, tree.nodes[*c].size))
        .filter(|(_, s)| *s > 0)
        .collect();
    if list.is_empty() {
        return;
    }
    let cells = treemap::squarify(&list, rect);
    for cell in cells {
        let is_dir = tree.nodes[cell.node].is_dir;
        let base = color_for(&tree.nodes[cell.node].name, is_dir);
        let r = cell.rect.shrink(0.5);
        if r.width() < 1.0 || r.height() < 1.0 {
            continue;
        }
        painter.rect_filled(r, CornerRadius::ZERO, base);

        // у папки — своя тёмная полоса заголовка, чтобы вложенность читалась
        let header = if is_dir && r.width() > 40.0 && r.height() > 24.0 {
            16.0
        } else {
            0.0
        };
        if header > 0.0 {
            let hrect = Rect::from_min_max(r.min, egui::pos2(r.right(), r.top() + header));
            painter.rect_filled(hrect, CornerRadius::ZERO, shade(base, 0.66));
        }
        painter.rect_stroke(
            r,
            CornerRadius::ZERO,
            Stroke::new(1.0, shade(base, 1.3)),
            StrokeKind::Inside,
        );
        if is_dir {
            hits.push((r, cell.node));
        }

        let size_txt = fmt_size(tree.nodes[cell.node].size);
        let ink = Color32::from_rgb(230, 234, 240);
        let dim = Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), 170);
        let label_ok = if is_dir {
            header > 0.0
        } else {
            r.width() > 44.0 && r.height() > 18.0
        };
        if label_ok {
            let name = &tree.nodes[cell.node].name;
            let wide = r.width() > 150.0;
            let fs = if wide { 12.0 } else { 10.5 };
            // подпись не должна вылезать за пределы ячейки и заезжать на размер
            let reserve = if header > 0.0 && r.width() > 190.0 { 62.0 } else { 8.0 };
            let max_chars = (((r.width() - reserve) / (fs * 0.52)).max(3.0) as usize).min(34);
            let name_txt = truncate(name, max_chars);
            let clip = r.intersect(painter.clip_rect()).shrink(1.0);
            let lp = painter.with_clip_rect(clip);
            lp.text(
                r.min + vec2(5.0, if header > 0.0 { 2.0 } else { 3.0 }),
                Align2::LEFT_TOP,
                name_txt,
                FontId::proportional(fs),
                ink,
            );
            if header > 0.0 {
                if r.width() > 190.0 {
                    lp.text(
                        egui::pos2(r.right() - 6.0, r.top() + 3.0),
                        Align2::RIGHT_TOP,
                        size_txt,
                        FontId::proportional(10.0),
                        dim,
                    );
                }
            } else if r.height() > 34.0 {
                lp.text(
                    r.min + vec2(5.0, 3.0 + fs + 2.0),
                    Align2::LEFT_TOP,
                    size_txt,
                    FontId::proportional(10.0),
                    dim,
                );
            }
        }

        if is_dir && r.area() > MIN_CELL_AREA && r.height() - header > 10.0 {
            let inner = Rect::from_min_max(
                egui::pos2(r.left() + 1.0, r.top() + header + 1.0),
                egui::pos2(r.right() - 1.0, r.bottom() - 1.0),
            );
            draw_cells(tree, cell.node, inner, depth + 1, painter, hits);
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        let cut: String = s.chars().take(n).collect();
        format!("{cut}…")
    } else {
        s.to_string()
    }
}


impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_job(ctx);
        self.handle_keys(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(p) = self.pending_start.take() {
            self.path_input = p;
            self.start_scan();
        }
        if self.shot_path.is_some() {
            ui.ctx().request_repaint();
            let ready = self.tree.is_some() && self.job.is_none();
            if ready {
                self.frames += 1;
            }
            if self.frames == 4 {
                let target = self.shot_path.clone().unwrap();
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |img| {
                        let [w, h] = img.size();
                        let mut buf = Vec::with_capacity(w * h * 4);
                        for px in img.pixels() {
                            buf.extend_from_slice(&[px.r(), px.g(), px.b(), px.a()]);
                        }
                        let _ = image::save_buffer(
                            &target,
                            &buf,
                            w as u32,
                            h as u32,
                            image::ColorType::Rgba8,
                        );
                    }),
                ));
            }
            if self.frames > 10 {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::right("side")
            .default_size(320.0)
            .min_size(280.0)
            .max_size(560.0)
            .resizable(true)
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.central(ui));
    }
}


const FRN_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

/// Применить изменения из USN-журнала к дереву: (создано, обновлено, удалено).
#[cfg(windows)]
fn apply_changes(
    tree: &mut Tree,
    changes: &[usn::Change],
    reader: Option<&mut mft::VolumeReader>,
) -> (u64, u64, u64, Vec<String>) {
    let mut trace: Vec<String> = Vec::new();
    use std::collections::HashMap;
    let mut map: HashMap<u64, usize> = HashMap::with_capacity(tree.nodes.len());
    for (i, n) in tree.nodes.iter().enumerate() {
        if n.frn != 0 {
            map.insert(n.frn, i);
        }
    }
    let root_frn = tree.nodes[tree.root].frn;
    if root_frn != 0 {
        map.entry(root_frn).or_insert(tree.root);
    }

    let mut frns: Vec<u64> = changes
        .iter()
        .filter(|c| !c.deleted())
        .map(|c| c.frn & FRN_MASK)
        .collect();
    frns.sort_unstable();
    frns.dedup();
    let info = match reader {
        Some(r) => mft::refresh(r, &frns),
        None => HashMap::new(),
    };

    let (mut created, mut updated, mut deleted) = (0u64, 0u64, 0u64);
    for c in changes {
        let key = c.frn & FRN_MASK;
        let noisy = c.name.contains("probe") || c.name.contains("smt-usn");
        if noisy {
            trace.push(format!(
                "rec name={} frn={} key={} del={} in_info={} in_map={}",
                c.name, c.frn, key, c.deleted(), info.contains_key(&key),
                map.contains_key(&key)
            ));
        }
        if c.deleted() {
            if let Some(&id) = map.get(&key) {
                if id != tree.root && tree.nodes[id].alive {
                    tree.nodes[id].alive = false;
                    deleted += 1;
                }
            }
            continue;
        }
        match (info.get(&key), map.get(&key).copied()) {
            (Some(fi), Some(id)) => {
                // номер записи MFT мог быть переиспользован после удаления
                if !tree.nodes[id].alive {
                    tree.nodes[id].alive = true;
                    tree.nodes[id].children.clear();
                    created += 1;
                } else {
                    updated += 1;
                }
                tree.nodes[id].name = fi.name.clone();
                tree.nodes[id].is_dir = fi.is_dir;
                tree.nodes[id].own_size = if fi.is_dir { 0 } else { fi.size };
                let pkey = fi.parent & FRN_MASK;
                if let Some(&pid) = map.get(&pkey) {
                    if tree.nodes[id].parent != pid && pid != id {
                        let old = tree.nodes[id].parent;
                        tree.nodes[old].children.retain(|x| *x != id);
                        tree.nodes[pid].children.push(id);
                        tree.nodes[id].parent = pid;
                    }
                }
                tree.nodes[id].frn = key;
            }
            (Some(fi), None) => {
                let pkey = fi.parent & FRN_MASK;
                if let Some(&pid) = map.get(&pkey) {
                    let id = tree.nodes.len();
                    tree.nodes.push(model::Node {
                        name: fi.name.clone(),
                        own_size: if fi.is_dir { 0 } else { fi.size },
                        size: fi.size,
                        parent: pid,
                        children: Vec::new(),
                        is_dir: fi.is_dir,
                        files_below: if fi.is_dir { 0 } else { 1 },
                        frn: key,
                        alive: true,
                    });
                    tree.nodes[pid].children.push(id);
                    map.insert(key, id);
                    created += 1;
                }
            }
            _ => {}
        }
    }
    tree.recompute();
    (created, updated, deleted, trace)
}

/// Самопроверка USN: базовый скан → создать файл известного размера → применить журнал
/// → проверить прирост → удалить файл → применить журнал → проверить возврат.
#[cfg(windows)]
fn usn_selftest(drive: &str) -> String {
    let mut j = match usn::Journal::open(drive) {
        Some(j) => j,
        None => return "{\"error\": \"usn journal unavailable\"}\n".to_string(),
    };
    let base = j.next_usn;
    let mut reader = match mft::open_volume(drive) {
        Some(r) => r,
        None => return "{\"error\": \"volume not readable\"}\n".to_string(),
    };
    let (mut tree, _sum) = match mft::scan(drive) {
        Some(v) => v,
        None => return "{\"error\": \"mft scan failed\"}\n".to_string(),
    };
    let t0 = tree.size(tree.root);

    let root = drive.trim_end_matches('\\').to_string();
    let dir = format!("{root}\\smt-usn-probe");
    let file = format!("{dir}\\probe.bin");
    let payload = vec![0x5Au8; 1_234_567];
    let made = std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&file, &payload).is_ok();

    let (next1, ch1) = j.read_since(base);
    // диагностика: видит ли refresh() записи probe.bin и каталога
    let probe_frn = ch1.iter().find(|c| c.name == "probe.bin").map(|c| c.frn & FRN_MASK);
    let dir_frn = ch1
        .iter()
        .find(|c| c.name == "smt-usn-probe")
        .map(|c| c.frn & FRN_MASK);
    let probe_refresh = match (probe_frn, dir_frn) {
        (Some(a), Some(b)) => {
            let info = mft::refresh(&mut reader, &[a, b]);
            let pf = info.get(&a);
            let df = info.get(&b);
            format!(
                "{{\"probe_frn\":{},\"dir_frn\":{},\"probe_found\":{},\"probe_size\":{},\"probe_parent\":{},\"dir_found\":{},\"dir_size\":{}}}",
                a,
                b,
                pf.is_some(),
                pf.map(|f| f.size).unwrap_or(0),
                pf.map(|f| f.parent & FRN_MASK).unwrap_or(0),
                df.is_some(),
                df.map(|f| f.size).unwrap_or(0)
            )
        }
        _ => "{\"probe_frn\":0}".to_string(),
    };
    let (c1, u1, d1, tr1) = apply_changes(&mut tree, &ch1, Some(&mut reader));
    let probe_seen = ch1.iter().any(|c| c.name == "probe.bin");
    let found_after_create = tree
        .nodes
        .iter()
        .any(|n| n.alive && n.name == "probe.bin" && n.own_size == 1_234_567);
    let t1 = tree.size(tree.root);
    let probe_parent_bytes = tree
        .nodes
        .iter()
        .find(|n| n.name == "smt-usn-probe" && n.is_dir && n.alive)
        .map(|n| n.size)
        .unwrap_or(0);
    let diag: Vec<String> = tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.name.contains("probe") || n.name.contains("smt-usn"))
        .take(6)
        .map(|(i, n)| {
            format!(
                "{{\"i\":{},\"name\":\"{}\",\"alive\":{},\"own\":{},\"size\":{},\"frn\":{},\"parent_name\":\"{}\"}}",
                i,
                esc(&n.name),
                n.alive,
                n.own_size,
                n.size,
                n.frn,
                esc(&tree.nodes[n.parent].name)
            )
        })
        .collect();

    let removed = std::fs::remove_file(&file).is_ok();
    let _ = std::fs::remove_dir(&dir);
    let (next2, ch2) = j.read_since(next1);
    let (c2, u2, d2, tr2) = apply_changes(&mut tree, &ch2, Some(&mut reader));
    let gone_after_delete = !tree.nodes.iter().any(|n| n.alive && n.name == "probe.bin");
    let t2 = tree.size(tree.root);

    let ok = made && removed && probe_seen && found_after_create && gone_after_delete;
    format!(
        "{{\n  \"ok\": {},\n  \"base_usn\": {},\n  \"probe_record_seen\": {},\n  \"found_after_create\": {},\n  \"gone_after_delete\": {},\n  \"records_create_pass\": {},\n  \"records_delete_pass\": {},\n  \"apply_create\": {{\"added\": {}, \"updated\": {}, \"deleted\": {}}},\n  \"apply_delete\": {{\"added\": {}, \"updated\": {}, \"deleted\": {}}},\n  \"bytes_before\": {},\n  \"bytes_after_create\": {},\n  \"bytes_after_delete\": {},\n  \"probe_parent_bytes\": {},\n  \"probe_nodes\": [{}],\n  \"probe_refresh\": {},\n  \"trace\": [{}]\n}}\n",
        ok,
        base,
        probe_seen,
        found_after_create,
        gone_after_delete,
        ch1.len(),
        ch2.len(),
        c1,
        u1,
        d1,
        c2,
        u2,
        d2,
        t0,
        t1,
        t2,
        probe_parent_bytes,
        diag.join(", "),
        probe_refresh,
        tr1.iter()
            .chain(tr2.iter())
            .map(|t| format!("\"{}\"", esc(t)))
            .collect::<Vec<_>>()
            .join(", ")
    )
}


/// Полный путь к узлу: корень тома + сегменты родителей.
fn node_path(tree: &Tree, id: usize, root_path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut cur = id;
    while cur != tree.root && parts.len() < 512 {
        parts.push(tree.nodes[cur].name.as_str());
        let p = tree.nodes[cur].parent;
        if p == cur {
            break;
        }
        cur = p;
    }
    parts.reverse();
    let root_name = tree.nodes[tree.root].name.clone();
    let mut base = if root_name.ends_with('\\') || root_name.ends_with(':') {
        root_name.trim_end_matches('\\').to_string()
    } else {
        root_path.trim_end_matches('\\').to_string()
    };
    for part in parts {
        if base.ends_with(':') {
            base.push('\\');
        } else {
            base.push('\\');
        }
        base.push_str(part);
    }
    if base.len() == 2 && base.ends_with(':') {
        base.push('\\');
    }
    base
}

/// Открыть проводник с выделением объекта.
#[cfg(windows)]
fn reveal_in_explorer(path: &str) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
}


/// Ключ сортировки по расширению: папки идут первыми, файлы — по расширению.
fn ext_of(name: &str, is_dir: bool) -> String {
    if is_dir {
        return "\u{0}dir".to_string();
    }
    match name.rsplit_once('.') {
        Some((_, e)) if !e.is_empty() && e.len() <= 12 && !e.contains(' ') => e.to_ascii_lowercase(),
        _ => "яяя".to_string(),
    }
}
