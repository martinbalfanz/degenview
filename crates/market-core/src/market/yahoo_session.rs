//! Standard US equity trading windows for Yahoo history and quotes.

use super::session::{close_ms, is_weekday, local_day, local_instant, open_ms};
use crate::{DataSource, Timeframe};
use std::ops::Range;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Session {
    Pre,
    Regular,
    Post,
}

impl Session {
    fn window(self, day: i64) -> Range<i64> {
        match self {
            Self::Pre => local_instant(day, 4 * HOUR_MS)..open_ms(day),
            Self::Regular => open_ms(day)..close_ms(day),
            Self::Post => close_ms(day)..local_instant(day, 20 * HOUR_MS),
        }
    }
}

/// Only the exact 1h US equity and ETF series uses native session-anchored bars.
pub fn native_hourly(source: DataSource, symbol: &str, timeframe: Timeframe) -> bool {
    timeframe == Timeframe::HOUR_1 && source.yahoo_stream_symbol(symbol)
}

/// Standard New York weekday hours. Holidays and early closes require venue metadata.
pub fn session_at(timestamp_ms: i64) -> Option<Session> {
    let day = local_day(timestamp_ms);
    if !is_weekday(day) {
        return None;
    }
    [Session::Pre, Session::Regular, Session::Post]
        .into_iter()
        .find(|session| session.window(day).contains(&timestamp_ms))
}

/// Premarket and after-hours intersections, as fractions of one intraday bar.
pub fn extended_spans(start: i64, end: i64) -> impl Iterator<Item = (Session, f32, f32)> {
    let valid = end > start && end.saturating_sub(start) <= DAY_MS;
    let first = local_day(start);
    let last = local_day(end.saturating_sub(1));
    (first..=last)
        .filter(move |day| valid && is_weekday(*day))
        .flat_map(move |day| {
            [Session::Pre, Session::Post]
                .into_iter()
                .filter_map(move |session| {
                    let window = session.window(day);
                    let left = start.max(window.start);
                    let right = end.min(window.end);
                    if left >= right {
                        return None;
                    }
                    let duration = (end - start) as f64;
                    Some((
                        session,
                        ((left - start) as f64 / duration) as f32,
                        ((right - start) as f64 / duration) as f32,
                    ))
                })
        })
}

/// Protobuf enum zero is PRE and can be omitted in proto3. Only accept
/// an omitted/zero field in the expected premarket window, never infer a
/// regular or postmarket session from a missing enum.
pub fn admits_wire_session(value: Option<u64>, timestamp_ms: i64, extended: bool) -> bool {
    matches!(
        (value, session_at(timestamp_ms)),
        (Some(1), Some(Session::Regular))
    ) || (extended
        && matches!(
            (value, session_at(timestamp_ms)),
            (None | Some(0), Some(Session::Pre)) | (Some(2), Some(Session::Post))
        ))
}
