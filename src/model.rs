//! Сканер файловой системы: параллельный обход, арена узлов, статистика.

use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Default)]
pub struct Stats {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub errors: AtomicU64,
    pub current: Mutex<String>,
}

impl Stats {
    pub fn snapshot(&self) -> StatsSnap {
        StatsSnap {
            files: self.files.load(Ordering::Relaxed),
            dirs: self.dirs.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
            current: self.current.lock().map(|s| s.clone()).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Default)]
pub struct StatsSnap {
    pub files: u64,
    pub dirs: u64,
    pub errors: u64,
    pub current: String,
}

/// Узел арены. Дети — индексы в том же векторе.
pub struct Node {
    pub name: String,
    /// Размер собственных данных (файла); у папок — 0.
    pub own_size: u64,
    /// Агрегированный размер (собственный + дети), пересчитывается `Tree::recompute`.
    pub size: u64,
    pub parent: usize,
    pub children: Vec<usize>,
    pub is_dir: bool,
    pub files_below: u64,
    /// Номер записи MFT (для USN-обновлений); 0 у скан-движка на каталогах.
    pub frn: u64,
    pub alive: bool,
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub root: usize,
}

impl Tree {
    pub fn name(&self, i: usize) -> &str {
        &self.nodes[i].name
    }
    pub fn size(&self, i: usize) -> u64 {
        self.nodes[i].size
    }
    /// Пересчёт агрегатов: reverse-preorder гарантирует, что дети посчитаны раньше родителя.
    pub fn recompute(&mut self) {
        let n = self.nodes.len();
        if n == 0 {
            return;
        }
        // пересобрать ссылки: после USN-правок (перемещения, переиспользование записей)
        // списки детей могли разойтись с полем parent
        for i in 0..n {
            self.nodes[i].children.clear();
        }
        for i in 0..n {
            let p = self.nodes[i].parent;
            if p != i && p < n {
                self.nodes[p].children.push(i);
            }
        }

        let mut order = Vec::with_capacity(n);
        let mut stack = vec![self.root];
        while let Some(i) = stack.pop() {
            order.push(i);
            for c in &self.nodes[i].children {
                stack.push(*c);
            }
        }
        let mut sizes = vec![0u64; n];
        let mut files = vec![0u64; n];
        for i in order.into_iter().rev() {
            if !self.nodes[i].alive {
                continue;
            }
            let mut s = self.nodes[i].own_size;
            let mut f = if self.nodes[i].is_dir { 0 } else { 1 };
            for c in &self.nodes[i].children {
                s += sizes[*c];
                f += files[*c];
            }
            sizes[i] = s;
            files[i] = f;
        }
        for i in 0..n {
            self.nodes[i].size = sizes[i];
            self.nodes[i].files_below = files[i];
        }
    }

    /// Путь от корня до узла (для breadcrumb).
    pub fn path_to(&self, mut i: usize) -> Vec<usize> {
        let mut out = vec![i];
        while i != self.root {
            i = self.nodes[i].parent;
            out.push(i);
        }
        out.reverse();
        out
    }
}

struct Raw {
    name: String,
    size: u64,
    is_dir: bool,
    files_below: u64,
    children: Vec<Raw>,
}

fn scan_dir(path: &Path, stats: &Stats, cancel: &AtomicBool) -> Raw {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());

    if cancel.load(Ordering::Relaxed) {
        return Raw { name, size: 0, is_dir: true, files_below: 0, children: Vec::new() };
    }

    stats.dirs.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut cur) = stats.current.lock() {
        *cur = path.to_string_lossy().to_string();
    }

    let rd = match std::fs::read_dir(path) {
        Ok(rd) => rd,
        Err(_) => {
            stats.errors.fetch_add(1, Ordering::Relaxed);
            return Raw { name, size: 0, is_dir: true, files_below: 0, children: Vec::new() };
        }
    };

    let entries: Vec<std::fs::DirEntry> = rd.filter_map(|e| e.ok()).collect();

    let handle = |e: &std::fs::DirEntry| -> Raw {
        let p: PathBuf = e.path();
        let fname = e.file_name().to_string_lossy().to_string();
        // symlink / junction / reparse point не разворачиваем: защита от циклов
        match e.file_type() {
            Ok(ft) if ft.is_symlink() => Raw { name: fname, size: 0, is_dir: false, files_below: 0, children: Vec::new() },
            Ok(ft) if ft.is_dir() => scan_dir(&p, stats, cancel),
            _ => match e.metadata() {
                Ok(m) => {
                    stats.files.fetch_add(1, Ordering::Relaxed);
                    Raw { name: fname, size: m.len(), is_dir: false, files_below: 1, children: Vec::new() }
                }
                Err(_) => {
                    stats.errors.fetch_add(1, Ordering::Relaxed);
                    Raw { name: fname, size: 0, is_dir: false, files_below: 0, children: Vec::new() }
                }
            },
        }
    };

    let children: Vec<Raw> = if entries.len() >= 8 {
        entries.par_iter().map(handle).collect()
    } else {
        entries.iter().map(handle).collect()
    };

    let size = children.iter().map(|c| c.size).sum();
    let files_below = children.iter().map(|c| c.files_below).sum();
    Raw { name, size, is_dir: true, files_below, children }
}

fn flatten(raw: Raw, parent: usize, nodes: &mut Vec<Node>) -> usize {
    let id = nodes.len();
    let mut kids = Vec::with_capacity(raw.children.len());
    nodes.push(Node {
        name: raw.name,
        own_size: if raw.is_dir { 0 } else { raw.size },
        size: raw.size,
        parent,
        children: Vec::new(),
        is_dir: raw.is_dir,
        files_below: raw.files_below,
        frn: 0,
        alive: true,
    });
    for c in raw.children {
        kids.push(flatten(c, id, nodes));
    }
    // крупные дети первыми — treemap рисует их первыми
    kids.sort_by(|a, b| nodes[*b].size.cmp(&nodes[*a].size));
    nodes[id].children = kids;
    id
}

pub fn scan(root: &Path, stats: &Stats, cancel: &AtomicBool) -> Tree {
    let raw = scan_dir(root, stats, cancel);
    let mut nodes = Vec::with_capacity(1024);
    let root_id = flatten(raw, 0, &mut nodes);
    nodes[root_id].parent = root_id;
    Tree { nodes, root: root_id }
}
