//! Folder-local shorthand for the existing numeric session ID. No registry,
//! renumbering or changes to the IDs used by storage and providers.
use super::{Store, valid_id};
use std::collections::BTreeMap;

const SHORT: usize = 6;
const LONG: usize = 12;
// A letter first keeps codes distinct from IDs and plain menu numbers.
const LETTERS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ";
const SYMBOLS: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn signature(id: &str) -> String {
    let mut bits = crate::disk::hash::digest(id.as_bytes()).0[0];
    let mut text = String::with_capacity(LONG);
    for i in 0..LONG {
        let alphabet = if i == 0 { LETTERS } else { SYMBOLS };
        text.push(alphabet[(bits % alphabet.len() as u64) as usize] as char);
        bits /= alphabet.len() as u64;
    }
    text
}

fn normalized(input: &str) -> Option<String> {
    let code = input
        .strip_prefix('#')
        .unwrap_or(input)
        .to_ascii_uppercase();
    ((SHORT..=LONG).contains(&code.len())
        && LETTERS.contains(&code.as_bytes()[0])
        && code.bytes().skip(1).all(|c| SYMBOLS.contains(&c)))
    .then_some(code)
}

pub(crate) fn valid_selector(input: &str) -> bool {
    valid_id(input) || normalized(input).is_some()
}

pub(crate) fn label(code: &str) -> String {
    if valid_id(code) {
        code.into()
    } else {
        format!("#{code}")
    }
}

/// Count prefixes only when the six-character form is shared. In the
/// unlikely case of identical signatures, the full IDs still work.
pub(crate) fn codes<'a>(ids: impl Iterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut ordered: Vec<_> = ids.map(|id| (signature(id), id)).collect();
    ordered.sort_unstable();
    ordered
        .iter()
        .enumerate()
        .map(|(i, (key, id))| {
            // The longest shared prefix must occur with an adjacent key.
            let shared = [
                i.checked_sub(1).and_then(|n| ordered.get(n)),
                ordered.get(i + 1),
            ]
            .into_iter()
            .flatten()
            .map(|(other, _)| {
                key.bytes()
                    .zip(other.bytes())
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max()
            .unwrap_or(0);
            let code = key.get(..SHORT.max(shared + 1)).unwrap_or(id);
            ((*id).to_owned(), code.to_owned())
        })
        .collect()
}

impl Store {
    /// Resolve once at the user boundary. Never guess based on list order,
    /// filter text, cache contents or which journals can currently be opened.
    pub(crate) fn resolve(&self, input: &str) -> Result<String, String> {
        if valid_id(input) {
            return Ok(input.into());
        }
        let code =
            normalized(input).ok_or("Expected a session ID or code from jecode sessions list")?;
        let (ids, _) = self.inventory()?;
        let mut matches = ids
            .into_iter()
            .filter(|id| signature(id).starts_with(&code));
        let id = matches.next().ok_or_else(|| {
            format!("No session #{code} in this folder. Use jecode sessions list.")
        })?;
        if matches.next().is_some() {
            return Err(format!(
                "Ambiguous session code #{code}. Use the longer code or full ID from jecode sessions list."
            ));
        }
        Ok(id)
    }

    /// Display hints must remain usable even when the folder cannot be listed.
    pub(crate) fn code_for(&self, id: &str) -> String {
        let Ok((mut ids, _)) = self.inventory() else {
            return id.into();
        };
        ids.insert(id.into());
        codes(ids.iter().map(String::as_str))
            .remove(id)
            .unwrap_or_else(|| id.into())
    }
}

/// UTC minutes, independent of the host locale. Skip full Gregorian cycles
/// first to keep the conversion bounded even for unexpected timestamps.
pub(crate) fn date_time(ms: u64) -> String {
    let minutes = ms / 60_000;
    let days = minutes / 1440;
    let mut year = 1970 + 400 * (days / 146_097);
    let mut day = days % 146_097;
    let february = loop {
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let length = if leap { 366 } else { 365 };
        if day < length {
            break if leap { 29 } else { 28 };
        }
        day -= length;
        year += 1;
    };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if day < length {
            break;
        }
        day -= length;
        month += 1;
    }
    format!(
        "{year:04}-{month:02}-{:02} {:02}:{:02} UTC",
        day + 1,
        minutes / 60 % 24,
        minutes % 60
    )
}

#[cfg(test)]
mod tests;
