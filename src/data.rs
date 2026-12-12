use crate::analysis::price::to_market_time;
use crate::models::*;
use crate::onvista;
use crate::schema::stock_exchanges::dsl::*;
use crate::schema::stock_infos::dsl::*;
use crate::schema::*;

use chrono::{Duration, NaiveDate, TimeZone, Utc};
use diesel::{
    prelude::*,
    r2d2::{ConnectionManager, Pool},
    upsert::excluded,
};
use log::{error, info, warn};
use std::error::Error;
use std::iter::successors;

/// The securities the server keeps fetching data for: those someone holds (their units, summed over
/// all users' transactions, are not zero) and those watched with `stock --add`. A sold-out
/// position's value no longer depends on new prices, and some of those securities are gone from
/// onvista (e.g. a delisted ETF), so fetching them only produces errors.
pub fn load_tracked_stocks(connection: &mut PgConnection) -> QueryResult<Vec<StockInfo>> {
    let held_isins = transactions::table
        .group_by(transactions::isin)
        .select((transactions::isin, diesel::dsl::sum(transactions::units)))
        .load::<(String, Option<f64>)>(connection)?
        .into_iter()
        // fractional units bought and sold back do not cancel exactly in binary
        .filter(|(_, units)| units.is_some_and(|u| u.abs() >= 1e-9))
        .map(|(held_isin, _)| held_isin)
        .collect::<Vec<_>>();

    stock_infos
        .filter(
            crate::schema::stock_infos::isin
                .eq_any(held_isins)
                .or(persistent),
        )
        .load(connection)
}

/// Re-reads the instruments' master data from onvista and returns the ISINs that failed. onvista
/// reclassifies instruments over time (e.g. a fund that becomes an ETC), and the stored kind
/// picks the endpoints its prices come from, so a stale kind cuts an instrument off from prices.
pub async fn refresh_infos(
    pool: Pool<ConnectionManager<PgConnection>>,
    provider: onvista::Provider,
    stocks: &[StockInfo],
) -> Result<Vec<String>, Box<dyn Error>> {
    let mut connection = pool.get()?;
    let mut failed_isins = Vec::new();

    for stock in stocks {
        let new_info = match onvista::get_info(provider, &stock.isin).await {
            Ok((new_info, _)) => new_info,
            Err(e) => {
                error!("Error obtaining stock info for {}: {}", stock.isin, e);
                failed_isins.push(stock.isin.clone());
                continue;
            }
        };
        // onvista only provides the instrument data, the rest is our own bookkeeping
        let new_info = StockInfo {
            persistent: stock.persistent,
            last_historical_update: stock.last_historical_update,
            last_realtime_update: stock.last_realtime_update,
            ..new_info
        };
        if new_info.kind != stock.kind {
            warn!(
                "onvista reclassified {} from {} to {}",
                stock.isin, stock.kind, new_info.kind
            );
        }

        diesel::update(stock_infos.filter(crate::schema::stock_infos::isin.eq(&stock.isin)))
            .set(new_info)
            .execute(&mut connection)?;
        info!("Updated stock info for {}", stock.isin);
    }

    Ok(failed_isins)
}

pub async fn fetch_realtime(
    pool: Pool<ConnectionManager<PgConnection>>,
    provider: onvista::Provider,
    stocks: &[&StockInfo],
) -> Result<(), Box<dyn Error>> {
    let mut connection = pool.get()?;
    let exs = stock_exchanges
        .filter(crate::schema::stock_exchanges::dsl::isin.eq_any(stocks.iter().map(|s| &s.isin)))
        .load::<StockExchange>(&mut connection)?;

    for s in stocks {
        match onvista::get_data_realtime(provider, s).await {
            Ok(data) => {
                let original_len = data.len();
                let data = data
                    .into_iter()
                    .filter(|d| {
                        exs.iter()
                            .any(|e| e.onvista_record_id == d.onvista_record_id)
                    })
                    .collect::<Vec<_>>();

                if data.len() < original_len {
                    warn!(
                        "Throwing away {} realtime data record(s) (of {}) for {} because they belong to unknown exchanges",
                        original_len - data.len(),
                        original_len,
                        s.isin
                    );
                }

                let row_count = diesel::insert_into(crate::schema::realtime_prices::table)
                    .values(&data)
                    .on_conflict_do_nothing()
                    .execute(&mut connection)?;

                info!(
                    "Inserted {} row(s) of realtime data (of {}) for {}",
                    row_count,
                    data.len(),
                    s.isin
                );
            }
            Err(e) => {
                error!("Error obtaining realtime data for {}: {}", s.isin, e);
            }
        }

        let now = Utc::now();
        diesel::update(stock_infos.filter(crate::schema::stock_infos::isin.eq(&s.isin)))
            .set(crate::schema::stock_infos::last_realtime_update.eq(now))
            .execute(&mut connection)?;
    }

    Ok(())
}

pub async fn fetch_historical(
    pool: Pool<ConnectionManager<PgConnection>>,
    provider: onvista::Provider,
    stocks: &[&StockInfo],
) -> Result<(), Box<dyn Error>> {
    let mut connection = pool.get()?;

    let mut exs = stock_exchanges
        .filter(crate::schema::stock_exchanges::dsl::isin.eq_any(stocks.iter().map(|s| &s.isin)))
        .load::<StockExchange>(&mut connection)?;
    exs.sort_by(exchange_comparison);

    for s in stocks {
        let now = Utc::now();

        for ex in exs.iter().filter(|&e| e.isin == s.isin).take(4) {
            let newest_stored_day = historical_prices::table
                .filter(historical_prices::dsl::onvista_record_id.eq(ex.onvista_record_id))
                .select(diesel::dsl::max(historical_prices::dsl::date))
                .first::<Option<NaiveDate>>(&mut connection)?
                .map(|d| Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0).unwrap()))
                .unwrap_or_else(|| now.checked_sub_signed(Duration::weeks(15 * 52)).unwrap());

            let grab_dates = successors(
                newest_stored_day.checked_sub_signed(Duration::weeks(2)),
                |t| t.checked_add_signed(Duration::weeks(4 * 52)),
            )
            .take_while(|&t| t < now);

            for t in grab_dates {
                info!(
                    "Requesting historical data for {} @ {} starting from {}",
                    ex.isin, ex.code, t
                );

                match onvista::get_data_historical(
                    provider,
                    s,
                    ex.onvista_record_id,
                    to_market_time(t).date(),
                )
                .await
                {
                    Ok(batch) => {
                        // a re-fetch must overwrite already stored days, so that corrected
                        // prices actually reach the database
                        let row_count = diesel::insert_into(historical_prices::table)
                            .values(&batch)
                            .on_conflict((
                                historical_prices::date,
                                historical_prices::onvista_record_id,
                            ))
                            .do_update()
                            .set((
                                historical_prices::opening.eq(excluded(historical_prices::opening)),
                                historical_prices::closing.eq(excluded(historical_prices::closing)),
                                historical_prices::high.eq(excluded(historical_prices::high)),
                                historical_prices::low.eq(excluded(historical_prices::low)),
                                historical_prices::volume.eq(excluded(historical_prices::volume)),
                            ))
                            .execute(&mut connection)?;

                        info!(
                            "Upserted {} row(s) of historical data (of {}) for {} @ {}",
                            row_count,
                            batch.len(),
                            s.isin,
                            ex.code
                        );
                    }
                    Err(x) => {
                        error!("Error updating data for {} @ {}: {:?}", s.isin, ex.code, x)
                    }
                }

                tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
            }
        }

        // note that this is set in any case, even if the request fails.
        diesel::update(stock_infos.filter(crate::schema::stock_infos::isin.eq(&s.isin)))
            .set(crate::schema::stock_infos::last_historical_update.eq(now))
            .execute(&mut connection)?;
    }

    Ok(())
}

pub fn exchange_comparison(a: &StockExchange, b: &StockExchange) -> std::cmp::Ordering {
    let exchange_favorites = [
        "GER", "FRA", "GAT", "QUO", "LUSG", "STU", "HAM", "MUN", "BER", "DUS",
    ];

    let idx_a = exchange_favorites.iter().position(|&e| a.code == e);
    let idx_b = exchange_favorites.iter().position(|&e| b.code == e);

    match (idx_a, idx_b) {
        (None, None) => std::cmp::Ordering::Equal,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(i_a), Some(i_b)) => i_a.cmp(&i_b),
        (_, _) => std::cmp::Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    // not `super::*`: the column names it brings in (e.g. `kind`) break `assert_eq!`
    use super::load_tracked_stocks;
    use crate::models::*;
    use crate::schema::*;

    use chrono::Utc;
    use diesel::prelude::*;

    fn stock_info(isin_: &str) -> StockInfo {
        StockInfo {
            isin: isin_.into(),
            wkn: "FIC001".into(),
            title: format!("FIC-Fictional {isin_}"),
            kind: "ETF".into(),
            company: None,
            fonds_type: None,
            focus: None,
            persistent: false,
            onvista_url: String::new(),
            last_historical_update: None,
            last_realtime_update: None,
            industry_breakdown: None,
            instrument_breakdown: None,
            country_breakdown: None,
            currency_breakdown: None,
            holdings: None,
            launch_date: None,
            currency: Some("EUR".into()),
            management_type: None,
            payout_type: None,
            ter: None,
            description: None,
            benchmark_index: None,
            instrument_id: None,
        }
    }

    /// Needs a scratch Postgres database (its contents are rolled back):
    /// `RENDITIER_TEST_DATABASE=postgres://... cargo test -- --ignored`
    #[test]
    #[ignore = "needs a database in RENDITIER_TEST_DATABASE"]
    fn sold_out_stocks_are_not_tracked_unless_watched() {
        const HELD: &str = "XF0000000012";
        const SOLD_OUT: &str = "XF0000000020";
        const WATCHED: &str = "XF0000000038";

        let mut connection = crate::test_connection();
        connection.test_transaction::<_, diesel::result::Error, _>(|c| {
            let user: User = diesel::insert_into(users::table)
                .values(NewUser {
                    name: "rudolph".into(),
                    full_name: "Rudolph".into(),
                    hash: String::new(),
                })
                .get_result(c)?;
            let account: Account = diesel::insert_into(accounts::table)
                .values(NewAccount {
                    user_id: user.id,
                    name: "Depot".into(),
                    iban: None,
                })
                .get_result(c)?;
            diesel::insert_into(stock_infos::table)
                .values(vec![
                    stock_info(HELD),
                    stock_info(SOLD_OUT),
                    StockInfo {
                        persistent: true,
                        ..stock_info(WATCHED)
                    },
                ])
                .execute(c)?;

            // 0.1 + 0.2 - 0.3 is not exactly zero in binary
            let bookings = [
                (SOLD_OUT, 0.1),
                (SOLD_OUT, 0.2),
                (SOLD_OUT, -0.3),
                (HELD, 2.5),
            ];
            diesel::insert_into(transactions::table)
                .values(
                    bookings
                        .iter()
                        .map(|&(isin_, units)| NewTransaction {
                            account_id: account.id,
                            isin: isin_.into(),
                            date: Utc::now(),
                            units,
                            amount: 0,
                            fees: 0,
                            onvista_exchange_id: None,
                            comments: String::new(),
                            exchange: None,
                            receipt_number: None,
                        })
                        .collect::<Vec<_>>(),
                )
                .execute(c)?;

            let mut tracked = load_tracked_stocks(c)?
                .into_iter()
                .map(|s| s.isin)
                .filter(|isin_| [HELD, SOLD_OUT, WATCHED].contains(&isin_.as_str()))
                .collect::<Vec<_>>();
            tracked.sort();
            assert_eq!(tracked, [HELD, WATCHED]);
            Ok(())
        });
    }
}
