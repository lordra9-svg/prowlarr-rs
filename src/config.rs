use std::env;

use anyhow::{Context, Result};

#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub api_key: Option<String>,
    pub secure_cookies: bool,
    pub external_url: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let host = env::var("PROWLARR_RS_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let port = env::var("PROWLARR_RS_PORT")
            .ok()
            .map(|value| {
                value
                    .parse::<u16>()
                    .context("PROWLARR_RS_PORT must be a number")
            })
            .transpose()?
            .unwrap_or(9696);
        let database_url = env::var("PROWLARR_RS_DATABASE_URL")
            .unwrap_or_else(|_| "sqlite://data/prowlarr-rs.db?mode=rwc".to_string());
        let api_key = env::var("PROWLARR_RS_API_KEY").ok();
        let secure_cookies = env::var("PROWLARR_RS_SECURE_COOKIES")
            .map(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
        let external_url = env::var("PROWLARR_RS_EXTERNAL_URL")
            .ok()
            .map(|value| value.trim().trim_end_matches('/').to_string())
            .filter(|value| !value.is_empty());
        if let Some(value) = external_url.as_deref() {
            let parsed = url::Url::parse(value)
                .with_context(|| "PROWLARR_RS_EXTERNAL_URL must be a valid URL")?;
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.query().is_some()
                || parsed.fragment().is_some()
            {
                anyhow::bail!(
                    "PROWLARR_RS_EXTERNAL_URL must be an http(s) base URL without credentials, query or fragment"
                );
            }
        }

        Ok(Self {
            host,
            port,
            database_url,
            api_key,
            secure_cookies,
            external_url,
        })
    }
}
