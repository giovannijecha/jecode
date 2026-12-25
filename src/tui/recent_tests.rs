use super::delete_tests::{app, confirm, seed};
use crate::test_support::Directory;

#[test]
fn saved_conversations_are_offered_only_on_resume() {
    let home = Directory::new();
    let directory = Directory::new();
    for title in ["One", "Two", "Three", "Four"] {
        seed(&mut app(&home, &directory), title);
    }
    let mut fresh = app(&home, &directory);
    assert!(fresh.saved_sessions.is_empty());
    assert!(fresh.state.notice.is_none());
    assert!(fresh.state.selector.is_none());
    fresh.dispatch("/resume".into()).unwrap();
    assert_eq!(fresh.saved_sessions.len(), 4);
    let id = fresh.saved_sessions[0].id.clone();
    confirm(&mut fresh, &id);
    fresh.finish_delete(true).unwrap();
    assert_eq!(fresh.saved_sessions.len(), 3);
    assert!(fresh.saved_sessions.iter().all(|session| session.id != id));
}
