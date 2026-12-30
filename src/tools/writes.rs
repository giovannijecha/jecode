//! Single-file write and edit routing.

use super::{Tools, files};
use crate::cancel::Cancellation;
use crate::file_change::Change;
use crate::json::Value;
use std::borrow::Cow;
use std::path::Path;

impl Tools {
    /// One file through the write or edit route. `base` is the root of a
    /// file outside the working folder.
    pub(super) fn change_file(
        &self,
        name: &str,
        arguments: &Value,
        base: Option<&Path>,
        cancellation: &Cancellation,
    ) -> Result<(Value, Option<Change>), String> {
        let (root, arguments) = match base {
            Some(base) => (
                base.to_path_buf(),
                Cow::Owned(self.absolute_arguments(arguments)?),
            ),
            None => self.file_arguments(arguments, name == "write")?,
        };
        if name == "write" {
            files::write_with_change(&root, &arguments, cancellation)
        } else {
            files::edit_with_diagnostics(&root, &arguments, cancellation, &self.outputs.redactor())
        }
    }
}
