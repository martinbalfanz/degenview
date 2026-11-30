//! Process-wide session policy, loaded from saved settings before market workers start.
//! Session changes publish a new revision so open chart histories cannot mix policies. Extended history
//! is limited to US equity/ETF intraday candles.
use degenview_market_core::{DataSource, Timeframe};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

pub use degenview_market_core::market::yahoo_session::{
    Session, extended_spans, native_hourly, session_at,
};

pub const SETTINGS_KEY: &str = "market.yahoo.extended_hours";
// Low bit is the mode; remaining bits are the revision. One atomic read
// observes both fields, so a worker cannot capture a torn session policy.
static POLICY: OnceLock<AtomicU64> = OnceLock::new();

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub(crate) struct PolicySnapshot {
    pub(crate) extended: bool,
    pub(crate) revision: u64,
}

impl PolicySnapshot {
    fn decode(value: u64) -> Self {
        Self {
            extended: value & 1 != 0,
            revision: value >> 1,
        }
    }

    /// Irrelevant markets have one stable policy, independent of global changes.
    pub(crate) fn effective(self, source: DataSource, symbol: &str, timeframe: Timeframe) -> Self {
        if source.yahoo_stream_symbol(symbol) && timeframe.is_intraday() {
            self
        } else {
            Self::default()
        }
    }
}

fn policy() -> &'static AtomicU64 {
    POLICY.get_or_init(|| AtomicU64::new(u64::from(environment_override().unwrap_or(false))))
}

pub(crate) fn snapshot() -> PolicySnapshot {
    PolicySnapshot::decode(policy().load(Ordering::Acquire))
}

/// Publish one revision only when the effective mode changes.
fn transition(state: &AtomicU64, extended: bool) -> PolicySnapshot {
    let mut old = state.load(Ordering::Acquire);
    loop {
        let current = PolicySnapshot::decode(old);
        if current.extended == extended {
            return current;
        }
        let next = (old & !1).wrapping_add(2) | u64::from(extended);
        match state.compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return PolicySnapshot::decode(next),
            Err(actual) => old = actual,
        }
    }
}

fn environment_override() -> Option<bool> {
    match std::env::var("DEGENVIEW_YAHOO_EXTENDED_HOURS").as_deref() {
        Ok("1") => Some(true),
        Ok("0") => Some(false),
        _ => None,
    }
}

/// Called before market workers and restored charts start.
pub fn initialize(saved: bool) {
    let _ = POLICY.set(AtomicU64::new(u64::from(
        environment_override().unwrap_or(saved),
    )));
}

pub fn extended_enabled() -> bool {
    snapshot().extended
}

/// Applies a persisted preference, respecting the diagnostic startup override.
pub(crate) fn apply_saved(saved: bool) -> PolicySnapshot {
    transition(policy(), environment_override().unwrap_or(saved))
}

pub fn overridden_by_environment() -> bool {
    environment_override().is_some()
}

pub fn extended_candles(source: DataSource, symbol: &str, timeframe: Timeframe) -> bool {
    snapshot().effective(source, symbol, timeframe).extended
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_market_core::market::yahoo_session::admits_wire_session;
    fn at(hour: i64, minute: i64) -> i64 {
        crate::pine::time::calendar::make(2026, 11, 25, hour, minute, 0, 0).unwrap()
    }
    #[test]
    fn yahoo_native_hourly_scope_is_exact_and_source_qualified() {
        assert!(native_hourly(DataSource::Yahoo, "NVDA", Timeframe::HOUR_1));
        assert!(native_hourly(DataSource::Yahoo, "SPY", Timeframe::HOUR_1));
        for symbol in ["SAP.DE", "^GSPC", "ES=F", "EURUSD=X"] {
            assert!(!native_hourly(DataSource::Yahoo, symbol, Timeframe::HOUR_1));
        }
        assert!(!native_hourly(
            DataSource::Alpaca,
            "NVDA",
            Timeframe::HOUR_1
        ));
        assert!(!native_hourly(
            DataSource::Yahoo,
            "NVDA",
            Timeframe::parse("2h").unwrap()
        ));
    }

    #[test]
    fn yahoo_session_revision_detects_round_trips_and_ignores_noops() {
        let state = AtomicU64::new(0);
        assert_eq!(transition(&state, false), PolicySnapshot::default());
        let extended = transition(&state, true);
        assert_eq!(
            extended,
            PolicySnapshot {
                extended: true,
                revision: 1
            }
        );
        assert_eq!(transition(&state, true), extended);
        let regular = transition(&state, false);
        assert_eq!(
            regular,
            PolicySnapshot {
                extended: false,
                revision: 2
            }
        );
        assert_eq!(
            PolicySnapshot::decode(state.load(Ordering::Acquire)),
            regular
        );
        assert_eq!(
            regular.effective(DataSource::Yahoo, "NVDA", Timeframe::HOUR_1),
            regular
        );
        assert_eq!(
            regular.effective(DataSource::Yahoo, "NVDA", Timeframe::DAY_1),
            PolicySnapshot::default()
        );
        assert_eq!(
            regular.effective(DataSource::Binance, "BTCUSDT", Timeframe::HOUR_1),
            PolicySnapshot::default()
        );
    }

    #[test]
    fn yahoo_session_shading_matches_new_york_hours_and_splits_mixed_buckets() {
        let spans = |start, end| extended_spans(start, end).collect::<Vec<_>>();
        assert_eq!(spans(at(9, 0), at(10, 0)), vec![(Session::Pre, 0.0, 1.0)]);
        assert_eq!(spans(at(14, 0), at(15, 0)), vec![(Session::Pre, 0.0, 0.5)]);
        assert!(spans(at(15, 0), at(16, 0)).is_empty());
        assert_eq!(
            spans(at(20, 30), at(21, 30)),
            vec![(Session::Post, 0.5, 1.0)]
        );
        assert_eq!(spans(at(22, 0), at(23, 0)), vec![(Session::Post, 0.0, 1.0)]);
        let summer = |hour| crate::pine::time::calendar::make(2026, 7, 1, hour, 0, 0, 0).unwrap();
        assert_eq!(
            spans(summer(13), summer(14)),
            vec![(Session::Pre, 0.0, 0.5)]
        );
        assert_eq!(
            spans(summer(20), summer(21)),
            vec![(Session::Post, 0.0, 1.0)]
        );
        let weekend =
            |hour| crate::pine::time::calendar::make(2026, 11, 28, hour, 0, 0, 0).unwrap();
        assert!(spans(weekend(10), weekend(23)).is_empty());
        assert!(spans(at(14, 0), at(14, 0)).is_empty());
        assert!(spans(at(14, 0), at(14, 0) + 2 * 86_400_000).is_empty());
    }

    #[test]
    fn wire_session_must_agree_with_new_york_window() {
        let pre = at(12, 0);
        let regular = at(15, 0);
        let post = at(22, 0);
        assert!(admits_wire_session(None, pre, true));
        assert!(admits_wire_session(Some(0), pre, true));
        assert!(!admits_wire_session(Some(0), pre, false));
        assert!(!admits_wire_session(Some(1), pre, true));
        assert!(admits_wire_session(Some(1), regular, false));
        assert!(admits_wire_session(Some(2), post, true));
        assert!(!admits_wire_session(Some(2), post, false));
        assert!(!admits_wire_session(Some(3), post, true));
    }
}
