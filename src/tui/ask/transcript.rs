//! A completed request reads as a series of question / answer pairs, not a
//! tool call. Use the same inset for both halves, including continuations.
use crate::{
    ask::{Reply, Request},
    json::Value,
    tui::{
        line::Line,
        text,
        theme::{MUTED, STRONG, USER_SURFACE},
    },
};

pub(in crate::tui) fn transcript(arguments: &Value, result: &Value, columns: usize) -> Vec<Line> {
    let width = columns.saturating_sub(2).max(1);
    let note = |message: &str| {
        Line::new(&text::clean(message), MUTED)
            .wrap(width, true)
            .into_iter()
            .map(|line| line.indent("  ", MUTED))
            .collect::<Vec<_>>()
    };
    let answers = match Reply::parse(result) {
        Some(Reply::Answered(answers)) => answers,
        Some(Reply::Dismissed) => return note("Questions dismissed · No answers"),
        None => {
            return note(
                result
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Question cancelled · no answer supplied"),
            );
        }
    };
    let Ok(request) = Request::parse("", arguments) else {
        return note("Question unavailable");
    };
    let mut rows = vec![];
    for question in request.questions {
        let Some(answer) = answers.iter().find(|answer| answer.id == question.id) else {
            continue;
        };
        if !rows.is_empty() {
            rows.push(Line::default());
        }
        rows.extend(note(&question.question));
        let mut values: Vec<_> = answer
            .choices
            .iter()
            .map(|id| {
                question
                    .options
                    .iter()
                    .find(|choice| choice.id == *id)
                    .map_or(id.as_str(), |choice| choice.label.as_str())
            })
            .collect();
        if !answer.text.is_empty() {
            values.push(&answer.text);
        }
        let mut reply = Line::default();
        reply.push_on(&text::clean(&values.join(", ")), STRONG, USER_SURFACE);
        rows.extend(
            reply
                .wrap(width, true)
                .into_iter()
                .map(|line| line.indent("  ", MUTED)),
        );
    }
    rows
}
