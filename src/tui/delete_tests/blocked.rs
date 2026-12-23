use super::*;
use std::{fs, os::windows::fs::OpenOptionsExt};

fn rendered(app: &App) -> String {
    view::frame(&app.state, "fixture/model", "fixture")
        .live
        .iter()
        .map(|line| line.plain())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn blocked_temporary_file_keeps_current_or_saved_session_until_retry() {
    for active in [true, false] {
        let home = Directory::new();
        let project = Directory::new();
        let mut current = app(&home, &project);
        seed(&mut current, "Blocked conversation");
        let id = current.persistence.as_ref().unwrap().id();
        let store = current.persistence.as_ref().unwrap().store();
        let root = store.temporary_area(&id).unwrap().ensure().unwrap();
        fs::create_dir(root.join("nested")).unwrap();
        let file = root.join("nested/locked.txt");
        let lock = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE, not FILE_SHARE_DELETE.
            .open(&file)
            .unwrap();
        let foreign = store.session_directory(&id).join("notes.txt");
        fs::write(&foreign, "unowned").unwrap();
        let outputs = store
            .outputs(&id, current.archive.redactor.clone())
            .unwrap();
        let logs = outputs.create().unwrap();
        let saved_output = outputs.resolve(&logs.stdout_ref).unwrap();
        drop(logs);
        if !active {
            drop(current);
            current = app(&home, &project);
            seed(&mut current, "Keep this conversation");
        }
        let original = current.persistence.as_ref().unwrap().id();
        let messages = current.archive.messages.lock().unwrap().clone();
        current.state.editor.insert("unsent draft");
        current.state.width = 48;
        current.state.height = 12;
        for _ in 0..2 {
            confirm(&mut current, &id);
            current.finish_delete(true).unwrap();
            assert_eq!(current.persistence.as_ref().unwrap().id(), original);
            assert_eq!(*current.archive.messages.lock().unwrap(), messages);
            assert!(store.read(&id).unwrap().messages.iter().any(|message| {
                message.get("content").and_then(crate::json::Value::as_str)
                    == Some("Blocked conversation")
            }));
            assert!(current.saved_sessions.iter().any(|entry| entry.id == id));
            assert!(file.is_file() && saved_output.is_file());
            assert!(root.join(".jecode-tmp.json").is_file());
            assert_eq!(fs::read_to_string(&foreign).unwrap(), "unowned");
            let notice = current.state.notice.as_ref().unwrap();
            assert!(matches!(notice.kind, Kind::Error));
            assert!(notice.text.contains("after removing 0 entries"));
            assert!(!notice.text.contains(&*home.path().to_string_lossy()));
            let picker = rendered(&current);
            assert!(picker.contains("Tab details"), "{picker}");
            assert!(!picker.contains("Enter delete"));
            key(&mut current, 9, 0);
            let mut rows = rendered(&current);
            assert!(rows.contains("Deletion details"), "{rows}");
            current.input(Decoded::Scroll(1)).unwrap();
            assert!(current.state.information.as_ref().unwrap().offset > 0);
            key(&mut current, 36, 0); // Home
            loop {
                let offset = current.state.information.as_ref().unwrap().offset;
                key(&mut current, 40, 0);
                if current.state.information.as_ref().unwrap().offset == offset {
                    break;
                }
                rows.push_str(&rendered(&current));
            }
            for detail in [
                &*id,
                "Temporary file removal",
                "tmp/nested/locked.txt",
                "os error 32",
            ] {
                assert!(rows.contains(detail), "{detail}: {rows}");
            }
            key(&mut current, 27, 0);
            assert_eq!(rendered(&current), picker);
        }
        drop(lock);
        confirm(&mut current, &id);
        current.finish_delete(true).unwrap();
        assert!(matches!(
            current.state.notice.as_ref().unwrap().kind,
            Kind::Notice
        ));
        assert!(!rendered(&current).contains("Tab details"));
        assert!(!root.exists() && !saved_output.exists());
        assert!(!store.fixture_journal(&id).exists());
        assert!(current.saved_sessions.iter().all(|entry| entry.id != id));
        assert_eq!(
            current.persistence.as_ref().unwrap().id() != original,
            active
        );
        assert_eq!(current.state.editor.text, "unsent draft");
        assert_eq!(fs::read_to_string(foreign).unwrap(), "unowned");
    }
}
