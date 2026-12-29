//! An operator requests each edge explicitly. Keep only the selected edge
//! while it is visible, never in the console's shared artwork cache.
use super::{About, Action, Editor, Field, Pending, Request, time};
use crate::ask::{Answer, read};
use base64::{Engine, engine::general_purpose::STANDARD};
use ferrex_api_types::api::{
    routes::v1::admin::playback_markers::EDGE,
    types::playback::markers::{EdgeRequest, MarkerEdge},
};
use uuid::Uuid;

/// One timestamp from the decoder and an in-memory, bounded still.
pub struct Frame {
    /// Position relative to the start of the file.
    pub at_ms: u64,
    jpeg: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("at_ms", &self.at_ms)
            .finish_non_exhaustive()
    }
}

impl Frame {
    /// A local picture for the native console.
    pub fn jpeg(&self) -> &[u8] {
        &self.jpeg
    }

    /// A local picture for the browser. The server supplies no URLs.
    pub fn image_data(&self) -> String {
        format!("data:image/jpeg;base64,{}", STANDARD.encode(&self.jpeg))
    }
}

/// The open filmstrip is tied to one draft time or reported boundary.
pub struct Edge {
    field: Field,
    /// Requested time on this cut.
    pub at_ms: u64,
    /// First millisecond of the audio excerpt.
    pub from_ms: u64,
    /// Last millisecond, exclusive.
    pub to_ms: u64,
    /// Chronological stills on either side of the boundary.
    pub frames: Vec<Frame>,
    audio: Option<Vec<u8>>,
}

impl std::fmt::Debug for Edge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edge")
            .field("frames", &self.frames.len())
            .field("has_audio", &self.audio.is_some())
            .finish_non_exhaustive()
    }
}

impl Edge {
    /// Only canonical mono 8 kHz, 16-bit PCM. There are no extra chunks.
    pub fn wav(&self) -> Option<&[u8]> {
        self.audio.as_deref()
    }

    /// Reported boundaries can be checked without changing the draft.
    pub fn editable(&self) -> bool {
        !matches!(self.field, Field::ReportStart(_) | Field::ReportTarget(_))
    }

    /// Explain which frames can change a draft.
    pub fn instructions(&self) -> &'static str {
        if self.editable() {
            "Choose a frame to change this time. This sample leaves your watch history unchanged."
        } else {
            "This sample is read-only. Check the timing, then return to the reports."
        }
    }

    /// Where a chosen time will be used.
    pub fn title(&self) -> String {
        let label = match self.field {
            Field::Start(i) => format!("Start of segment {}", i + 1),
            Field::End(i) => format!("End of segment {}", i + 1),
            Field::ReportStart(_) => "Reported skip start".to_owned(),
            Field::ReportTarget(_) => "Reported landing".to_owned(),
            _ => "Finish time".to_owned(),
        };
        format!("{label} · {}", time(self.at_ms))
    }

    /// The operator can hear how far into the clip the edit occurs.
    pub fn span(&self) -> String {
        format!(
            "{} – {} · Boundary at {} in this sample",
            time(self.from_ms),
            time(self.to_ms),
            time(self.at_ms - self.from_ms)
        )
    }

    fn parse(
        raw: MarkerEdge,
        file: Uuid,
        revision: Uuid,
        duration: u64,
        field: Field,
        at: u64,
    ) -> Option<Self> {
        if raw.file_id != file
            || raw.revision != revision
            || raw.at_ms != at
            || raw.from_ms != at.saturating_sub(2_000)
            || raw.to_ms != at.saturating_add(2_000).min(duration)
            || raw.from_ms >= raw.to_ms
            || !(1..=9).contains(&raw.frames.len())
        {
            return None;
        }
        let mut frames = Vec::with_capacity(raw.frames.len());
        let mut next = raw.from_ms;
        for (at_ms, data) in raw.frames {
            if at_ms < next || at_ms >= raw.to_ms || data.len() > 128 * 1024 {
                return None;
            }
            let jpeg = STANDARD.decode(data).ok()?;
            if !still(&jpeg) {
                return None;
            }
            next = at_ms + 1;
            frames.push(Frame { at_ms, jpeg });
        }
        let audio = if let Some(data) = raw.audio {
            let size = (raw.to_ms - raw.from_ms) as usize * 16;
            if data.len() > 86_000 {
                return None;
            }
            let bytes = STANDARD.decode(data).ok()?;
            if !wave(&bytes, size) {
                return None;
            }
            Some(bytes)
        } else {
            None
        };
        Some(Self {
            field,
            at_ms: at,
            from_ms: raw.from_ms,
            to_ms: raw.to_ms,
            frames,
            audio,
        })
    }
}

// Bound dimensions before either host hands a still to its image decoder.
fn still(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"\xff\xd8") || !bytes.ends_with(b"\xff\xd9") {
        return false;
    }
    let mut bytes = &bytes[2..];
    while let [0xff, kind, high, low, ..] = bytes {
        let length = usize::from(u16::from_be_bytes([*high, *low]));
        if length < 2 || length + 2 > bytes.len() {
            break;
        }
        match kind {
            0xc0 => {
                return length >= 8 && bytes[4..10] == [8, 0, 108, 0, 192, 3];
            }
            0xc4 | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => {
                bytes = &bytes[length + 2..]
            }
            _ => break,
        }
    }
    false
}

fn wave(bytes: &[u8], size: usize) -> bool {
    bytes.len() == size + 44
        && &bytes[..4] == b"RIFF"
        && bytes[4..8] == ((size + 36) as u32).to_le_bytes()
        && &bytes[8..16] == b"WAVEfmt "
        && bytes[16..20] == 16u32.to_le_bytes()
        && bytes[20..24] == [1, 0, 1, 0]
        && bytes[24..28] == 8_000u32.to_le_bytes()
        && bytes[28..32] == 16_000u32.to_le_bytes()
        && bytes[32..36] == [2, 0, 16, 0]
        && &bytes[36..40] == b"data"
        && bytes[40..44] == (size as u32).to_le_bytes()
}

impl Editor {
    /// The operator opened an edge of the current cut.
    pub fn edge(&self) -> Option<&Edge> {
        self.edge.as_ref()
    }

    /// A closed or obscured console retains its draft but releases
    /// pictures, sound and any outstanding audition request.
    pub fn dismiss_edge(&mut self) {
        self.edge = None;
        if matches!(self.pending, Some(Pending::Edge { .. })) {
            self.pending = None;
            self.serial = self.serial.wrapping_add(1);
        }
    }

    pub(super) fn audition(&mut self, field: Field) -> Result<Request, String> {
        let file = self.review.as_ref().ok_or("Select a file.")?;
        let text = match field {
            Field::Start(i) => self.draft.rows.get(i).map(|row| &row.start),
            Field::End(i) => self.draft.rows.get(i).map(|row| &row.end),
            Field::Finish => Some(&self.draft.finish),
            _ => None,
        };
        let at_ms = match field {
            Field::ReportStart(i) => file.reports.get(i).map(|r| r.from_ms),
            Field::ReportTarget(i) => file.reports.get(i).map(|r| r.to_ms),
            _ => text.and_then(|s| super::form::parse(s)),
        }
        .filter(|&t| t <= file.duration_ms)
        .ok_or("Enter a time within this file first.")?;
        let revision = file.revision;
        let id = file.file_id;
        let body = serde_json::to_string(&EdgeRequest { revision, at_ms })
            .map_err(|_| "Could not request a sample.")?;
        Ok(self.request(
            About::MarkerEdge,
            EDGE.replace("{file_id}", &id.to_string()),
            Some(body),
            Pending::Edge {
                id,
                revision,
                at_ms,
                field,
            },
        ))
    }

    pub(super) fn choose_frame(&mut self, index: usize) -> Result<(), String> {
        let sample = self.edge.as_ref().ok_or("Open this boundary first.")?;
        if !sample.editable() {
            return Err("This sample is read-only.".into());
        }
        let at = sample.frames.get(index).ok_or("Choose a frame.")?.at_ms;
        let edit = Action::Type(sample.field, time(at));
        self.edge = None;
        self.edit(edit)
    }

    pub(crate) fn hear_edge(&mut self, serial: u64, answer: Answer) {
        if self.serial != serial
            || !matches!(self.pending, Some(Pending::Edge { .. }))
        {
            return;
        }
        let Some(Pending::Edge {
            id,
            revision,
            at_ms,
            field,
        }) = self.pending.take()
        else {
            return;
        };
        let Some(file) = &self.review else { return };
        if file.file_id != id || file.revision != revision {
            return;
        }
        if answer.as_ref().is_ok_and(|(_, body)| body.len() > 2 << 20) {
            self.notice = Some("The sample is too large.".into());
            return;
        }
        match read::<MarkerEdge>(answer) {
            Ok(raw) => {
                self.edge = Edge::parse(
                    raw,
                    id,
                    revision,
                    file.duration_ms,
                    field,
                    at_ms,
                );
                if self.edge.is_none() {
                    self.notice = Some(
                        "The sample did not match this edit. Refresh this cut."
                            .into(),
                    );
                }
            }
            Err(error) if error.is_denied() => {
                self.notice =
                    Some("This account cannot stream the sample.".into());
            }
            Err(error) if error.status == Some(409) => self.failure(error),
            Err(_) => {
                self.notice = Some("This sample is unavailable. Try another time or refresh this cut.".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_surprising_dimensions_and_non_pcm_audio() {
        let mut picture = vec![
            0xff, 0xd8, 0xff, 0xe0, 0, 2, 0xff, 0xc0, 0, 8, 8, 0, 108, 0, 192,
            3, 0xff, 0xd9,
        ];
        assert!(still(&picture));
        picture[11] = 0xff;
        assert!(!still(&picture));
        assert!(!still(&picture[..3]));
        let mut wav = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0".to_vec();
        assert!(wave(&wav, 2));
        wav[20] = 3;
        assert!(!wave(&wav, 2));
        assert!(!wave(b"file:///tmp/no", 2));
    }
}
