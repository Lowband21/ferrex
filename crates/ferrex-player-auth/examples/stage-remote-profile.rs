//! Prepare an isolated staging desktop using the ordinary authentication owner.
use anyhow::{Context, Result, ensure};
use ferrex_player_api::ApiClient;
use ferrex_player_auth::{AuthManager, DeviceIdentity, storage::AuthStorage};
use std::path::PathBuf;

#[tokio::main]
async fn main() -> Result<()> {
    let config = PathBuf::from(
        std::env::var("XDG_CONFIG_HOME")
            .context("explicit isolated profile required")?,
    );
    ensure!(
        config.starts_with("/tmp/ferrex-remote-reset/staging/desktop-profile"),
        "staging helper requires its isolated desktop profile"
    );
    let _owner = DeviceIdentity::claim_profile()?;
    let credentials: serde_json::Value =
        serde_json::from_slice(&std::fs::read(
            "/tmp/ferrex-remote-reset/staging/account-private.json",
        )?)?;
    let origin = "https://ferrex.example.ts.net:8443";
    let storage = AuthStorage::new()?;
    storage.save_selected_endpoint(origin, None)?;
    let manager = AuthManager::new(ApiClient::new(origin.into()));
    let result = manager
        .authenticate_device(
            credentials["username"].as_str().context("username")?.into(),
            credentials["password"].as_str().context("password")?.into(),
            true,
        )
        .await?;
    let device = DeviceIdentity::load()
        .await?
        .context("ordinary identity missing")?;
    ensure!(
        manager.load_stored_auth().await?.is_some(),
        "ordinary encrypted sign-in was not retained"
    );
    println!(
        "{}",
        serde_json::json!({"device_id":device.id,"account_id":result.user.id,"authentication":"ordinary AuthManager device sign-in with encrypted profile storage","hardware_acceptance":"unrun"})
    );
    Ok(())
}
