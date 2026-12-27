use yoump3_lib::server::start_http_server;
use yoump3_lib::services::jobs::pump_jobs;
use yoump3_lib::{resolve_default_config, AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cfg = resolve_default_config(None);
    let port_req: u16 = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3210);

    let state = AppState::init(cfg).await?;
    let (port, handle) = start_http_server(state.clone(), port_req).await?;
    println!("YouMP3 → http://127.0.0.1:{port}");
    pump_jobs(state.clone());

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            state.shutdown();
        }
        _ = handle => {}
    }
    Ok(())
}
