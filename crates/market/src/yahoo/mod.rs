//! Yahoo Finance's keyless candle, search and watchlist capabilities.

use crate::error::{ErrorKind, ProviderError};
use crate::ports::{clock::Clock, context::MarketContext, http};
use crate::venue::streams::QuoteStream;
use crate::venue::{
    Venue,
    candles::Candles,
    info::{Caching, VenueInfo},
    quotes::QuoteSource,
    search::SymbolSearch,
};
use degenview_market_core::{DataSource, lock::lock};

mod hourly;
mod klines;
mod quote_stream;
mod quotes;
mod search;
mod wire;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const HOSTS: [&str; 2] = ["query1.finance.yahoo.com", "query2.finance.yahoo.com"];
const HEADERS: &[(&str, &str)] = &[
    (
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36",
    ),
    ("Accept", "application/json"),
];
const RATE_LIMIT_COOLDOWN_MS: i64 = 30_000;

pub struct Yahoo {
    http: Arc<dyn http::Http>,
    clock: Arc<dyn Clock>,
    rate_limited_until: Mutex<Option<i64>>,
    periods: hourly::CurrentSchedules,
}

impl Yahoo {
    pub fn new(context: &MarketContext) -> Self {
        Self {
            http: context.http.clone(),
            clock: context.clock.clone(),
            rate_limited_until: Mutex::default(),
            periods: hourly::CurrentSchedules::default(),
        }
    }
}

static INFO: VenueInfo = VenueInfo {
    id: DataSource::Yahoo,
    caching: Caching::Always(Duration::from_secs(30)),
    pace: None,
};

impl Venue for Yahoo {
    fn info(&self) -> &'static VenueInfo {
        &INFO
    }
    fn candles(&self) -> Candles<'_> {
        Candles::Ranged(self)
    }
    fn search(&self) -> &dyn SymbolSearch {
        self
    }
    fn quote_stream(&self) -> Option<&dyn QuoteStream> {
        Some(self)
    }

    fn quotes(&self) -> Option<&dyn QuoteSource> {
        Some(self)
    }
}

/// Wickline uses two Yahoo hosts. Do not retry a rate limit against the second
/// hostname: a 429 is exposed to DegenView's existing backoff machinery.
impl Yahoo {
    fn get(&self, path: &str) -> Result<String, ProviderError> {
        let get_host = |host| {
            if lock(&self.rate_limited_until).is_some_and(|until| self.clock.now_ms() < until) {
                return Err(ProviderError::new(
                    DataSource::Yahoo,
                    ErrorKind::RateLimited,
                ));
            }
            let url = format!("https://{host}{path}");
            let request = http::Request::get(&url)
                .headers(HEADERS)
                .retry(http::Retry::Never);
            let result = self.http.fetch(DataSource::Yahoo, &request);
            if result
                .as_ref()
                .is_err_and(|error| error.kind == ErrorKind::RateLimited)
            {
                *lock(&self.rate_limited_until) =
                    Some(self.clock.now_ms() + RATE_LIMIT_COOLDOWN_MS);
            }
            result
        };
        match get_host(HOSTS[0]) {
            Err(error) if matches!(&error.kind, ErrorKind::Transport(cause) if cause.is_transient()) => {
                get_host(HOSTS[1])
            }
            result => result,
        }
    }
}

#[cfg(test)]
mod tests;
