use hs_drive::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    hs_core::telemetry::init("drive");
    let config: Config = hs_core::load_config("drive")?;
    let state = hs_drive::init(&config).await?;
    hs_core::serve::serve(hs_drive::router(state), &config.listen).await
}
