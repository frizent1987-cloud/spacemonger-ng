//! Платформенные мелочи: список дисков и свободное место (Windows).

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn drives() -> Vec<String> {
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for i in 0..26u32 {
            if mask & (1 << i) != 0 {
                let letter = (b'A' + i as u8) as char;
                out.push(format!("{letter}:\\"));
            }
        }
        out
    }

    pub fn free_space(path: &str) -> Option<u64> {
        let w = wide(path);
        let mut free: u64 = 0;
        let mut total: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                w.as_ptr(),
                &mut free as *mut u64,
                &mut total as *mut u64,
                &mut total_free as *mut u64,
            )
        };
        if ok != 0 {
            Some(free)
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
mod win {
    pub fn drives() -> Vec<String> {
        vec!["/".to_string()]
    }
    pub fn free_space(_path: &str) -> Option<u64> {
        None
    }
}

pub use win::{drives, free_space};
