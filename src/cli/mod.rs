pub mod account;
pub mod data;
pub mod export;
pub mod import;
pub mod serve;
pub mod stock;
pub mod transaction;
pub mod user;

use chrono_tz::Tz;
use clap::{Arg, ArgAction, Command, crate_authors, crate_name, crate_version};
use config::ConfigError;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub fn build() -> Command {
    Command::new(crate_name!())
        .version(crate_version!())
        .author(crate_authors!())
        .about("Stock database and analysis tool")
        .arg(Arg::new("config")
                .short('c')
                .long("config")
                .value_name("file")
                .help("read configuration from this file (instead of config.* in '/etc/renditier' and renditier.* in '.')"))
        .arg(Arg::new("dump")
                .long("dump")
                .action(ArgAction::SetTrue)
                .help("dump configuration and exit"))
        .arg(Arg::new("v")
                .short('v')
                .long("verbose")
                .action(ArgAction::Count)
                .help("specify multiple times (up to three) to increase verbosity level"))
        .arg(Arg::new("database")
                .long("database")
                .help("database url [default: 'postgres://localhost/stocks']")
                .value_name("url"))
        .subcommand(user::build())
        .subcommand(account::build())
        .subcommand(transaction::build())
        .subcommand(stock::build())
        .subcommand(data::build())
        .subcommand(import::build())
        .subcommand(export::build())
        .subcommand(serve::build())
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    #[serde(skip)]
    pub verbosity: i64,
    pub database: String,
    // the users' time zone: where their days, weeks and years begin
    pub timezone: Tz,
    pub provider: crate::onvista::Provider,
    pub web: serve::Config,
    pub receipts: crate::receipts::Config,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            database: "postgres://localhost/stocks".into(),
            verbosity: 0,
            timezone: chrono_tz::Europe::Berlin,
            provider: Default::default(),
            web: Default::default(),
            receipts: Default::default(),
        }
    }
}

// set default settings and load overrides from config files
// files that are considered: basenames /etc/renditier/config and ./renditier
// fails, if additional_file does not exist or cannot be read
pub fn initialize_settings(
    additional_file: Option<&str>,
) -> config::ConfigBuilder<config::builder::DefaultState> {
    let mut settings = config::Config::builder();

    settings = if let Some(p) = additional_file {
        settings.add_source(config::File::from(Path::new(p)).required(true))
    } else {
        settings
            .add_source(config::File::with_name("/etc/renditier/config").required(false))
            .add_source(config::File::with_name("./renditier").required(false))
    };

    settings.add_source(
        config::Environment::with_prefix("RENDITIER")
            .prefix_separator("__")
            .separator("__"),
    )
}

// parse the command line flags and add them as overrides to settings
pub fn merge_settings(
    opts: &clap::ArgMatches,
    mut settings: config::ConfigBuilder<config::builder::DefaultState>,
) -> Result<config::ConfigBuilder<config::builder::DefaultState>, ConfigError> {
    let ov = ["database"];

    for x in ov.iter() {
        if let Some(y) = opts.get_one::<String>(x) {
            settings = settings.set_override(x, y.clone())?;
        }
    }

    settings = settings.set_override("verbosity", opts.get_count("v") as i64)?;

    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::onvista::Provider;

    fn parse(key: &str, value: Option<&str>) -> Result<Config, config::ConfigError> {
        let mut settings = config::Config::builder();
        if let Some(value) = value {
            settings = settings.set_override(key, value).unwrap();
        }
        settings.build().unwrap().try_deserialize()
    }

    #[test]
    fn the_time_zone_is_optional() {
        assert_eq!(
            parse("timezone", None).unwrap().timezone,
            Config::default().timezone
        );
        assert_eq!(
            parse("timezone", Some("America/New_York"))
                .unwrap()
                .timezone,
            chrono_tz::America::New_York
        );
    }

    #[test]
    fn an_unknown_time_zone_is_an_error() {
        let error = parse("timezone", Some("Mars/Olympus_Mons"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Mars/Olympus_Mons"), "{}", error);
    }

    #[test]
    fn the_provider_defaults_to_the_website() {
        assert_eq!(
            parse("provider", None).unwrap().provider,
            Provider::OnvistaWeb
        );
        assert_eq!(
            parse("provider", Some("onvista_api")).unwrap().provider,
            Provider::OnvistaApi
        );
        assert!(parse("provider", Some("yahoo")).is_err());
    }
}
