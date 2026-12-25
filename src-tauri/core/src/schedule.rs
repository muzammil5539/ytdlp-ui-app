use chrono::{DateTime, Duration, Local, NaiveDateTime, NaiveTime, TimeZone};

/// The next firing as a Unix timestamp. `once` uses `at` as given, even if it is past.
pub fn next_run(kind: &str, at: &str, every_min: i64, now: DateTime<Local>) -> Result<f64, String> {
    match kind {
        "every" => {
            if every_min < 1 {
                return Err("Repeat interval must be at least 1 minute".into());
            }
            Ok((now + Duration::minutes(every_min)).timestamp() as f64)
        }
        "daily" => {
            let t = NaiveTime::parse_from_str(at, "%H:%M").map_err(|_| format!("'{at}' is not a time (HH:MM)"))?;
            let today = local(now.date_naive().and_time(t))?;
            let next = if today > now { today } else { local((now.date_naive() + Duration::days(1)).and_time(t))? };
            Ok(next.timestamp() as f64)
        }
        "once" => {
            let t = NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M").map_err(|_| format!("'{at}' is not a date and time"))?;
            Ok(local(t)?.timestamp() as f64)
        }
        other => Err(format!("Unknown repeat kind '{other}'")),
    }
}

/// A wall-clock time skipped by a daylight-saving jump fires an hour later.
fn local(t: NaiveDateTime) -> Result<DateTime<Local>, String> {
    Local
        .from_local_datetime(&t)
        .earliest()
        .or_else(|| Local.from_local_datetime(&(t + Duration::hours(1))).earliest())
        .ok_or_else(|| "That local time does not exist".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(d: u32, h: u32, m: u32, mo: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, mo, d, h, m, 0).unwrap()
    }

    #[test]
    fn next_run_matches_the_python_app() {
        let now = at(3, 10, 0, 11);
        for (kind, time, every, expected) in [
            ("every", "", 30, at(3, 10, 30, 11)),
            ("every", "", 360, at(3, 16, 0, 11)),
            ("daily", "09:00", 0, at(4, 9, 0, 11)),
            ("daily", "23:15", 0, at(3, 23, 15, 11)),
            ("daily", "10:00", 0, at(4, 10, 0, 11)), // exactly now counts as passed
            ("once", "2026-12-01T08:00", 0, at(1, 8, 0, 12)),
        ] {
            assert_eq!(next_run(kind, time, every, now).unwrap(), expected.timestamp() as f64, "{kind} {time}");
        }
    }

    #[test]
    fn schedules_that_could_not_work_are_refused() {
        let now = Local::now();
        for (kind, time, every) in [("every", "", 0), ("every", "", -5), ("daily", "25:00", 0), ("daily", "", 0), ("once", "whenever", 0), ("hourly", "", 0)] {
            assert!(next_run(kind, time, every, now).is_err(), "{kind} {time} {every}");
        }
    }
}
