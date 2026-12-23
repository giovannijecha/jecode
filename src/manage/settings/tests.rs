use super::*;
use crate::test_support::Directory;
use std::fs;

#[test]
fn unsupported_keys_fail_before_loading_settings() {
    let directory = Directory::new();
    let context = Context::at(directory.path());
    fs::write(context.store.path(), "invalid JSON").unwrap();
    assert!(matches!(get(&context, "routing"), Err(Failure::Usage(_))));
    assert!(matches!(
        set(&context, "routing", "auto", None),
        Err(Failure::Usage(_))
    ));
    assert_eq!(
        fs::read_to_string(context.store.path()).unwrap(),
        "invalid JSON"
    );
}
