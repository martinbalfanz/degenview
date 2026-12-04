use super::Yahoo;
use super::wire::{YahooError, derivative_metadata, equity_price_scale, index_price_scale};
use crate::error::ProviderError;
use crate::url::encode_component;
use crate::venue::quotes::{Fetched, QuoteRequest, QuoteSource};
use degenview_market_core::{DataSource, market::yahoo::YahooDerivative};
use degenview_market_core::{
    exchange::Market,
    market::quote::{SourceQuote, VolumeKind},
};
use serde::Deserialize;

impl QuoteSource for Yahoo {
    fn batch_size(&self, _market: Market) -> usize {
        QUOTE_BATCH_SIZE
    }

    fn fetch_quotes(
        &self,
        _market: Market,
        requests: &[QuoteRequest],
    ) -> Result<Fetched, ProviderError> {
        let symbols: Vec<_> = requests
            .iter()
            .map(|request| request.symbol.as_str())
            .collect();
        let quotes = self.quotes(&symbols)?;
        Ok(Fetched::from_quotes(
            requests
                .iter()
                .filter_map(|request| {
                    let quote = quotes
                        .iter()
                        .find(|quote| quote.symbol.eq_ignore_ascii_case(request.symbol.as_str()))?;
                    let equity_scale = quote.equity_price_scale();
                    let derivative = quote.derivative();
                    let scale = equity_scale
                        .or_else(|| quote.index_price_scale())
                        .or_else(|| derivative.map(|_| 1.0))?;
                    let volume_kind = if equity_scale.is_some() {
                        Some(VolumeKind::Shares)
                    } else if derivative.is_some_and(|market| market.has_volume()) {
                        Some(VolumeKind::Contracts)
                    } else {
                        None
                    };
                    let volume = volume_kind.and(quote.regular_market_volume);
                    Some((
                        request.symbol.as_str().to_owned(),
                        SourceQuote {
                            price: quote.price * scale,
                            previous_day_price: quote.previous_close.map(|price| price * scale),
                            volume_24h: volume,
                            volume_kind: volume.and(volume_kind),
                            timestamp_ms: quote
                                .timestamp
                                .and_then(|seconds| seconds.checked_mul(1_000)),
                        },
                    ))
                })
                .collect(),
        ))
    }
}

const QUOTE_BATCH_SIZE: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Quote {
    pub symbol: String,
    pub price: f64,
    pub previous_close: Option<f64>,
    pub regular_market_volume: Option<f64>,
    pub timestamp: Option<i64>,
    pub currency: Option<String>,
    pub instrument_type: Option<String>,
    pub exchange_timezone_name: Option<String>,
    pub exchange_name: Option<String>,
}

impl Quote {
    pub fn derivative(&self) -> Option<YahooDerivative> {
        derivative_metadata(
            &self.symbol,
            self.currency.as_deref(),
            self.exchange_timezone_name.as_deref(),
            self.exchange_name.as_deref(),
            self.instrument_type.as_deref(),
        )
    }

    pub fn equity_price_scale(&self) -> Option<f64> {
        equity_price_scale(
            &self.symbol,
            self.currency.as_deref(),
            self.exchange_timezone_name.as_deref(),
            self.exchange_name.as_deref(),
            self.instrument_type.as_deref(),
        )
    }

    pub fn index_price_scale(&self) -> Option<f64> {
        index_price_scale(
            &self.symbol,
            self.currency.as_deref(),
            self.exchange_timezone_name.as_deref(),
            self.instrument_type.as_deref(),
        )
    }

    #[cfg(test)]
    pub(super) fn is_supported_equity(&self) -> bool {
        self.equity_price_scale().is_some()
    }

    #[cfg(test)]
    pub(super) fn is_supported_index(&self) -> bool {
        self.index_price_scale().is_some()
    }

    #[cfg(test)]
    pub(super) fn is_us_equity(&self) -> bool {
        DataSource::Yahoo.yahoo_market(&self.symbol).is_none() && self.is_supported_equity()
    }
}

#[derive(Deserialize)]
struct SparkEnvelope {
    spark: SparkResponse,
}

#[derive(Deserialize)]
struct SparkResponse {
    result: Option<Vec<SparkResult>>,
    error: Option<YahooError>,
}

#[derive(Deserialize)]
struct SparkResult {
    symbol: String,
    response: Option<Vec<SparkRow>>,
}

#[derive(Deserialize)]
struct SparkRow {
    meta: SparkMeta,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SparkMeta {
    regular_market_price: Option<f64>,
    regular_market_volume: Option<f64>,
    chart_previous_close: Option<f64>,
    previous_close: Option<f64>,
    regular_market_time: Option<i64>,
    currency: Option<String>,
    instrument_type: Option<String>,
    exchange_timezone_name: Option<String>,
    exchange_name: Option<String>,
}

/// One spark batch, matching Wickline's keyless quote method. The caller
/// chunks larger watchlists and owns scheduling/caching.
impl Yahoo {
    pub(super) fn quotes(&self, symbols: &[&str]) -> Result<Vec<Quote>, ProviderError> {
        if symbols.is_empty() {
            return Ok(Vec::new());
        }
        if symbols.len() > QUOTE_BATCH_SIZE
            || symbols
                .iter()
                .any(|symbol| symbol.trim().is_empty() || symbol.contains(','))
        {
            return Err(ProviderError::refused(
                DataSource::Yahoo,
                "Invalid Yahoo quote batch",
            ));
        }
        let path = format!(
            "/v7/finance/spark?symbols={}&range=1d&interval=1d",
            encode_component(&symbols.join(","))
        );
        parse_quotes(&self.get(&path)?)
    }
}

pub(super) fn parse_quotes(body: &str) -> Result<Vec<Quote>, ProviderError> {
    let envelope: SparkEnvelope = serde_json::from_str(body)
        .map_err(|error| ProviderError::malformed(DataSource::Yahoo, error))?;
    if let Some(error) = envelope.spark.error {
        return Err(error.into_provider_error());
    }
    let results = envelope
        .spark
        .result
        .ok_or_else(|| ProviderError::malformed(DataSource::Yahoo, "Yahoo spark result missing"))?;
    Ok(results
        .into_iter()
        .filter_map(|result| {
            let meta = result.response?.into_iter().next()?.meta;
            let price = meta
                .regular_market_price
                .filter(|price| price.is_finite())?;
            Some(Quote {
                symbol: result.symbol,
                price,
                previous_close: meta
                    .chart_previous_close
                    .filter(|price| price.is_finite() && *price > 0.0)
                    .or_else(|| {
                        meta.previous_close
                            .filter(|price| price.is_finite() && *price > 0.0)
                    }),
                regular_market_volume: meta
                    .regular_market_volume
                    .filter(|volume| volume.is_finite() && *volume >= 0.0),
                timestamp: meta.regular_market_time.filter(|time| *time > 0),
                currency: meta.currency,
                instrument_type: meta.instrument_type,
                exchange_timezone_name: meta.exchange_timezone_name,
                exchange_name: meta.exchange_name,
            })
        })
        .collect())
}
