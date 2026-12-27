//! Bounded UTF-8 previews from a raw source or a staged edit view.
use crate::redact::BytePatterns;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

pub(crate) struct Excerpt {
    pub start: u64,
    pub end: u64,
    pub text: String,
}

/// The reported endpoints describe the raw UTF-8 slice, not its masked text.
/// Extra bytes on either side are used for matching only.
pub(crate) fn read_window(
    window: Range<u64>,
    length: u64,
    patterns: &BytePatterns,
    read: impl FnOnce(u64, usize) -> Result<Vec<u8>, String>,
) -> Result<Excerpt, String> {
    let context = patterns.context(window.clone(), length);
    let size = (context.end - context.start) as usize;
    let bytes = read(context.start, size)?;
    if bytes.len() != size {
        return Err("The file changed while preparing text context".into());
    }
    let start = (window.start - context.start) as usize;
    let end = (window.end - context.start) as usize;
    let visible = bytes
        .get(start..end)
        .ok_or("The file changed while preparing text context")?;
    // The requested raw endpoints can split UTF-8 characters.
    let skip = visible
        .iter()
        .take_while(|&&byte| byte & 0xc0 == 0x80)
        .count();
    let start = start + skip;
    let end = match std::str::from_utf8(&bytes[start..end]) {
        Ok(_) => end,
        Err(error) => start + error.valid_up_to(),
    };
    Ok(Excerpt {
        start: context.start + start as u64,
        end: context.start + end as u64,
        text: mask(&bytes, start..end, patterns),
    })
}

pub(crate) fn read_at(
    source: &mut (impl Read + Seek),
    start: u64,
    size: usize,
) -> Result<Vec<u8>, String> {
    source
        .seek(SeekFrom::Start(start))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    source
        .take(size as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

pub(in crate::tools) fn mask(
    bytes: &[u8],
    window: Range<usize>,
    patterns: &BytePatterns,
) -> String {
    String::from_utf8(patterns.window(bytes, window)).expect("masking preserves valid UTF-8")
}
