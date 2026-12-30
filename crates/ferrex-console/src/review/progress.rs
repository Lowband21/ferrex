//! One watch-history dialog shared by the web and desktop consoles.
use super::{About, Ask, Method, Request, ReviewDesk, Trouble};
pub(super) use ferrex_api_types::api::types::catalog::ProgressSource;
use ferrex_api_types::api::types::catalog::{
    ProgressChange, ProgressPreview, ProgressReview,
};
use uuid::Uuid;

/// Endpoint for both preview and confirmation.
pub const PATH: &str = "/api/v1/admin/review/progress";

/// Reviewer intent. Only confirmation can consume a preview ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Browse existing links, including unavailable titles.
    Links,
    /// Check the proposed merge against the catalog.
    Preview,
    /// Preview the original watch histories after separation.
    Split,
    /// Toggle one row and replace the preview.
    Include(Uuid),
    /// Preview the remaining selection with a fresh ticket.
    Next,
    /// Apply the currently displayed page.
    Confirm,
    /// Dismiss the page and ignore any late response.
    Close,
}

/// One pending review per console, bound to the original selection.
#[derive(Debug, Default)]
pub struct Dialog {
    serial: u64,
    busy: bool,
    // A later page may contain just a subset of the selected releases.
    // Invalidate its controls if the selection in Review has since changed.
    origin: Option<ProgressSource>,
    request: Option<ProgressReview>,
    page: Option<ProgressPreview>,
    notice: Option<String>,
}

/// A proposed link or separation, with aggregate account counts.
#[derive(Debug)]
pub struct Impact {
    /// Release, alternate cuts and destination when known.
    pub name: String,
    /// Consequences or the reason this release cannot be linked.
    pub description: String,
    /// Control to change whether this release is included.
    pub option: Option<(&'static str, Action)>,
}

impl ReviewDesk {
    /// Whether the reviewer is browsing all links in this library.
    pub fn managing_history(&self) -> bool {
        self.progress.managing()
    }
    fn progress_selection(&self) -> Option<(Uuid, ProgressSource)> {
        if self.progress.managing() {
            return Some((
                self.library()?,
                ProgressSource::Links {
                    after: None,
                    selected: vec![],
                },
            ));
        }
        if self.is_deciding() {
            return None;
        }
        if self.local.visible() {
            return self.local.progress_releases();
        }
        let case = self.case()?;
        let linked = case.local_title.as_ref()?;
        linked.tmdb?;
        Some((
            case.item.library,
            ProgressSource::Profile {
                place: case.item.id.parse().ok()?,
                stamp: linked.stamp,
                after: None,
            },
        ))
    }

    /// Current dialog if the active selection supports a watch preview.
    pub fn progress_dialog(&self) -> Option<&Dialog> {
        self.progress_selection().map(|_| &self.progress)
    }

    pub(crate) fn progress_answer(
        &mut self,
        serial: u64,
        result: Result<ProgressPreview, Trouble>,
    ) -> Vec<Request> {
        if serial != self.progress.serial || !self.progress.busy {
            return vec![];
        }
        self.progress.hear(serial, result);
        if let Some(page) = self.progress.page.as_ref().filter(|p| p.applied) {
            if self.local.visible() {
                self.local.mark_progress(page);
            } else if !self.progress.managing() {
                return self.look();
            }
        }
        vec![]
    }
    pub(crate) fn review_progress(&mut self, action: Action) -> Vec<Request> {
        if action == Action::Close {
            let refresh = self.progress.managing() && !self.local.visible();
            self.progress.close();
            return if refresh { self.look() } else { vec![] };
        }
        if action == Action::Links {
            let Some(library) = self.library() else {
                return vec![];
            };
            return self
                .progress
                .send(
                    library,
                    ProgressSource::Links {
                        after: None,
                        selected: vec![],
                    },
                    action,
                )
                .into_iter()
                .collect();
        }
        let Some((library, source)) = self.progress_selection() else {
            self.progress.close();
            return vec![];
        };
        self.progress
            .send(library, source, action)
            .into_iter()
            .collect()
    }
}

impl Dialog {
    fn managing(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|r| matches!(r.source, ProgressSource::Links { .. }))
    }
    pub(crate) fn close(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            ..Default::default()
        };
    }

    fn send(
        &mut self,
        library: Uuid,
        source: ProgressSource,
        action: Action,
    ) -> Option<Request> {
        if self.busy {
            return None;
        }
        let request = match action {
            Action::Close => return None,
            Action::Links | Action::Preview | Action::Split => ProgressReview {
                library,
                source: source.clone(),
                change: if action == Action::Preview {
                    ProgressChange::Merge
                } else {
                    ProgressChange::Separate
                },
                excluded: vec![],
                confirm: None,
            },
            _ => {
                let mut request = self.request.clone()?;
                if request.library != library {
                    return None;
                }
                if self.origin.as_ref() != Some(&source) {
                    return None;
                }
                let page = self.page.as_ref()?;
                request.confirm = None;
                match action {
                    Action::Include(id) if !page.applied => {
                        let row = page.rows.iter().find(|r| {
                            r.item == id && r.destination.is_some()
                        })?;
                        if let ProgressSource::Links { selected, .. } =
                            &mut request.source
                        {
                            if row.excluded {
                                selected.push(id);
                            } else {
                                selected.retain(|i| *i != id);
                            }
                        } else if row.excluded {
                            request.excluded.retain(|i| *i != id);
                        } else {
                            request.excluded.push(id);
                        }
                    }
                    Action::Next => {
                        request.source = page.after.clone()?;
                        request.excluded.clear();
                    }
                    Action::Confirm if !page.applied => {
                        request.confirm = Some(page.ticket?)
                    }
                    _ => return None,
                }
                request
            }
        };
        let body = serde_json::to_string(&request).ok()?;
        self.close();
        self.busy = true;
        self.origin = Some(source);
        self.request = Some(request);
        Some(Request {
            ask: Ask::Review(self.serial, About::Progress),
            method: Method::Post,
            path: PATH.into(),
            body: Some(body),
        })
    }

    pub(crate) fn hear(
        &mut self,
        serial: u64,
        result: Result<ProgressPreview, Trouble>,
    ) {
        if serial != self.serial || !self.busy {
            return;
        }
        self.busy = false;
        let Some(request) = &self.request else {
            return;
        };
        match result{
            Ok(page) if page.change==request.change && page.applied==request.confirm.is_some()=>{
                self.page=Some(page);
            }
            Err(error) if error.is_denied()=>self.close(),
            Err(error) if error.status==Some(409)=>self.notice=Some(error.message),
            _=>self.notice=Some("Could not confirm this operation. Check the current matches and request a new preview.".into()),
        }
    }

    /// Whether a preview or confirmation is in flight.
    pub fn busy(&self) -> bool {
        self.busy
    }
    /// Scope, totals and expiry for this page, or its current status.
    pub fn note(&self) -> String {
        if self.busy {
            return if self.request.as_ref().is_some_and(|r|r.confirm.is_some()){
            "Checking the preview and saving the decision…"
        }else{"Checking episode assignments and progress…"}
        .into();
        }
        if let Some(text) = &self.notice {
            return text.clone();
        }
        let Some(page) = &self.page else {
            return "Watch histories stay separate unless you merge them. A merge preview checks TMDB by ID. Separating needs no provider.".into();
        };
        let count = page
            .rows
            .iter()
            .filter(|r| r.skipped.is_none() && !r.excluded)
            .count();
        let viewers = page.viewers;
        let label = match (page.change, page.applied) {
            (ProgressChange::Merge, true) => "Histories merged",
            (ProgressChange::Merge, false) => "Merge preview",
            (ProgressChange::Separate, true) => "Histories separated",
            (ProgressChange::Separate, false) => "Separation preview",
        };
        let scope = if page.after.is_some() {
            " Only this page is included."
        } else {
            ""
        };
        if self.managing() && page.rows.is_empty() {
            return "No watched marks are linked from this library.".into();
        }
        if self.managing() && !page.applied && count == 0 {
            return format!(
                "Linked histories · {} releases. Include the links to separate. The names are from the original merges. No changes selected.{scope}",
                page.rows.len()
            );
        }
        let detail = if page.applied {
            "The original events and bookmarks are intact."
        } else if count == 0 {
            "No changes on this page."
        } else if page.change == ProgressChange::Merge {
            "Each account shares watched status across the linked copies. The latest mark wins. Bookmarks stay with each cut. Preview expires in 10 minutes."
        } else {
            "Each copy keeps its own events, including plays since the merge. Bookmarks stay put. Preview expires in 10 minutes."
        };
        format!(
            "{label} · {count} releases · {viewers} accounts. {detail}{scope}"
        )
    }

    /// Rows in server order, with no user identifiers or times.
    pub fn impacts(&self) -> Vec<Impact> {
        let Some(page) = &self.page else {
            return vec![];
        };
        page.rows.iter().map(|row|{
            let name=match &row.destination{
                Some(target)=>format!("{} → {target}",row.name),
                None=>row.name.clone(),
            };
            let name=if row.additional.is_empty(){name}else{
                format!("{name} · all {} confirmed cuts",row.additional.len()+1)
            };
            let description=if row.excluded{"Excluded from this preview.".to_owned()}
                else if let Some(reason)=&row.skipped{reason.clone()}
                else{
                    let [old_here,old_there]=row.counts_before;
                    let [new_here,new_there]=row.counts_after;
                    let totals=match page.change{
                        ProgressChange::Merge=>format!("Completions here and there go from {old_here} and {old_there} to a shared total of {new_here}."),
                        ProgressChange::Separate=>format!("A shared total of {old_here} completions becomes {new_here} here and {new_there} there."),
                    };
                    format!("Watched here by {} and there by {}. {} accounts gain a watched mark and {} lose one. {totals} {} bookmarks stay in place. {} accounts have both.",
                       row.completed_here,row.completed_there,row.gained,row.lost,row.bookmarks,row.both_bookmarked)
                };
            let option=(!page.applied && row.destination.is_some()).then_some((
                if row.excluded{"Include and preview"}else{"Exclude and preview"},Action::Include(row.item)
            ));
            Impact{name,description,option}
        }).collect()
    }

    /// Actions valid for this page and its current ticket.
    pub fn actions(&self) -> Vec<(&'static str, Action)> {
        if self.busy {
            return vec![("Close", Action::Close)];
        }
        let mut actions = vec![];
        if self.managing() {
            if self.page.as_ref().is_none_or(|p| p.applied) {
                actions.push(("Refresh links", Action::Links));
            }
            if self.page.is_none() {
                actions.push(("Close", Action::Close));
            }
        } else if self.page.as_ref().is_none_or(|p| p.applied) {
            actions.extend([
                ("Preview merge", Action::Preview),
                ("Preview separation", Action::Split),
            ]);
        }
        if let Some(page) = &self.page {
            if page.ticket.is_some() && !page.applied {
                actions.push((
                    match page.change {
                        ProgressChange::Merge => "Confirm merge",
                        ProgressChange::Separate => "Confirm separation",
                    },
                    Action::Confirm,
                ));
            }
            if page.after.is_some() {
                actions.push(("Preview next page", Action::Next));
            }
            actions.push(("Close", Action::Close));
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_api_types::api::types::catalog::ProgressImpact;
    #[test]
    fn catalog_review_pages_keep_original_selection_and_require_a_new_ticket() {
        use ferrex_api_types::api::types::catalog::ReviewVersion;
        let library = Uuid::from_u128(2);
        let releases = |start| ProgressSource::Releases {
            selected: (start..=50)
                .map(|id| ReviewVersion {
                    id: Uuid::from_u128(id),
                    revision: 2,
                })
                .collect(),
        };
        let mut dialog = Dialog::default();
        let mut page = ProgressPreview {
            change: ProgressChange::Merge,
            applied: false,
            viewers: 1,
            ticket: Some(Uuid::from_u128(1234)),
            rows: vec![],
            after: Some(releases(17)),
        };
        dialog.send(library, releases(1), Action::Preview).unwrap();
        dialog.hear(dialog.serial, Ok(page.clone()));
        assert!(dialog.send(library, releases(2), Action::Next).is_none());
        let next = dialog.send(library, releases(1), Action::Next).unwrap();
        let sent: ProgressReview =
            serde_json::from_str(&next.body.unwrap()).unwrap();
        assert_eq!(sent.source, releases(17));
        assert_eq!(sent.confirm, None);
        assert!(dialog.send(library, releases(1), Action::Confirm).is_none());
        page.ticket = Some(Uuid::from_u128(5678));
        page.after = Some(releases(33));
        dialog.hear(dialog.serial, Ok(page.clone()));
        assert!(
            dialog
                .send(library, releases(17), Action::Confirm)
                .is_none()
        );
        let confirm =
            dialog.send(library, releases(1), Action::Confirm).unwrap();
        let sent: ProgressReview =
            serde_json::from_str(&confirm.body.unwrap()).unwrap();
        assert_eq!(sent.source, releases(17));
        assert_eq!(sent.confirm, page.ticket);
        page.applied = true;
        page.ticket = None;
        dialog.hear(dialog.serial, Ok(page));
        let next = dialog.send(library, releases(1), Action::Next).unwrap();
        let sent: ProgressReview =
            serde_json::from_str(&next.body.unwrap()).unwrap();
        assert_eq!(sent.source, releases(33));
        assert_eq!(sent.confirm, None);
    }

    #[test]
    fn catalog_review_merge_requires_the_current_preview_for_exactly_the_selected_page()
     {
        let mut dialog = Dialog::default();
        let library = Uuid::from_u128(7);
        let item = Uuid::from_u128(12);
        let source = ProgressSource::Profile {
            place: Uuid::from_u128(5),
            stamp: 1,
            after: None,
        };
        let ask = |dialog: &mut Dialog, action| {
            dialog.send(library, source.clone(), action).map(|r| {
                serde_json::from_str::<ProgressReview>(&r.body.unwrap())
                    .unwrap()
            })
        };
        assert!(ask(&mut dialog, Action::Confirm).is_none());
        let initial = ask(&mut dialog, Action::Preview).unwrap();
        assert!(initial.confirm.is_none());
        assert!(ask(&mut dialog, Action::Confirm).is_none());
        let serial = dialog.serial;
        let ticket = Uuid::from_u128(1111);
        let mut page = ProgressPreview {
            ticket: Some(ticket),
            change: ProgressChange::Merge,
            applied: false,
            viewers: 4,
            after: Some(ProgressSource::Profile {
                place: Uuid::from_u128(5),
                stamp: 1,
                after: Some(100),
            }),
            rows: vec![ProgressImpact {
                item,
                name: "Dock".into(),
                destination: Some("Pier".into()),
                viewers: 4,
                bookmarks: 3,
                both_bookmarked: 1,
                gained: 2,
                lost: 1,
                ..Default::default()
            }],
        };
        dialog.hear(serial, Ok(page.clone()));
        assert!(dialog.impacts()[0].description.contains("3 bookmarks"));
        let excluded = ask(&mut dialog, Action::Include(item)).unwrap();
        assert_eq!(excluded.excluded, vec![item]);
        assert!(excluded.confirm.is_none());
        dialog.hear(serial, Ok(page.clone()));
        assert!(dialog.busy());
        page.ticket = None;
        page.rows[0].excluded = true;
        dialog.hear(dialog.serial, Ok(page.clone()));
        assert!(ask(&mut dialog, Action::Confirm).is_none());
        let next = ask(&mut dialog, Action::Next).unwrap();
        assert!(matches!(
            next.source,
            ProgressSource::Profile {
                after: Some(100),
                ..
            }
        ));
        assert!(next.excluded.is_empty());
        page.ticket = Some(Uuid::from_u128(2222));
        page.after = None;
        page.rows[0].excluded = false;
        dialog.hear(dialog.serial, Ok(page.clone()));
        let applied = ask(&mut dialog, Action::Confirm).unwrap();
        assert_eq!(applied.confirm, page.ticket);
        assert_eq!(applied.source, next.source);
        assert!(ask(&mut dialog, Action::Confirm).is_none());
        let late = dialog.serial;
        dialog.close();
        dialog.hear(late, Ok(page));
        assert!(ask(&mut dialog, Action::Confirm).is_none());
    }
}
