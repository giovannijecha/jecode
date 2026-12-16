use super::Area;
use crate::disk::owned;

/// A fully inspected, owned session area ready for one deletion attempt.
pub(crate) struct Removal(owned::Removal);

impl Removal {
    pub(crate) fn contents(&self) -> Result<(usize, usize, u64), String> {
        self.0.contents()
    }

    pub(crate) fn references(&self) -> impl Iterator<Item = String> {
        self.0.content_files().map(|path| {
            let alias = path.to_string_lossy();
            #[cfg(windows)]
            let alias = alias.replace('\\', "/");
            format!("tmp:{alias}")
        })
    }

    pub(crate) fn clean(self) -> Result<(), String> {
        self.0.clean()
    }

    pub(crate) fn remove(self) -> Result<(usize, usize), String> {
        let removed = self.0.remove()?;
        Ok((removed.files, removed.directories))
    }
}

impl Area {
    /// Inspect an existing area without creating a missing one. The marker and
    /// root are included in the removal count and ordered after their contents.
    pub(crate) fn prepare_removal(&self) -> Result<Option<Removal>, String> {
        Ok(self
            .owned_directory(self.path.clone())
            .prepare_removal()?
            .map(Removal))
    }
}
