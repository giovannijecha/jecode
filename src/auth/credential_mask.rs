//! Registers rotated account credentials without re-reading unchanged private records.
use super::{account_redactor, accounts, refresh_account_redactor};
use crate::redact::Redactor;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

type Stamp = (PathBuf, SystemTime, u64);

pub(crate) struct AccountMask {
    home: PathBuf,
    redactor: Redactor,
    records: Mutex<Vec<Stamp>>,
}

impl AccountMask {
    pub(crate) fn new(home: &Path, status: &mut impl io::Write) -> Result<Self, String> {
        let records = stamps(home)?;
        let redactor = account_redactor(home, status)?;
        Ok(Self {
            home: home.to_path_buf(),
            redactor,
            records: Mutex::new(records),
        })
    }

    pub(crate) fn redactor(&self) -> Redactor {
        self.redactor.clone()
    }

    pub(crate) fn refresh(&self) -> Result<(), String> {
        let mut records = self.records.lock().unwrap();
        let current = stamps(&self.home)?;
        if *records != current {
            // Store the stamps from before the read so a racing renewal is
            // picked up on the next pass, even if this read saw the old file.
            refresh_account_redactor(&self.home, &self.redactor, &mut io::sink())?;
            *records = current;
        }
        Ok(())
    }
}

fn stamps(home: &Path) -> Result<Vec<Stamp>, String> {
    fn directory(path: &Path) -> io::Result<bool> {
        match crate::disk::metadata_if_present(path)? {
            None => Ok(false),
            Some(metadata) if crate::disk::ordinary_directory(&metadata) => Ok(true),
            Some(_) => Err(io::Error::other("Account path is not a regular directory")),
        }
    }
    fn list(home: &Path) -> io::Result<Vec<Stamp>> {
        let accounts_dir = home.join("accounts");
        let mut stamps = Vec::new();
        if !directory(&accounts_dir)? {
            return Ok(stamps);
        }
        for backend in accounts::BACKENDS {
            let directory_path = accounts_dir.join(backend);
            if !directory(&directory_path)? {
                continue;
            }
            for entry in fs::read_dir(directory_path)? {
                let entry = entry?;
                if !super::storage_io::is_account_record(&entry.file_name()) {
                    continue;
                }
                let path = entry.path();
                if let Some(metadata) = crate::disk::metadata_if_present(&path)? {
                    stamps.push((path, metadata.modified()?, metadata.len()));
                }
            }
        }
        stamps.sort_unstable();
        Ok(stamps)
    }
    list(home).map_err(|error| format!("Could not check for renewed account credentials: {error}"))
}
