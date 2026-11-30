use super::SymbolGrammar;

pub struct Grammar;

impl SymbolGrammar for Grammar {
    fn id(&self, symbol: &str) -> String {
        symbol.to_uppercase()
    }

    fn base_asset(&self, symbol: &str) -> String {
        let ticker = symbol
            .split_once(" — ")
            .map_or(symbol, |(ticker, _)| ticker);
        ticker.to_uppercase()
    }
}

#[cfg(test)]
mod tests {
    use crate::{DataSource, InstrumentId};

    #[test]
    fn yahoo_share_class_tickers_keep_the_hyphen_in_keys_and_artwork() {
        let instrument = InstrumentId::new(DataSource::Yahoo, " brk-b ");
        assert_eq!(instrument.key(), "YAHOO:BRK-B");
        assert_eq!(
            DataSource::Yahoo.base_asset("brk-b — Berkshire Hathaway"),
            "BRK-B"
        );
    }
}
