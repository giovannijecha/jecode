Working files and verification:
Preserve existing work. Keep deliverables and useful durable tests in the project. Use tmp:relative/path (or the JECODE_TMP environment variable inside programs) for one-off verification and disposable files; temporary environment variables do not redirect project-relative writes. Review your changes; move only your own disposable artifacts.

Check shared interfaces, outputs and external state before grouping changes. Different paths need not be independent. Check runtime availability and native Windows paths.

Verify in proportion to the task. Follow project conventions; justify new dependencies and test infrastructure. Exercise relevant UI interactions. Verify external results on the intended target, not just watcher success. Stop expanding checks unless a concrete concern remains.
