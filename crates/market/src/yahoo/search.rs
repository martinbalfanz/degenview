//! Yahoo remote symbol search and instrument validation.

use super::Yahoo;
use crate::error::ProviderError;
use crate::url::encode_component;
use crate::venue::search::{Cut, Found, NAME_SEPARATOR, SearchResult, SymbolSearch};
use degenview_market_core::{DataSource, market::yahoo::YahooDerivative};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Instrument {
    pub symbol: String,
    pub name: String,
    pub exchange: Option<String>,
    pub exchange_code: Option<String>,
    pub quote_type: String,
}

fn is_supported(hit: &Instrument) -> bool {
    if let Some(market) = DataSource::Yahoo.yahoo_derivative(&hit.symbol) {
        return match market {
            YahooDerivative::Forex { .. } => {
                hit.quote_type == "CURRENCY" && hit.exchange_code.as_deref() == Some("CCY")
            }
            YahooDerivative::Future { exchange, .. } => {
                hit.quote_type == "FUTURE" && hit.exchange_code.as_deref() == Some(exchange)
            }
        };
    }
    if hit.quote_type == "INDEX" {
        return DataSource::Yahoo.is_yahoo_index(&hit.symbol);
    }
    if let Some(market) = DataSource::Yahoo.yahoo_market(&hit.symbol) {
        return matches!(hit.quote_type.as_str(), "EQUITY" | "ETF")
            && hit.exchange_code.as_deref() == Some(market.exchange());
    }
    matches!(hit.quote_type.as_str(), "EQUITY" | "ETF")
        && matches!(
            hit.exchange_code.as_deref(),
            Some("NMS" | "NGM" | "NCM" | "NYQ" | "ASE" | "PCX" | "BTS")
        )
}

#[derive(Deserialize)]
struct SearchEnvelope {
    quotes: Vec<SearchHit>,
}

#[derive(Deserialize)]
struct SearchHit {
    symbol: Option<String>,
    shortname: Option<String>,
    longname: Option<String>,
    exchange: Option<String>,
    #[serde(rename = "exchDisp")]
    exchange_display: Option<String>,
    #[serde(rename = "quoteType")]
    quote_type: Option<String>,
}

impl Yahoo {
    pub(super) fn search(&self, query: &str) -> Result<Vec<Instrument>, ProviderError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let path = format!(
            "/v1/finance/search?q={}&quotesCount=25&newsCount=0&listsCount=0&enableFuzzyQuery=false",
            encode_component(query)
        );
        parse_search(&self.get(&path)?)
    }
}

pub(super) fn parse_search(body: &str) -> Result<Vec<Instrument>, ProviderError> {
    let envelope: SearchEnvelope = serde_json::from_str(body)
        .map_err(|error| ProviderError::malformed(DataSource::Yahoo, error))?;
    let mut seen = HashSet::new();
    Ok(envelope
        .quotes
        .into_iter()
        .filter_map(|hit| {
            let symbol = hit.symbol?;
            let quote_type = hit.quote_type?;
            if symbol.is_empty()
                || !matches!(
                    quote_type.as_str(),
                    "EQUITY" | "ETF" | "INDEX" | "CURRENCY" | "FUTURE" | "MUTUALFUND"
                )
                || !seen.insert(symbol.clone())
            {
                return None;
            }
            Some(Instrument {
                name: hit
                    .shortname
                    .filter(|name| !name.is_empty())
                    .or(hit.longname)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| symbol.clone()),
                symbol,
                exchange: hit.exchange_display.or_else(|| hit.exchange.clone()),
                exchange_code: hit.exchange,
                quote_type,
            })
        })
        .collect())
}

impl SymbolSearch for Yahoo {
    fn search_tickers(&self, query: &str) -> Result<Found, ProviderError> {
        let hits = self
            .search(query)?
            .into_iter()
            .filter(is_supported)
            .map(|hit| {
                let label = format!("{}{NAME_SEPARATOR}{}", hit.symbol, hit.name);
                SearchResult::new(DataSource::Yahoo, label, hit.symbol)
            })
            .collect();
        Ok(Found::ranked(hits, query, Cut::All))
    }
}
