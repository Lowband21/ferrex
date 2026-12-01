//! Opt-in network acceptance lab. Run through ferrex-dev check with nft, tc,
//! tcpdump and conntrack on PATH. Set FERREX_ASSISTED_OUTPUT outside the source
//! tree (fresh per invocation). Only throwaway identities and synthetic payloads
//! are used. This is characterization, not a product relay mode: the migration
//! case MUST reproduce Iroh/Noq 1.5.0's known Sticky(PathId) limitation. A passing
//! suite therefore records a NO-GO for enabling assisted transport as-is.
#[cfg(target_os = "linux")]
mod direct;
#[cfg(target_os = "linux")]
mod http;
#[cfg(target_os = "linux")]
mod lab;
#[cfg(target_os = "linux")]
mod migration;
#[cfg(target_os = "linux")]
mod qlog;
#[cfg(target_os = "linux")]
mod scenarios;

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    // Must precede Tokio (or any other thread), so this test has its own harness.
    patchbay::init_userns()?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(scenarios::run())
}
#[cfg(not(target_os = "linux"))]
fn main() {
    panic!("the assisted-direct prototype requires Linux user namespaces");
}
