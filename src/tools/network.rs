use super::Tools;
use crate::{cancel::Cancellation, json::Value};

impl Tools {
    pub(super) fn browser(
        &self,
        arguments: &Value,
        cancellation: &Cancellation,
    ) -> Result<Value, String> {
        let mut result = self.browsers.execute(
            self.temporary()?,
            self.browser_profiles.as_deref(),
            arguments,
            cancellation,
        )?;
        if let Some(pool) = self.attachments.as_ref()
            && let Some(path) = result
                .get("screenshot_path")
                .and_then(Value::as_str)
                .map(str::to_owned)
        {
            let arguments = Value::object([("path", Value::string(path))]);
            let (root, arguments) = self.file_arguments(&arguments, false)?;
            let attachment = super::attachment::read_file(
                Some(pool),
                &root,
                &arguments,
                cancellation,
                &self.outputs.redactor(),
            )?;
            if let (Value::Object(result), Value::Object(attachment)) = (&mut result, attachment) {
                result.extend(attachment);
            }
        }
        Ok(result)
    }
}
