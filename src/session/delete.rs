use crate::{
    agent::Agent,
    sessions::{DeleteReport, Summary},
};

pub(crate) fn sessions(agent: &Agent) -> Result<(Vec<Summary>, Vec<String>), String> {
    let handle = agent.sessions().ok_or("Session storage is unavailable")?;
    let listing = handle.list_sessions()?;
    Ok((listing.sessions, listing.warnings))
}

pub(crate) fn message(title: &str, report: &DeleteReport, current: bool) -> String {
    let subject = if current {
        "Conversation deleted".into()
    } else {
        format!("Deleted {title}")
    };
    let mut text = format!(
        "{subject} · {} files and {} directories removed",
        report.files, report.directories
    );
    if current {
        text.push_str(" · new conversation opened");
    }
    if let Some(path) = &report.retained_collaboration {
        text.push_str(&format!(
            "; Collaborator files retained at {}",
            path.display()
        ));
    }
    if let Some(folder) = report.kept.first().and_then(|path| path.parent()) {
        let names = report
            .kept
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy())
            .collect::<Vec<_>>()
            .join(", ");
        text.push_str(&format!(
            "; Unrecognized entries kept in {}: {names}",
            folder.display()
        ));
    }
    text
}

#[cfg(test)]
mod tests;
