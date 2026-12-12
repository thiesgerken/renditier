//! The `onvista_web` provider: the data www.onvista.de embeds in its pages for Next.js. A page
//! carries the same snapshot the API serves, but far less history (see `get_data_historical`).

use super::json_utils::*;
use super::{
    EXCHANGE_TIMEZONE, EntityType, USER_AGENT, WEBSITE_URL, crypto, etc, etf, euro_exchanges,
    euro_prices, snapshot_quotes, stock,
};
use crate::models::*;

use chrono::NaiveDate;
use log::debug;
use serde_json::Value;
use std::error::Error;

pub(super) async fn get_info(
    needle: &str,
) -> Result<(StockInfo, Vec<StockExchange>), Box<dyn Error>> {
    let params = qstring::QString::new(vec![("searchValue", needle)]);
    // the search redirects to the page of the instrument it finds
    let data = get_page_data(&format!("/suche/?{params}")).await?;
    let snapshot = &data["snapshot"];
    let entity_type = EntityType::from_api_name(
        &get_string(&snapshot["instrument"]["entityType"]).ok_or("error parsing entity type")?,
    )?;
    debug!("recognized {needle} as {entity_type:?}");

    let info = match entity_type {
        EntityType::Fund => etf::parse_info(snapshot, &data["breakdowns"])?,
        EntityType::Stock => stock::parse_info(snapshot, &data["company"])?,
        EntityType::Derivative => etc::parse_info(snapshot)?,
        EntityType::Crypto => crypto::parse_info(snapshot)?,
    };
    let exchanges = euro_exchanges(&info.isin, snapshot_quotes(snapshot)?)?;

    Ok((info, exchanges))
}

pub(super) async fn get_data_realtime(
    stock: &StockInfo,
) -> Result<Vec<RealtimePrice>, Box<dyn Error>> {
    let data = get_page_data(&stock.onvista_url).await?;
    euro_prices(snapshot_quotes(&data["snapshot"])?)
}

/// Only stock pages carry a history, of about the last month. The other kinds get the bar of the
/// quote's current day: `fetch_historical` fetches it every few hours, and its upsert keeps
/// overwriting the bar until the close lands.
pub(super) async fn get_data_historical(
    stock: &StockInfo,
    onvista_record_id: i32,
) -> Result<Vec<HistoricalPrice>, Box<dyn Error>> {
    let data = get_page_data(&format!(
        "{}?notation={onvista_record_id}",
        stock.onvista_url
    ))
    .await?;
    let quote = &data["snapshot"]["quote"];
    // a page shows its default notation instead of one it does not know
    if get_i64(&quote["market"]["idNotation"]) != Some(onvista_record_id.into()) {
        return Err(format!(
            "onvista shows no quote of {} for notation {onvista_record_id}",
            stock.isin
        )
        .into());
    }

    match EntityType::from_kind(&stock.kind)? {
        EntityType::Stock => parse_eod_history(&data["eodHistory"], onvista_record_id),
        _ => {
            let bar = parse_day_bar(quote, onvista_record_id)
                .ok_or_else(|| format!("error parsing quote {quote}"))?;
            Ok(vec![bar])
        }
    }
}

/// Fetches a page of www.onvista.de, following redirects, and returns its data.
async fn get_page_data(path: &str) -> Result<Value, Box<dyn Error>> {
    let url = format!("{WEBSITE_URL}{path}");
    debug!("Making request to {url}");
    let resp = reqwest::Client::new()
        .get(&url)
        .header("User-Agent", USER_AGENT)
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(format!("Request to {url} unsuccessful: status {}", resp.status()).into());
    }
    let final_url = resp.url().to_string();

    parse_page_data(&resp.text().await?).map_err(|e| format!("{final_url}: {e}").into())
}

/// The data of an instrument page: the page props in the JSON that Next.js embeds for the browser.
fn parse_page_data(html: &str) -> Result<Value, Box<dyn Error>> {
    const SCRIPT_START: &str = r#"<script id="__NEXT_DATA__" type="application/json">"#;
    // Next.js escapes `<` inside the JSON, so the first `</script>` ends it
    let json = html
        .split_once(SCRIPT_START)
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map(|(json, _)| json)
        .ok_or("page has no __NEXT_DATA__")?;
    let mut next_data: Value = serde_json::from_str(json)?;
    let data = next_data
        .pointer_mut("/props/pageProps/data")
        .map(Value::take)
        .unwrap_or_default();
    if !data["snapshot"].is_object() {
        return Err("page shows no instrument".into());
    }

    Ok(data)
}

fn parse_eod_history(
    eod_history: &Value,
    onvista_record_id: i32,
) -> Result<Vec<HistoricalPrice>, Box<dyn Error>> {
    get_array(&eod_history["history"])
        .ok_or("error parsing eod history")?
        .iter()
        .map(|day| {
            parse_eod_day(day, onvista_record_id)
                .ok_or_else(|| format!("error parsing eod history entry {day}").into())
        })
        .collect()
}

fn parse_eod_day(day: &Value, onvista_record_id: i32) -> Option<HistoricalPrice> {
    Some(HistoricalPrice {
        date: exchange_date(&day["datetime"])?,
        opening: get_f64(&day["first"])?,
        closing: get_f64(&day["last"])?,
        high: get_f64(&day["high"])?,
        low: get_f64(&day["low"])?,
        volume: get_f64(&day["volume"])? as i32,
        onvista_record_id,
    })
}

fn parse_day_bar(quote: &Value, onvista_record_id: i32) -> Option<HistoricalPrice> {
    Some(HistoricalPrice {
        date: exchange_date(&quote["datetimeLast"])?,
        opening: get_f64(&quote["open"])?,
        closing: get_f64(&quote["last"])?,
        high: get_f64(&quote["high"])?,
        low: get_f64(&quote["low"])?,
        // quotes without any trading (e.g. the issuer's daily NAV) carry no volume
        volume: get_f64(&quote["totalVolume"]).unwrap_or(0.0) as i32,
        onvista_record_id,
    })
}

/// The day a timestamp falls on at the exchange, which is the day its price belongs to.
fn exchange_date(timestamp: &Value) -> Option<NaiveDate> {
    get_timestamp(timestamp).map(|t| t.with_timezone(&EXCHANGE_TIMEZONE).date_naive())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onvista::Provider;
    use crate::onvista::tests::{check_historical, check_info, check_realtime, fixture};

    use chrono::{Duration, TimeZone, Utc};
    use test_log::test;

    /// A web page fixture: the page's data, trimmed to what the parsers read.
    fn page(name: &str) -> Value {
        fixture(&format!("web_{name}_page"))
    }

    #[test]
    fn test_parse_page_data() {
        let html = r#"<html><body><div id="__next"></div><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"data":{"snapshot":{"type":"x"}}}},"page":"/aktien/[...snapshot]"}</script><script>var x = 1;</script></body></html>"#;

        assert_eq!(
            parse_page_data(html).unwrap(),
            serde_json::json!({"snapshot": {"type": "x"}})
        );
    }

    #[test]
    fn test_parse_page_data_without_instrument() {
        // what the search shows when it finds nothing
        let html = r#"<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"searchValue":"XX0000000000"}},"page":"/suche"}</script>"#;

        assert_eq!(
            parse_page_data(html).unwrap_err().to_string(),
            "page shows no instrument"
        );
        assert_eq!(
            parse_page_data("<html></html>").unwrap_err().to_string(),
            "page has no __NEXT_DATA__"
        );
    }

    #[test]
    fn test_parse_stock_info() {
        let data = page("stock");
        let info = stock::parse_info(&data["snapshot"], &data["company"]).unwrap();

        assert_eq!(info.isin, "DE0007164600");
        assert_eq!(info.kind, "Aktie");
        assert_eq!(info.onvista_url, "/aktien/SAP-Aktie-DE0007164600");
        assert!(info.description.unwrap().starts_with("Die SAP AG"));
    }

    #[test]
    fn test_parse_etf_info() {
        let data = page("etf");
        let info = etf::parse_info(&data["snapshot"], &data["breakdowns"]).unwrap();

        assert_eq!(info.isin, "IE00BK5BQT80");
        assert_eq!(info.kind, "ETF");
        assert_eq!(info.ter, Some(0.0014119));
        let holdings: Vec<Value> = serde_json::from_str(&info.holdings.unwrap()).unwrap();
        assert_eq!(holdings[0]["instrument"]["name"], "Apple");
    }

    #[test]
    fn test_parse_etc_info() {
        let info = etc::parse_info(&page("etc")["snapshot"]).unwrap();

        assert_eq!(info.isin, "DE000EWG2LD7");
        assert_eq!(info.title, "EUWAX Gold II");
        assert_eq!(info.kind, "ETC");
        assert_eq!(info.company.as_deref(), Some("Börse Stuttgart Commodities"));
        assert_eq!(
            info.onvista_url,
            "/derivate/ETCs/128897970-EWG2LD-DE000EWG2LD7"
        );
    }

    #[test]
    fn test_euro_prices_of_a_page() {
        let prices = euro_prices(snapshot_quotes(&page("etf")["snapshot"]).unwrap()).unwrap();

        // the fixture's second quote is London's in USD
        assert_eq!(prices.len(), 1);
        assert_eq!(prices[0].onvista_record_id, 262733170);
        assert_eq!(prices[0].price, 164.06);
        assert_eq!(
            prices[0].date,
            Utc.with_ymd_and_hms(2026, 12, 11, 20, 58, 41).unwrap() + Duration::milliseconds(310)
        );
    }

    #[test]
    fn test_parse_crypto_info_and_exchanges() {
        let snapshot = &page("crypto")["snapshot"];
        let info = crypto::parse_info(snapshot).unwrap();

        assert_eq!(info.isin, "EU000A2YZK67");
        assert_eq!(info.title, "Bitcoin");
        assert_eq!(info.onvista_url, "/kryptowaehrungen/Bitcoin-Euro-BTC-EUR");
        // unlike the API's, the page's quote list holds the euro quotes of all exchanges
        let exchanges = euro_exchanges(&info.isin, snapshot_quotes(snapshot).unwrap()).unwrap();
        let codes = exchanges
            .iter()
            .map(|e| e.code.as_str())
            .collect::<Vec<_>>();
        assert_eq!(codes, ["BTC", "CCD", "BFN"]);
    }

    #[test]
    fn test_parse_eod_history() {
        let history = parse_eod_history(&page("stock")["eodHistory"], 163500).unwrap();

        assert_eq!(history.len(), 3);
        let last = &history[2];
        assert_eq!(last.date, NaiveDate::from_ymd_opt(2026, 12, 11).unwrap());
        assert_eq!(last.opening, 183.1);
        assert_eq!(last.closing, 183.12);
        assert_eq!(last.high, 183.68);
        assert_eq!(last.low, 180.94);
        assert_eq!(last.volume, 2093394);
        assert_eq!(last.onvista_record_id, 163500);
    }

    #[test]
    fn test_parse_day_bar() {
        let quote = &page("etc")["snapshot"]["quote"];
        let bar = parse_day_bar(quote, 199856773).unwrap();

        // 20:50 UTC is still the same day in Germany
        assert_eq!(bar.date, NaiveDate::from_ymd_opt(2026, 12, 11).unwrap());
        assert_eq!(bar.opening, 111.5);
        assert_eq!(bar.closing, 112.51);
        assert_eq!(bar.high, 113.71);
        assert_eq!(bar.low, 111.02);
        assert_eq!(bar.volume, 61896);
    }

    #[test]
    fn test_day_bar_files_late_quotes_under_the_german_day() {
        let mut quote = page("etc")["snapshot"]["quote"].clone();
        quote["datetimeLast"] = "2026-12-11T23:30:00.000+00:00".into();

        assert_eq!(
            parse_day_bar(&quote, 199856773).unwrap().date,
            NaiveDate::from_ymd_opt(2026, 12, 12).unwrap()
        );
    }

    #[test]
    fn test_day_bar_without_volume() {
        let mut quote = page("etc")["snapshot"]["quote"].clone();
        quote.as_object_mut().unwrap().remove("totalVolume");

        assert_eq!(parse_day_bar(&quote, 199856773).unwrap().volume, 0);
    }

    #[test]
    fn test_day_bar_without_price() {
        let mut quote = page("etc")["snapshot"]["quote"].clone();
        quote.as_object_mut().unwrap().remove("last");

        assert!(parse_day_bar(&quote, 199856773).is_none());
    }

    const PROVIDER: Provider = Provider::OnvistaWeb;

    #[test(tokio::test)]
    async fn test_stock_info() {
        check_info(PROVIDER, "DE0007164600", "Aktie").await;
    }

    #[test(tokio::test)]
    async fn test_stock_realtime() {
        check_realtime(PROVIDER, "DE0007164600").await
    }

    #[test(tokio::test)]
    async fn test_stock_historical() {
        let history = check_historical(PROVIDER, "DE0007164600").await;
        assert!(history.len() > 10, "{history:?}");
    }

    #[test(tokio::test)]
    async fn test_etf_info() {
        check_info(PROVIDER, "IE00BK5BQT80", "ETF").await;
    }

    #[test(tokio::test)]
    async fn test_etf_realtime() {
        check_realtime(PROVIDER, "IE00BK5BQT80").await
    }

    #[test(tokio::test)]
    async fn test_etf_historical() {
        assert_eq!(check_historical(PROVIDER, "IE00BK5BQT80").await.len(), 1);
    }

    #[test(tokio::test)]
    async fn test_etc_info() {
        check_info(PROVIDER, "DE000EWG2LD7", "ETC").await;
    }

    #[test(tokio::test)]
    async fn test_etc_realtime() {
        check_realtime(PROVIDER, "DE000EWG2LD7").await
    }

    #[test(tokio::test)]
    async fn test_etc_historical() {
        assert_eq!(check_historical(PROVIDER, "DE000EWG2LD7").await.len(), 1);
    }

    #[test(tokio::test)]
    async fn test_crypto_info() {
        check_info(PROVIDER, "EU000A2YZK67", "Krypto").await;
    }

    #[test(tokio::test)]
    async fn test_crypto_realtime() {
        check_realtime(PROVIDER, "EU000A2YZK67").await
    }

    #[test(tokio::test)]
    async fn test_crypto_historical() {
        assert_eq!(check_historical(PROVIDER, "EU000A2YZK67").await.len(), 1);
    }

    #[test(tokio::test)]
    async fn test_unknown_notation() {
        let (info, _) = get_info("DE0007164600").await.unwrap();

        let error = get_data_historical(&info, 1).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "onvista shows no quote of DE0007164600 for notation 1"
        );
    }

    #[test(tokio::test)]
    async fn test_unknown_instrument() {
        let error = get_info("XX0000000000").await.unwrap_err();
        assert!(
            error.to_string().ends_with("page shows no instrument"),
            "{error}"
        );
    }
}
