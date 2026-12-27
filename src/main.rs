use anyhow::Result;
use prowlarr_rs::bootstrap;
use prowlarr_rs::build_app;
use prowlarr_rs::config::Config;
use prowlarr_rs::db;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,prowlarr_rs=debug".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let config = Config::from_env()?;
    let listener = tokio::net::TcpListener::bind((config.host.as_str(), config.port)).await?;
    let pool = db::connect(&config.database_url).await?;
    let state = bootstrap::sqlite_state(pool, config.api_key.clone(), config.secure_cookies)
        .await
        .with_external_url(config.external_url.clone());

    // Ensure the API key exists and is logged before serving requests.
    state.auth.api_key().await?;

    let app = build_app(state);

    tracing::info!(
        address = %format!("{}:{}", config.host, config.port),
        database = %config.database_url,
        "prowlarr-rs listening"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
