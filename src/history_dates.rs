//! 本地日历日期解析为半开时间区间；SVN 和缓存使用同一组绝对时间边界。

use time::{format_description::well_known::Rfc3339, Date, Duration, OffsetDateTime, UtcOffset};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DateRange {
    pub start: Option<Date>,
    pub end: Option<Date>,
    start_at: Option<OffsetDateTime>,
    end_before: Option<OffsetDateTime>,
}

impl DateRange {
    pub fn parse(start: &str, end: &str) -> Result<Self, String> {
        Self::parse_with(start, end, |instant| {
            UtcOffset::local_offset_at(instant).ok()
        })
    }

    fn parse_with(
        start: &str,
        end: &str,
        offset_at: impl Fn(OffsetDateTime) -> Option<UtcOffset>,
    ) -> Result<Self, String> {
        let start = parse_date(start)?;
        let end = parse_date(end)?;
        if start.zip(end).is_some_and(|(start, end)| start > end) {
            return Err("开始日期不能晚于结束日期".into());
        }
        let start_at = start
            .map(|day| local_midnight(day, &offset_at))
            .transpose()?;
        let end_before = end
            .map(|day| {
                let next = day.next_day().ok_or("结束日期超出可支持范围")?;
                local_midnight(next, &offset_at)
            })
            .transpose()?;
        Ok(Self {
            start,
            end,
            start_at,
            end_before,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.start.is_none() && self.end.is_none()
    }

    pub fn label(&self) -> String {
        if self.is_empty() {
            return "不限时间".into();
        }
        format!(
            "{} 至 {}",
            self.start
                .map(|day| day.to_string())
                .unwrap_or_else(|| "最早".into()),
            self.end
                .map(|day| day.to_string())
                .unwrap_or_else(|| "至今".into())
        )
    }

    pub fn contains(&self, date: &str) -> bool {
        if self.is_empty() {
            return true;
        }
        OffsetDateTime::parse(date, &Rfc3339).is_ok_and(|date| {
            self.start_at.is_none_or(|start| date >= start)
                && self.end_before.is_none_or(|end| date < end)
        })
    }

    /// SVN 日期修订指向该时刻或之前的版本；下界可能多带一个锚点，缓存匹配会移除它。
    pub fn revision_bounds(&self) -> (String, String) {
        (
            self.end_before
                .map(date_revision)
                .unwrap_or_else(|| "HEAD".into()),
            self.start_at
                .map(date_revision)
                .unwrap_or_else(|| "0".into()),
        )
    }

    pub fn reached_start(&self, date: &str) -> bool {
        self.start_at.is_some_and(|start| {
            OffsetDateTime::parse(date, &Rfc3339).is_ok_and(|date| date < start)
        })
    }

    pub fn cache_key(&self) -> Option<String> {
        (!self.is_empty()).then(|| {
            format!(
                "{}:{}",
                self.start_at
                    .map(|date| date.unix_timestamp_nanos().to_string())
                    .unwrap_or_default(),
                self.end_before
                    .map(|date| date.unix_timestamp_nanos().to_string())
                    .unwrap_or_default()
            )
        })
    }
}

fn parse_date(value: &str) -> Result<Option<Date>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes
            .iter()
            .enumerate()
            .any(|(i, byte)| i != 4 && i != 7 && !byte.is_ascii_digit())
    {
        return Err("日期格式应为 YYYY-MM-DD，例如 2026-12-01".into());
    }
    let invalid = || "日期无效，请检查年、月、日".to_owned();
    let year = value[..4].parse::<i32>().map_err(|_| invalid())?;
    let month = value[5..7].parse::<u8>().map_err(|_| invalid())?;
    let day = value[8..].parse::<u8>().map_err(|_| invalid())?;
    if year == 0 {
        return Err(invalid());
    }
    Date::from_calendar_date(year, month.try_into().map_err(|_| invalid())?, day)
        .map(Some)
        .map_err(|_| invalid())
}

fn local_midnight(
    day: Date,
    offset_at: &impl Fn(OffsetDateTime) -> Option<UtcOffset>,
) -> Result<OffsetDateTime, String> {
    let wall = day.midnight();
    let estimate = wall.assume_utc();
    // 分别解析两端当天的偏移，跨夏令时不能沿用当前时区的固定小时数。
    // 少数地区午夜回拨时取较早的午夜；不存在的午夜明确报错。
    [-2, -1, 0, 1, 2]
        .into_iter()
        .filter_map(|days| offset_at(estimate + Duration::days(days)))
        .filter_map(|offset| {
            let instant = wall.assume_offset(offset);
            (offset_at(instant) == Some(offset)).then_some(instant)
        })
        .min()
        .ok_or_else(|| format!("无法解析 {day} 的本地午夜，请检查系统时区或更换边界日期"))
}

fn date_revision(instant: OffsetDateTime) -> String {
    let utc = (instant - Duration::microseconds(1)).to_offset(UtcOffset::UTC);
    format!(
        "{{{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z}}",
        utc.year(),
        u8::from(utc.month()),
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second(),
        utc.microsecond()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn range(start: &str, end: &str) -> DateRange {
        DateRange::parse_with(start, end, |_| Some(UtcOffset::from_hms(8, 0, 0).unwrap())).unwrap()
    }

    #[test]
    fn dates_include_both_local_days_and_support_open_ends() {
        let dates = range("2026-12-01", "2026-12-02");
        assert!(dates.contains("2026-11-30T16:00:00Z"));
        assert!(dates.contains("2026-12-02T15:59:59.999999Z"));
        assert!(!dates.contains("2026-11-30T15:59:59.999999Z"));
        assert!(!dates.contains("2026-12-02T16:00:00Z"));
        assert!(!dates.contains("invalid"));
        assert!(range("", "2026-12-02").contains("2000-01-01T00:00:00Z"));
        assert!(range("2026-12-01", "").contains("2030-01-01T00:00:00Z"));
        assert_eq!(
            dates.revision_bounds(),
            (
                "{2026-12-02T15:59:59.999999Z}".into(),
                "{2026-11-30T15:59:59.999999Z}".into()
            )
        );
        assert_eq!(range("", "").cache_key(), None);
    }

    #[test]
    fn invalid_calendar_input_is_rejected() {
        for (start, end) in [
            ("2026-02-29", ""),
            ("2026-13-01", ""),
            ("2026-1-01", ""),
            ("0000-01-01", ""),
            ("2026-12-02", "2026-12-01"),
            ("", "9999-12-31"),
        ] {
            assert!(DateRange::parse(start, end).is_err(), "{start} {end}");
        }
        assert!(DateRange::parse("2024-02-29", "2024-02-29").is_ok());
        assert!(DateRange::parse_with("2026-12-01", "", |_| None).is_err());
    }

    #[test]
    fn resolves_each_midnight_offset_across_dst() {
        let transition = OffsetDateTime::parse("2026-03-29T01:00:00Z", &Rfc3339).unwrap();
        let dates = DateRange::parse_with("2026-03-29", "2026-03-29", |instant| {
            UtcOffset::from_hms(if instant < transition { 1 } else { 2 }, 0, 0).ok()
        })
        .unwrap();
        assert_eq!(
            dates.end_before.unwrap() - dates.start_at.unwrap(),
            Duration::hours(23)
        );
    }
}
