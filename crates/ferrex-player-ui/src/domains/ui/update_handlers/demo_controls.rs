use iced::Task;

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::library,
    infra::api_types::DemoResetRequest,
    state::State,
};

pub fn handle_movies_input(
    state: &mut State,
    value: String,
) -> DomainUpdateResult {
    state.domains.library.state.demo_controls.movies_input = value;
    state.domains.library.state.demo_controls.error = None;
    DomainUpdateResult::task(Task::none())
}

pub fn handle_series_input(
    state: &mut State,
    value: String,
) -> DomainUpdateResult {
    state.domains.library.state.demo_controls.series_input = value;
    state.domains.library.state.demo_controls.error = None;
    DomainUpdateResult::task(Task::none())
}

pub fn handle_apply_sizing(state: &mut State) -> DomainUpdateResult {
    let controls = &mut state.domains.library.state.demo_controls;
    match build_demo_reset_request(
        &controls.movies_input,
        &controls.series_input,
    ) {
        Ok(request) => {
            controls.error = None;
            controls.is_updating = true;
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                library::messages::LibraryMessage::ApplyDemoSizing(request),
            )))
        }
        Err(err) => {
            controls.error = Some(err);
            DomainUpdateResult::task(Task::none())
        }
    }
}

pub fn handle_discard_sizing(state: &mut State) -> DomainUpdateResult {
    let controls = &mut state.domains.library.state.demo_controls;
    let written = |count: Option<usize>| {
        count.map(|count| count.to_string()).unwrap_or_default()
    };
    controls.movies_input = written(controls.movies_current);
    controls.series_input = written(controls.series_current);
    controls.error = None;
    DomainUpdateResult::task(Task::none())
}

pub fn handle_refresh_status(state: &mut State) -> DomainUpdateResult {
    let controls = &mut state.domains.library.state.demo_controls;
    controls.is_loading = true;
    controls.error = None;
    DomainUpdateResult::task(Task::done(DomainMessage::Library(
        library::messages::LibraryMessage::FetchDemoStatus,
    )))
}

/// The number in an input, or nothing when it is empty.
fn parse_demo_numeric(input: &str, of: &str) -> Result<Option<usize>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<usize>() {
        Ok(count) if count > 0 => Ok(Some(count)),
        _ => Err(format!("Enter a whole number of {of}, at least 1.")),
    }
}

fn build_demo_reset_request(
    movies_input: &str,
    series_input: &str,
) -> Result<DemoResetRequest, String> {
    let movie_count = parse_demo_numeric(movies_input, "movies")?;
    let series_count = parse_demo_numeric(series_input, "series")?;

    if movie_count.is_none() && series_count.is_none() {
        return Err("Enter how many movies or series there should be.".into());
    }

    Ok(DemoResetRequest {
        movie_count,
        series_count,
    })
}
