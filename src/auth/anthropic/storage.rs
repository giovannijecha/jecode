use crate::auth::openai::native;
pub(super) use crate::auth::storage_io::now;
use crate::auth::storage_io::{self, ReadError, hex};
use crate::cancel::Cancellation;
use crate::json::Value;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

const LIMIT: usize = 32 * 1024;
const LABEL: &str = "Claude account";

#[derive(Clone)]
pub(super) struct Record {
    pub id: String,
    pub label: String,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
    pub scopes: String,
}

impl Record {
    pub fn enabled(&self) -> bool {
        !self.access_token.is_empty()
            && !self.refresh_token.is_empty()
            && self
                .scopes
                .split_whitespace()
                .any(|scope| scope == "user:inference")
    }

    pub fn clear(&mut self) {
        self.access_token.clear();
        self.refresh_token.clear();
        self.expires_at = 0;
    }

    fn value(&self) -> Value {
        Value::object([
            ("format", Value::string("jecode-anthropic-account-v1")),
            ("id", Value::string(&self.id)),
            ("label", Value::string(&self.label)),
            ("access_token", Value::string(&self.access_token)),
            ("refresh_token", Value::string(&self.refresh_token)),
            ("expires_at", Value::number(self.expires_at)),
            ("scopes", Value::string(&self.scopes)),
        ])
    }

    fn parse(value: &Value) -> Result<Self, String> {
        let field = |name: &str| -> Result<String, String> {
            value
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid Claude account field {name}"))
        };
        if field("format")? != "jecode-anthropic-account-v1" {
            return Err("Unknown Claude account format".into());
        }
        let expires_at = match value.get("expires_at") {
            Some(Value::Number(raw)) => raw.parse().map_err(|_| "Invalid Claude token expiry")?,
            _ => return Err("Invalid Claude token expiry".into()),
        };
        let record = Self {
            id: field("id")?,
            label: field("label")?,
            access_token: field("access_token")?,
            refresh_token: field("refresh_token")?,
            expires_at,
            scopes: field("scopes")?,
        };
        if record.id.is_empty() || record.id.len() > 256 || record.label.len() > 1024 {
            return Err("Invalid Claude account identity".into());
        }
        Ok(record)
    }
}

pub(super) struct Files {
    directory: PathBuf,
}

impl Files {
    pub fn new(home: &Path) -> Self {
        Self {
            directory: home.join("accounts").join("anthropic"),
        }
    }

    fn ensure(&self) -> Result<(), String> {
        storage_io::ensure_dir(&self.directory, LABEL)
    }

    pub fn lock(&self, cancel: &Cancellation) -> Result<File, String> {
        storage_io::lock_dir(&self.directory, LABEL, cancel)
    }

    fn record_path(&self, id: &str) -> Result<PathBuf, String> {
        let digest = native::sha256(id.as_bytes(), &Cancellation::default())?;
        Ok(self
            .directory
            .join(format!("account-{}.json", hex(&digest))))
    }

    pub fn save_record(&self, record: &Record) -> Result<(), String> {
        self.atomic(&self.record_path(&record.id)?, &record.value())
    }

    pub fn record(&self, id: &str) -> Result<Record, String> {
        let path = self.record_path(id)?;
        let value =
            storage_io::read_json(&path, LIMIT, LABEL)?.ok_or("Claude account is not saved")?;
        let record = Record::parse(&value)?;
        if record.id != id {
            return Err("Claude account identity mismatch".into());
        }
        Ok(record)
    }

    pub fn records(&self) -> Result<Vec<Record>, String> {
        Ok(self.scan()?.0)
    }

    pub fn secrets_report(&self) -> Result<(Vec<String>, usize), String> {
        let (_, secrets, invalid) = self.scan()?;
        Ok((secrets, invalid))
    }

    fn scan(&self) -> Result<(Vec<Record>, Vec<String>, usize), String> {
        if !self.directory.exists() {
            return Ok((vec![], vec![], 0));
        }
        self.ensure()?;
        let mut records = Vec::new();
        let mut secrets = Vec::new();
        let mut invalid = 0;
        for entry in fs::read_dir(&self.directory).map_err(|_| "Could not list Claude accounts")? {
            let entry = entry.map_err(|_| "Could not list Claude accounts")?;
            if !storage_io::is_account_record(&entry.file_name()) {
                continue;
            }
            let value = match storage_io::read_json(&entry.path(), LIMIT, LABEL) {
                Ok(Some(value)) => value,
                Ok(None) | Err(ReadError::Invalid(_)) => {
                    invalid += 1;
                    continue;
                }
                Err(ReadError::Io(error)) => return Err(error),
            };
            for name in ["access_token", "refresh_token"] {
                if let Some(secret) = value.get(name).and_then(Value::as_str) {
                    secrets.push(secret.to_owned());
                }
            }
            if let Ok(record) = Record::parse(&value) {
                if self.record_path(&record.id)? == entry.path() {
                    records.push(record);
                } else {
                    invalid += 1;
                }
            } else {
                invalid += 1;
            }
        }
        Ok((records, secrets, invalid))
    }

    pub fn active(&self) -> Result<Option<String>, String> {
        let Some(value) = storage_io::read_json(&self.directory.join("active.json"), LIMIT, LABEL)?
        else {
            return Ok(None);
        };
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or("Invalid active Claude account")?;
        Ok((!id.is_empty()).then(|| id.to_owned()))
    }

    pub fn set_active(&self, id: Option<&str>) -> Result<(), String> {
        self.atomic(
            &self.directory.join("active.json"),
            &Value::object([("id", Value::string(id.unwrap_or("")))]),
        )
    }

    fn atomic(&self, path: &Path, value: &Value) -> Result<(), String> {
        self.ensure()?;
        storage_io::atomic_write(&self.directory, path, value, LIMIT, LABEL)
    }
}
