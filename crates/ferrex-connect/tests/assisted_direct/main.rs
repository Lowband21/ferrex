//! Opt-in network acceptance lab. Run through ferrex-dev check with nft, tc,
//! tcpdump and conntrack on PATH. Set FERREX_ASSISTED_OUTPUT outside the source
//! tree (fresh per invocation). Only throwaway identities and synthetic payloads
//! are used. This tests stream affinity plus disabled passive path migration,
//! and the product Bridge and server route code over a relay-only link. The
//! positive controls deliberately allow relayed payloads so the packet-level
//! oracle must detect them.
#[cfg(target_os = "linux")]
mod direct;
#[cfg(target_os = "linux")]
mod http;
#[cfg(target_os = "linux")]
mod lab;
#[cfg(target_os = "linux")]
mod migration;
#[cfg(target_os = "linux")]
mod product;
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
