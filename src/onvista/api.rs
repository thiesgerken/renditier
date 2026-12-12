//! The `onvista_api` provider: onvista's JSON API at api.onvista.de, which also backs its website.

use super::json_utils::*;
use super::{
    EntityType, USER_AGENT, crypto, etc, etf, euro_exchanges, euro_prices, snapshot_quotes, stock,
};
use crate::models::*;

use chrono::{DateTime, NaiveDate};
use itertools::izip;
use log::debug;
use serde_json::Value;
use std::error::Error;

const API_URL: &str = "https://api.onvista.de/api/v1";

impl EntityType {
    /// The prefix of the type's own endpoints, which find an instrument by its ISIN.
    fn api_path(self) -> Option<&'static str> {
        match self {
            Self::Fund => Some("funds"),
            Self::Stock => Some("stocks"),
            Self::Derivative => Some("derivatives"),
            Self::Crypto => None,
        }
    }
}

pub(super) async fn get_info(
    needle: &str,
) -> Result<(StockInfo, Vec<StockExchange>), Box<dyn Error>> {
    let params = qstring::QString::new(vec![("searchValue", needle)]);
    let results = get_json(&format!("instruments/query?{params}")).await?;
    let hit = get_array(&results["list"])
        .and_then(|list| list.first())
        .ok_or_else(|| format!("onvista search for {needle} returned nothing"))?;
    let entity_type = EntityType::from_api_name(
        &get_string(&hit["entityType"]).ok_or("error parsing entity type")?,
    )?;
    let isin = get_string(&hit["isin"]).ok_or("error parsing isin")?;
    debug!("recognized {needle} as {entity_type:?} {isin}");

    let snapshot = match entity_type {
        EntityType::Crypto => {
            let entity_value =
                get_string(&hit["entityValue"]).ok_or("error parsing entity value")?;
            get_crypto_snapshot(&entity_value).await?
        }
        _ => get_instrument_json(entity_type, &isin, "snapshot").await?,
    };
    let info = match entity_type {
        EntityType::Fund => etf::parse_info(
            &snapshot,
            &get_instrument_json(entity_type, &isin, "breakdowns").await?,
        )?,
        EntityType::Stock => stock::parse_info(
            &snapshot,
            &get_instrument_json(entity_type, &isin, "company_snapshot").await?,
        )?,
        EntityType::Derivative => etc::parse_info(&snapshot)?,
        EntityType::Crypto => crypto::parse_info(&snapshot)?,
    };
    let quotes = match entity_type {
        EntityType::Crypto => vec![get_crypto_quote(&isin).await?],
        _ => snapshot_quotes(&snapshot)?.clone(),
    };
    let exchanges = euro_exchanges(&info.isin, &quotes)?;

    Ok((info, exchanges))
}

pub(super) async fn get_data_realtime(
    stock: &StockInfo,
) -> Result<Vec<RealtimePrice>, Box<dyn Error>> {
    let entity_type = EntityType::from_kind(&stock.kind)?;
    let quotes = match entity_type {
        EntityType::Crypto => vec![get_crypto_quote(&stock.isin).await?],
        _ => {
            let snapshot = get_instrument_json(entity_type, &stock.isin, "snapshot").await?;
            snapshot_quotes(&snapshot)?.clone()
        }
    };

    euro_prices(&quotes)
}

pub(super) async fn get_data_historical(
    stock: &StockInfo,
    onvista_record_id: i32,
    start: NaiveDate,
) -> Result<Vec<HistoricalPrice>, Box<dyn Error>> {
    let entity_type = EntityType::from_kind(&stock.kind)?;
    let history = get_json(&format!(
        "instruments/{}/ISIN:{}/eod_history?idNotation={onvista_record_id}&range=Y5&startDate={}",
        entity_type.api_name(),
        stock.isin,
        start.format("%Y-%m-%d"),
    ))
    .await?;

    let dates = get_array(&history["datetimeLast"])
        .ok_or("error obtaining dates")?
        .iter()
        .map(|t| {
            get_i64(t)
                .and_then(|secs| DateTime::from_timestamp(secs, 0))
                .map(|datetime| datetime.date_naive())
                .ok_or_else(|| format!("error parsing date {t}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let column = |name: &str| {
        get_array(&history[name])
            .ok_or_else(|| format!("error obtaining {name} values"))?
            .iter()
            .map(|x| get_f64(x).ok_or_else(|| format!("error parsing {name} value {x}")))
            .collect::<Result<Vec<_>, _>>()
    };

    Ok(izip!(
        dates,
        column("first")?,
        column("last")?,
        column("low")?,
        column("high")?,
        column("volume")?
    )
    .map(
        |(date, opening, closing, low, high, volume)| HistoricalPrice {
            date,
            opening,
            closing,
            low,
            high,
            volume: volume as i32,
            onvista_record_id,
        },
    )
    // onvista fills days before an instrument existed (e.g. Ether before 2015-08) with zeros,
    // which are no prices
    .filter(|p| p.closing > 0.0)
    .collect())
}

/// Fetches one of the per-instrument endpoints, e.g. `snapshot`.
async fn get_instrument_json(
    entity_type: EntityType,
    isin: &str,
    endpoint: &str,
) -> Result<Value, Box<dyn Error>> {
    let api_path = entity_type
        .api_path()
        .ok_or_else(|| format!("onvista has no {entity_type:?} endpoints"))?;
    get_json(&format!("{api_path}/ISIN:{isin}/{endpoint}")).await
}

/// onvista does not find the snapshot of a crypto currency by its ISIN, only by its entity value
/// (e.g. `BTCEUR`).
async fn get_crypto_snapshot(entity_value: &str) -> Result<Value, Box<dyn Error>> {
    get_json(&format!(
        "instruments/{}/{entity_value}/snapshot",
        EntityType::Crypto.api_name()
    ))
    .await
}

/// The quote of a crypto currency on onvista's default exchange for it (e.g. Bitstamp for Bitcoin,
/// CoinDesk Data for Ether), the one exchange renditier tracks it on. The snapshot's quote list is
/// no alternative: it holds Bitfinex quotes in EUR and USD alike.
async fn get_crypto_quote(isin: &str) -> Result<Value, Box<dyn Error>> {
    get_json(&format!(
        "instruments/{}/ISIN:{isin}/quote",
        EntityType::Crypto.api_name()
    ))
    .await
}

async fn get_json(path: &str) -> Result<Value, Box<dyn Error>> {
    let url = format!("{API_URL}/{path}");
    debug!("Making request to {url}");
    let resp = reqwest::Client::new()
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(format!("Request to {url} unsuccessful: status {}", resp.status()).into());
    }

    Ok(serde_json::from_str(&resp.text().await?)?)
}

/// Live tests against api.onvista.de, which CI skips by name (see `.gitea/workflows/ci.yml`).
#[cfg(test)]
mod tests {
    use crate::onvista::Provider;
    use crate::onvista::tests::{check_historical, check_info, check_realtime};

    use test_log::test;

    const PROVIDER: Provider = Provider::OnvistaApi;

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_stock_info() {
        check_info(PROVIDER, "DE0007164600", "Aktie").await;
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_stock_realtime() {
        check_realtime(PROVIDER, "DE0007164600").await
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_stock_historical() {
        let data = check_historical(PROVIDER, "DE0007164600").await;
        assert!(data.iter().any(|p| p.closing != p.opening));
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_etf_info() {
        check_info(PROVIDER, "IE00BK5BQT80", "ETF").await;
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_etf_realtime() {
        check_realtime(PROVIDER, "IE00BK5BQT80").await
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_etf_historical() {
        let data = check_historical(PROVIDER, "IE00BK5BQT80").await;
        assert!(data.iter().any(|p| p.closing != p.opening));
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_etc_info() {
        check_info(PROVIDER, "DE000EWG2LD7", "ETC").await;
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_etc_realtime() {
        check_realtime(PROVIDER, "DE000EWG2LD7").await
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_etc_historical() {
        let data = check_historical(PROVIDER, "DE000EWG2LD7").await;
        assert!(data.iter().any(|p| p.closing != p.opening));
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_crypto_info() {
        check_info(PROVIDER, "EU000A2YZK67", "Krypto").await;
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_crypto_realtime() {
        check_realtime(PROVIDER, "EU000A2YZK67").await
    }

    #[test(tokio::test)]
    #[ignore = "api.onvista.de answers 429 (bot protection) since 2026-12-04"]
    async fn test_crypto_historical() {
        let data = check_historical(PROVIDER, "EU000A2YZK67").await;
        assert!(data.iter().any(|p| p.closing != p.opening));
    }
}
