//! Optional directory process, normally bound to loopback behind an HTTPS proxy.
use clap::Parser;
use std::{net::SocketAddr, path::PathBuf};

#[derive(Parser, Debug)]
#[command(
    about = "Signed Ferrex addresses and expiring connection codes; never a media relay"
)]
struct Args {
    #[arg(
        long,
        env = "FERREX_DIRECTORY_BIND",
        default_value = "127.0.0.1:33211"
    )]
    bind: SocketAddr,
    #[arg(long, env = "FERREX_DIRECTORY_STATE")]
    state: PathBuf,
    #[arg(
        long,
        env = "FERREX_DIRECTORY_KEYS",
        value_delimiter = ',',
        required = true
    )]
    allow_key: Vec<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let store =
        ferrex_connect_directory::Store::open(&args.state, &args.allow_key)?;
    let listener = tokio::net::TcpListener::bind(args.bind).await?;
    axum::serve(
        listener,
        ferrex_connect_directory::router(store)
            .into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    Ok(())
}
