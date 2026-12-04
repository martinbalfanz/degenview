//! Yahoo Finance instrument profiles and symbol capabilities.

use crate::DataSource;

/// Supported non-US Yahoo exchange profiles. The suffix is only a candidate;
/// chart and quote metadata must agree before prices are accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum YahooMarket {
    Xetra,
    Paris,
    Amsterdam,
    Brussels,
    Milan,
    Madrid,
    Zurich,
    London,
    Toronto,
}

impl YahooMarket {
    pub fn for_symbol(symbol: &str) -> Option<Self> {
        let upper = symbol.trim().to_ascii_uppercase();
        match upper.as_str() {
            "^GDAXI" => return Some(Self::Xetra),
            "^FCHI" => return Some(Self::Paris),
            "^AEX" => return Some(Self::Amsterdam),
            "^BFX" => return Some(Self::Brussels),
            "FTSEMIB.MI" => return Some(Self::Milan),
            "^IBEX" => return Some(Self::Madrid),
            "^SSMI" => return Some(Self::Zurich),
            "^FTSE" => return Some(Self::London),
            "^GSPTSE" => return Some(Self::Toronto),
            _ => {}
        }
        let (root, suffix) = upper.rsplit_once('.')?;
        if root.is_empty() || !root.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return None;
        }
        Some(match suffix {
            "DE" => Self::Xetra,
            "PA" => Self::Paris,
            "AS" => Self::Amsterdam,
            "BR" => Self::Brussels,
            "MI" => Self::Milan,
            "MC" => Self::Madrid,
            "SW" => Self::Zurich,
            "L" => Self::London,
            "TO" => Self::Toronto,
            _ => return None,
        })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Xetra => "Xetra",
            Self::Paris => "Euronext Paris",
            Self::Amsterdam => "Euronext Amsterdam",
            Self::Brussels => "Euronext Brussels",
            Self::Milan => "Euronext Milan",
            Self::Madrid => "Madrid",
            Self::Zurich => "SIX Swiss Exchange",
            Self::London => "London Stock Exchange",
            Self::Toronto => "Toronto Stock Exchange",
        }
    }

    pub const fn exchange(self) -> &'static str {
        match self {
            Self::Xetra => "GER",
            Self::Paris => "PAR",
            Self::Amsterdam => "AMS",
            Self::Brussels => "BRU",
            Self::Milan => "MIL",
            Self::Madrid => "MCE",
            Self::Zurich => "EBS",
            Self::London => "LSE",
            Self::Toronto => "TOR",
        }
    }

    pub const fn currency(self) -> &'static str {
        match self {
            Self::London => "GBP",
            Self::Zurich => "CHF",
            Self::Toronto => "CAD",
            _ => "EUR",
        }
    }

    pub const fn timezone(self) -> &'static str {
        match self {
            Self::Xetra => "Europe/Berlin",
            Self::Paris => "Europe/Paris",
            Self::Amsterdam => "Europe/Amsterdam",
            Self::Brussels => "Europe/Brussels",
            Self::Milan => "Europe/Rome",
            Self::Madrid => "Europe/Madrid",
            Self::Zurich => "Europe/Zurich",
            Self::London => "Europe/London",
            Self::Toronto => "America/Toronto",
        }
    }

    /// Core weekday session, excluding auctions and special/holiday hours.
    pub const fn regular_session(self) -> &'static str {
        match self {
            Self::London => "0800-1630:23456",
            Self::Toronto => "0930-1600:23456",
            Self::Zurich => "0900-1720:23456",
            _ => "0900-1730:23456",
        }
    }

    /// Scale a vendor price to the profile's displayed currency. GBp is
    /// pence, not pounds. Do not case-fold currency units or accept other
    /// currency listings on the same exchange.
    pub fn price_scale(self, vendor_currency: &str) -> Option<f64> {
        if self == Self::London && matches!(vendor_currency, "GBp" | "GBX") {
            Some(0.01)
        } else if vendor_currency == self.currency() {
            Some(1.0)
        } else {
            None
        }
    }
}

/// A deliberately limited set of Yahoo currency pairs and rolling futures.
/// These are charting instruments, not executable contracts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum YahooDerivative {
    Forex {
        base: &'static str,
        quote: &'static str,
    },
    Future {
        root: &'static str,
        exchange: &'static str,
    },
}

impl YahooDerivative {
    pub fn for_symbol(symbol: &str) -> Option<Self> {
        let upper = symbol.trim().to_ascii_uppercase();
        let (base, quote) = match upper.as_str() {
            "EURUSD=X" => ("EUR", "USD"),
            "GBPUSD=X" => ("GBP", "USD"),
            "USDJPY=X" | "JPY=X" => ("USD", "JPY"),
            "USDCHF=X" | "CHF=X" => ("USD", "CHF"),
            "USDCAD=X" | "CAD=X" => ("USD", "CAD"),
            "AUDUSD=X" => ("AUD", "USD"),
            "NZDUSD=X" => ("NZD", "USD"),
            "EURGBP=X" => ("EUR", "GBP"),
            "EURJPY=X" => ("EUR", "JPY"),
            "ES=F" => {
                return Some(Self::Future {
                    root: "ES",
                    exchange: "CME",
                });
            }
            "NQ=F" => {
                return Some(Self::Future {
                    root: "NQ",
                    exchange: "CME",
                });
            }
            "GC=F" => {
                return Some(Self::Future {
                    root: "GC",
                    exchange: "CMX",
                });
            }
            "CL=F" => {
                return Some(Self::Future {
                    root: "CL",
                    exchange: "NYM",
                });
            }
            _ => return None,
        };
        Some(Self::Forex { base, quote })
    }

    pub const fn kind(self) -> &'static str {
        match self {
            Self::Forex { .. } => "forex",
            Self::Future { .. } => "futures",
        }
    }

    pub const fn currency(self) -> &'static str {
        match self {
            Self::Forex { quote, .. } => quote,
            Self::Future { .. } => "USD",
        }
    }

    pub const fn base_currency(self) -> Option<&'static str> {
        match self {
            Self::Forex { base, .. } => Some(base),
            Self::Future { .. } => None,
        }
    }

    pub const fn has_volume(self) -> bool {
        matches!(self, Self::Future { .. })
    }

    /// Session conventions used for grouping bars (not a holiday calendar).
    pub const fn timezone(self) -> &'static str {
        match self {
            Self::Forex { .. } => "America/New_York",
            Self::Future { .. } => "America/Chicago",
        }
    }

    pub const fn regular_session(self) -> &'static str {
        match self {
            Self::Forex { .. } => "1700-2400:12345,0000-1700:23456",
            Self::Future { .. } => "1700-1600:12345",
        }
    }

    /// Date of the trading session, with the evening assigned to the next day.
    /// Return a UTC-midnight date label, not the actual session open instant.
    pub fn trading_day_ms(self, timestamp_ms: i64) -> i64 {
        let offset = match self {
            Self::Forex { .. } => super::session::eastern_offset_ms(timestamp_ms),
            Self::Future { .. } => {
                super::session::eastern_offset_ms(timestamp_ms - 3_600_000) - 3_600_000
            }
        };
        let local = timestamp_ms + offset;
        (local + 7 * 3_600_000).div_euclid(86_400_000) * 86_400_000
    }
}

impl DataSource {
    /// First Yahoo streaming scope: USD equities and ETFs, not indexes, FX,
    /// futures or non-US listings. REST metadata still has to validate them.
    pub fn yahoo_stream_symbol(self, symbol: &str) -> bool {
        self == Self::Yahoo
            && !symbol.is_empty()
            && symbol.len() <= 12
            && symbol
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
    }

    /// Providers listed in the stock/index picker (not a session or currency test).
    pub fn is_us_equity_source(self) -> bool {
        matches!(self, Self::Alpaca | Self::Yahoo)
    }

    /// Index tickers supported by Yahoo; validated against vendor metadata.
    pub fn is_yahoo_index(self, symbol: &str) -> bool {
        self == Self::Yahoo
            && matches!(
                symbol.trim().to_ascii_uppercase().as_str(),
                "^GSPC"
                    | "^IXIC"
                    | "^NDX"
                    | "^DJI"
                    | "^RUT"
                    | "^VIX"
                    | "^GDAXI"
                    | "^FCHI"
                    | "^AEX"
                    | "^BFX"
                    | "FTSEMIB.MI"
                    | "^IBEX"
                    | "^SSMI"
                    | "^FTSE"
                    | "^GSPTSE"
            )
    }

    pub fn yahoo_market(self, symbol: &str) -> Option<YahooMarket> {
        if self == Self::Yahoo {
            YahooMarket::for_symbol(symbol)
        } else {
            None
        }
    }

    pub fn yahoo_derivative(self, symbol: &str) -> Option<YahooDerivative> {
        if self == Self::Yahoo {
            YahooDerivative::for_symbol(symbol)
        } else {
            None
        }
    }

    pub fn yahoo_portfolio_excluded(self, symbol: &str) -> bool {
        self.is_yahoo_index(symbol)
            || self.yahoo_market(symbol).is_some()
            || self.yahoo_derivative(symbol).is_some()
    }

    /// Currency after normalizing the vendor's quote units.
    pub fn equity_currency(self, symbol: &str) -> Option<&'static str> {
        if let Some(derivative) = self.yahoo_derivative(symbol) {
            Some(derivative.currency())
        } else if let Some(market) = self.yahoo_market(symbol) {
            Some(market.currency())
        } else if self.is_us_equity_source() {
            Some("USD")
        } else {
            None
        }
    }

    /// Index levels are not traded shares. Do not present index feed volume
    /// (which may be absent or an aggregate) as ordinary share volume.
    pub fn provides_market_volume(self, symbol: &str) -> bool {
        self.provides_volume()
            && !self.is_yahoo_index(symbol)
            && self
                .yahoo_derivative(symbol)
                .is_none_or(|market| market.has_volume())
    }
}
