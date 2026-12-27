//! Прямое чтение $MFT NTFS: перечисление всех записей за один последовательный проход.
//! Работает только для корня тома и только с правами администратора.

use crate::model::{Node, Tree};
use ntfs::Ntfs;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

const BLOCK: usize = 1 << 20; // 1 МиБ, кратно сектору

/// Чтение с сырого тома: ReadFile требует выравнивания по сектору,
/// поэтому читаем блоками по 1 МиБ и отдаём байты из кэша.
pub struct VolumeReader {
    f: File,
    buf: Vec<u8>,
    base: u64,
    pos: u64,
    len: usize,
}

impl VolumeReader {
    fn new(f: File) -> Self {
        Self { f, buf: vec![0u8; BLOCK], base: 0, pos: 0, len: 0 }
    }

    fn fill(&mut self, at: u64) -> io::Result<()> {
        if self.len > 0 && at >= self.base && at < self.base + self.len as u64 {
            return Ok(());
        }
        let aligned = at - at % 4096;
        self.f.seek(SeekFrom::Start(aligned))?;
        let n = self.f.read(&mut self.buf)?;
        self.base = aligned;
        self.len = n;
        Ok(())
    }
}

impl Read for VolumeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        self.fill(self.pos)?;
        if self.len == 0 {
            return Ok(0);
        }
        let start = (self.pos - self.base) as usize;
        if start >= self.len {
            return Ok(0);
        }
        let n = (self.len - start).min(out.len());
        out[..n].copy_from_slice(&self.buf[start..start + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for VolumeReader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let new = match from {
            SeekFrom::Start(o) => o as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(_) => return Err(io::Error::new(io::ErrorKind::Unsupported, "volume has no end")),
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "negative seek"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}
use std::os::windows::io::FromRawHandle;

pub struct MftSummary {
    pub records: u64,
    pub used: u64,
    pub orphans: u64,
    pub bytes: u64,
}

pub fn open_volume(drive: &str) -> Option<VolumeReader> {
    Some(VolumeReader::new(open_volume_file(drive)?))
}

pub fn open_volume_file(drive: &str) -> Option<File> {
    use windows_sys::Win32::Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let d = drive.trim_end_matches('\\');
    let path: Vec<u16> = format!("\\\\.\\{d}\0").encode_utf16().collect();
    let h = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        return None;
    }
    Some(unsafe { File::from_raw_handle(h as _) })
}

struct Rec {
    name: String,
    parent: u64,
    is_dir: bool,
    size: u64,
}

fn parse_record(buf: &[u8]) -> Option<Rec> {
    if buf.len() < 48 || &buf[0..4] != b"FILE" {
        return None;
    }
    let flags = u16::from_le_bytes([buf[0x16], buf[0x17]]);
    if flags & 0x0001 == 0 {
        return None; // запись удалена
    }
    let is_dir = flags & 0x0002 != 0;
    let mut off = u16::from_le_bytes([buf[0x14], buf[0x15]]) as usize;
    let mut best: Option<(String, u64, u8)> = None;
    let mut size = 0u64;

    while off + 8 <= buf.len() {
        let ty = u32::from_le_bytes(buf[off..off + 4].try_into().ok()?);
        if ty == 0xFFFF_FFFF {
            break;
        }
        let len = u32::from_le_bytes(buf[off + 4..off + 8].try_into().ok()?) as usize;
        if len < 8 || off + len > buf.len() {
            break;
        }
        let non_res = buf[off + 8] != 0;
        let att_name_len = buf[off + 9] as usize;

        if ty == 0x30 {
            // $FILE_NAME
            let vlen = u32::from_le_bytes(buf[off + 16..off + 20].try_into().ok()?) as usize;
            let voff = u16::from_le_bytes([buf[off + 20], buf[off + 21]]) as usize;
            let v = off + voff;
            if vlen >= 66 && v + vlen <= buf.len() {
                let parent =
                    u64::from_le_bytes(buf[v..v + 8].try_into().ok()?) & 0x0000_FFFF_FFFF_FFFF;
                let nlen = buf[v + 64] as usize;
                let ns = buf[v + 65];
                let fsize = u64::from_le_bytes(buf[v + 48..v + 56].try_into().ok()?);
                if size == 0 && fsize <= (1u64 << 47) {
                    size = fsize;
                }
                if v + 66 + nlen * 2 <= buf.len() {
                    let units: Vec<u16> = (0..nlen)
                        .map(|i| u16::from_le_bytes([buf[v + 66 + i * 2], buf[v + 67 + i * 2]]))
                        .collect();
                    let name = String::from_utf16_lossy(&units);
                    let better = match &best {
                        None => true,
                        Some((_, _, old_ns)) => *old_ns == 2 && ns != 2,
                    };
                    if better {
                        best = Some((name, parent, ns));
                    }
                }
            }
        } else if ty == 0x80 && non_res && att_name_len == 0 && off + 64 <= buf.len() {
            // реальный размер — только из первой экстенты (lowest VCN == 0)
            let vcn = u64::from_le_bytes(buf[off + 16..off + 24].try_into().ok()?);
            let d = u64::from_le_bytes(buf[off + 48..off + 56].try_into().ok()?);
            if vcn == 0 && d <= (1u64 << 47) {
                size = d;
            }
        }
        off += len;
    }

    let (name, parent, _) = best?;
    Some(Rec {
        name,
        parent,
        is_dir,
        size,
    })
}

/// Быстрый скан тома через $MFT. `None`, если том не открылся (нет прав / не NTFS).
pub fn scan(drive: &str) -> Option<(Tree, MftSummary)> {
    let mut file = open_volume(drive)?;
    let (recs, used) = read_records(&mut file)?;
    let n = recs.len();
    if n == 0 {
        return None;
    }

    // индексы = номера записей MFT
    let mut children: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (i, r) in recs.iter().enumerate() {
        if let Some(r) = r {
            let p = r.parent as usize;
            if p < n && p != i {
                children[p].push(i as u32);
            }
        }
    }
    // корень — запись 5 ($Root), иначе любая самоссылающаяся
    let root = if recs.get(5).map(|r| r.is_some()).unwrap_or(false) {
        5usize
    } else {
        (0..n).find(|i| {
            recs[*i]
                .as_ref()
                .map(|r| r.parent as usize == *i)
                .unwrap_or(false)
        })?
    };

    // пост-обход: размеры и число файлов
    let mut sizes = vec![0u64; n];
    let mut files = vec![0u64; n];
    let mut stack: Vec<(usize, bool)> = vec![(root, false)];
    while let Some((i, done)) = stack.pop() {
        if done {
            let mut s = 0u64;
            let mut f = 0u64;
            for c in &children[i] {
                s += sizes[*c as usize];
                f += files[*c as usize];
            }
            if let Some(r) = &recs[i] {
                if !r.is_dir {
                    s += r.size;
                    f += 1;
                }
            }
            sizes[i] = s;
            files[i] = f;
        } else {
            stack.push((i, true));
            for c in &children[i] {
                stack.push((*c as usize, false));
            }
        }
    }

    // арена для UI
    let mut nodes: Vec<Node> = Vec::with_capacity(n);
    let mut seen = vec![false; n];
    let mut stack: Vec<(usize, u32)> = vec![(root, u32::MAX)];
    while let Some((rec_idx, parent)) = stack.pop() {
        if seen[rec_idx] {
            continue;
        }
        seen[rec_idx] = true;
        let r = recs[rec_idx].as_ref()?;
        let id = nodes.len() as u32;
        nodes.push(Node {
            name: if rec_idx == root {
                drive.to_string()
            } else {
                r.name.clone()
            },
            own_size: if r.is_dir { 0 } else { r.size },
            frn: rec_idx as u64,
            alive: true,
            size: sizes[rec_idx],
            parent: if parent == u32::MAX { id as usize } else { parent as usize },
            children: Vec::with_capacity(children[rec_idx].len()),
            is_dir: r.is_dir,
            files_below: files[rec_idx],
        });
        if parent != u32::MAX {
            nodes[parent as usize].children.push(id as usize);
        }
        for c in children[rec_idx].iter().rev() {
            stack.push((*c as usize, id));
        }
    }

    for i in 0..nodes.len() {
        let mut ch = std::mem::take(&mut nodes[i].children);
        ch.sort_by(|a, b| nodes[*b].size.cmp(&nodes[*a].size));
        ch.dedup();
        nodes[i].children = ch;
    }

    let orphans = (0..n)
        .filter(|i| recs[*i].is_some() && !seen[*i] && *i != root)
        .count() as u64;

    let summary = MftSummary {
        records: n as u64,
        used,
        orphans,
        bytes: sizes[root],
    };
    Some((Tree { nodes, root: 0 }, summary))
}

fn read_records(file: &mut VolumeReader) -> Option<(Vec<Option<Rec>>, u64)> {
    let ntfs = Ntfs::new(file).ok()?;
    let rec_size = ntfs.file_record_size() as usize;
    if rec_size < 64 || rec_size > 65536 {
        return None;
    }
    let mft = ntfs.file(file, 0).ok()?;
    let item = mft.data(file, "")?.ok()?;
    let attr = item.to_attribute().ok()?;
    let value = attr.value(file).ok()?;
    let total = value.len();
    let mut reader = value.attach(file);

    let mut recs: Vec<Option<Rec>> = Vec::with_capacity((total / rec_size as u64) as usize + 8);
    let mut buf = vec![0u8; rec_size];
    let mut used = 0u64;
    loop {
        if reader.read_exact(&mut buf).is_err() {
            break;
        }
        let rec = parse_record(&buf);
        if rec.is_some() {
            used += 1;
        }
        recs.push(rec);
    }
    Some((recs, used))
}


/// Свежие данные по конкретным записям MFT (для USN-обновлений).
pub struct FileInfo {
    pub name: String,
    pub parent: u64,
    pub is_dir: bool,
    pub size: u64,
}

pub fn refresh(
    reader: &mut VolumeReader,
    frns: &[u64],
) -> std::collections::HashMap<u64, FileInfo> {
    let mut out = std::collections::HashMap::new();
    let ntfs = match Ntfs::new(reader) {
        Ok(n) => n,
        Err(_) => return out,
    };
    for frn in frns {
        let f = match ntfs.file(reader, *frn) {
            Ok(f) => f,
            Err(_) => continue,
        };
        let is_dir = f.is_directory();
        let mut name = String::new();
        let mut parent = 0u64;
        if let Some(Ok(fname)) = f.name(reader, None, None) {
            name = fname.name().to_string_lossy().to_string();
            parent = fname.parent_directory_reference().file_record_number();
        }
        if name.is_empty() {
            continue;
        }
        let mut size = 0u64;
        if !is_dir {
            if let Some(Ok(item)) = f.data(reader, "") {
                if let Ok(attr) = item.to_attribute() {
                    if let Ok(value) = attr.value(reader) {
                        size = value.len();
                    }
                }
            }
        }
        out.insert(
            *frn,
            FileInfo {
                name,
                parent,
                is_dir,
                size,
            },
        );
    }
    out
}
