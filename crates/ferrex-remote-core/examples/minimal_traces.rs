//! Diagnostic reproductions, deliberately separate from acceptance tests.
//! Run with `cargo run -p ferrex-remote-core --example minimal_traces`.
#[path = "../tests/sim/mod.rs"]
mod sim;
use ferrex_remote_core::{hub::*, wire::*};
use serde_json::{Value, json};
use sim::*;

fn visible(effects: &[Effect]) -> Vec<Value> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Send { link, frame } => {
                Some(json!({"link":link.0,"frame":frame}))
            }
            Effect::Close { link } => Some(json!({"close":link.0})),
            Effect::Roster { .. } | Effect::CheckParty { .. } => None,
        })
        .collect()
}
fn reconnect(s: &mut Sim) {
    s.hub = HubCore::new(uuid(998));
    s.traffic.clear();
    s.active.clear();
    for p in s.players.values().cloned().collect::<Vec<_>>() {
        s.reconnect_link(p.link, LinkId(uuid(p.link.0.as_u128() + 100_000)));
    }
}
fn setup() -> Sim {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut state = idle();
    state.session = Some(session(700, Rendering::Paused));
    s.add(2, state);
    s
}
fn equal_revision() -> Value {
    let mut s = setup();
    let state = s.players[&link(2)].state.clone();
    s.add(3, state);
    let initial = visible(&s.trace);
    assert!(
        !commands(&s.trace)
            .iter()
            .any(|(_, c)| matches!(c.body, CommandBody::Release { .. }))
    );
    let adopt = commands(&s.trace)
        .into_iter()
        .find(|(_, c)| matches!(c.body, CommandBody::Adopt { .. }))
        .unwrap();
    assert_eq!(adopt.0, link(2));
    s.drain();
    assert!(s.players[&link(3)].state.session.is_none());
    json!({"trace":"approved_equal_revision_existing_Adopt", "events":["Hello(A,s@1,Paused)","Hello(B,s@1,Paused)","deterministic smallest DeviceKey receives higher-revision Adopt", "only its renderer report triggers Release to the other device"],"before_renderer_report":initial,"winner":key(2),"remaining_renderers":1,"owner_rev":s.players[&link(2)].state.session.as_ref().unwrap().owner_rev})
}
fn replacement() -> Value {
    let mut s = setup();
    let state = s.players[&link(2)].state.clone();
    s.add_key(key(2), link(22), state);
    let replacing = s.trace.clone();
    let stale = s.step(Event::Lost { link: link(2) });
    let live = s.step(Event::Frame {
        link: link(22),
        frame: ClientFrame::Ping {
            c0: 77,
            rtt_us: None,
        },
    });
    assert!(live.iter().any(|e|matches!(e,Effect::Send{link:l,frame:ServerFrame::Pong{c0:77,..}} if *l==link(22))));
    json!({"trace":"same_device_link_replacement", "events":["Hello(key,A)","Hello(key,B)","Lost(A)","Ping(B)"],"replacement":visible(&replacing),"stale_close":visible(&stale),"new_link":visible(&live),"gate":"Native single-instance/audio remains Phase 1 M16; this trace makes no native impossibility claim"})
}
fn bounded_restart() -> Value {
    let mut s = setup();
    s.add(3, idle());
    s.intent(
        1,
        800,
        Intent::Play {
            to: key(3),
            item: item(500),
            from: From::Start,
            mode: Mode::Now,
            replace: false,
        },
    );
    let _ = s.traffic.remove(0);
    s.traffic.clear();
    s.advance(10_000_001);
    reconnect(&mut s);
    s.replay_outbox();
    for _ in 0..8 {
        s.ping_all();
        s.advance(5_000_000);
    }
    let op = IntentKey {
        controller: key(1),
        id: uuid(800),
    };
    assert_eq!(
        s.consumed[&op],
        IntentOutcome::Failed {
            reason: FailedReason::Timeout
        }
    );
    let controller = s.active[&key(1)];
    assert!(!s.deliver_status(controller, uuid(800), Status::Done));
    assert_eq!(
        s.consumed[&op],
        IntentOutcome::Failed {
            reason: FailedReason::Timeout
        }
    );
    json!({"trace":"live_wait_restart_after_retry_expiry", "events":["Play; drop Load", "10s retry expiry; restart; Welcome", "local original 20s deadline records Timeout and removes outbox", "late terminal cannot revise consumed Timeout"], "outcome":s.consumed[&op],"outbox_empty":s.outbox.is_empty(),"consumptions":s.consumption_events.iter().filter(|k|**k==op).count()})
}
fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&json!([
            equal_revision(),
            replacement(),
            bounded_restart()
        ]))
        .unwrap()
    );
}
