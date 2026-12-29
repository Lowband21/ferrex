//! A Web Audio source exists only while the operator has an edge open.
//! Its input is validated mono PCM. No playback URL, browser media history
//! or watch service is involved.
use crate::bench::Bench;
use dioxus::prelude::*;
use ferrex_console::{desk::Message, review::markers::Action};
use web_sys::{AudioBufferSourceNode, AudioContext};

struct Playing {
    context: AudioContext,
    source: AudioBufferSourceNode,
}

impl Drop for Playing {
    fn drop(&mut self) {
        let _ = self.context.close();
    }
}

fn listen(bench: Bench) -> Option<Playing> {
    let desk = bench.desk.read();
    if !desk.may(&Message::MarkerReview(Action::Listen)) {
        return None;
    }
    let wav = desk.console.review.markers.edge()?.wav()?;
    let samples: Vec<f32> = wav
        .get(44..)?
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    let context = AudioContext::new().ok()?;
    let source = context.create_buffer_source().ok()?;
    let playing = Playing { context, source };
    let buffer = playing
        .context
        .create_buffer(1, samples.len() as u32, 8_000.0)
        .ok()?;
    buffer.copy_to_channel(&samples, 0).ok()?;
    playing.source.set_buffer(Some(&buffer));
    playing
        .source
        .connect_with_audio_node(&playing.context.destination())
        .ok()?;
    playing.source.start().ok()?;
    Some(playing)
}

#[component]
pub(super) fn Soundtrack(bench: Bench) -> Element {
    let mut active = use_signal(|| None::<Playing>);
    let mut failed = use_signal(|| false);
    rsx! {
        button { class:"action lead", r#type:"button", onclick:move |_| {
            active.set(None);
            let next = listen(bench);
            failed.set(next.is_none());
            active.set(next);
        }, "Play audio" }
        button { class:"action", r#type:"button", onclick:move |_| active.set(None), "Stop" }
        if failed() { span { class:"warn", "This browser could not play the sample." } }
    }
}
