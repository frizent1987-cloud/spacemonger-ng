//! USN-журнал: инкрементальные изменения тома NTFS.

use std::fs::File;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::System::Ioctl::{FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL};
use windows_sys::Win32::System::IO::DeviceIoControl;

pub const REASON_DELETE: u32 = 0x0000_0200;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct UsnJournalData {
    id: u64,
    first: i64,
    next: i64,
    lowest: i64,
    max: i64,
    max_size: u64,
    alloc_delta: u64,
}

#[repr(C)]
struct ReadUsn {
    start: i64,
    reason_mask: u32,
    return_only_on_close: u32,
    timeout: u64,
    bytes_to_wait: u64,
    journal_id: u64,
}

pub struct Change {
    pub frn: u64,
    pub parent: u64,
    pub reason: u32,
    pub name: String,
}

impl Change {
    pub fn deleted(&self) -> bool {
        self.reason & REASON_DELETE != 0
    }
}

pub struct Journal {
    file: File,
    pub id: u64,
    pub next_usn: i64,
    pub first_usn: i64,
}

impl Journal {
    pub fn open(drive: &str) -> Option<Journal> {
        let file = crate::mft::open_volume_file(drive)?;
        let mut data = UsnJournalData::default();
        let mut ret: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle() as _,
                FSCTL_QUERY_USN_JOURNAL,
                std::ptr::null(),
                0,
                &mut data as *mut _ as *mut core::ffi::c_void,
                std::mem::size_of::<UsnJournalData>() as u32,
                &mut ret,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return None;
        }
        Some(Journal {
            file,
            id: data.id,
            next_usn: data.next,
            first_usn: data.first,
        })
    }

    /// Все изменения после `start`. Возвращает (следующий USN, записи).
    pub fn read_since(&self, start: i64) -> (i64, Vec<Change>) {
        let mut out: Vec<Change> = Vec::new();
        let mut from = start.max(self.first_usn);
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let input = ReadUsn {
                start: from,
                reason_mask: u32::MAX,
                return_only_on_close: 0,
                timeout: 0,
                bytes_to_wait: 0,
                journal_id: self.id,
            };
            let mut ret: u32 = 0;
            let ok = unsafe {
                DeviceIoControl(
                    self.file.as_raw_handle() as _,
                    FSCTL_READ_USN_JOURNAL,
                    &input as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<ReadUsn>() as u32,
                    buf.as_mut_ptr() as *mut core::ffi::c_void,
                    buf.len() as u32,
                    &mut ret,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || (ret as usize) < 8 {
                return (from, out);
            }
            let used = ret as usize;
            let next = i64::from_le_bytes(match buf[0..8].try_into() {
                Ok(b) => b,
                Err(_) => return (from, out),
            });
            let mut off = 8usize;
            while off + 60 <= used {
                let len = match buf[off..off + 4].try_into() {
                    Ok(b) => u32::from_le_bytes(b) as usize,
                    Err(_) => break,
                };
                if len < 60 || off + len > used {
                    break;
                }
                let major = u16::from_le_bytes([buf[off + 4], buf[off + 5]]);
                if major == 2 {
                    let frn = u64::from_le_bytes(buf[off + 8..off + 16].try_into().unwrap_or([0; 8]));
                    let parent =
                        u64::from_le_bytes(buf[off + 16..off + 24].try_into().unwrap_or([0; 8]));
                    let reason =
                        u32::from_le_bytes(buf[off + 40..off + 44].try_into().unwrap_or([0; 4]));
                    // FileNameLength — в байтах, не в символах
                    let nlen = u16::from_le_bytes([buf[off + 56], buf[off + 57]]) as usize;
                    let noff = u16::from_le_bytes([buf[off + 58], buf[off + 59]]) as usize;
                    if nlen >= 2 && off + noff + nlen <= used {
                        let units: Vec<u16> = (0..nlen / 2)
                            .map(|i| {
                                u16::from_le_bytes([buf[off + noff + i * 2], buf[off + noff + i * 2 + 1]])
                            })
                            .collect();
                        out.push(Change {
                            frn,
                            parent,
                            reason,
                            name: String::from_utf16_lossy(&units),
                        });
                    }
                }
                off += len;
            }
            if next <= from {
                return (from, out);
            }
            from = next;
            if out.len() > 20_000 {
                return (from, out);
            }
        }
    }
}
