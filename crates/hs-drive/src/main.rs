use hs_drive::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    hs_core::telemetry::init("drive");
    let config: Config = hs_core::load_config("drive")?;
    let state = hs_drive::init(&config).await?;
    tokio::spawn(hs_drive::sweep::run(state.clone()));
    tokio::spawn(hs_drive::thumbs::run_worker(state.clone()));
    hs_core::serve::serve(hs_drive::router(state), &config.listen).await
}
