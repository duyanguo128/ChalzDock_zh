pub mod alarm;
pub mod audio;
pub mod awake;
// Builder 2 wires these backend APIs into the application.
#[allow(dead_code)]
pub mod brightness;
pub mod desktop;
pub mod everything;
pub mod folder_player;
pub mod light_player;
pub mod lunar;
pub mod converter;
pub mod media;
pub mod memo;
pub mod monitors;
pub mod notifications;
pub mod ocr;
pub mod print_queue;
pub mod power;
pub mod qr_transfer;
pub mod quick_controls;
pub mod run_dialog;
pub mod screentime;
pub mod shelf;
pub mod stats;
pub mod stock;
pub mod storage;
#[allow(dead_code)]
pub mod updater;
pub mod weather;

// Shared local civil calendar for Screen Time and CLI log analytics.
// Day numbers use the FILETIME epoch (1601-01-01, a Monday). They represent
// calendar dates, so stepping by a day works across DST transitions.
pub(crate) mod calendar {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::{
            SystemInformation::GetLocalTime,
            Time::{FileTimeToSystemTime, SystemTimeToFileTime},
        },
    };

    pub const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const DAY_TICKS: u64 = 864_000_000_000;

    pub fn day(st: &SYSTEMTIME) -> Option<i32> {
        let mut ft = FILETIME::default();
        unsafe { SystemTimeToFileTime(st, &mut ft) }.ok()?;
        let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
        Some((ticks / DAY_TICKS) as i32)
    }

    pub fn date(day: i32) -> SYSTEMTIME {
        let ticks = day as u64 * DAY_TICKS;
        let ft = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut st = SYSTEMTIME::default();
        unsafe { FileTimeToSystemTime(&ft, &mut st) }.expect("valid civil day");
        st
    }

    pub fn month(day: i32) -> i32 {
        let st = date(day);
        i32::from(st.wYear) * 12 + i32::from(st.wMonth) - 1
    }

    pub fn month_start(month: i32) -> i32 {
        day(&SYSTEMTIME {
            wYear: (month / 12) as u16,
            wMonth: (month % 12 + 1) as u16,
            wDay: 1,
            ..Default::default()
        })
        .expect("valid calendar month")
    }

    pub fn now() -> (i32, u16) {
        let st = unsafe { GetLocalTime() };
        (day(&st).expect("local date"), st.wHour * 60 + st.wMinute)
    }
}
