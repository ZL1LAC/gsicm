use std::env;
use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::PathBuf;

use axum::Router;
use fs2::FileExt;
use gsicm::api::{AppState, router};
use gsicm::store::Store;
use tokio::net::TcpListener;
use tower_http::services::{ServeDir, ServeFile};

fn project_root() -> PathBuf {
    env::var_os("GSICM_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::current_dir().expect("Cannot read current directory"))
}

fn acquire_process_lock(data_dir: &PathBuf) -> Result<File, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join("manager.lock");
    let mut lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.try_lock_exclusive()
        .map_err(|_| "A manager is already using this data directory.")?;
    lock.set_len(0)?;
    lock.seek(SeekFrom::Start(0))?;
    write!(lock, "{}", std::process::id())?;
    lock.sync_all()?;
    Ok(lock)
}

fn listen_address() -> Result<SocketAddr, Box<dyn std::error::Error>> {
    let host = env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = env::var("PORT")
        .unwrap_or_else(|_| "3210".into())
        .parse::<u16>()?;
    let address: SocketAddr = format!("{host}:{port}").parse()?;
    if env::var("GSICM_PUBLIC").as_deref() != Ok("1") && !address.ip().is_loopback() {
        return Err("Non-loopback listening requires GSICM_PUBLIC=1.".into());
    }
    Ok(address)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = project_root();
    let data_dir = env::var_os("GSICM_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("data"));
    let _lock = acquire_process_lock(&data_dir)?;
    let store = Store::open(&data_dir)?;
    let address = listen_address()?;
    let listener = TcpListener::bind(address).await?;

    let state = AppState::new(store, root.clone());
    let app: Router = router(state).fallback_service(
        ServeDir::new(root.join("dist"))
            .not_found_service(ServeFile::new(root.join("dist").join("index.html"))),
    );

    println!("GSICM is ready at http://{address}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to listen for Ctrl+C");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
