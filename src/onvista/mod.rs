mod api;
mod crypto;
mod etc;
mod etf;
mod json_utils;
mod stock;
mod web;

use crate::models::*;
use crate::onvista::json_utils::*;

use chrono::NaiveDate;
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::error::Error;

/// onvista quotes German exchanges; their prices and timestamps are in German local time. Crypto
/// currencies are quoted in UTC, but their daily prices are filed the same way.
pub const EXCHANGE_TIMEZONE: Tz = chrono_tz::Europe::Berlin;

const WEBSITE_URL: &str = "https://www.onvista.de";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:97.0) Gecko/20100101 Firefox/97.0";

/// Where renditier reads onvista's data from, fixed by configuration. Both read the same snapshots
/// and differ in what they can reach: see the README for their limits.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// onvista's JSON API at api.onvista.de
    OnvistaApi,
    /// the data embedded in the pages of www.onvista.de
    #[default]
    OnvistaWeb,
}

/// onvista's classification of instruments, which decides where their data comes from.
#[derive(Debug, Clone, Copy)]
enum EntityType {
    Fund,
    Stock,
    Derivative,
    Crypto,
}

impl EntityType {
    const ALL: [EntityType; 4] = [Self::Fund, Self::Stock, Self::Derivative, Self::Crypto];

    fn from_api_name(name: &str) -> Result<Self, String> {
        Self::ALL
            .iter()
            .copied()
            .find(|t| t.api_name() == name)
            .ok_or_else(|| format!("unsupported onvista entity type {name}"))
    }

    fn from_kind(kind: &str) -> Result<Self, String> {
        match kind {
            // stocks stored by older versions still carry this kind
            "ETN" => Ok(Self::Derivative),
            _ => Self::ALL
                .iter()
                .copied()
                .find(|t| t.kind() == kind)
                .ok_or_else(|| format!("unsupported stock kind {kind}")),
        }
    }

    fn api_name(self) -> &'static str {
        match self {
            Self::Fund => "FUND",
            Self::Stock => "STOCK",
            Self::Derivative => "DERIVATIVE",
            Self::Crypto => "CRYPTO",
        }
    }

    /// value of `StockInfo::kind`
    fn kind(self) -> &'static str {
        match self {
            Self::Fund => "ETF",
            Self::Stock => "Aktie",
            Self::Derivative => "ETC",
            Self::Crypto => "Krypto",
        }
    }
}

pub async fn get_info(
    provider: Provider,
    needle: &str,
) -> Result<(StockInfo, Vec<StockExchange>), Box<dyn Error>> {
    match provider {
        Provider::OnvistaApi => api::get_info(needle).await,
        Provider::OnvistaWeb => web::get_info(needle).await,
    }
}

pub async fn get_data_realtime(
    provider: Provider,
    stock: &StockInfo,
) -> Result<Vec<RealtimePrice>, Box<dyn Error>> {
    match provider {
        Provider::OnvistaApi => api::get_data_realtime(stock).await,
        Provider::OnvistaWeb => web::get_data_realtime(stock).await,
    }
}

/// The daily prices of one exchange from `start` on, as far as the provider reaches.
pub async fn get_data_historical(
    provider: Provider,
    stock: &StockInfo,
    onvista_record_id: i32,
    start: NaiveDate,
) -> Result<Vec<HistoricalPrice>, Box<dyn Error>> {
    match provider {
        Provider::OnvistaApi => api::get_data_historical(stock, onvista_record_id, start).await,
        Provider::OnvistaWeb => web::get_data_historical(stock, onvista_record_id).await,
    }
}

/// Fills the fields that all kinds of instruments share and leaves the kind-specific ones empty.
fn parse_base_info(
    snapshot: &Value,
    entity_type: EntityType,
    title: String,
    company: Option<String>,
    currency: String,
) -> Result<StockInfo, Box<dyn Error>> {
    let instrument = &snapshot["instrument"];
    let website = get_string(&instrument["urls"]["WEBSITE"]).ok_or("error parsing website url")?;
    let onvista_url = website
        .strip_prefix(WEBSITE_URL)
        .ok_or_else(|| format!("website url {website} does not begin with {WEBSITE_URL}"))?
        .to_string();

    Ok(StockInfo {
        isin: get_string(&instrument["isin"]).ok_or("error parsing isin")?,
        wkn: get_string(&instrument["wkn"]).ok_or("error parsing wkn")?,
        title,
        kind: entity_type.kind().to_string(),
        company,
        fonds_type: None,
        focus: None,
        persistent: false,
        onvista_url,
        last_historical_update: None,
        last_realtime_update: None,
        industry_breakdown: None,
        instrument_breakdown: None,
        country_breakdown: None,
        currency_breakdown: None,
        holdings: None,
        launch_date: None,
        currency: Some(currency),
        management_type: None,
        payout_type: None,
        ter: None,
        description: None,
        benchmark_index: None,
        instrument_id: Some(
            get_string(&instrument["entityValue"]).ok_or("error parsing instrument id")?,
        ),
    })
}

/// One entry per exchange the instrument is traded on.
fn snapshot_quotes(snapshot: &Value) -> Result<&Vec<Value>, &'static str> {
    get_array(&snapshot["quoteList"]["list"]).ok_or("error parsing quote list")
}

/// Renditier values everything in euros, so a listing in another currency (Nasdaq in USD, SIX in
/// CHF) would pass its foreign prices off as euros.
fn is_euro_quote(quote: &Value) -> bool {
    get_string(&quote["isoCurrency"]).as_deref() == Some("EUR")
}

/// The euro exchanges among the quotes; an instrument without any is of no use to renditier.
fn euro_exchanges(isin: &str, quotes: &[Value]) -> Result<Vec<StockExchange>, Box<dyn Error>> {
    let exchanges = quotes
        .iter()
        .filter(|q| is_euro_quote(q))
        .map(|q| parse_exchange(isin, q).ok_or_else(|| format!("error parsing quote {q}")))
        .collect::<Result<Vec<_>, _>>()?;
    if exchanges.is_empty() {
        return Err(format!("onvista has no euro listing for {isin}").into());
    }

    Ok(exchanges)
}

fn euro_prices(quotes: &[Value]) -> Result<Vec<RealtimePrice>, Box<dyn Error>> {
    Ok(quotes
        .iter()
        .filter(|q| is_euro_quote(q))
        .map(|q| parse_price(q).ok_or_else(|| format!("error parsing quote {q}")))
        .collect::<Result<Vec<_>, _>>()?)
}

fn parse_exchange(isin: &str, quote: &Value) -> Option<StockExchange> {
    Some(StockExchange {
        isin: isin.to_string(),
        onvista_exchange_id: None,
        onvista_record_id: get_i64(&quote["market"]["idNotation"])? as i32,
        code: get_string(&quote["market"]["codeExchange"])?,
        quality: Some(get_string(&quote["codeQualityPrice"])?),
        name: get_string(&quote["market"]["name"])?,
    })
}

fn parse_price(quote: &Value) -> Option<RealtimePrice> {
    // some exchanges (e.g. Xetra for ETCs) only publish one of the two
    let (price, date) = get_f64(&quote["last"])
        .zip(get_timestamp(&quote["datetimeLast"]))
        .or_else(|| get_f64(&quote["bid"]).zip(get_timestamp(&quote["datetimeBid"])))?;

    Some(RealtimePrice {
        onvista_record_id: get_i64(&quote["market"]["idNotation"])? as i32,
        price,
        date,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use chrono::{Duration, TimeZone, Utc};
    use test_log::test;

    /// A real onvista response, trimmed to what the parsers read, from `src/onvista/fixtures`.
    pub(super) fn fixture(name: &str) -> Value {
        let path = format!(
            "{}/src/onvista/fixtures/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let json = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        serde_json::from_str(&json).unwrap()
    }

    /// Tradegate's quote of the Vanguard FTSE All-World, which has both a last and a bid price.
    fn tradegate_quote() -> Value {
        snapshot_quotes(&fixture("etf_snapshot")).unwrap()[1].clone()
    }

    #[test]
    fn test_snapshot_quotes() {
        assert_eq!(snapshot_quotes(&fixture("etf_snapshot")).unwrap().len(), 3);
    }

    #[test]
    fn test_only_euro_quotes_count() {
        let snapshot = fixture("etf_snapshot");
        let euro = snapshot_quotes(&snapshot)
            .unwrap()
            .iter()
            .filter(|q| is_euro_quote(q))
            .count();

        // the fixture's third quote is in USD
        assert_eq!(euro, 2);
        assert!(is_euro_quote(&fixture("crypto_quote")));
    }

    #[test]
    fn test_parse_exchange() {
        let exchange = parse_exchange("IE00BK5BQT80", &tradegate_quote()).unwrap();

        assert_eq!(exchange.isin, "IE00BK5BQT80");
        assert_eq!(exchange.onvista_record_id, 264715168);
        assert_eq!(exchange.onvista_exchange_id, None);
        assert_eq!(exchange.code, "GAT");
        assert_eq!(exchange.name, "Tradegate BSX");
        assert_eq!(exchange.quality.as_deref(), Some("RLT"));
    }

    #[test]
    fn test_parse_price() {
        let price = parse_price(&tradegate_quote()).unwrap();

        assert_eq!(price.onvista_record_id, 264715168);
        assert_eq!(price.price, 164.76);
        assert_eq!(
            price.date,
            Utc.with_ymd_and_hms(2026, 11, 6, 21, 3, 10).unwrap() + Duration::milliseconds(80)
        );
    }

    #[test]
    fn test_parse_price_falls_back_to_bid() {
        let mut quote = tradegate_quote();
        quote.as_object_mut().unwrap().remove("last");
        let price = parse_price(&quote).unwrap();

        assert_eq!(price.price, 164.62);
        assert_eq!(
            price.date,
            Utc.with_ymd_and_hms(2026, 11, 6, 21, 2, 1).unwrap() + Duration::milliseconds(560)
        );
    }

    #[test]
    fn test_parse_price_without_any_price() {
        let mut quote = tradegate_quote();
        let fields = quote.as_object_mut().unwrap();
        fields.remove("last");
        fields.remove("bid");

        assert!(parse_price(&quote).is_none());
    }

    #[test]
    fn test_parse_crypto_quote() {
        let quote = fixture("crypto_quote");

        let exchange = parse_exchange("EU000A2YZK67", &quote).unwrap();
        assert_eq!(exchange.onvista_record_id, 213086260);
        assert_eq!(exchange.code, "BTC");
        assert_eq!(exchange.name, "Bitstamp Currencies");
        assert_eq!(exchange.quality.as_deref(), Some("RLT"));

        let price = parse_price(&quote).unwrap();
        assert_eq!(price.onvista_record_id, 213086260);
        assert_eq!(price.price, 67957.57);
        assert_eq!(
            price.date,
            Utc.with_ymd_and_hms(2026, 11, 7, 20, 5, 47).unwrap() + Duration::milliseconds(310)
        );
    }

    pub(super) async fn check_info(provider: Provider, isin: &str, kind: &str) {
        let (info, exs) = get_info(provider, isin).await.unwrap();

        log::info!("{info:?}");
        log::info!("{exs:?}");

        assert_eq!(info.isin, isin);
        assert_eq!(info.kind, kind);
        assert_ne!(exs.len(), 0);
    }

    pub(super) async fn check_realtime(provider: Provider, isin: &str) {
        let (info, _) = get_info(provider, isin).await.unwrap();

        let data = get_data_realtime(provider, &info).await.unwrap();
        assert_ne!(data.len(), 0)
    }

    /// The prices of the instrument's first exchange from two weeks ago on.
    pub(super) async fn check_historical(provider: Provider, isin: &str) -> Vec<HistoricalPrice> {
        let (info, exs) = get_info(provider, isin).await.unwrap();

        let data = get_data_historical(
            provider,
            &info,
            exs[0].onvista_record_id,
            Utc::now()
                .with_timezone(&EXCHANGE_TIMEZONE)
                .date_naive()
                .checked_sub_signed(Duration::weeks(2))
                .unwrap(),
        )
        .await
        .unwrap();

        // (this might actually fail, the exchange could be inactive for the stock)
        assert_ne!(data.len(), 0);
        data
    }
}
