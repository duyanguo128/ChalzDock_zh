//! Chinese lunisolar (农历) helpers for the calendar popup.
//!
//! Built on `lunar-lite` for solar→lunar conversion, the 24 solar terms (节气)
//! and Chinese month/day names; lunar festivals are mapped locally.

use lunar_lite::{SolarDate, solar_term_on, solar_to_lunar, lunar_month_days};

#[derive(Debug, Clone, Default)]
pub struct LunarLabel {
    /// Short text shown under the solar day number (month name / day name / festival / term).
    pub text: String,
    /// Whether this day is a traditional lunar festival.
    pub festival: bool,
    /// Whether this day is a solar term (节气).
    pub term: bool,
}

/// Main lunar festivals: (lunar month, lunar day, Chinese name).
const FESTIVALS: [(u8, u8, &str); 7] = [
    (1, 1, "春节"),
    (1, 15, "元宵"),
    (5, 5, "端午"),
    (7, 7, "七夕"),
    (8, 15, "中秋"),
    (9, 9, "重阳"),
    (12, 8, "腊八"),
];

/// Compute the short lunar label for a Gregorian date.
///
/// Returns an empty [`LunarLabel`] when the date is out of the supported range.
pub fn label_for(year: i32, month: u32, day: u32) -> LunarLabel {
    let solar = SolarDate {
        year,
        month: month as u8,
        day: day as u8,
    };

    let lunar = match solar_to_lunar(solar) {
        Ok(l) => l,
        Err(_) => return LunarLabel::default(),
    };

    // Lunar festivals take the top priority.
    for (m, d, name) in FESTIVALS {
        if lunar.month == m && lunar.day == d && !lunar.is_leap_month {
            return LunarLabel {
                text: (*name).to_string(),
                festival: true,
                term: false,
            };
        }
    }

    // 除夕：腊月（十二月）的最后一天。
    if lunar.month == 12 {
        if let Ok(days) = lunar_month_days(lunar.year, 12, lunar.is_leap_month) {
            if lunar.day == days {
                return LunarLabel {
                    text: "除夕".to_string(),
                    festival: true,
                    term: false,
                };
            }
        }
    }

    // Solar terms (节气) shown on their exact day.
    if let Ok(Some(term)) = solar_term_on(solar) {
        return LunarLabel {
            text: term.chinese_name().to_string(),
            festival: false,
            term: true,
        };
    }

    // On the first day of a lunar month show the month name (正月/二月…);
    // otherwise show the day name (初二/初三…).
    let text = if lunar.day == 1 {
        lunar.chinese_month_name().to_string()
    } else {
        lunar.chinese_day_name().to_string()
    };

    LunarLabel {
        text,
        festival: false,
        term: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_festivals_and_terms() {
        // 2024-02-10 春节（正月初一）
        assert_eq!(label_for(2024, 2, 10).text, "春节");
        // 2024-06-10 端午（五月初五）
        assert_eq!(label_for(2024, 6, 10).text, "端午");
        // 2024-09-17 中秋（八月十五）
        assert_eq!(label_for(2024, 9, 17).text, "中秋");
        // 2024-12-21 冬至
        let t = label_for(2024, 12, 21);
        assert_eq!(t.text, "冬至");
        assert!(t.term);
        // 2024-02-04 立春
        assert_eq!(label_for(2024, 2, 4).text, "立春");
        // 2025-01-28 除夕（腊月廿九/三十），次日为春节
        assert_eq!(label_for(2025, 1, 28).text, "除夕");
        assert_eq!(label_for(2025, 1, 29).text, "春节");
    }
}
