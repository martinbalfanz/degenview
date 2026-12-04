//! Candles held in memory by `(source, symbol, timeframe)`, in front of the slow providers.
//!
//! A refresh is not a download: a held series is brought up to date by asking for its last few
//! candles only (`TAIL_LIMIT`), which turns Coinbase's weekly fold (a dozen paged requests) and
//! GeckoTerminal's rate-limited pool lookups into one call. Concurrent requests for the same series
//! share one network call (single flight), so two charts of one pool, or a chart and a Pine
//! `request.security`, do not spend the limiter twice.

pub mod control;
pub mod disk;
pub mod lookup;

use crate::service::for_source;
use degenview_market::error::ProviderError;
use degenview_market::venue::candles::TAIL_LIMIT;
use degenview_market::venue::info::Caching;
use degenview_market_core::market::history::historical_prices_revised;
use degenview_market_core::{DataSource, Kline, Listing, Timeframe};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Series kept at once; the least recently fetched goes first.
const MAX_ENTRIES: usize = 64;
/// A series older than this is fetched whole again rather than patched.
const MAX_PATCH_AGE: Duration = Duration::from_secs(600);

/// How one source's candles are cached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Policy {
    /// Candles younger than this are served without a request.
    pub fresh: Duration,
}

/// The series worth holding, and for how long they are served as they are: what the venue says of
/// its own series (`Caching`). The line charts are small and not held.
pub fn policy(listing: impl Into<Listing>, timeframe: Timeframe) -> Option<Policy> {
    let listing = listing.into();
    let fresh = match for_source(listing.source).info().caching {
        Caching::Never => return None,
        Caching::Always(fresh) => fresh,
        Caching::WhenFolded => listing
            .plan(timeframe)
            .is_some_and(|plan| !plan.is_native())
            .then_some(Duration::ZERO)?,
    };
    Some(Policy { fresh })
}

struct Entry {
    fetched: Instant,
    request_started_ms: i64,
    /// The `limit` the series was fetched for: a request for more cannot be answered from it.
    requested: u32,
    candles: Vec<Kline>,
}

#[derive(Default)]
struct Held {
    entries: HashMap<String, Entry>,
    flights: HashMap<String, Arc<Mutex<()>>>,
}

fn held() -> &'static Mutex<Held> {
    static HELD: OnceLock<Mutex<Held>> = OnceLock::new();
    HELD.get_or_init(Mutex::default)
}

fn key(source: DataSource, symbol: &str, timeframe: Timeframe, extended: bool) -> String {
    let mode = if extended { ":extended" } else { "" };
    let grid = if crate::model::yahoo::session::native_hourly(source, symbol, timeframe) {
        ":native-hourly"
    } else {
        ""
    };
    format!(
        "{source:?}:{}:{timeframe}{grid}{mode}",
        symbol.to_lowercase()
    )
}

/// Read already-fresh Yahoo intraday history without waiting for a provider or
/// a cache lock. A missing, stale or undersized series follows the normal worker
/// path; in particular, never serve the other session as a fallback.
pub(crate) fn peek_yahoo_session(
    symbol: &str,
    timeframe: Timeframe,
    limit: u32,
    extended: bool,
) -> Option<Vec<Kline>> {
    let source = DataSource::Yahoo;
    if !source.yahoo_stream_symbol(symbol) || !timeframe.is_intraday() {
        return None;
    }
    let fresh = policy(source, timeframe)?.fresh;
    let held = held().try_lock().ok()?;
    let entry = held
        .entries
        .get(&key(source, symbol, timeframe, extended))?;
    fresh_entry(entry, limit, fresh)
}

fn fresh_entry(entry: &Entry, limit: u32, fresh: Duration) -> Option<Vec<Kline>> {
    (entry.requested >= limit && entry.fetched.elapsed() < fresh && !entry.candles.is_empty())
        .then(|| newest(&entry.candles, limit))
}

/// The newest `limit` candles of `candles`.
fn newest(candles: &[Kline], limit: u32) -> Vec<Kline> {
    let start = candles.len().saturating_sub(limit as usize);
    candles[start..].to_vec()
}

/// `candles` brought up to date with `tail`, a fetch of its end. `None` when the tail does not
/// reach back to the series (the gap between them is unknown), so it must be fetched whole.
///
/// Across the overlap the tail's copy of a candle wins, and a candle the series holds that the tail
/// lacks stays: a tail with a gap in it does not erase what is already known.
fn patched(candles: &[Kline], tail: &[Kline]) -> Option<Vec<Kline>> {
    let (last, first) = (candles.last()?, tail.first()?);
    // The tail must start inside the series and not end before it does.
    if first.open_time > last.open_time || tail.last()?.open_time < last.open_time {
        return None;
    }
    let keep = candles.partition_point(|candle| candle.open_time < first.open_time);
    let mut merged = candles[..keep].to_vec();
    let mut overlap = candles[keep..].iter().peekable();
    for candle in tail {
        while let Some(held) = overlap.next_if(|held| held.open_time < candle.open_time) {
            merged.push(held.clone());
        }
        overlap.next_if(|held| held.open_time == candle.open_time);
        merged.push(candle.clone());
    }
    Some(merged)
}

/// Candles for `source`/`symbol`/`timeframe` through `fetch`, which asks the provider for a `limit`.
///
/// Fresh candles are served as they are; older ones are patched with `fetch(TAIL_LIMIT)`; anything
/// else, or a tail that failed for any reason but a rate limit, is fetched whole. Calls for one
/// series wait for each other, and the later ones find what the first brought.
#[cfg(test)]
pub fn fetch(
    source: DataSource,
    symbol: &str,
    timeframe: Timeframe,
    limit: u32,
    policy: Policy,
    extended: bool,
    fetch: impl Fn(u32) -> Result<Vec<Kline>, ProviderError>,
) -> Result<Vec<Kline>, ProviderError> {
    fetch_observed(source, symbol, timeframe, limit, policy, extended, fetch)
        .map(|(candles, _)| candles)
}

/// Carry the originating provider request time with the exact returned series.
/// A cache hit retains that time; it must never advance a reconciliation floor.
pub(super) fn fetch_observed(
    source: DataSource,
    symbol: &str,
    timeframe: Timeframe,
    limit: u32,
    policy: Policy,
    extended: bool,
    fetch: impl Fn(u32) -> Result<Vec<Kline>, ProviderError>,
) -> Result<(Vec<Kline>, i64), ProviderError> {
    let key = key(source, symbol, timeframe, extended);
    let flight = {
        let mut held = held()
            .lock()
            .map_err(|_| ProviderError::interrupted(source))?;
        // Series nobody waits on are forgotten, so the table follows the entries.
        if held.flights.len() > MAX_ENTRIES * 4 {
            held.flights
                .retain(|_, flight| Arc::strong_count(flight) > 1);
        }
        held.flights.entry(key.clone()).or_default().clone()
    };
    let _turn = flight
        .lock()
        .map_err(|_| ProviderError::interrupted(source))?;

    let current = {
        let held = held()
            .lock()
            .map_err(|_| ProviderError::interrupted(source))?;
        held.entries
            .get(&key)
            .filter(|entry| entry.requested >= limit)
            .map(|entry| {
                (
                    entry.fetched.elapsed(),
                    entry.request_started_ms,
                    entry.requested,
                    entry.candles.clone(),
                )
            })
    };
    if let Some((age, requested_at, requested, candles)) = current {
        if age < policy.fresh {
            return Ok((newest(&candles, limit), requested_at));
        }
        if age < MAX_PATCH_AGE {
            let requested_at = crate::clock::now_ms();
            match fetch(TAIL_LIMIT) {
                Ok(tail) => {
                    // Yahoo's historical OHLC can be revised after corporate
                    // actions. Do not splice a newly adjusted tail onto old prices.
                    let revised =
                        source == DataSource::Yahoo && historical_prices_revised(&candles, &tail);
                    if !revised && let Some(merged) = patched(&candles, &tail) {
                        return Ok((
                            store(&key, requested, merged, limit, requested_at),
                            requested_at,
                        ));
                    }
                }
                // Asking again whole would only spend the limit that was just refused.
                Err(error) if error.is_rate_limited() => return Err(error),
                // A window that holds no bar (a weekend) or a failed short request says nothing
                // about the series: the whole fetch decides.
                Err(_) => {}
            }
        }
    }
    let requested_at = crate::clock::now_ms();
    let candles = fetch(limit)?;
    Ok((
        store(&key, limit, candles, limit, requested_at),
        requested_at,
    ))
}

/// Keeps `candles` and returns the newest `limit` of them.
fn store(
    key: &str,
    requested: u32,
    mut candles: Vec<Kline>,
    limit: u32,
    request_started_ms: i64,
) -> Vec<Kline> {
    // A series stays as long as it was asked for, however many buckets arrived since.
    if candles.len() > requested as usize {
        candles.drain(..candles.len() - requested as usize);
    }
    let shown = newest(&candles, limit);
    if let Ok(mut held) = held().lock() {
        if held.entries.len() >= MAX_ENTRIES
            && !held.entries.contains_key(key)
            && let Some(oldest) = held
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.fetched)
                .map(|(key, _)| key.clone())
        {
            held.entries.remove(&oldest);
        }
        held.entries.insert(
            key.to_owned(),
            Entry {
                fetched: Instant::now(),
                request_started_ms,
                requested,
                candles,
            },
        );
    }
    shown
}

/// Forgets every series (the user cleared the cache).
pub fn clear() {
    forget_where(|_| true);
}

fn forget_where(forget: impl Fn(&str) -> bool) {
    if let Ok(mut held) = held().lock() {
        held.entries.retain(|key, _| !forget(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_market::ports::http;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn candle(open_time: i64, close: f64) -> Kline {
        Kline {
            open_time,
            close_time: open_time + 9,
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
        }
    }

    fn series(times: std::ops::Range<i64>) -> Vec<Kline> {
        times.map(|time| candle(time * 10, time as f64)).collect()
    }

    const STALE: Policy = Policy {
        fresh: Duration::ZERO,
    };
    const LONG: Policy = Policy {
        fresh: Duration::from_secs(3_600),
    };

    #[test]
    fn a_tail_that_reaches_the_series_replaces_its_end() {
        let held = series(0..10);
        let mut tail = series(8..12);
        tail[0].close = 99.0;
        let merged = patched(&held, &tail).expect("overlaps");
        let times: Vec<i64> = merged.iter().map(|c| c.open_time / 10).collect();
        assert_eq!(times, (0..12).collect::<Vec<_>>());
        assert_eq!(merged[8].close, 99.0, "the tail's copy of a candle wins");
        // A candle the tail skips stays: [2, 4] over [2, 3, 4] keeps 3.
        let gapped = [series(2..3), series(4..5)].concat();
        let merged = patched(&series(2..5), &gapped).expect("overlaps");
        let times: Vec<i64> = merged.iter().map(|c| c.open_time / 10).collect();
        assert_eq!(times, [2, 3, 4]);
        // One candle past the end still joins.
        assert!(patched(&held, &series(10..12)).is_none());
        assert!(patched(&held, &series(9..12)).is_some());
        assert!(
            patched(&held, &series(2..5)).is_none(),
            "a tail older than the series"
        );
        assert!(patched(&[], &tail).is_none());
        assert!(patched(&held, &[]).is_none());
    }

    #[test]
    fn fresh_candles_are_not_fetched_again_and_stale_ones_are_patched() {
        let calls = AtomicUsize::new(0);
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            calls.fetch_add(1, Ordering::SeqCst);
            asked.lock().unwrap().push(limit);
            Ok(if limit == TAIL_LIMIT {
                series(8..12)
            } else {
                series(0..10)
            })
        };
        let source = DataSource::Coinbase;
        let first = fetch(
            source,
            "patch-test",
            Timeframe::HOUR_1,
            10,
            LONG,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(first.len(), 10);
        // Served from memory.
        fetch(
            source,
            "patch-test",
            Timeframe::HOUR_1,
            10,
            LONG,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // No longer fresh: only the tail is asked for, and the series keeps its length.
        let patched = fetch(
            source,
            "patch-test",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT]);
        assert_eq!(patched.len(), 10);
        assert_eq!(patched.last().unwrap().open_time, 110);
        // More than was held needs a whole fetch.
        fetch(
            source,
            "patch-test",
            Timeframe::HOUR_1,
            50,
            LONG,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 50]);
    }

    #[test]
    fn yahoo_historical_price_revision_requires_a_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            if limit == TAIL_LIMIT {
                let mut tail = series(6..10);
                tail[0].close = 99.0;
                Ok(tail)
            } else {
                Ok(series(0..10))
            }
        };
        let source = DataSource::Yahoo;
        fetch(
            source,
            "revision-test",
            Timeframe::DAY_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        fetch(
            source,
            "revision-test",
            Timeframe::DAY_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 10]);
    }

    #[test]
    fn yahoo_native_hourly_completed_boundary_revision_requires_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            if limit == TAIL_LIMIT {
                let mut tail = series(6..10);
                tail[0].close_time -= 1;
                Ok(tail)
            } else {
                Ok(series(0..10))
            }
        };
        let source = DataSource::Yahoo;
        fetch(
            source,
            "HOURBOUNDARY",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        fetch(
            source,
            "HOURBOUNDARY",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 10]);
    }

    #[test]
    fn a_tail_that_leaves_a_gap_is_followed_by_a_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            Ok(if limit == TAIL_LIMIT {
                series(50..54)
            } else {
                series(0..10)
            })
        };
        fetch(
            DataSource::Alpaca,
            "gap-test",
            Timeframe::DAY_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        fetch(
            DataSource::Alpaca,
            "gap-test",
            Timeframe::DAY_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 10]);
    }

    #[test]
    fn a_failed_tail_falls_back_to_a_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            if limit == TAIL_LIMIT {
                Err(ProviderError::refused(
                    degenview_market_core::DataSource::Alpaca,
                    "No data in that window",
                ))
            } else {
                Ok(series(0..10))
            }
        };
        fetch(
            DataSource::Alpaca,
            "tail-error-test",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        let refreshed = fetch(
            DataSource::Alpaca,
            "tail-error-test",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            provider,
        );
        assert_eq!(refreshed.unwrap().len(), 10);
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT, 10]);
    }

    #[test]
    fn a_rate_limited_tail_is_an_error_without_a_whole_fetch() {
        let asked = Mutex::new(Vec::new());
        let provider = |limit: u32| {
            asked.lock().unwrap().push(limit);
            if limit == TAIL_LIMIT {
                Err(ProviderError::http(
                    DataSource::Coinbase,
                    http::Error::Status(429),
                ))
            } else {
                Ok(series(0..10))
            }
        };
        fetch(
            DataSource::Coinbase,
            "tail-limit-test",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            provider,
        )
        .unwrap();
        let refreshed = fetch(
            DataSource::Coinbase,
            "tail-limit-test",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            provider,
        );
        assert!(refreshed.unwrap_err().is_rate_limited());
        assert_eq!(*asked.lock().unwrap(), [10, TAIL_LIMIT]);
    }

    #[test]
    fn a_failed_refresh_is_an_error_not_a_stale_answer() {
        let ok = |_: u32| Ok(series(0..10));
        fetch(
            DataSource::Coinbase,
            "error-test",
            Timeframe::HOUR_1,
            10,
            STALE,
            false,
            ok,
        )
        .unwrap();
        let broken = |_: u32| {
            Err(ProviderError::http(
                DataSource::Coinbase,
                http::Error::Network("down".to_owned()),
            ))
        };
        assert!(
            fetch(
                DataSource::Coinbase,
                "error-test",
                Timeframe::HOUR_1,
                10,
                STALE,
                false,
                broken
            )
            .is_err()
        );
    }

    #[test]
    fn concurrent_requests_for_one_series_make_one_call() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let calls = calls.clone();
                std::thread::spawn(move || {
                    fetch(
                        DataSource::DexScreener,
                        "flight-test",
                        Timeframe::HOUR_1,
                        10,
                        LONG,
                        false,
                        |_| {
                            calls.fetch_add(1, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(60));
                            Ok(series(0..10))
                        },
                    )
                    .unwrap()
                    .len()
                })
            })
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), 10);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn clearing_forgets_every_series() {
        let calls = AtomicUsize::new(0);
        let provider = |_: u32| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(series(0..10))
        };
        fetch(
            DataSource::CoinGecko,
            "clear-test",
            Timeframe::DAY_1,
            10,
            LONG,
            false,
            provider,
        )
        .unwrap();
        // Not `clear()`: the other tests share the table and run alongside this one.
        forget_where(|key| key.contains("clear-test"));
        fetch(
            DataSource::CoinGecko,
            "clear-test",
            Timeframe::DAY_1,
            10,
            LONG,
            false,
            provider,
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn only_the_slow_providers_are_cached() {
        assert!(policy(DataSource::Binance, Timeframe::HOUR_1).is_none());
        assert!(policy(DataSource::Polymarket, Timeframe::HOUR_1).is_none());
        assert!(policy(DataSource::DexScreener, Timeframe::HOUR_1).is_some());
    }

    #[test]
    fn each_source_is_held_for_the_time_it_always_was() {
        let fresh = |source: DataSource| {
            policy(source, Timeframe::HOUR_1).map(|policy| policy.fresh.as_secs())
        };
        let expected = [
            (DataSource::Binance, None),
            (DataSource::Coinbase, Some(0)),
            (DataSource::Okx, Some(0)),
            (DataSource::Kraken, None),
            (DataSource::Bybit, None),
            (DataSource::Gate, None),
            (DataSource::Mexc, None),
            (DataSource::CoinGecko, Some(120)),
            (DataSource::DexScreener, Some(30)),
            (DataSource::Alpaca, Some(0)),
            (DataSource::Yahoo, Some(30)),
            (DataSource::Oanda, None),
            (DataSource::Polymarket, None),
            (DataSource::Kalshi, None),
            (DataSource::CoinMarketCap, None),
        ];
        assert_eq!(expected.map(|(source, _)| source), DataSource::ALL);
        for (source, held) in expected {
            assert_eq!(fresh(source), held, "{source:?}");
        }
    }

    #[test]
    fn binance_is_cached_only_where_a_series_is_folded_from_finer_candles() {
        for native in ["1m", "1h", "4h", "1d", "1w", "1M"] {
            let timeframe = Timeframe::parse(native).unwrap();
            assert!(policy(DataSource::Binance, timeframe).is_none(), "{native}");
        }
        for folded in ["22m", "3h", "3d", "2w", "3M", "1Y"] {
            let timeframe = Timeframe::parse(folded).unwrap();
            assert!(policy(DataSource::Binance, timeframe).is_some(), "{folded}");
        }
    }

    #[test]
    fn yahoo_session_modes_have_independent_cached_series() {
        let source = DataSource::Yahoo;
        let symbol = "session-isolation-test";
        let timeframe = Timeframe::MINUTE_1;
        let regular = fetch(source, symbol, timeframe, 2, LONG, false, |_| {
            Ok(series(1..3))
        })
        .unwrap();
        let extended = fetch(source, symbol, timeframe, 2, LONG, true, |_| {
            Ok(series(3..5))
        })
        .unwrap();
        assert_ne!(regular, extended);
        let cached = fetch(source, symbol, timeframe, 2, LONG, false, |_| {
            panic!("regular history should still be cached")
        })
        .unwrap();
        assert_eq!(regular, cached);
    }

    #[test]
    fn yahoo_native_hourly_cache_identity_is_distinct() {
        let regular = key(DataSource::Yahoo, "NVDA", Timeframe::HOUR_1, false);
        let extended = key(DataSource::Yahoo, "NVDA", Timeframe::HOUR_1, true);
        assert!(regular.ends_with(":native-hourly"));
        assert!(extended.ends_with(":native-hourly:extended"));
        assert_ne!(regular, extended);
        assert!(
            !key(DataSource::Yahoo, "SAP.DE", Timeframe::HOUR_1, false).contains("native-hourly")
        );
    }

    #[test]
    fn yahoo_cached_series_keeps_original_request_timestamp() {
        let source = DataSource::Yahoo;
        let symbol = "WATERMARK";
        let timeframe = Timeframe::HOUR_1;
        let key = key(source, symbol, timeframe, false);
        store(&key, 2, series(0..2), 2, 12345);
        let (bars, started) = fetch_observed(source, symbol, timeframe, 2, LONG, false, |_| {
            panic!("fresh cache should not call provider")
        })
        .unwrap();
        assert_eq!(bars, series(0..2));
        assert_eq!(started, 12345);
        forget_where(|candidate| candidate == key);
    }

    #[test]
    fn yahoo_warm_session_cache_requires_fresh_and_sufficient_history() {
        let entry = Entry {
            fetched: Instant::now(),
            request_started_ms: 0,
            requested: 10,
            candles: series(0..10),
        };
        assert_eq!(fresh_entry(&entry, 2, LONG.fresh).unwrap(), series(8..10));
        assert!(fresh_entry(&entry, 11, LONG.fresh).is_none());
        assert!(fresh_entry(&entry, 2, Duration::ZERO).is_none());
    }

    #[test]
    fn yahoo_warm_session_cache_never_falls_back_to_other_mode() {
        let source = DataSource::Yahoo;
        let symbol = "WARMSESSION";
        let timeframe = Timeframe::HOUR_1;
        // Hold the table for setup, then use the same nonblocking path as a UI frame.
        let regular = series(1..3);
        let extended = series(3..5);
        let regular_key = key(source, symbol, timeframe, false);
        let extended_key = key(source, symbol, timeframe, true);
        store(&regular_key, 2, regular.clone(), 2, 123);
        store(&extended_key, 2, extended.clone(), 2, 456);
        // Another test may briefly hold the global table; retry only in the test.
        let peek = |mode| {
            (0..1000).find_map(|_| {
                let result = peek_yahoo_session(symbol, timeframe, 2, mode);
                if result.is_none() {
                    std::thread::yield_now();
                }
                result
            })
        };
        assert_eq!(peek(false), Some(regular));
        assert_eq!(peek(true), Some(extended));
        forget_where(|key| key == extended_key);
        assert!(peek_yahoo_session(symbol, timeframe, 2, true).is_none());
        assert_eq!(peek(false), Some(series(1..3)));
        forget_where(|key| key == regular_key);
    }

    #[test]
    fn a_series_is_held_per_timeframe() {
        let key_of = |timeframe| key(DataSource::Coinbase, "BTC-USD", timeframe, false);
        assert_eq!(key_of(Timeframe::DAY_1), key_of(Timeframe::DAY_1));
        assert_ne!(key_of(Timeframe::DAY_1), key_of(Timeframe::HOUR_1));
        // Lengths of one duration are two series: a calendar day is not 24 hours.
        assert_ne!(
            key_of(Timeframe::DAY_1),
            key_of(Timeframe::parse("24h").unwrap())
        );
        assert_ne!(
            key_of(Timeframe::parse("22m").unwrap()),
            key_of(Timeframe::parse("2m").unwrap())
        );
    }
}
