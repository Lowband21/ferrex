//! A direct question about a recurring name can have a specific answer
//! even after many episodes. Look for a witnessed introduction. Avoid a
//! permanent identity index and never ascribe a face or voice to a name.

use super::{
    Line, MOMENT_MS, Moments, Played, Uuid, earlier, excerpt, meaningful,
    number, recent, temporal, title,
};

/// Keep the spelling and capitalization evidence from this line alone.
/// Do not promote a job title, possessive, number or a common greeting.
fn name(words: &[&str], capitals: u64) -> bool {
    (1..=2).contains(&words.len())
        && words.iter().enumerate().all(|(i, w)| {
            capitals & (1 << i) != 0
                && !title(w)
                && !number(w)
                && meaningful(w)
                && !temporal(w)
                && w.chars().all(char::is_alphabetic)
        })
}

fn question(line: &Line) -> Option<Vec<&str>> {
    if !line.dialogue || !line.question {
        return None;
    }
    let mut words = line
        .text
        .split_ascii_whitespace()
        .take(8)
        .collect::<Vec<_>>();
    let skip = match words.as_slice() {
        ["who", "is" | "s" | "was", ..] => 2,
        ["who", "exactly", "is" | "was", ..] => 3,
        ["do", "you", "remember", ..] => 3,
        _ => return None,
    };
    let mut asked = words.split_off(skip);
    if asked.last() == Some(&"again") {
        asked.pop();
    }
    name(&asked, line.capitalized >> skip).then_some(asked)
}

fn introduces(line: &Line, asked: &[&str]) -> bool {
    if line.question || !line.dialogue || !line.text.contains(asked[0]) {
        return false;
    }
    let words = line
        .text
        .split_ascii_whitespace()
        .take(10)
        .collect::<Vec<_>>();
    let skip = match words.as_slice() {
        ["my", "name", "is" | "s", ..] => 3,
        ["i", "am" | "m", ..] | ["this", "is", ..] | ["please", "meet", ..] => {
            2
        }
        ["meet", ..] => 1,
        _ => return false,
    };
    let introduced = &words[skip..];
    introduced.starts_with(asked) && name(introduced, line.capitalized >> skip)
}

/// None leaves the ordinary callback search available. Two introductions
/// can refer to different people even if they share one scene. Suppress
/// the ordinary fallback as well in that case.
pub(super) fn answer(
    seen: &[Played],
    current: Uuid,
    position: u64,
) -> Option<Moments<'_>> {
    let now = seen.last().filter(|part| part.clip.file == current)?;
    let (_, last) = recent(&now.lines, position).next()?;
    let asked = question(last)?;
    let mut found = None;
    for part in seen {
        for (i, line) in part.lines.iter().enumerate() {
            if !earlier(part.clip.file, current, position, line.end_ms)
                || !introduces(line, &asked)
            {
                continue;
            }
            if found.is_some() {
                return Some(Moments::default());
            }
            let Some(scene) = excerpt(part, i, i, MOMENT_MS) else {
                return Some(Moments::default());
            };
            found = Some(Moments::one(scene, part, i, i));
        }
    }
    found
}
