use super::*;
use crate::test_support::Directory;

/// A session folder laid out as the store does: home/sessions/BUCKET/ID.
fn session(home: &Directory) -> PathBuf {
    let session = home
        .path()
        .join("sessions")
        .join("0".repeat(32))
        .join("123-45-6");
    fs::create_dir_all(&session).unwrap();
    session
}

#[test]
fn only_a_record_held_by_a_guardian_is_live_or_kept() {
    let home = Directory::new();
    let session = session(&home);
    let record = record(&session.join("tmp"), std::ffi::OsStr::new("/bin/app")).unwrap();
    assert!(live(&record).unwrap().is_none(), "no guardian holds it yet");
    // Stands in for the native guardian's lock.
    let guardian = File::open(&record).unwrap();
    guardian.lock().unwrap();
    // Windows forbids reading a range another handle locks exclusively; the
    // real guardian locks only past the data, which this fixture cannot.
    #[cfg(unix)]
    {
        let launches = running(Some(&session)).unwrap();
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].command, "Persistent · app");
    }
    discard(&record);
    assert!(record.exists(), "a running guardian's record was discarded");
    drop(guardian);
    assert!(running(Some(&session)).unwrap().is_empty());
    discard(&record);
    assert!(!record.exists());
}

#[test]
fn a_damaged_ended_record_does_not_block_listing() {
    let home = Directory::new();
    let session = session(&home);
    let record = session.join("persistent-1-2-3");
    fs::write(&record, "").unwrap();
    assert!(Launch::open(&record).is_err());
    assert!(live(&record).unwrap().is_none());
    assert!(running(Some(&session)).unwrap().is_empty());
}
