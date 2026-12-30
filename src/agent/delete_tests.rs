use super::*;
use crate::test_support::{Directory, HttpFixture, completion};
use std::fs;

fn agent(home: &Directory, project: &Directory, endpoint: &str) -> Agent {
    let mut agent = Agent::new(
        OpenRouter::fixture(endpoint.into()),
        Tools::new(project.path()).unwrap(),
    );
    agent.enable_sessions(home.path()).unwrap();
    for (role, content) in [("user", "Old request"), ("assistant", "Old answer")] {
        agent.messages.lock().unwrap().push(Value::object([
            ("role", Value::string(role)),
            ("content", Value::string(content)),
        ]));
    }
    agent.save_session().unwrap();
    agent
}

#[test]
fn deleting_current_removes_owned_orphans_and_the_next_turn_saves_only_the_new_context() {
    let home = Directory::new();
    let project = Directory::new();
    let provider = HttpFixture::new(vec![(200, completion("New answer", vec![]))]);
    let mut current = agent(&home, &project, &provider.endpoint);
    fs::write(project.path().join("keep.txt"), "project data").unwrap();
    fs::write(project.path().join("manual-export.json"), "manual data").unwrap();
    let old = current.sessions().unwrap();
    let store = old.store();
    let id = old.id();
    let temporary = current.temporary_path();
    fs::write(temporary.join("orphan.txt"), "probe").unwrap();
    let result = current.tools.execute(
        "execute",
        &crate::test_support::execute_args(&["out:out", "err:err"]).encode(),
    );
    assert!(result.get("error").is_none());
    let reference = result
        .get("stdout")
        .and_then(|s| s.get("reference"))
        .unwrap()
        .as_str()
        .unwrap();
    assert!(reference.starts_with(&format!("output:{id}:")));
    // The output was never added to the journal; ownership still identifies it.
    assert!(store.session_directory(&id).join("outputs").exists());
    assert_eq!(temporary, store.session_directory(&id).join("tmp"));
    let (report, replaced) = current
        .delete_session(&id, "fixture/default".into(), Effort::High)
        .unwrap();
    assert!(replaced && report.files >= 6);
    assert!(!temporary.exists());
    assert!(!store.session_directory(&id).join("outputs").exists());
    // Only the inert lock stays; the deleted conversation is not listed.
    let left = fs::read_dir(store.session_directory(&id))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(left, ["session.lock"]);
    assert!(store.list().unwrap().sessions.is_empty());
    assert_eq!(
        fs::read_to_string(project.path().join("keep.txt")).unwrap(),
        "project data"
    );
    assert_eq!(
        fs::read_to_string(project.path().join("manual-export.json")).unwrap(),
        "manual data"
    );
    let next_id = current.sessions().unwrap().id();
    current.run_turn("New request", &mut |_| Ok(())).unwrap();
    let requests = provider.finish();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].body.encode().contains("Old request"));
    assert!(requests[0].body.encode().contains("New request"));
    assert_eq!(current.effort(), Effort::High);
    let listing = store.list().unwrap();
    assert_eq!(listing.sessions.len(), 1);
    assert_eq!(listing.sessions[0].id, next_id);
    assert_eq!(listing.sessions[0].preview, "New request");
    assert!(listing.sessions[0].title.is_empty());
    assert_eq!(listing.sessions[0].code, store.code_for(&next_id));
    old.flush().unwrap();
    assert_eq!(store.list().unwrap().sessions.len(), 1);
}

#[test]
fn prepared_current_turn_cannot_be_deleted() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = agent(&home, &project, "http://127.0.0.1:1/chat/completions");
    let handle = current.sessions().unwrap();
    let id = handle.id();
    current.prepare_turn("Prepared request").unwrap();
    let before = current.messages.lock().unwrap().clone();
    assert!(
        current
            .delete_session(&id, "fixture/default".into(), Effort::Default)
            .unwrap_err()
            .contains("ready")
    );
    assert_eq!(current.sessions().unwrap().id(), id);
    assert_eq!(*current.messages.lock().unwrap(), before);
    assert!(handle.active());
    assert_eq!(handle.store().list().unwrap().sessions.len(), 1);
}

#[test]
fn deleting_a_session_removes_its_attachments_without_touching_another_session() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = agent(&home, &project, "http://127.0.0.1:1/chat/completions");
    let old_pool = current.tools.attachments().unwrap().clone();
    let old_asset = old_pool.import_bytes("own.bin", &[1, 2]).unwrap();
    let marker = crate::attachments::MARKER;
    let send = |agent: &Agent, attachments: Vec<crate::attachments::Attachment>| {
        let text = marker.to_string().repeat(attachments.len());
        let prompt = crate::attachments::Prompt::new(text, attachments);
        agent.messages.lock().unwrap().push(prompt.message());
        agent.save_session().unwrap();
    };
    send(&current, vec![old_asset.clone()]);
    let old = current.sessions().unwrap().id();
    current
        .start_new("fixture/model".into(), Effort::High)
        .unwrap();
    let new_pool = current.tools.attachments().unwrap().clone();
    let new_asset = new_pool.import_bytes("next.txt", b"next").unwrap();
    send(&current, vec![new_asset.clone()]);
    let (report, replaced) = current
        .delete_session(&old, "fixture/model".into(), Effort::High)
        .unwrap();
    assert!(!replaced && report.files >= 1);
    assert!(old_pool.load(&old_asset.id).is_err());
    assert!(new_pool.load(&new_asset.id).is_ok());
}

#[test]
fn deleting_old_session_keeps_new_session_and_its_attachments() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = agent(&home, &project, "http://127.0.0.1:1/chat/completions");
    let old_pool = current.tools.attachments().unwrap().clone();
    let old_attachment = old_pool.import_bytes("old.txt", b"old").unwrap();
    let prompt = crate::attachments::Prompt::new(
        crate::attachments::MARKER.to_string(),
        vec![old_attachment.clone()],
    );
    current.messages.lock().unwrap().push(prompt.message());
    let previous = current.sessions().unwrap();
    current.save_session().unwrap();
    let old_id = previous.id();
    current
        .start_new("fixture/model".into(), Effort::High)
        .unwrap();
    let new_pool = current.tools.attachments().unwrap().clone();
    let next_attachment = new_pool.import_bytes("next.txt", b"next").unwrap();
    let next_prompt = crate::attachments::Prompt::new(
        crate::attachments::MARKER.to_string(),
        vec![next_attachment.clone()],
    );
    let next = current.sessions().unwrap();
    next.input(crate::sessions::Input {
        history: vec![next_prompt],
        ..Default::default()
    });
    current.save_session().unwrap();
    drop(previous);
    current
        .delete_session(&old_id, "fixture/model".into(), Effort::High)
        .unwrap();
    assert!(old_pool.load(&old_attachment.id).is_err());
    assert!(new_pool.load(&next_attachment.id).is_ok());
    assert_eq!(next.store().list().unwrap().sessions.len(), 1);
}

#[test]
fn attachment_rollback_requires_readable_records_and_preserves_retained_references() {
    let home = Directory::new();
    let dir = home.path().join("sessions/1-2-3");
    let pool = crate::attachments::Pool::new(dir.join("attachments"));
    let kept = pool.import_bytes("kept.txt", b"used").unwrap();
    let orphan = pool.import_bytes("unused.txt", b"unused").unwrap();
    let ids = [kept.id.clone(), orphan.id.clone()];
    let journal = dir.join("session.jsonl");
    fs::create_dir(&journal).unwrap();
    cleanup_unreferenced_attachments(&pool, Some(&dir), &ids);
    assert!(pool.load(&kept.id).is_ok() && pool.load(&orphan.id).is_ok());
    fs::remove_dir(&journal).unwrap();
    let child = dir.join("collaboration/child-home/sessions/4-5-6");
    fs::create_dir_all(&child).unwrap();
    fs::write(child.join("session.jsonl"), kept.reference()).unwrap();
    cleanup_unreferenced_attachments(&pool, Some(&dir), &ids);
    assert_eq!(pool.read_bytes(&kept.id).unwrap(), b"used");
    assert!(pool.load(&orphan.id).is_err());
}

#[test]
fn failed_deletion_preserves_draft_and_does_not_leave_a_provisional_copy() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = agent(&home, &project, "http://127.0.0.1:1/chat/completions");
    let handle = current.sessions().unwrap();
    let store = handle.store();
    let pool = store.attachments(&handle.id());
    let asset = pool.import_bytes("draft.txt", b"carry").unwrap();
    handle.input(crate::sessions::Input {
        draft: crate::sessions::Draft::from_prompt(crate::attachments::Prompt::new(
            String::new(),
            vec![asset.clone()],
        )),
        ..Default::default()
    });
    current.save_session().unwrap();
    let blocked = pool.directory().join(format!("{}.partial", asset.id));
    fs::create_dir(&blocked).unwrap();
    assert!(
        current
            .delete_session(&handle.id(), "fixture/model".into(), Effort::High)
            .is_err()
    );
    assert_eq!(current.sessions().unwrap().id(), handle.id());
    assert_eq!(pool.read_bytes(&asset.id).unwrap(), b"carry");
    assert_eq!(fs::read_dir(store.sessions_dir()).unwrap().count(), 1);

    // Now allow the copy to finish, but block deletion on a different asset.
    fs::remove_dir(&blocked).unwrap();
    let other = pool.import_bytes("other.txt", b"old").unwrap();
    fs::create_dir(pool.directory().join(format!("{}.partial", other.id))).unwrap();
    assert!(
        current
            .delete_session(&handle.id(), "fixture/model".into(), Effort::High)
            .is_err()
    );
    assert_eq!(pool.read_bytes(&asset.id).unwrap(), b"carry");
    assert_eq!(fs::read_dir(store.sessions_dir()).unwrap().count(), 1);
}

#[test]
fn deleting_current_session_keeps_attachment_in_inherited_draft() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = agent(&home, &project, "http://127.0.0.1:1/chat/completions");
    let pool = current.tools.attachments().unwrap().clone();
    let attachment = pool.import_bytes("draft.txt", b"draft").unwrap();
    let prompt = crate::attachments::Prompt::new(
        crate::attachments::MARKER.to_string(),
        vec![attachment.clone()],
    );
    current.messages.lock().unwrap().push(prompt.message());
    let handle = current.sessions().unwrap();
    handle.input(crate::sessions::Input {
        draft: crate::sessions::Draft::from_prompt(prompt),
        ..Default::default()
    });
    current.save_session().unwrap();
    let id = handle.id();
    let (_, replaced) = current
        .delete_session(&id, "fixture/model".into(), Effort::High)
        .unwrap();
    assert!(replaced);
    // The attachment moved to the replacement session's own pool and left the deleted session.
    assert!(pool.load(&attachment.id).is_err());
    let new_pool = current.tools.attachments().unwrap().clone();
    assert_eq!(
        std::fs::read(new_pool.load(&attachment.id).unwrap().path).unwrap(),
        b"draft"
    );
    assert_eq!(
        current
            .sessions()
            .unwrap()
            .snapshot()
            .input
            .draft
            .attachments[0]
            .id,
        attachment.id
    );
}

#[test]
fn start_new_transfers_draft_attachments_to_the_new_session_pool() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = agent(&home, &project, "http://127.0.0.1:1/chat/completions");
    let old_pool = current.tools.attachments().unwrap().clone();
    let attachment = old_pool.import_bytes("carry.txt", b"carried").unwrap();
    let sent = old_pool.import_bytes("sent.txt", b"historical").unwrap();
    let prompt = crate::attachments::Prompt::new(
        crate::attachments::MARKER.to_string(),
        vec![attachment.clone()],
    );
    current.sessions().unwrap().input(crate::sessions::Input {
        history: vec![crate::attachments::Prompt::new(
            String::new(),
            vec![sent.clone()],
        )],
        draft: crate::sessions::Draft::from_prompt(prompt),
        ..Default::default()
    });
    current.save_session().unwrap();
    current
        .start_new("fixture/model".into(), Effort::High)
        .unwrap();
    let new_pool = current.tools.attachments().unwrap().clone();
    assert_ne!(old_pool.directory(), new_pool.directory());
    assert!(new_pool.load(&sent.id).is_err());
    assert_eq!(old_pool.read_bytes(&sent.id).unwrap(), b"historical");
    assert_eq!(
        std::fs::read(new_pool.load(&attachment.id).unwrap().path).unwrap(),
        b"carried"
    );
}

#[test]
fn attachment_only_draft_is_saved_and_resumed_before_any_sent_request() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    current.enable_sessions(home.path()).unwrap();
    let handle = current.sessions().unwrap();
    let pool = handle.store().attachments(&handle.id());
    let attachment = pool.import_bytes("draft.txt", b"draft").unwrap();
    handle.input(crate::sessions::Input {
        draft: crate::sessions::Draft::from_prompt(crate::attachments::Prompt::new(
            crate::attachments::MARKER.to_string(),
            vec![attachment.clone()],
        )),
        ..Default::default()
    });
    handle.flush().unwrap();
    let id = handle.id();
    drop(handle);
    drop(current);
    let mut resumed = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    resumed.enable_sessions(home.path()).unwrap();
    resumed.resume(&id).unwrap();
    assert_eq!(
        resumed
            .sessions()
            .unwrap()
            .snapshot()
            .input
            .draft
            .attachments[0]
            .id,
        attachment.id
    );
    assert!(pool.load(&attachment.id).is_ok());
}

#[test]
fn text_only_draft_still_does_not_create_a_session_before_first_request() {
    let home = Directory::new();
    let project = Directory::new();
    let mut current = Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1/chat/completions".into()),
        Tools::new(project.path()).unwrap(),
    );
    current.enable_sessions(home.path()).unwrap();
    let handle = current.sessions().unwrap();
    handle.input(crate::sessions::Input {
        draft: crate::sessions::Draft::from_prompt("unsent text".into()),
        ..Default::default()
    });
    handle.flush().unwrap();
    assert!(handle.store().list().unwrap().sessions.is_empty());
}
