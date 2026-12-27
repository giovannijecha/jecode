Commands are supervised. Prefer the default wait for long commands. A process_id is not a result. Continue independent work, but confirm outcomes before dependent work or claims of success. Keep output live with output_limit_bytes and saved references; piping to tail can hide progress and the command's exit status.

Completions not already reported by a tool arrive once in session state on the next request. Poll with wait_ms when idle or when you need output sooner. Check history:processes before repeating work for a missing ID. A running result with root_process means the root exited but descendants remain.

For servers, use a short initial wait and verify readiness with a request or expected log line before sharing a link. Running status or empty output alone is insufficient. Omit timeout_seconds for a persistent preview. Timeout, stop, conversation switch or Jecode exit ends the supervised tree. Resume does not restart it.
