//! Authenticated virtual controller and pushed-roster assertion. Never hardware proof.
use anyhow::{Context, Result, bail};
use clap::Parser;
use ferrex_remote_core::wire::*;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::{collections::BTreeSet, path::PathBuf, time::Duration};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{
        Message, client::IntoClientRequest, protocol::WebSocketConfig,
    },
};
use uuid::Uuid;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    endpoint: String,
    /// Private file containing only the bearer token; never put credentials in argv.
    #[arg(long)]
    token_file: PathBuf,
    #[arg(long)]
    device_id: Uuid,
    /// JSON array of device natural keys and required current facts.
    #[arg(long)]
    expect_file: PathBuf,
    /// QA observation budget, not a product timeout.
    #[arg(long, default_value_t = 10_000)]
    within_ms: u64,
    /// Optional existing typed Intent JSON to submit once after Welcome.
    #[arg(long)]
    intent_file: Option<PathBuf>,
    #[arg(long)]
    intent_id: Option<Uuid>,
}
#[derive(Deserialize)]
struct Expected {
    device_id: Uuid,
    #[serde(default = "online")]
    presence: Presence,
    session: Option<SessionId>,
    rendering: Option<Rendering>,
    role: Option<Role>,
    accepts_remote_start: Option<bool>,
}
fn online() -> Presence {
    Presence::Online
}
fn matches(roster: &Roster, account: Uuid, expected: &[Expected]) -> bool {
    expected.iter().all(|e| {
        roster.devices.iter().any(|d| {
            d.key.account_id == account
                && d.key.client_device_id == e.device_id
                && d.presence == e.presence
                && e.accepts_remote_start
                    .is_none_or(|v| d.state.accepts_remote_start == v)
                && e.session.is_none_or(|v| {
                    d.state.session.as_ref().is_some_and(|s| s.id == v)
                })
                && e.rendering.is_none_or(|v| {
                    d.state.session.as_ref().is_some_and(|s| s.rendering == v)
                })
                && e.role.is_none_or(|v| {
                    d.state.session.as_ref().is_some_and(|s| s.role == v)
                })
        })
    })
}
async fn observe(args: &Args) -> Result<()> {
    let expected: Vec<Expected> =
        serde_json::from_slice(&std::fs::read(&args.expect_file)?)?;
    let token = std::fs::read_to_string(&args.token_file)?;
    let intent = args
        .intent_file
        .as_ref()
        .map(|p| -> Result<Intent> {
            Ok(serde_json::from_slice(&std::fs::read(p)?)?)
        })
        .transpose()?;
    let intent_id = args.intent_id.unwrap_or_else(Uuid::new_v4);
    let mut request = args
        .endpoint
        .as_str()
        .into_client_request()
        .context("invalid remote URL")?;
    request
        .headers_mut()
        .insert("Authorization", format!("Bearer {}", token.trim()).parse()?);
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_MESSAGE_BYTES);
    config.max_frame_size = Some(MAX_MESSAGE_BYTES);
    let started = std::time::Instant::now();
    let (mut socket, _) =
        connect_async_with_config(request, Some(config), false)
            .await
            .context("remote handshake failed")?;
    let hello = ClientFrame::Hello(Hello {
        protocol: PROTOCOL,
        party_version: None,
        run: Uuid::new_v4(),
        roles: Limited::new(vec![LinkRole::Controller]).unwrap(),
        platform: Text::new("ferrexctl-virtual-controller").unwrap(),
        caps: Caps::default(),
        state: DeviceState {
            name: Text::new("Remote acceptance observer").unwrap(),
            accepts_remote_start: false,
            background: false,
            volume_ppm: 1_000_000,
            session: None,
            last_intents: Limited::default(),
        },
    });
    socket
        .send(Message::Text(serde_json::to_string(&hello)?.into()))
        .await?;
    let mut welcome = None;
    let mut roster_matches = false;
    let mut intent_done = intent.is_none();
    let mut ping = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = ping.tick() => {
                let frame = ClientFrame::Ping { c0: started.elapsed().as_micros() as u64, rtt_us: None };
                socket.send(Message::Text(serde_json::to_string(&frame)?.into())).await?;
            }
            message = socket.next() => {
                let message = message.context("remote closed before observations")?.context("remote read failed")?;
                let frame = match message {
                    Message::Text(text) => serde_json::from_str::<ServerFrame>(&text).context("invalid remote frame")?,
                    Message::Ping(bytes) => { socket.send(Message::Pong(bytes)).await?; continue; },
                    Message::Pong(_) => continue,
                    _ => bail!("remote closed before observations"),
                };
                match frame {
                    ServerFrame::Welcome { you, boot_id, .. } => {
                        if welcome.is_some() || you.client_device_id != args.device_id { bail!("unexpected virtual device identity"); }
                        welcome = Some((you, boot_id));
                        println!("{}", json!({"event":"Welcome","device":you.client_device_id,"boot_id":boot_id,"elapsed_us":started.elapsed().as_micros()}));
                        if let Some(intent) = &intent {
                            socket.send(Message::Text(serde_json::to_string(&ClientFrame::Intent { id:intent_id, intent:intent.clone() })?.into())).await?;
                            println!("{}",json!({"event":"IntentSubmitted","id":intent_id,"elapsed_us":started.elapsed().as_micros()}));
                        }
                    }
                    ServerFrame::Roster(roster) => {
                        let (you, boot) = welcome.context("roster preceded Welcome")?;
                        if roster.boot_id != boot || roster.devices.iter().any(|d| d.key.account_id != you.account_id)
                            || roster.devices.iter().map(|d| d.key).collect::<BTreeSet<_>>().len() != roster.devices.len() { bail!("roster identity mismatch"); }
                        roster_matches = matches(&roster, you.account_id, &expected);
                        println!("{}",json!({"event":"Roster","boot_id":boot,"rev":roster.rev,"elapsed_us":started.elapsed().as_micros(),"matches":roster_matches,
                            "devices":roster.devices.iter().map(|d| json!({"device":d.key.client_device_id,"presence":d.presence,"accepts_remote_start":d.state.accepts_remote_start,"session":d.state.session.as_ref().map(|s| json!({"id":s.id,"item":s.item.id,"owner_rev":s.owner_rev,"rendering":s.rendering,"role":s.role}))})).collect::<Vec<_>>() }));
                    }
                    ServerFrame::IntentStatus { id, status } if id == intent_id => {
                        let label = match status { Status::Accepted => "Accepted", Status::Confirm {..} => "Confirm", Status::Done => { intent_done=true; "Done" }, Status::Failed {..} => { println!("{}",json!({"event":"IntentStatus","id":id,"status":"Failed","elapsed_us":started.elapsed().as_micros()}));bail!("submitted intent failed"); } };
                        println!("{}",json!({"event":"IntentStatus","id":id,"status":label,"elapsed_us":started.elapsed().as_micros()}));
                    }
                    ServerFrame::Error { code } => { println!("{}",json!({"event":"Error","code":code}));bail!("remote terminal error"); },
                    _ => {}
                }
                if roster_matches && intent_done {
                    socket.send(Message::Text(serde_json::to_string(&ClientFrame::Bye)?.into())).await?;
                    println!("{}",json!({"status":"pass","scope":"virtual_socket_roster_only","elapsed_us":started.elapsed().as_micros(),"hardware_acceptance":"unrun"}));
                    return Ok(());
                }
            }
        }
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args = Args::parse();
    let outcome = tokio::time::timeout(
        Duration::from_millis(args.within_ms),
        observe(&args),
    )
    .await;
    if !matches!(outcome, Ok(Ok(()))) {
        // Avoid echoing URL, credentials, HTTP response headers or native private text.
        eprintln!(
            "{}",
            json!({"status":"pending","reason":"required_live_observations_missing_or_transport_failed","scope":"virtual_socket_roster_only","hardware_acceptance":"unrun"})
        );
        std::process::exit(2);
    }
}
