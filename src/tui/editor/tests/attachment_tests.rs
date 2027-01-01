//! Attachments remain separate elements even beside incomplete quoted references.

use super::*;

#[test]
fn quoted_references_cannot_capture_attachment_markers() {
    let mut editor = Editor::default();
    editor.insert("See @\"docs/");
    editor.attach(image());
    editor.insert(" ");
    editor.insert("file.md\" ");
    let second = Attachment {
        name: "report.log".into(),
        media: "text/plain".into(),
        width: None,
        height: None,
        ..image()
    };
    editor.attach(second);

    assert_eq!(shown(&editor, 80), [" Image ", " report.log "]);
    assert_eq!(editor.prompt().text.matches(MARKER).count(), 2);
    editor.key(key(8, 0));
    assert_eq!(editor.attachments, [image()]);
    assert_eq!(shown(&editor, 80), [" Image "]);
}
