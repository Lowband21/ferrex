//! Desktop and 10-foot authoring use the same visit-scoped commands. Only a
//! validated portable manifest crosses the native file picker.
use super::*;
use edit::{
    Binding, Draft, Inspection, Instructions, Link, Manifest, Match, Save,
    Saved, Scene,
};
use ferrex_player_playback::story::{Controls, EditAction as E};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const OTHER: &str =
    "This edit needs a different cut. No scenes were substituted.";
const INVALID: &str = "Choose a valid Ferrex story file.";
const ACCESS: &str =
    "Open a film in this edit and check that all its files are available.";
const SAVE_FAILED: &str =
    "Could not save this edit. Reopen My story edits to check.";
const LIMIT: &str =
    "A callback needs up to 12 earlier scenes totaling at most 90 seconds.";
type ResultOf<T> = Result<T, &'static str>;

#[derive(Clone)]
pub(super) enum Outcome {
    Library(Vec<Saved>),
    Cuts(Vec<Saved>),
    Scenes(Draft),
    Chapters(Manifest),
    Exported,
    Review(Save),
    Different(Manifest),
    Aligned(Save, Vec<String>),
    Saved(Saved),
    Removed(Uuid),
    Cancelled,
}

enum Work {
    List(Uuid),
    Cuts,
    Scenes(Uuid),
    Chapters(Uuid),
    LastReplay(Uuid),
    Draft { name: String, draft: Draft },
    Accept(Save),
    Export(Uuid),
    Inspect(Uuid),
    Compare(edit::Align),
    Remove(Uuid),
}

impl Work {
    async fn run(self, connection: StoryConnection) -> ResultOf<Outcome> {
        match self {
            Self::List(file) => connection.saved(file).await.map(Outcome::Library)
                .map_err(|_|UNAVAILABLE),
            Self::Cuts => connection.cuts().await.map(Outcome::Cuts).map_err(|_|UNAVAILABLE),
            Self::Scenes(id) => connection.scenes(id).await.map(Outcome::Scenes).map_err(|_|ACCESS),
            Self::Chapters(id) => connection.export(id).await.map(Outcome::Chapters).map_err(|_|ACCESS),
            Self::LastReplay(id)=>connection.replay_scenes(id).await.map(Outcome::Scenes)
                .map_err(|_|"This replay is unavailable or has a scene shorter than half a second."),
            Self::Remove(id) => {
                connection.delete_edit(id).await.map_err(|_|SAVE_FAILED)?;
                Ok(Outcome::Removed(id))
            }
            Self::Export(id) => export(connection,id).await,
            Self::Inspect(file) => inspect(connection,file).await,
            Self::Compare(request) => compare(connection,request).await,
            Self::Accept(save) => connection.save(&save).await.map(Outcome::Saved)
                .map_err(|_|SAVE_FAILED),
            Self::Draft {name,draft} => {
                let manifest = connection.draft(&draft).await.map_err(|_|SAVE_FAILED)?;
                let save = Save {name,manifest,sources:draft.sources};
                connection.save(&save).await.map(Outcome::Saved).map_err(|_|SAVE_FAILED)
            }
        }
    }
}

async fn export(connection: StoryConnection, id: Uuid) -> ResultOf<Outcome> {
    let manifest = connection.export(id).await.map_err(|_| UNAVAILABLE)?;
    let bytes = serde_json::to_vec(&manifest).map_err(|_| INVALID)?;
    if bytes.len() > edit::MAX_DOCUMENT {
        return Err(INVALID);
    }
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Export story instructions")
        .set_file_name("story.ferrex.json")
        .add_filter("Story", &["json"])
        .save_file()
        .await
    else {
        return Ok(Outcome::Cancelled);
    };
    if !connection.current() {
        return Err(UNAVAILABLE);
    }
    let mut output = tokio::fs::File::create_new(file.path())
        .await
        .map_err(|_| "Choose a new, writable file for the story.")?;
    output.write_all(&bytes).await.map_err(|_| SAVE_FAILED)?;
    output.flush().await.map_err(|_| SAVE_FAILED)?;
    Ok(Outcome::Exported)
}

async fn inspect(
    connection: StoryConnection,
    current: Uuid,
) -> ResultOf<Outcome> {
    let Some(dialog) = rfd::AsyncFileDialog::new()
        .set_title("Open story instructions")
        .add_filter("Story", &["json"])
        .pick_file()
        .await
    else {
        return Ok(Outcome::Cancelled);
    };
    let path = dialog.path();
    if !tokio::fs::metadata(path).await.is_ok_and(|m| m.is_file()) {
        return Err(INVALID);
    }
    let file = tokio::fs::File::open(path).await.map_err(|_| INVALID)?;
    let mut bytes = vec![];
    file.take(edit::MAX_DOCUMENT as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| INVALID)?;
    if bytes.len() > edit::MAX_DOCUMENT {
        return Err(INVALID);
    }
    let manifest: Manifest =
        serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    manifest.duration_ms().ok_or(INVALID)?;
    let files = if manifest.editions.len() == 1 {
        vec![Some(current)]
    } else {
        vec![]
    };
    let inspection = Inspection { manifest, files };
    let matched = connection
        .inspect(&inspection)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if matches!(matched.sources.as_slice(), [Match::OtherCut])
        && inspection.manifest.editions[0].work.has_catalog_id()
    {
        return Ok(Outcome::Different(inspection.manifest));
    }
    let sources = matched
        .sources
        .into_iter()
        .map(|m| match m {
            Match::Exact { binding } => Ok(binding),
            Match::Missing => Err(ACCESS),
            Match::OtherCut => Err(OTHER),
            Match::Ambiguous => {
                Err("More than one copy matched. No scenes were substituted.")
            }
        })
        .collect::<ResultOf<Vec<_>>>()?;
    if !sources.iter().any(|b| b.file_id == current) {
        return Err(ACCESS);
    }
    Ok(Outcome::Review(Save {
        name: "Imported edit".to_owned(),
        manifest: inspection.manifest,
        sources,
    }))
}

fn draft(
    source: &StorySource,
    extra: &[Binding],
    scenes: &[Scene],
    link: bool,
) -> ResultOf<Draft> {
    if scenes.is_empty() || scenes.len() > edit::MAX_SCENES {
        return Err(INVALID);
    }
    let mut instructions = Instructions {
        scenes: scenes.to_vec(),
        order: (0..scenes.len() as u16).collect(),
        links: vec![],
    };
    if link {
        let trigger = scenes.last().ok_or(INVALID)?;
        let earlier = &scenes[..scenes.len() - 1];
        if earlier.is_empty()
            || earlier.len() > MAX_REEL_CLIPS as usize
            || earlier.iter().map(|s| s.end_ms - s.start_ms).sum::<u64>()
                > MAX_REEL_MS
        {
            return Err(LIMIT);
        }
        if trigger.source != 0
            || earlier
                .iter()
                .any(|s| s.source == 0 && s.end_ms > trigger.start_ms)
        {
            return Err(
                "The last scene must come after all the earlier scenes.",
            );
        }
        let trigger = instructions.order.pop().ok_or(INVALID)?;
        let replay = std::mem::take(&mut instructions.order);
        instructions.links.push(Link {
            trigger,
            requires: vec![],
            replay,
        });
    }
    let binding = Binding {
        file_id: source.file_id,
        revision: source.revision.clone(),
    };
    let sources = std::iter::once(binding)
        .chain(extra.iter().cloned())
        .collect();
    Ok(Draft {
        sources,
        instructions,
    })
}

/// Repeats and reordered scenes are separate stops on the edit clock.
/// Include no server paths, titles or private edit names from the source.
fn chapters(manifest: &Manifest, item: &Saved) -> ResultOf<Vec<(u64, String)>> {
    if item.duration_ms == 0 || manifest.duration_ms() != Some(item.duration_ms)
    {
        return Err(ACCESS);
    }
    let mut starts = Vec::with_capacity(manifest.instructions.order.len());
    let mut at = 0;
    for &index in &manifest.instructions.order {
        let scene = manifest.instructions.scene(index).ok_or(INVALID)?;
        let source = match manifest.editions[usize::from(scene.source)].work {
            edit::Work::Episode {
                season, episode, ..
            } => format!("  ·  S{season} E{episode}"),
            _ => String::new(),
        };
        starts.push((at, source));
        at += scene.end_ms - scene.start_ms;
    }
    Ok(starts)
}

/// Build the addition off to the side. A stale file in even the last
/// scene leaves the original draft untouched. Repeated visits to one
/// file share its binding and retain the author's exact order.
fn append_scenes(
    editor: &mut ferrex_player_playback::story::Edits,
    source: &StorySource,
    cut: Draft,
) -> ResultOf<()> {
    let added = cut.instructions.order.len();
    if added == 0
        || editor.draft.len() + added > edit::MAX_SCENES
        || cut.sources.len() > edit::MAX_SOURCES
        || !cut.instructions.links.is_empty()
    {
        return Err("This cut does not fit in the draft.");
    }
    let mut bindings = editor.additional.clone();
    let mut parts = Vec::with_capacity(added);
    for index in &cut.instructions.order {
        let mut scene = *cut.instructions.scene(*index).ok_or(INVALID)?;
        if scene.end_ms.saturating_sub(scene.start_ms) < edit::MIN_SCENE_MS
            || scene.end_ms > 7 * 86_400_000
        {
            return Err(INVALID);
        }
        let local = cut.sources.get(scene.source as usize).ok_or(INVALID)?;
        if local.file_id.is_nil() || local.revision.is_empty() {
            return Err(INVALID);
        }
        scene.source = if local.file_id == source.file_id {
            if local.revision != source.revision {
                return Err(ACCESS);
            }
            0
        } else if let Some(i) =
            bindings.iter().position(|b| b.file_id == local.file_id)
        {
            if &bindings[i] != local {
                return Err(ACCESS);
            }
            (i + 1) as u16
        } else {
            if bindings.len() + 1 >= edit::MAX_SOURCES {
                return Err("A draft can reference up to 64 different files.");
            }
            bindings.push(local.clone());
            bindings.len() as u16
        };
        parts.push(scene);
    }
    editor.additional = bindings;
    editor.draft.extend(parts);
    Ok(())
}

impl Visit {
    pub(super) fn leave_editor(&mut self, controls: &mut Controls) {
        let editor = &mut controls.edits;
        controls.status = None;
        if controls.busy {
            self.preparing = None;
            self.requested = None;
            controls.busy = false;
            controls.status = Some(
                "Cancelled. Reopen My story edits to check any pending changes.",
            );
        } else if editor.removing {
            editor.removing = false;
        } else if !editor.chapters.is_empty() {
            editor.chapters.clear();
        } else if editor.review.take().is_some() || editor.other_cut {
            editor.other_cut = false;
            editor.adjustments.clear();
            editor.review_index = 0;
            self.import = None;
        } else if editor.cuts.take().is_some() {
            editor.composing = true;
        } else if editor.composing {
            editor.composing = false;
        } else if editor.selected.take().is_none() {
            editor.open = false;
        }
    }

    pub(super) fn edit(
        &mut self,
        state: &mut State,
        action: E,
    ) -> Task<DomainMessage> {
        let p = &mut state.domains.player.state;
        let Some(source) = self.source.as_ref().filter(|s| s.enabled) else {
            return Task::none();
        };
        let position = p
            .playback_snapshot()
            .filter(|s| {
                s.is_paused()
                    && !s.buffer.buffering
                    && s.generation == self.generation
            })
            .map(|s| s.position.as_millis() as u64);
        let controls = &mut p.story;
        if (!controls.edits.open && action != E::Open) || controls.busy {
            return Task::none();
        }
        if let E::Name(name) = action {
            if name.len() <= edit::MAX_NAME
                && !name.chars().any(char::is_control)
            {
                controls.edits.name = name;
            }
            return Task::none();
        }
        if !controls
            .choices()
            .iter()
            .any(|(choice, _)| matches!(choice,Action::Edit(e) if *e == action))
        {
            return Task::none();
        }
        controls.status = None;
        let editor = &mut controls.edits;
        let work = match action {
            E::Open => {
                editor.open = true;
                editor.has_replay = self.last_replay.is_some_and(|(_, at)| {
                    at.elapsed() < Duration::from_secs(600)
                });
                editor.saved.clear();
                editor.selected = None;
                editor.composing = editor.marking.is_some();
                Work::List(self.file)
            }
            E::Select(id) => {
                editor.selected = Some(id);
                return Task::none();
            }
            E::Chapters => {
                let Some(id) = editor.selected else {
                    return Task::none();
                };
                Work::Chapters(id)
            }
            E::Play | E::Restart | E::FromScene(_) => {
                if editor.start(&action).is_none() {
                    return Task::none();
                }
                self.requested = Some((Action::Edit(action), Instant::now()));
                controls.status = Some("Preparing your edit…");
                controls.busy = true;
                return Task::none();
            }
            E::Delete => {
                editor.removing = true;
                return Task::none();
            }
            E::Confirm | E::Export => {
                let Some(id) = editor.selected else {
                    return Task::none();
                };
                if action == E::Confirm {
                    Work::Remove(id)
                } else {
                    Work::Export(id)
                }
            }
            E::Compose => {
                editor.composing = true;
                if editor.name.is_empty() {
                    editor.name =
                        format!("Story edit {}", editor.saved.len() + 1);
                }
                return Task::none();
            }
            E::BrowseCuts => Work::Cuts,
            E::LastReplay => {
                let Some((id, at)) = self.last_replay else {
                    return Task::none();
                };
                if at.elapsed() >= Duration::from_secs(600) {
                    editor.has_replay = false;
                    controls.status = Some(
                        "This replay has expired. Play it again to add its scenes.",
                    );
                    return Task::none();
                }
                Work::LastReplay(id)
            }
            E::Append(id) => Work::Scenes(id),
            E::Start | E::End | E::Recent => {
                let Some(end_ms) = position else {
                    controls.status =
                        Some("Wait for playback to pause, then try again.");
                    return Task::none();
                };
                if action == E::Start {
                    editor.marking = Some(end_ms);
                    self.close(state);
                    return Task::none();
                }
                let start_ms = editor
                    .marking
                    .unwrap_or_else(|| end_ms.saturating_sub(12_000));
                if end_ms.saturating_sub(start_ms) < edit::MIN_SCENE_MS {
                    controls.status =
                        Some("End at least half a second after the start.");
                } else if editor.draft.len() >= edit::MAX_SCENES {
                    controls.status =
                        Some("This edit is full. Save it to start another.");
                } else {
                    editor.marking = None;
                    editor.draft.push(Scene {
                        source: 0,
                        start_ms,
                        end_ms,
                    });
                    controls.status = Some("Scene added to this draft.");
                }
                return Task::none();
            }
            E::Cancel => {
                editor.marking = None;
                return Task::none();
            }
            E::Undo => {
                editor.draft.pop();
                let last = editor
                    .draft
                    .iter()
                    .map(|s| s.source as usize)
                    .max()
                    .unwrap_or(0);
                editor.additional.truncate(last);
                return Task::none();
            }
            E::Name(_) => return Task::none(),
            E::Accept | E::Save | E::Link => {
                let name = editor.name.trim().to_owned();
                if name.is_empty() {
                    controls.status = Some("Choose a name for this edit.");
                    return Task::none();
                }
                if action == E::Accept {
                    let Some(mut save) = self.import.clone() else {
                        return Task::none();
                    };
                    save.name = name;
                    Work::Accept(save)
                } else {
                    match draft(
                        source,
                        &editor.additional,
                        &editor.draft,
                        action == E::Link,
                    ) {
                        Ok(draft) => Work::Draft { name, draft },
                        Err(message) => {
                            controls.status = Some(message);
                            return Task::none();
                        }
                    }
                }
            }
            E::Import => Work::Inspect(self.file),
            E::Compare => {
                let Some(save) = self.import.as_ref() else {
                    return Task::none();
                };
                Work::Compare(edit::Align {
                    manifest: save.manifest.clone(),
                    source: 0,
                    original: None,
                    target: Binding {
                        file_id: self.file,
                        revision: source.revision.clone(),
                    },
                })
            }
            E::Next | E::Previous => {
                if action == E::Next {
                    editor.review_index += 1;
                } else {
                    editor.review_index = editor.review_index.saturating_sub(1);
                }
                return Task::none();
            }
        };
        controls.busy = true;
        controls.status = Some(match &work {
            Work::List(_) => "Loading saved edits…",
            Work::Cuts
            | Work::Scenes(_)
            | Work::Chapters(_)
            | Work::LastReplay(_) => "Loading scenes…",
            Work::Inspect(_) | Work::Draft { .. } => {
                "Checking the file versions. Large videos may take several minutes."
            }
            Work::Export(_) => "Preparing instructions…",
            Work::Compare(_) => "Comparing picture and sound on your server…",
            _ => "Saving…",
        });
        let token = Uuid::new_v4();
        let (abort, registration) = AbortHandle::new_pair();
        self.preparing = Some(Preparation { token, abort });
        let visit = self.id;
        Task::perform(
            Abortable::new(work.run(self.connection.clone()), registration),
            move |reply| {
                msg(
                    visit,
                    Event::Edited(
                        token,
                        reply.unwrap_or(Ok(Outcome::Cancelled)),
                    ),
                )
            },
        )
    }

    pub(super) fn edited(
        &mut self,
        controls: &mut Controls,
        token: Uuid,
        reply: ResultOf<Outcome>,
    ) {
        if !controls.open
            || !controls.edits.open
            || self.preparing.as_ref().map(|p| p.token) != Some(token)
        {
            return;
        }
        self.preparing = None;
        controls.busy = false;
        controls.status = None;
        let editor = &mut controls.edits;
        match reply {
            Err(reason) => controls.status = Some(reason),
            Ok(Outcome::Cancelled) => {}
            Ok(Outcome::Library(list)) => editor.saved = list,
            Ok(Outcome::Cuts(cuts)) if cuts.is_empty() => {
                controls.status =
                    Some("Save a cut first, then add its scenes here.");
            }
            Ok(Outcome::Cuts(cuts)) => editor.cuts = Some(cuts),
            Ok(Outcome::Chapters(manifest)) => {
                match editor
                    .selection()
                    .ok_or(ACCESS)
                    .and_then(|item| chapters(&manifest, item))
                {
                    Ok(starts) => editor.chapters = starts,
                    Err(reason) => controls.status = Some(reason),
                }
            }
            Ok(Outcome::Scenes(cut)) => {
                let result = self
                    .source
                    .as_ref()
                    .ok_or(ACCESS)
                    .and_then(|source| append_scenes(editor, source, cut));
                controls.status = Some(match result {
                    Ok(()) => {
                        editor.cuts = None;
                        if editor.draft.iter().all(|s| s.source != 0) {
                            "Added. Include a scene from this video to save the new cut."
                        } else {
                            "Added scenes to this draft."
                        }
                    }
                    Err(reason) => reason,
                });
            }
            Ok(Outcome::Exported) => {
                controls.status =
                    Some("Instructions exported without video or dialogue.")
            }
            Ok(Outcome::Different(manifest)) => {
                editor.other_cut = true;
                self.import = Some(Save {
                    name: String::new(),
                    sources: vec![],
                    manifest,
                });
            }
            Ok(Outcome::Aligned(save, adjustments)) => {
                editor.other_cut = false;
                editor.review_index = 0;
                editor.adjustments = adjustments;
                editor.name = save.name.clone();
                editor.review = Some((
                    save.manifest.instructions.scenes.len(),
                    save.manifest.duration_ms().unwrap_or_default(),
                ));
                self.import = Some(save);
            }
            Ok(Outcome::Review(save)) => {
                editor.name = save.name.clone();
                editor.review = Some((
                    save.manifest.instructions.scenes.len(),
                    save.manifest.duration_ms().unwrap_or_default(),
                ));
                self.import = Some(save);
            }
            Ok(Outcome::Saved(item)) => {
                editor.selected = Some(item.id);
                editor.saved.insert(0, item);
                if editor.review.take().is_none() {
                    editor.draft.clear();
                    editor.additional.clear();
                    editor.marking = None;
                }
                self.import = None;
                editor.composing = false;
                editor.adjustments.clear();
                editor.review_index = 0;
                editor.name.clear();
                controls.status = Some("Saved to My story edits.");
            }
            Ok(Outcome::Removed(id)) => {
                editor.saved.retain(|item| item.id != id);
                editor.selected = None;
                editor.removing = false;
                controls.status = Some("Edit deleted.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_episode_calls_preserve_order_and_never_copy_a_partial_cut() {
        let source = StorySource {
            file_id: Uuid::new_v4(),
            file_revision: "film".into(),
            revision: "B".into(),
            enabled: true,
            can_manage: true,
            pause_context: false,
            tools: false,
        };
        let first = Binding {
            file_id: Uuid::new_v4(),
            revision: "A".into(),
        };
        let mut clip = Draft {
            sources: vec![first.clone()],
            instructions: Instructions {
                scenes: vec![
                    Scene {
                        source: 0,
                        start_ms: 1_000,
                        end_ms: 2_000,
                    },
                    Scene {
                        source: 0,
                        start_ms: 60_000,
                        end_ms: 64_000,
                    },
                ],
                order: vec![1, 0, 1],
                links: vec![],
            },
        };
        let mut editor = ferrex_player_playback::story::Edits::default();
        append_scenes(&mut editor, &source, clip.clone()).unwrap();
        assert_eq!(editor.additional, vec![first]);
        assert_eq!(
            editor.draft.iter().map(|s| s.start_ms).collect::<Vec<_>>(),
            [60_000, 1000, 60_000]
        );
        assert!(editor.draft.iter().all(|s| s.source == 1));
        clip.instructions.order.push(77);
        assert!(append_scenes(&mut editor, &source, clip).is_err());
        assert_eq!(editor.draft.len(), 3);
        editor.draft.push(Scene {
            source: 0,
            start_ms: 500,
            end_ms: 4000,
        });
        let link =
            draft(&source, &editor.additional, &editor.draft, true).unwrap();
        assert_eq!(link.sources.len(), 2);
        assert_eq!(link.instructions.links[0].trigger, 3);
        assert_eq!(link.instructions.links[0].replay, [0, 1, 2]);
    }

    #[test]
    fn callback_authoring_never_includes_the_reveal_or_a_later_scene() {
        let source = StorySource {
            file_id: Uuid::new_v4(),
            file_revision: "film".into(),
            revision: "v".into(),
            enabled: true,
            can_manage: true,
            pause_context: false,
            tools: false,
        };
        let earlier = Scene {
            source: 0,
            start_ms: 100,
            end_ms: 12_100,
        };
        let reveal = Scene {
            source: 0,
            start_ms: 50_000,
            end_ms: 53_000,
        };
        let link = draft(&source, &[], &[earlier, reveal], true)
            .unwrap()
            .instructions;
        assert!(link.order.is_empty());
        assert_eq!(link.links[0].replay, vec![0]);
        assert_eq!(link.links[0].trigger, 1);
        assert!(draft(&source, &[], &[reveal, earlier], true).is_err());
        assert!(draft(&source, &[], &[earlier, earlier], true).is_err());
        let mut lengthy = vec![earlier; 8];
        lengthy.push(reveal);
        assert!(draft(&source, &[], &lengthy, true).is_err());
        assert_eq!(
            draft(&source, &[], &[reveal, earlier], false)
                .unwrap()
                .instructions
                .order,
            vec![0, 1]
        );
    }
}

async fn compare(
    connection: StoryConnection,
    request: edit::Align,
) -> ResultOf<Outcome> {
    let proposal = connection.align(&request).await
        .map_err(|_|"Both cuts must be available locally and identified as the same title.")?;
    let manifest = proposal.revised.ok_or(
        "Some scenes are missing or uncertain. The edit hasn’t been imported.",
    )?;
    let format_time = |at: u64| {
        format!("{}:{:02}.{:03}", at / 60000, at / 1000 % 60, at % 1000)
    };
    let scenes = &manifest.instructions.scenes;
    let changes = request
        .manifest
        .instructions
        .scenes
        .iter()
        .zip(scenes)
        .enumerate()
        .map(|(i, (old, new))| {
            format!(
                "Scene {} of {}\n{} – {} → {} – {}",
                i + 1,
                scenes.len(),
                format_time(old.start_ms),
                format_time(old.end_ms),
                format_time(new.start_ms),
                format_time(new.end_ms)
            )
        })
        .collect();
    Ok(Outcome::Aligned(
        Save {
            name: "Adapted edit".to_owned(),
            manifest,
            sources: vec![request.target],
        },
        changes,
    ))
}
