use super::{Badge, Choice, OptionRow, Purpose, Selector, match_text, row};
use crate::sessions::Summary;

pub struct Detail {
    pub created: u64,
    pub backend: String,
    pub prompts: usize,
    pub preview: String,
    legacy_title: String,
    id: String,
}

impl Detail {
    pub(super) fn exact(&self, query: &str, label: &str) -> bool {
        self.id == query
            || label
                .trim_start_matches('#')
                .eq_ignore_ascii_case(query.trim_start_matches('#'))
    }

    // Match each field separately: a digit in the ID must not complete a
    // fuzzy match that started in the first request.
    pub(super) fn search(&self, query: &str, option: &OptionRow) -> Option<(usize, Vec<usize>)> {
        if query.is_empty() {
            return None;
        }
        [&self.id, &self.legacy_title, &self.preview, &option.search]
            .into_iter()
            .filter_map(|field| match_text(query, field))
            .min_by_key(|(score, _)| *score)
    }
}

impl Selector {
    pub fn sessions(sessions: &[Summary], current: &str) -> Self {
        let options = sessions
            .iter()
            .enumerate()
            .map(|(index, session)| OptionRow {
                badge: Some(if session.id == current {
                    Badge::Current
                } else {
                    Badge::Note(session.elapsed())
                }),
                search: format!(
                    "{} · {} / {}",
                    session.age(),
                    session.backend,
                    session.model
                ),
                ..row(
                    session.label(),
                    session.model.clone(),
                    Choice::Session(index),
                )
            })
            .collect();
        let mut menu = Self::new(
            "Resume",
            Purpose::Sessions {
                details: sessions
                    .iter()
                    .map(|session| Detail {
                        id: session.id.clone(),
                        legacy_title: session.title.clone(),
                        backend: session.backend.clone(),
                        created: session.created,
                        prompts: session.prompts,
                        preview: session.preview.clone(),
                    })
                    .collect(),
                launch: None,
                current: sessions.iter().position(|session| session.id == current),
                delete: None,
                working: false,
                failure: None,
            },
            options,
        );
        "current folder".clone_into(&mut menu.context);
        menu.selected = sessions
            .iter()
            .position(|session| session.id != current)
            .unwrap_or(0);
        menu
    }
}
