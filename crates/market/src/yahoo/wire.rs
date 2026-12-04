//! Chart response layout and metadata checks shared by candles and quotes.

use super::Yahoo;
use crate::error::ProviderError;
use crate::url::encode_component;
use degenview_market_core::{DataSource, market::yahoo::YahooDerivative};
use serde::Deserialize;

pub(super) const DAY: i64 = 86_400;

/// Native Yahoo chart intervals, not a claim about which DegenView timeframes
/// can be constructed from them. Intraday history has a finite vendor horizon.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Interval {
    Minute,
    FiveMinutes,
    FifteenMinutes,
    Hour,
    Day,
}

impl Interval {
    fn token(self) -> &'static str {
        match self {
            Self::Minute => "1m",
            Self::FiveMinutes => "5m",
            Self::FifteenMinutes => "15m",
            Self::Hour => "60m",
            Self::Day => "1d",
        }
    }

    pub fn max_window_seconds(self) -> Option<i64> {
        match self {
            Self::Minute => Some(7 * DAY),
            Self::FiveMinutes | Self::FifteenMinutes => Some(60 * DAY),
            Self::Hour => Some(730 * DAY),
            Self::Day => None,
        }
    }
}

/// Chart metadata must travel with its rows. A current GMT offset is not
/// sufficient to reconstruct historical local times across daylight saving.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct ChartMeta {
    pub symbol: String,
    pub currency: Option<String>,
    pub exchange_timezone_name: Option<String>,
    pub exchange_name: Option<String>,
    pub full_exchange_name: Option<String>,
    pub instrument_type: Option<String>,
    pub regular_market_price: Option<f64>,
    pub regular_market_time: Option<i64>,
    pub gmtoffset: Option<i64>,
    pub trading_periods: Option<serde_json::Value>,
    pub current_trading_period: Option<serde_json::Value>,
}

pub(super) fn index_price_scale(
    symbol: &str,
    currency: Option<&str>,
    timezone: Option<&str>,
    kind: Option<&str>,
) -> Option<f64> {
    if !DataSource::Yahoo.is_yahoo_index(symbol) || kind != Some("INDEX") {
        return None;
    }
    if let Some(market) = DataSource::Yahoo.yahoo_market(symbol) {
        if timezone != Some(market.timezone()) {
            return None;
        }
        return market.price_scale(currency?);
    }
    (currency == Some("USD") && matches!(timezone, Some("America/New_York" | "America/Chicago")))
        .then_some(1.0)
}

pub(super) fn equity_price_scale(
    symbol: &str,
    currency: Option<&str>,
    timezone: Option<&str>,
    exchange: Option<&str>,
    kind: Option<&str>,
) -> Option<f64> {
    if !matches!(kind, Some("EQUITY" | "ETF"))
        || DataSource::Yahoo.is_yahoo_index(symbol)
        || DataSource::Yahoo.yahoo_derivative(symbol).is_some()
    {
        return None;
    }
    if let Some(market) = DataSource::Yahoo.yahoo_market(symbol) {
        if timezone != Some(market.timezone()) || exchange != Some(market.exchange()) {
            return None;
        }
        return market.price_scale(currency?);
    }
    (currency == Some("USD") && timezone == Some("America/New_York")).then_some(1.0)
}

pub(super) fn derivative_metadata(
    symbol: &str,
    currency: Option<&str>,
    timezone: Option<&str>,
    exchange: Option<&str>,
    kind: Option<&str>,
) -> Option<YahooDerivative> {
    let market = DataSource::Yahoo.yahoo_derivative(symbol)?;
    if currency != Some(market.currency()) {
        return None;
    }
    let valid = match market {
        YahooDerivative::Forex { .. } => {
            kind == Some("CURRENCY")
                && exchange == Some("CCY")
                && matches!(
                    timezone,
                    Some("Europe/London" | "America/New_York" | "Etc/UTC" | "UTC" | "GMT")
                )
        }
        YahooDerivative::Future {
            exchange: expected, ..
        } => {
            kind == Some("FUTURE")
                && exchange == Some(expected)
                && matches!(timezone, Some("America/Chicago" | "America/New_York"))
        }
    };
    valid.then_some(market)
}

impl ChartMeta {
    pub(super) fn derivative(&self) -> Option<YahooDerivative> {
        derivative_metadata(
            &self.symbol,
            self.currency.as_deref(),
            self.exchange_timezone_name.as_deref(),
            self.exchange_name.as_deref(),
            self.instrument_type.as_deref(),
        )
    }

    pub(super) fn equity_price_scale(&self) -> Option<f64> {
        equity_price_scale(
            &self.symbol,
            self.currency.as_deref(),
            self.exchange_timezone_name.as_deref(),
            self.exchange_name.as_deref(),
            self.instrument_type.as_deref(),
        )
    }

    pub(super) fn index_price_scale(&self) -> Option<f64> {
        index_price_scale(
            &self.symbol,
            self.currency.as_deref(),
            self.exchange_timezone_name.as_deref(),
            self.instrument_type.as_deref(),
        )
    }
}

/// Unmodified Yahoo candle. Timestamp is Unix seconds; absent volume is not zero.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Bar {
    pub timestamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chart {
    pub meta: ChartMeta,
    pub bars: Vec<Bar>,
}

#[derive(Deserialize)]
struct ChartEnvelope {
    chart: ChartResponse,
}

#[derive(Deserialize)]
struct ChartResponse {
    result: Option<Vec<ChartResult>>,
    error: Option<YahooError>,
}

#[derive(Deserialize)]
pub(super) struct YahooError {
    code: Option<String>,
    description: Option<String>,
}

impl YahooError {
    pub(super) fn into_provider_error(self) -> ProviderError {
        ProviderError::refused(
            DataSource::Yahoo,
            format!(
                "Yahoo Finance: {}",
                self.description
                    .or(self.code)
                    .unwrap_or_else(|| "request failed".into())
            ),
        )
    }
}

#[derive(Deserialize)]
struct ChartResult {
    meta: ChartMeta,
    timestamp: Option<Vec<Option<i64>>>,
    indicators: Option<Indicators>,
}

#[derive(Deserialize)]
struct Indicators {
    quote: Vec<Columns>,
}

#[derive(Deserialize)]
struct Columns {
    open: Vec<Option<f64>>,
    high: Vec<Option<f64>>,
    low: Vec<Option<f64>>,
    close: Vec<Option<f64>>,
    volume: Option<Vec<Option<f64>>>,
}

pub(super) fn chart_path(
    symbol: &str,
    interval: Interval,
    start: i64,
    end: i64,
    extended: bool,
) -> Result<String, ProviderError> {
    let symbol = symbol.trim();
    if symbol.is_empty() || start < 0 || end <= start {
        return Err(ProviderError::refused(
            DataSource::Yahoo,
            "Invalid Yahoo chart symbol or range",
        ));
    }
    if interval
        .max_window_seconds()
        .is_some_and(|max| end - start > max)
    {
        return Err(ProviderError::refused(
            DataSource::Yahoo,
            "Yahoo chart range exceeds interval limit",
        ));
    }
    let prepost = extended && interval.max_window_seconds().is_some();
    Ok(format!(
        "/v8/finance/chart/{}?interval={}&period1={start}&period2={end}&includePrePost={prepost}",
        encode_component(symbol),
        interval.token()
    ))
}

/// Fetch one explicitly bounded native interval. The caller chooses the
/// window, handles the vendor's historical reach and folds missing intervals.
impl Yahoo {
    pub(super) fn chart(
        &self,
        symbol: &str,
        interval: Interval,
        start: i64,
        end: i64,
        extended: bool,
    ) -> Result<Chart, ProviderError> {
        let path = chart_path(symbol, interval, start, end, extended)?;
        let response = parse_chart(&self.get(&path)?)?;
        if !response.meta.symbol.eq_ignore_ascii_case(symbol.trim()) {
            return Err(ProviderError::malformed(
                DataSource::Yahoo,
                "Yahoo returned a different chart symbol",
            ));
        }
        Ok(response)
    }
}

pub(super) fn parse_chart(body: &str) -> Result<Chart, ProviderError> {
    let envelope: ChartEnvelope = serde_json::from_str(body)
        .map_err(|error| ProviderError::malformed(DataSource::Yahoo, error))?;
    if let Some(error) = envelope.chart.error {
        return Err(error.into_provider_error());
    }
    let result = envelope
        .chart
        .result
        .and_then(|results| results.into_iter().next())
        .ok_or_else(|| ProviderError::malformed(DataSource::Yahoo, "Yahoo chart result missing"))?;
    if result.meta.symbol.is_empty() {
        return Err(ProviderError::malformed(
            DataSource::Yahoo,
            "Yahoo chart symbol missing",
        ));
    }
    let timestamps = result.timestamp.unwrap_or_default();
    let mut bars = Vec::with_capacity(timestamps.len());
    if !timestamps.is_empty() {
        let columns = result
            .indicators
            .and_then(|indicators| indicators.quote.into_iter().next())
            .ok_or_else(|| {
                ProviderError::malformed(DataSource::Yahoo, "Yahoo OHLC columns missing")
            })?;
        if [
            columns.open.len(),
            columns.high.len(),
            columns.low.len(),
            columns.close.len(),
        ]
        .into_iter()
        .any(|len| len != timestamps.len())
            || columns
                .volume
                .as_ref()
                .is_some_and(|volume| volume.len() != timestamps.len())
        {
            return Err(ProviderError::malformed(
                DataSource::Yahoo,
                "Yahoo OHLC column length mismatch",
            ));
        }
        for (index, timestamp) in timestamps.into_iter().enumerate() {
            let (Some(timestamp), Some(open), Some(high), Some(low), Some(close)) = (
                timestamp,
                columns.open[index],
                columns.high[index],
                columns.low[index],
                columns.close[index],
            ) else {
                continue;
            };
            if timestamp < 0
                || ![open, high, low, close].into_iter().all(f64::is_finite)
                || low > open.min(close)
                || high < open.max(close)
            {
                continue;
            }
            let volume = columns
                .volume
                .as_ref()
                .and_then(|values| values[index])
                .filter(|value| value.is_finite() && *value >= 0.0);
            bars.push(Bar {
                timestamp,
                open,
                high,
                low,
                close,
                volume,
            });
        }
    }
    // Keep the last valid observation for a duplicate timestamp. Do not add
    // the volume of a second snapshot of the same bar to the first.
    bars.sort_by_key(|bar| bar.timestamp);
    let mut unique: Vec<Bar> = Vec::with_capacity(bars.len());
    for bar in bars {
        if let Some(last) = unique.last_mut()
            && last.timestamp == bar.timestamp
        {
            *last = bar;
        } else {
            unique.push(bar);
        }
    }
    Ok(Chart {
        meta: result.meta,
        bars: unique,
    })
}
