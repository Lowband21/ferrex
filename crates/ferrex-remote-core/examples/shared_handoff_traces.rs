//! Ordered transport/native-request reproductions, not physical sync evidence.
#[path = "../tests/sim/mod.rs"]
mod sim;
use ferrex_remote_core::{hub::*, wire::*};
use serde_json::{Value, json};
use sim::*;
fn setup() -> Sim {
    let mut s = Sim::new();
    s.add(1, idle());
    let mut source = idle();
    source.session = Some(session(700, Rendering::Playing));
    s.add(2, source);
    s.add(3, idle());
    s
}
fn moving() -> Intent {
    Intent::Move {
        session: SessionId(uuid(700)),
        to: key(3),
        replace: false,
    }
}
fn take(s: &mut Sim, predicate: impl Fn(&CommandBody) -> bool) -> Command {
    let n = s
        .traffic
        .iter()
        .position(|(_, c)| predicate(&c.body))
        .unwrap();
    s.traffic.remove(n).1
}
fn visible(effects: &[Effect]) -> Vec<Value> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Send { link, frame } => {
                Some(json!({"link":link.0,"frame":frame}))
            }
            Effect::Close { link } => Some(json!({"close":link.0})),
            _ => None,
        })
        .collect()
}
fn delayed_state() -> Value {
    let mut s = setup();
    s.intent(1, 800, moving());
    let prep = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    s.traffic.clear();
    s.execute(link(3), prep);
    let f1 = take(&mut s, |b| matches!(b, CommandBody::Follow { .. }));
    s.traffic.clear();
    s.apply_only(link(3), &f1);
    let old = s.players[&link(3)].state.clone();
    let replacement = s.intent(1, 801, moving());
    let stream = commands(&replacement)
        .into_iter()
        .filter(|(l, _)| *l == link(3))
        .map(|(_, c)| c)
        .collect::<Vec<_>>();
    assert!(matches!(stream[0].body, CommandBody::Discard { .. }));
    assert!(matches!(
        stream[1].body,
        CommandBody::Load {
            start: Start::Prepare,
            ..
        }
    ));
    let delayed = s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::State(old.clone()),
    });
    let old_result = s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::Result {
            command: f1.id,
            result: CommandResult::Ok,
        },
    });
    s.traffic.clear();
    s.execute(link(3), stream[0].clone());
    s.execute(link(3), stream[1].clone());
    let f2 = take(&mut s, |b| matches!(b, CommandBody::Follow { .. }));
    s.traffic.clear();
    s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::State(old),
    });
    s.step(Event::Frame {
        link: link(3),
        frame: ClientFrame::Result {
            command: f1.id,
            result: CommandResult::Ok,
        },
    });
    assert!(!commands(&s.trace).iter().any(|(_, c)| matches!(
        c.body,
        CommandBody::Adopt { .. } | CommandBody::Release { .. }
    )));
    let before = s.trace.len();
    s.execute(link(3), f2.clone());
    s.drain();
    assert_eq!(s.outcomes[&(link(1), uuid(801))], Status::Done);
    json!({"trace":"delayed_State1_before_Prepare2", "events":["Prepare1 completes; Follow1 applies; withhold State1 and Result1", "Move2 emits Discard then Prepare2", "State1/Result1 arrive before Prepare2 delivery: no promotion", "Prepare2 completes; old State1/Result1 still cannot satisfy Follow2", "actual Follow2 State then Result permits in-place Adopt; Leader report permits Release/Done"],"follow_ids":[f1.id,f2.id],"replacement":visible(&replacement),"delayed_state_effects":visible(&delayed),"old_result_effects":visible(&old_result),"completion":visible(&s.trace[before..])})
}
fn cancellation() -> Value {
    let mut s = setup();
    s.intent(1, 800, moving());
    let old = take(&mut s, |b| matches!(b, CommandBody::Load { .. }));
    s.traffic.clear();
    s.begin_load(link(3), old.clone());
    let effects = s.intent(1, 801, moving());
    let stream = commands(&effects)
        .into_iter()
        .filter(|(l, _)| *l == link(3))
        .map(|(_, c)| c)
        .collect::<Vec<_>>();
    s.traffic.clear();
    s.execute(link(3), stream[0].clone());
    let late_after_discard = s.complete_load(link(3), &old);
    s.begin_load(link(3), stream[1].clone());
    let late_after_replacement = s.complete_load(link(3), &old);
    assert!(!late_after_discard && !late_after_replacement);
    assert!(s.complete_load(link(3), &stream[1]));
    s.drain();
    assert_eq!(
        s.players
            .values()
            .filter(|p| p
                .state
                .session
                .as_ref()
                .is_some_and(|s| s.id == SessionId(uuid(700))))
            .count(),
        1
    );
    json!({"trace":"FIFO_ordinary_async_cancellation", "events":["ordinary Prepare1 load in flight", "Discard synchronously invalidates old ordinary request before Prepare2 starts", "late completion1 ignored before and after replacement", "completion2 follows/promotes; one renderer after quiescence"],"replacement":visible(&effects),"old_completion_attached":[late_after_discard,late_after_replacement],"final_status":s.outcomes[&(link(1),uuid(801))]})
}
fn main() {
    println!(
        "{}",
        serde_json::to_string_pretty(&json!([delayed_state(), cancellation()]))
            .unwrap()
    );
}
