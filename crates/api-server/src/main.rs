//! Mocksmith HTTP server entry point.

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use api_server::{Config, build_app};
use storage::PgPool;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let config = Config::from_env()?;
    let filter = EnvFilter::try_new(&config.rust_log).unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let pool = storage::connect(&config.database_url)
        .await
        .context("connect to PostgreSQL")?;
    storage::migrate(&pool).await.context("run migrations")?;

    let bind = config.bind.clone();
    let app = build_app(config, pool.clone());

    spawn_maintenance(pool);
    let listener = TcpListener::bind(&bind)
        .await
        .with_context(|| format!("bind {bind}"))?;
    tracing::info!(address = %listener.local_addr()?, "mocksmith api-server listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

/// Every minute: prune each project's request logs to the retention limit.
/// Every tenth tick: delete expired projects and everything that cascades from them.
fn spawn_maintenance(pool: PgPool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        let mut tick: u64 = 0;
        loop {
            interval.tick().await;
            match storage::projects::list_projects(&pool).await {
                Ok(projects) => {
                    for project in projects {
                        if let Err(error) = storage::logs::prune_request_logs(
                            &pool,
                            &project.id,
                            storage::DEFAULT_LOG_RETENTION,
                        )
                        .await
                        {
                            tracing::warn!(%error, project_id = %project.id, "log prune failed");
                        }
                    }
                }
                Err(error) => tracing::warn!(%error, "maintenance could not list projects"),
            }
            tick = tick.wrapping_add(1);
            if tick.is_multiple_of(10) {
                match storage::projects::sweep_expired_projects(
                    &pool,
                    time::OffsetDateTime::now_utc(),
                )
                .await
                {
                    Ok(removed) if removed > 0 => {
                        tracing::info!(removed, "removed expired projects");
                    }
                    Ok(_) => {}
                    Err(error) => tracing::warn!(%error, "TTL sweep failed"),
                }
            }
        }
    });
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
