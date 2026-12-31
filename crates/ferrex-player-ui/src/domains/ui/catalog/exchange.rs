//! File dialogs are explicit desktop actions. A visit owns its preview and
//! observations. Switching account or library retires any outstanding reply.
use super::*;
use ferrex_core::api::types::catalog::{
    ARCHIVE_BYTES, ImportSummary, ListenRequest, ListenStatus, ListeningAction,
    ListeningArchive, ListeningResult,
};
use iced::{
    Element,
    widget::{column, container, row},
};
use std::io::{Read, Write};

#[derive(Clone, Copy)]
pub enum Input {
    Status,
    Enable,
    Disable,
    Flush,
    Show,
    Pick,
    Apply,
    Save,
    ConfirmUndo,
    Undo,
    Cancel,
}

pub enum Event {
    Listening(ListenStatus),
    Latest(Option<ImportSummary>),
    Preview(Arc<ListeningArchive>, ImportSummary),
    Applied(ImportSummary, bool, bool),
    Exported(usize, usize, u32),
    Canceled,
    Undone,
    Failed(&'static str),
}

#[derive(Default)]
pub(super) struct Panel {
    pub visible: bool,
    listening: Option<ListenStatus>,
    preview: Option<(Arc<ListeningArchive>, ImportSummary)>,
    latest: Option<ImportSummary>,
    confirm_undo: bool,
    message: Option<String>,
}

pub(super) fn act(
    s: &mut Surface,
    input: Input,
) -> Option<Task<DomainMessage>> {
    if s.busy
        || !s.controls.resume_queue
        || s.selected()?.family != "music"
        || !matches!(s.nav.visit().route, CatalogRoute::Titles { .. })
    {
        return None;
    }
    let library = s.selected()?.id.clone();
    s.nav.refresh();
    let token = s.token();
    let panel = &mut s.transfer;
    if !matches!(input, Input::Show) && !panel.visible {
        return None;
    }
    let connection = s.connection.clone();
    let task = match input {
        Input::Show => {
            *panel = Panel {
                visible: true,
                ..Default::default()
            };
            run(connection, library, ListeningAction::Latest, None)
        }
        Input::Status | Input::Enable | Input::Disable | Input::Flush => {
            let request = match input {
                Input::Enable => ListenRequest::Enable {
                    user: panel.listening.as_ref()?.user.clone()?,
                },
                Input::Disable => ListenRequest::Disable,
                Input::Flush => ListenRequest::Flush,
                _ => ListenRequest::Status,
            };
            run(
                connection,
                library,
                ListeningAction::ListenBrainz { request },
                None,
            )
        }
        Input::Save => {
            panel.preview = None;
            panel.confirm_undo = false;
            s.busy = true;
            return Some(Task::perform(
                export(connection, library),
                move |event| msg(Message::Transfer(token, Arc::new(event))),
            ));
        }
        Input::Pick => {
            panel.preview = None;
            panel.confirm_undo = false;
            s.busy = true;
            return Some(Task::perform(
                pick(connection, library),
                move |event| msg(Message::Transfer(token, Arc::new(event))),
            ));
        }
        Input::Apply => {
            let (archive, report) = panel.preview.as_ref()?;
            if !changes(report) {
                return None;
            }
            run(
                connection,
                library,
                ListeningAction::Import {
                    archive: (**archive).clone(),
                    check: report.check.clone(),
                },
                None,
            )
        }
        Input::ConfirmUndo => {
            panel.latest.as_ref()?;
            panel.confirm_undo = true;
            return Some(Task::none());
        }
        Input::Undo if panel.confirm_undo => {
            let snapshot = panel.latest.as_ref()?.snapshot;
            run(
                connection,
                library,
                ListeningAction::Undo { snapshot },
                None,
            )
        }
        Input::Undo => return None,
        Input::Cancel => {
            panel.preview = None;
            panel.confirm_undo = false;
            panel.message = None;
            return Some(Task::none());
        }
    };
    s.busy = true;
    s.changing = matches!(
        input,
        Input::Apply
            | Input::Undo
            | Input::Enable
            | Input::Disable
            | Input::Flush
    );
    Some(Task::perform(task, move |event| {
        msg(Message::Transfer(token, Arc::new(event)))
    }))
}

async fn run(
    connection: CatalogConnection,
    library: String,
    action: ListeningAction,
    preview: Option<Arc<ListeningArchive>>,
) -> Event {
    let service = matches!(&action, ListeningAction::ListenBrainz { .. });
    match connection.listening_transfer(&library, action).await {
        Ok(ListeningResult::ListenBrainz { status }) => {
            Event::Listening(status)
        }
        Ok(ListeningResult::Latest { summary }) => Event::Latest(summary),
        Ok(ListeningResult::Imported {
            summary,
            repeated,
            latest,
        }) => Event::Applied(summary, repeated, latest),
        Ok(ListeningResult::Undone { .. }) => Event::Undone,
        Ok(ListeningResult::Preview { summary }) => {
            if let Some(file) = preview {
                return Event::Preview(file, summary);
            }
            Event::Failed("No matching preview. Choose your file again.")
        }
        _ if service => Event::Failed(
            "ListenBrainz could not confirm this change. Refresh the status and check the configured account and connection.",
        ),
        _ => Event::Failed(
            "Transfer not confirmed. Check your connection, reopen listening data and preview the same file again. An earlier import of this snapshot will be recognized.",
        ),
    }
}

async fn pick(connection: CatalogConnection, library: String) -> Event {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Import listening data")
        .add_filter("Listening archive", &["json"])
        .pick_file()
        .await
    else {
        return Event::Canceled;
    };
    let read = tokio::task::spawn_blocking(move || {
        let path = file.path();
        if !path.is_file() {
            return None;
        }
        let mut data = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take((ARCHIVE_BYTES + 1) as u64)
            .read_to_end(&mut data)
            .ok()?;
        if data.len() > ARCHIVE_BYTES {
            return None;
        }
        let archive: ListeningArchive = serde_json::from_slice(&data).ok()?;
        archive.valid().then_some(archive)
    })
    .await;
    let Ok(Some(archive)) = read else {
        return Event::Failed(
            "Choose a Ferrex listening archive in JSON format, up to 16 MiB.",
        );
    };
    let action = ListeningAction::Preview {
        archive: archive.clone(),
    };
    run(connection, library, action, Some(Arc::new(archive))).await
}

async fn export(connection: CatalogConnection, library: String) -> Event {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Save listening data")
        .set_file_name("listening.json")
        .save_file()
        .await
    else {
        return Event::Canceled;
    };
    let Ok(ListeningResult::Export {
        archive,
        omitted_lists,
    }) = connection
        .listening_transfer(&library, ListeningAction::Export)
        .await
    else {
        return Event::Failed(
            "Export unavailable. Check your connection, the selected library and the archive size.",
        );
    };
    let tracks = archive.recordings.len();
    let lists = archive.lists.len();
    let saved = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let data = serde_json::to_vec(&archive)?;
        if connection.grant().is_err() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let mut output = options.open(file.path())?;
        output.write_all(&data)?;
        output.sync_all()
    })
    .await;
    if matches!(saved, Ok(Ok(()))) {
        Event::Exported(tracks, lists, omitted_lists)
    } else {
        Event::Failed(
            "File could not be saved. Choose an unused filename in a writable folder.",
        )
    }
}

pub(super) fn received(s: &mut Surface, event: &Event) {
    s.busy = false;
    s.changing = false;
    let p = &mut s.transfer;
    p.confirm_undo = false;
    p.preview = None;
    p.message = match event {
        Event::Listening(status) => {
            p.listening = Some(status.clone());
            None
        }
        Event::Latest(summary) => {
            p.latest = summary.clone();
            None
        }
        Event::Preview(archive, report) => {
            p.preview = Some((archive.clone(), report.clone()));
            None
        }
        Event::Applied(report, repeated, latest) => {
            if *latest {
                p.latest = Some(report.clone());
            }
            if *repeated {
                Some(
                    "Already imported this snapshot. Nothing changed."
                        .to_owned(),
                )
            } else {
                Some(format!(
                    "Imported {} plays and {} playlists.",
                    report.added_plays, report.created_lists
                ))
            }
        }
        Event::Undone => {
            p.latest = None;
            Some(
                "Import undone. Later listens and edits are preserved."
                    .to_owned(),
            )
        }
        Event::Canceled => None,
        Event::Failed(reason) => Some((*reason).to_owned()),
        Event::Exported(tracks, lists, skipped) => Some(format!(
            "Saved {tracks} tracks and {lists} playlists. Omitted {skipped} lists that were empty, smart or incomplete."
        )),
    };
    s.last_check = Instant::now();
}

fn changes(report: &ImportSummary) -> bool {
    report.added_plays > 0 || report.preferences > 0 || report.created_lists > 0
}

pub(super) fn view<'a>(
    k: &ferrex_player_kit::Kit,
    s: &'a Surface,
) -> Element<'a, UiMessage> {
    use ferrex_player_kit::{
        Icon, Ink, Type, action, label, prose, rule, scroll, tone,
    };
    let note = |value| prose(k, value, Type::Body, Ink::Soft);
    let heading = |name| label(k, name).strong().size(Type::Title);
    let summary = |value: String| prose(k, value, Type::Body, Ink::Text);
    let send = |input| s.click(Action::Transfer(input));
    let mut body = column![
        heading("Listening archive"),
        summary(format!("Only your account in {}", s.selected().map(|f| f.name.as_str()).unwrap_or_default())),
        note("An archive contains track and release information, favorites, ratings, play counts and your complete manual audio playlists. It does not include audio or playback positions."),
    ].spacing(k.px(16.));
    let p = &s.transfer;
    if s.busy {
        body = body.push(ferrex_player_kit::notice::working(k));
    } else if let Some((_, r)) = &p.preview {
        body = body.push(summary(format!("{} · {} recordings", r.source, r.total)))
            .push(summary(format!("{} matched · {} missing · {} ambiguous · {} duplicates",
                r.matched, r.missing, r.ambiguous, r.duplicates)))
            .push(summary(format!("{} ratings or favorites to update · {} existing edits kept · {} plays to add",
                r.preferences, r.preserved_edits, r.added_plays)))
            .push(summary(format!("{} playlists to create · {} incomplete playlists skipped", r.created_lists, r.skipped_lists)));
        if !r.exceptions.is_empty() {
            body = body
                .push(summary(format!("Check input rows {:?}", r.exceptions)));
        }
        body = body.push(note("The larger play count wins. Existing edits are kept. Importing replaces the previous undo option."))
            .push(row![action(k,"Cancel").on_press(send(Input::Cancel)),
                action(k,"Import matched data").lead().on_press_maybe(changes(r).then(|| send(Input::Apply)))].spacing(k.px(10.)).wrap());
    } else if p.confirm_undo {
        body = body.push(note("Remove the last import? Ferrex keeps later listens, your newer ratings and any playlists you’ve edited."))
            .push(row![action(k,"Cancel").on_press(send(Input::Cancel)),
                action(k,"Undo import").danger().on_press(send(Input::Undo))].spacing(k.px(10.)).wrap());
    } else {
        body = body.push(
            row![
                action(k, "Export JSON")
                    .icon(Icon::Download)
                    .on_press(send(Input::Save)),
                action(k, "Preview import")
                    .icon(Icon::Upload)
                    .on_press(send(Input::Pick))
            ]
            .spacing(k.px(10.))
            .wrap(),
        );
        if let Some(info) = &p.message {
            body = body.push(prose(k, info.as_str(), Type::Body, Ink::Live));
        }
        if let Some(r) = &p.latest {
            body = body
                .push(summary(format!(
                    "Last import from {} · {} matches",
                    r.source, r.matched
                )))
                .push(
                    action(k, "Undo last import…")
                        .bare()
                        .icon(Icon::Undo2)
                        .on_press(send(Input::ConfirmUndo)),
                );
        }
        body = body.push(rule(tone::seam())).push(heading("ListenBrainz"));
        if let Some(service) = &p.listening {
            if service.enabled {
                body = body.push(summary(format!(
                    "Sharing future plays with {}",
                    service.user.as_deref().unwrap_or_default()
                )));
            } else if let Some(name) = &service.user {
                body = body.push(summary(format!("Connect to {name} on ListenBrainz for this library only?")))
                    .push(note("This can make your listening public. Ferrex sends artist, track, album, MusicBrainz IDs and play time for new eligible listens, including downloads after reconnecting. Past plays and imported totals stay local."))
                    .push(action(k,"Share new plays with ListenBrainz").on_press(send(Input::Enable)));
            } else {
                body = body.push(note("The server has no ListenBrainz account configured for you."));
            }
            if service.linked {
                body = body.push(summary(format!("{} sent · {} queued · {} missing tags · {} rejected · {} unconfirmed",
                    service.sent, service.waiting, service.incomplete, service.rejected, service.uncertain)))
                    .push(note("Unconfirmed deliveries are never sent again automatically. Disconnecting drops unsent listens. An active request may finish. Earlier submissions remain on ListenBrainz."))
                    .push(action(k,"Disconnect and clear pending listens").danger().on_press(send(Input::Disable)));
                if service.enabled && service.waiting > 0 {
                    body = body.push(
                        action(k, "Send pending listens")
                            .on_press(send(Input::Flush)),
                    );
                }
            }
            body = body.push(
                action(k, "Refresh status")
                    .bare()
                    .icon(Icon::RefreshCw)
                    .on_press(send(Input::Status)),
            );
        } else {
            body = body.push(
                action(k, "Check connection").on_press(send(Input::Status)),
            );
        }
    }
    scroll(
        k,
        container(body)
            .padding(k.pad(12., 10.))
            .max_width(k.px(780.)),
    )
    .into()
}
