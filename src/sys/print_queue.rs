//! 清空 Windows 打印后台队列。
//!
//! 枚举本地与已连接的打印机,逐台列出排队作业并删除。`DeleteJobW` 在
//! windows 0.58 中未封装,这里通过 libloading 从 `winspool.drv` 动态加载;
//! 其余 OpenPrinter / EnumPrinters / EnumJobs / ClosePrinter 用已封装 API。
//!
//! 普通权限可删除自己提交的作业;删除系统或他人提交的作业会被后台拒绝,
//! 这类失败会计入失败数,但不会让整个流程崩溃。

use std::sync::OnceLock;

use libloading::Library;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Printing::{
    ClosePrinter, EnumJobsW, EnumPrintersW, JOB_INFO_1W, OpenPrinterW,
    PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_INFO_1W,
};

type FnDeleteJobW = unsafe extern "system" fn(HANDLE, u32) -> i32;

/// winspool.drv 句柄常驻进程,保证 DeleteJobW 指针始终有效。
static SPOOLER_LIB: OnceLock<Option<Library>> = OnceLock::new();

fn delete_job_w() -> Option<FnDeleteJobW> {
    let lib = SPOOLER_LIB
        .get_or_init(|| unsafe { Library::new("winspool.drv").ok() })
        .as_ref()?;
    Some(unsafe { *lib.get(b"DeleteJobW\0").ok()? })
}

unsafe fn read_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut cursor = p.as_ptr();
    let mut len = 0;
    while !cursor.is_null() && *cursor != 0 {
        len += 1;
        cursor = cursor.add(1);
    }
    let slice = std::slice::from_raw_parts(p.as_ptr(), len);
    String::from_utf16_lossy(slice)
}

/// 枚举打印机名称列表。
fn enumerate_printers() -> Vec<String> {
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let mut needed = 0u32;
    let mut returned = 0u32;
    unsafe {
        if EnumPrintersW(flags, None, 1, None, &mut needed, &mut returned).is_err() {
            return Vec::new();
        }
        if needed == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u8; needed as usize];
        if EnumPrintersW(flags, None, 1, Some(&mut buf), &mut needed, &mut returned).is_err() {
            return Vec::new();
        }
        let count = returned as usize;
        let ptr = buf.as_ptr() as *const PRINTER_INFO_1W;
        (0..count)
            .map(|i| read_pwstr((*ptr.add(i)).pName))
            .filter(|n| !n.is_empty())
            .collect()
    }
}

/// 清空单台打印机的作业,返回 (删除成功数, 失败数)。
fn clear_one(printer_name: &str) -> (u32, u32) {
    let delete_job_w = match delete_job_w() {
        Some(f) => f,
        None => return (0, 1),
    };
    let wide: Vec<u16> = printer_name.encode_utf16().chain([0]).collect();
    let mut hprinter = HANDLE::default();

    unsafe {
        if OpenPrinterW(PCWSTR(wide.as_ptr()), &mut hprinter, None).is_err() {
            return (0, 1);
        }
        let mut needed = 0u32;
        let mut returned = 0u32;
        if EnumJobsW(hprinter, 0, 255, 1, None, &mut needed, &mut returned).is_err() {
            let _ = ClosePrinter(hprinter);
            return (0, 1);
        }
        if needed == 0 {
            let _ = ClosePrinter(hprinter);
            return (0, 0);
        }
        let mut buf = vec![0u8; needed as usize];
        if EnumJobsW(hprinter, 0, 255, 1, Some(&mut buf), &mut needed, &mut returned).is_err()
        {
            let _ = ClosePrinter(hprinter);
            return (0, 1);
        }
        let count = returned as usize;
        let job_ptr = buf.as_ptr() as *const JOB_INFO_1W;

        let mut ok = 0u32;
        let mut failed = 0u32;
        for i in 0..count {
            let job = &*job_ptr.add(i);
            if (delete_job_w)(hprinter, job.JobId) != 0 {
                ok += 1;
            } else {
                failed += 1;
            }
        }
        let _ = ClosePrinter(hprinter);
        (ok, failed)
    }
}

/// 清空所有打印机队列。返回 (成功删除的作业数, 删除失败的作业数)。
pub fn clear_print_queue() -> (u32, u32) {
    let mut ok = 0u32;
    let mut failed = 0u32;
    for name in enumerate_printers() {
        let (o, f) = clear_one(&name);
        ok += o;
        failed += f;
    }
    (ok, failed)
}
