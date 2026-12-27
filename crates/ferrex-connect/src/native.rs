//! Process-owned runtime for native shells whose constructors are synchronous.
use std::sync::{Arc, OnceLock};

use crate::{
    Bridge, BridgePath, BridgeStatus, ConnectionDescriptor, PathTiming,
    TransferBytes,
};

pub(crate) fn runtime() -> anyhow::Result<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, std::io::Error>> =
        OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("ferrex-connect")
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|_| anyhow::anyhow!("Could not start the connection runtime"))
}

/// Owns a local bridge independently of UI executors. Dropping or closing stops
/// every request, body and upgrade. Clones of an HTTP client do not own it.
#[derive(Debug)]
pub struct NativeConnection {
    bridge: Arc<Bridge>,
}

impl NativeConnection {
    /// Foreign executors do not supply Tokio; discovery uses our owned runtime.
    pub async fn resolve_link(
        input: String,
    ) -> anyhow::Result<ConnectionDescriptor> {
        runtime()?
            .spawn(async move {
                crate::discovery::resolve_connection_link(&input).await
            })
            .await?
    }

    /// Bind local sockets only. The first request dials asynchronously. A short
    /// constructor thread avoids nesting block_on inside a host Tokio runtime.
    pub fn start(descriptor: ConnectionDescriptor) -> anyhow::Result<Self> {
        let runtime = runtime()?;
        let bridge = std::thread::Builder::new()
            .name("ferrex-connect-bind".into())
            .spawn(move || runtime.block_on(Bridge::start(descriptor)))?
            .join()
            .map_err(|_| {
                anyhow::anyhow!("Could not start the direct connection")
            })??;
        Ok(Self {
            bridge: Arc::new(bridge),
        })
    }

    /// Secret local route; never persist or display this URL.
    pub fn base_url(&self) -> &str {
        self.bridge.base_url()
    }
    pub fn status(&self) -> BridgeStatus {
        self.bridge.status()
    }
    /// Cancellable observation, independent of optional timing samples.
    pub async fn path_changed(&self, after: BridgePath) -> BridgePath {
        self.bridge.path_changed(after).await
    }

    pub fn transferred(&self) -> TransferBytes {
        self.bridge.transferred()
    }

    /// Attach the same bounded observer as [Bridge::observe_paths].
    pub fn observe_paths(
        &self,
        revision: impl Fn() -> u64 + Send + Sync + 'static,
        report: impl Fn(u64, PathTiming) + Send + Sync + 'static,
    ) -> bool {
        self.bridge.observe_paths(revision, report)
    }

    /// Non-blocking hint from the host's connectivity monitor.
    pub fn network_changed(&self) {
        self.bridge.network_changed();
    }

    pub async fn connect(&self) -> anyhow::Result<()> {
        let bridge = self.bridge.clone();
        runtime()?
            .spawn(async move { bridge.connect().await })
            .await?
    }

    /// Cancellation is immediate; the returned task joins the owned work.
    pub fn close(&self) -> tokio::task::JoinHandle<()> {
        self.bridge.cancel();
        let bridge = self.bridge.clone();
        runtime()
            .expect("runtime belongs to this connection")
            .spawn(async move { bridge.close().await })
    }
}

impl Drop for NativeConnection {
    fn drop(&mut self) {
        drop(self.close());
    }
}
