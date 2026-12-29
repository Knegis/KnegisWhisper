//! Windows may synthesize a bitmap handle and palette from a DIB. Never
//! serialize those handles. Retain the actual data while the clipboard is open.
//! https://learn.microsoft.com/windows/win32/dataxchg/clipboard-formats
use super::{clipboard_error, ClipboardSnapshot, PlatformError};
use clipboard_win::{formats::*, raw};

const MAX_SNAPSHOT: usize = 256 * 1024 * 1024;

fn unsupported() -> PlatformError {
    PlatformError::PreserveClipboard
}

fn registered(id: u32) -> Option<String> {
    (id >= 0xc000).then(|| raw::format_name_big(id)).flatten()
}

/// Select only memory-backed formats. Reject partial snapshots, including
/// mixed file drops. Registered formats may carry application-specific state.
fn image_formats(formats: &[(u32, Option<String>)]) -> Result<Option<Vec<u32>>, PlatformError> {
    let dib = formats
        .iter()
        .any(|(id, _)| matches!(*id, CF_DIB | CF_DIBV5));
    let png = formats
        .iter()
        .any(|(_, name)| matches!(name.as_deref(), Some("PNG" | "image/png")));
    if !dib && formats.iter().any(|(id, _)| *id == CF_BITMAP) {
        return Err(unsupported());
    }
    if !dib && !png {
        return Ok(None);
    }
    let mut ids = Vec::new();
    for (id, name) in formats {
        match *id {
            CF_BITMAP | CF_PALETTE if dib => continue,
            CF_DIB | CF_DIBV5 | CF_UNICODETEXT | CF_LOCALE | CF_TEXT | CF_OEMTEXT => (),
            _ if matches!(
                name.as_deref(),
                Some(
                    "PNG"
                        | "image/png"
                        | "HTML Format"
                        | "Rich Text Format"
                        | "ExcludeClipboardContentFromMonitorProcessing"
                        | "CanIncludeInClipboardHistory"
                        | "CanUploadToCloudClipboard"
                )
            ) => {}
            _ => return Err(unsupported()),
        }
        ids.push(*id);
    }
    Ok(Some(ids))
}

pub(super) fn snapshot() -> Result<Option<ClipboardSnapshot>, PlatformError> {
    let formats = raw::EnumFormats::new()
        .map(|id| (id, registered(id)))
        .collect::<Vec<_>>();
    if raw::count_formats() != Some(formats.len()) {
        return Err(PlatformError::Clipboard(
            "The clipboard changed while it was inspected.".into(),
        ));
    }
    let Some(ids) = image_formats(&formats)? else {
        return Ok(None);
    };
    let mut blocks = Vec::new();
    let mut remaining = MAX_SNAPSHOT;
    for id in ids {
        let size = raw::size(id).ok_or_else(unsupported)?.get();
        remaining = remaining.checked_sub(size).ok_or_else(unsupported)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size).map_err(|_| unsupported())?;
        bytes.resize(size, 0);
        if raw::get(id, &mut bytes).map_err(|_| unsupported())? != size {
            return Err(unsupported());
        }
        blocks.push((id, bytes));
    }
    Ok(Some(ClipboardSnapshot::Screenshot(blocks)))
}

pub(super) fn restore(blocks: &[(u32, Vec<u8>)]) -> Result<(), PlatformError> {
    let exclusion = raw::register_format("ExcludeClipboardContentFromMonitorProcessing")
        .ok_or_else(|| {
            PlatformError::Clipboard("Couldn't protect the original screenshot.".into())
        })?;
    raw::empty().map_err(clipboard_error)?;
    // Attempt every block even if one fails. A failed auxiliary format
    // should not prevent restoring the image.
    let mut result = raw::set_without_clear(exclusion.get(), &0u32.to_ne_bytes());
    for (id, bytes) in blocks {
        if *id != exclusion.get() {
            result = result.and(raw::set_without_clear(*id, bytes));
        }
    }
    result.map_err(clipboard_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_handles_are_recreated_from_memory_formats() {
        let formats = [
            (CF_BITMAP, None),
            (CF_DIB, None),
            (CF_PALETTE, None),
            (CF_DIBV5, None),
            (0xc001, Some("PNG".to_owned())),
            (CF_UNICODETEXT, None),
        ];
        assert_eq!(
            image_formats(&formats).ok().flatten(),
            Some(vec![CF_DIB, CF_DIBV5, 0xc001, CF_UNICODETEXT])
        );
        assert!(image_formats(&[(CF_BITMAP, None)]).is_err());
        assert!(image_formats(&[(CF_DIB, None), (CF_HDROP, None)]).is_err());
        assert!(image_formats(&[(CF_DIB, None), (0xc002, Some("opaque".into()))]).is_err());
        assert!(matches!(image_formats(&[(CF_UNICODETEXT, None)]), Ok(None)));
    }
}
