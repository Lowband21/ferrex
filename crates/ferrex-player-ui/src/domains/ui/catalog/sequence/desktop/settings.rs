//! Audio controls stay on the listening page, with the transport in place.
use super::*;
use iced::widget::{column, row};

impl Player<'_> {
    pub(super) fn settings(
        &self,
        notes: &CatalogNotes,
        size: Size,
    ) -> View<'static> {
        let k = &self.k;
        let p = &self.s.sequence;
        let output = &self.state.domains.player.state;
        let volume = if output.is_muted {
            "Muted".to_owned()
        } else {
            format!("{:.0}%", 100. * output.volume)
        };
        let quality = if notes.quality.trim().is_empty() {
            "Original audio".to_owned()
        } else {
            notes.quality.clone()
        };
        let delivery = self.s.audio_kbps.map_or_else(
            || "Original".to_owned(),
            |kbps| format!("AAC · 48 kHz · stereo · {kbps} kbps"),
        );
        let fact = |title: &'static str, value: String| {
            row![
                label(k, title).size(Type::Small).ink(Ink::Soft).fill(),
                label(k, value).size(Type::Body).lines(2),
            ]
            .align_y(Alignment::Center)
            .spacing(k.px(12.))
        };
        let leveling: View<'static> = if output
            .playback_snapshot()
            .is_some_and(|snapshot| snapshot.target.is_audio_only())
        {
            row![
                label(k, "Normalization")
                    .size(Type::Small)
                    .ink(Ink::Soft)
                    .fill(),
                action(k, p.gain.label())
                    .quiet()
                    .id("music-leveling")
                    .explained("Cycle ReplayGain between off, track and album")
                    .on_press(self.send(Transport::Leveling))
            ]
            .align_y(Alignment::Center)
            .into()
        } else {
            fact("Normalization", p.gain.label().to_owned()).into()
        };
        let mut body = column![
            row![
                label(k, "Playback settings")
                    .strong()
                    .size(Type::Heading)
                    .fill(),
                action(k, "Close settings")
                    .only_icon(Icon::X)
                    .quiet()
                    .id("music-close-settings")
                    .on_press(self.send(Transport::Settings))
            ]
            .align_y(Alignment::Center),
            rule(tone::seam()),
            row![
                label(k, "This device").fill(),
                label(k, volume).ink(Ink::Soft).mono(),
                action(k, "Outputs")
                    .quiet()
                    .icon(Icon::Cast)
                    .id("music-settings-outputs")
                    .on_press(DomainMessage::Player(
                        PlayerMessage::OpenOutputPicker
                    ))
            ]
            .align_y(Alignment::Center)
            .spacing(k.px(8.)),
            fact("Source", quality),
            fact("Playing", delivery),
            leveling,
            rule(tone::seam()),
        ]
        .spacing(k.px(12.));
        if self.s.playlist_output {
            body = body.push(
                action(k, "Group controls")
                    .icon(Icon::Users)
                    .on_press(self.send(Transport::Group)),
            );
        } else if !party::active(self.state) {
            if !play_order_ui::owns(self.state)
                && self.s.controls.resume_queue
                && playback::device_order(self.state).is_some()
            {
                body = body.push(
                    action(k, "Play on my devices")
                        .icon(Icon::MonitorSpeaker)
                        .on_press(self.send(Transport::Devices)),
                );
            }
            if (play_order_ui::owns(self.state)
                || !self.s.controls.resume_queue)
                && let Some(share) = play_order_ui::devices(self.state)
            {
                body = body.push(
                    action(k, "Play on my devices")
                        .icon(Icon::MonitorSpeaker)
                        .on_press(share),
                );
            }
            let mut window = p.lineup.window(0, 0);
            play_order_ui::project(self.state, &mut window);
            let timer = window.sleep_minutes;
            let mut choices = row![].spacing(k.px(6.));
            for (minutes, text) in [
                (None, "Off"),
                (Some(0), "End of track"),
                (Some(15), "15 min"),
                (Some(30), "30 min"),
                (Some(60), "60 min"),
            ] {
                choices = choices.push(
                    action(k, text)
                        .quiet()
                        .on(timer == minutes)
                        .on_press(self.send(Transport::Sleep(minutes))),
                );
            }
            body = body
                .push(label(k, "Sleep timer").ink(Ink::Soft).size(Type::Small))
                .push(choices.wrap());
        }
        let height = (size.height - k.px(330.)).clamp(k.px(170.), k.px(464.));
        panel(scroll(k, body).height(Length::Shrink))
            .padding(k.pad(12., 16.))
            .height(height)
            .into()
    }
}
