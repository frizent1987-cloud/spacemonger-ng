//! Кэш результата скана на диск: бинарный формат без внешних зависимостей.

use crate::model::{Node, Tree};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::PathBuf;

const MAGIC: &[u8; 8] = b"SMNGC001";

pub struct CacheMeta {
    pub drive: String,
    pub journal_id: u64,
    pub base_usn: i64,
    pub nodes: u64,
    pub bytes: u64,
}

pub fn cache_dir() -> PathBuf {
    if let Ok(d) = std::env::var("SMT_CACHE_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("SpaceMongerNG").join("cache")
}

pub fn cache_path(drive: &str) -> PathBuf {
    let drive = drive.trim_end_matches('\\');
    let tag: String = drive
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    cache_dir().join(format!("{tag}.smngc"))
}

pub fn to_bytes(tree: &Tree, drive: &str, journal_id: u64, base_usn: i64) -> Vec<u8> {
    let mut w: Vec<u8> = Vec::with_capacity(64 << 20);
    w.extend_from_slice(MAGIC);
    w.extend_from_slice(&(tree.nodes.len() as u32).to_le_bytes());
    w.extend_from_slice(&(tree.root as u32).to_le_bytes());
    w.extend_from_slice(&journal_id.to_le_bytes());
    w.extend_from_slice(&base_usn.to_le_bytes());
    let name = drive.as_bytes();
    w.extend_from_slice(&(name.len() as u16).to_le_bytes());
    w.extend_from_slice(name);
    for n in &tree.nodes {
        let nb = n.name.as_bytes();
        w.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        w.extend_from_slice(nb);
        w.extend_from_slice(&n.own_size.to_le_bytes());
        w.extend_from_slice(&(n.parent as u32).to_le_bytes());
        w.extend_from_slice(&n.frn.to_le_bytes());
        w.push((n.is_dir as u8) | ((n.alive as u8) << 1));
    }
    w
}

/// Запись готового буфера: временный файл + rename, чтобы обрыв не оставил мусор.
pub fn write_bytes(drive: &str, bytes: &[u8]) -> std::io::Result<u64> {
    let dir = cache_dir();
    std::fs::create_dir_all(&dir)?;
    let path = cache_path(drive);
    let tmp = path.with_extension("tmp");
    {
        let f = File::create(&tmp)?;
        let mut w = BufWriter::with_capacity(8 << 20, f);
        w.write_all(bytes)?;
        w.flush()?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0))
}

pub fn save(tree: &Tree, drive: &str, journal_id: u64, base_usn: i64) -> std::io::Result<u64> {
    let bytes = to_bytes(tree, drive, journal_id, base_usn);
    write_bytes(drive, &bytes)
}

pub fn load(drive: &str) -> Option<(Tree, CacheMeta)> {
    let path = cache_path(drive);
    let f = File::open(path).ok()?;
    let mut r = BufReader::with_capacity(8 << 20, f);
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic).ok()?;
    if &magic != MAGIC {
        return None;
    }
    let mut buf4 = [0u8; 4];
    let mut buf8 = [0u8; 8];
    let mut buf2 = [0u8; 2];

    r.read_exact(&mut buf4).ok()?;
    let count = u32::from_le_bytes(buf4) as usize;
    r.read_exact(&mut buf4).ok()?;
    let root = u32::from_le_bytes(buf4) as usize;
    r.read_exact(&mut buf8).ok()?;
    let journal_id = u64::from_le_bytes(buf8);
    r.read_exact(&mut buf8).ok()?;
    let base_usn = i64::from_le_bytes(buf8);
    r.read_exact(&mut buf2).ok()?;
    let dlen = u16::from_le_bytes(buf2) as usize;
    let mut dbuf = vec![0u8; dlen];
    r.read_exact(&mut dbuf).ok()?;
    let cached_drive = String::from_utf8_lossy(&dbuf).to_string();

    let mut nodes = Vec::with_capacity(count);
    let mut name = String::new();
    let mut nbuf = Vec::with_capacity(256);
    for _ in 0..count {
        r.read_exact(&mut buf2).ok()?;
        let nlen = u16::from_le_bytes(buf2) as usize;
        if nbuf.len() < nlen {
            nbuf.resize(nlen, 0);
        }
        r.read_exact(&mut nbuf[..nlen]).ok()?;
        name.clear();
        name.push_str(&String::from_utf8_lossy(&nbuf[..nlen]));
        r.read_exact(&mut buf8).ok()?;
        let own_size = u64::from_le_bytes(buf8);
        r.read_exact(&mut buf4).ok()?;
        let parent = u32::from_le_bytes(buf4) as usize;
        r.read_exact(&mut buf8).ok()?;
        let frn = u64::from_le_bytes(buf8);
        let mut fb = [0u8; 1];
        r.read_exact(&mut fb).ok()?;
        nodes.push(Node {
            name: name.clone(),
            own_size,
            size: 0,
            parent,
            children: Vec::new(),
            is_dir: fb[0] & 1 != 0,
            files_below: 0,
            frn,
            alive: (fb[0] >> 1) & 1 != 0,
        });
    }
    if nodes.is_empty() || root >= nodes.len() {
        return None;
    }
    let mut tree = Tree { nodes, root };
    tree.recompute();
    let bytes = tree.size(root);
    let nodes_n = tree.nodes.len() as u64;
    Some((
        tree,
        CacheMeta {
            drive: cached_drive,
            journal_id,
            base_usn,
            nodes: nodes_n,
            bytes,
        },
    ))
}
