//! One shared ticker socket per streamed source, for every market a visible watchlist shows of
//! it. The ticker carries the last trade plus the 24h open and volume, which is all a row needs.

use crate::service::net::ws;
use degenview_market::venue::streams::{QuoteStream, StreamTick};
use degenview_market_core::VenueSymbol;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

/// A live connection; dropping it closes the socket.
pub struct QuoteSocket {
    shutdown: Arc<AtomicBool>,
    products: Vec<VenueSymbol>,
}

impl QuoteSocket {
    /// Opens the ticker of `products` on `stream`.
    pub fn connect(
        stream: &dyn QuoteStream,
        products: Vec<VenueSymbol>,
        sender: Sender<StreamTick>,
    ) -> Self {
        let (session, parse) = stream.open(&products);
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        std::thread::spawn(move || {
            ws::run(&session, &thread_shutdown, |text| {
                parse(text).is_none_or(|tick| sender.send(tick).is_ok())
            });
        });
        Self { shutdown, products }
    }

    pub fn products(&self) -> &[VenueSymbol] {
        &self.products
    }
}

impl Drop for QuoteSocket {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_market_core::DataSource;

    fn connect(source: DataSource, products: &[&str], sender: Sender<StreamTick>) -> QuoteSocket {
        let stream = crate::service::for_source(source)
            .quote_stream()
            .expect("the source has a ticker socket");
        let products = products
            .iter()
            .map(|product| VenueSymbol::new(source, product))
            .collect();
        QuoteSocket::connect(stream, products, sender)
    }

    /// Run with `cargo test --lib quote_stream::tests::live_okx -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network"]
    fn live_okx_streams_a_ticker() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _socket = connect(DataSource::Okx, &["BTC-USDT", "ETH-USDT"], sender);
        let tick = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("a tick in 30 s");
        assert_eq!(tick.source, DataSource::Okx);
        assert!(["BTC-USDT", "ETH-USDT"].contains(&tick.product_id.as_str()));
        assert!(tick.quote.price > 0.0);
    }

    /// Run with `cargo test --lib quote_stream::tests::live_kraken -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network"]
    fn live_kraken_streams_a_ticker() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _socket = connect(DataSource::Kraken, &["BTC/USD", "ETH/USD"], sender);
        let tick = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("a tick in 30 s");
        assert_eq!(tick.source, DataSource::Kraken);
        assert!(["BTC/USD", "ETH/USD"].contains(&tick.product_id.as_str()));
        assert!(tick.quote.price > 0.0 && tick.quote.previous_day_price.is_some());
    }

    /// Run with `cargo test --lib quote_stream::tests::live_bybit -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network"]
    fn live_bybit_streams_a_ticker_beside_an_unknown_product() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _socket = connect(DataSource::Bybit, &["NOPEUSDT", "BTCUSDT"], sender);
        let tick = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("a tick in 30 s");
        assert_eq!(tick.source, DataSource::Bybit);
        assert_eq!(tick.product_id, "BTCUSDT");
        assert!(tick.quote.price > 0.0 && tick.quote.previous_day_price.is_some());
    }

    /// Run with `cargo test --lib quote_stream::tests::live_gate -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the network"]
    fn live_gate_streams_a_ticker_beside_an_unknown_product() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _socket = connect(DataSource::Gate, &["NOPE_USDT", "BTC_USDT"], sender);
        let tick = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("a tick in 30 s");
        assert_eq!(tick.source, DataSource::Gate);
        assert_eq!(tick.product_id, "BTC_USDT");
        assert!(tick.quote.price > 0.0 && tick.quote.previous_day_price.is_some());
    }
    fn live_yahoo_tick(extended: bool) {
        use degenview_market_core::market::yahoo_session::{Session, session_at};
        let in_session = |timestamp| match session_at(timestamp) {
            Some(Session::Regular) => !extended,
            Some(Session::Pre | Session::Post) => extended,
            None => false,
        };
        assert!(
            in_session(crate::clock::now_ms()),
            "run during the matching US trading session"
        );
        let (sender, receiver) = std::sync::mpsc::channel();
        let _socket = connect(DataSource::Yahoo, &["NVDA", "SPY", "TSLA"], sender);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
        while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
            let Ok(tick) = receiver.recv_timeout(remaining) else {
                break;
            };
            if tick.quote.timestamp_ms.is_some_and(in_session) {
                assert!(tick.quote.price > 0.0);
                println!(
                    "{}: {} at {:?}",
                    tick.product_id, tick.quote.price, tick.quote.timestamp_ms
                );
                return;
            }
        }
        panic!("no Yahoo price in the expected session");
    }

    #[test]
    #[ignore = "needs network and an open US market"]
    fn live_yahoo_receives_regular_session_tick() {
        live_yahoo_tick(false);
    }

    #[test]
    #[ignore = "needs network and US premarket or after-hours activity"]
    fn live_yahoo_receives_extended_session_tick() {
        live_yahoo_tick(true);
    }
}
