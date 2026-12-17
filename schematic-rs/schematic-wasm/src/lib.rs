//! The planner's schematic export: `schematic-io` behind a plain C ABI, with no JS glue and no object API (the same
//! shape as the simulator's `sim-wasm/src/schematic_ops.rs`). The host writes its input into memory it got from
//! [`schematic_alloc`], calls an export, then reads the result from [`schematic_result_ptr`]/[`schematic_result_len`].
//!
//! ## `schematic_export(ptr, len, format, target_data_version, now_ms) -> len`
//! At `ptr..ptr+len`:
//! ```text
//! u32 authorLength, author (UTF-8), padded to 4 | u32 descriptionLength, description (UTF-8), padded to 4
//! the FXSE export input (`schematic-io/src/input.rs`)
//! ```
//! `format` 0 = litematic, 1 = Sponge v3 `.schem`, 2 = vanilla structure `.nbt`; `target_data_version` 0 = as is
//! (the canonical data version); `now_ms` stamps a litematic's creation time. The result is `FXSX` + `u32
//! lossesLength` + the loss JSON (padded to 4) + the file bytes, or `FXER` + a UTF-8 message.
//!
//! The module grows its linear memory while it converts and writes, and that memory never shrinks, so the host
//! instantiates it per export and drops the instance afterwards.

use std::cell::RefCell;

thread_local! {
    static RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Reserve `len` bytes for the host to write its input into.
#[unsafe(no_mangle)]
pub extern "C" fn schematic_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len.max(1));
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Release memory [`schematic_alloc`] reserved.
#[unsafe(no_mangle)]
pub extern "C" fn schematic_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    unsafe { drop(Vec::from_raw_parts(ptr, 0, len.max(1))) };
}

/// The last result's address.
#[unsafe(no_mangle)]
pub extern "C" fn schematic_result_ptr() -> *const u8 {
    RESULT.with(|r| r.borrow().as_ptr())
}

/// The last result's length.
#[unsafe(no_mangle)]
pub extern "C" fn schematic_result_len() -> usize {
    RESULT.with(|r| r.borrow().len())
}

/// The data version the export input is at and the newest one an export can target.
#[unsafe(no_mangle)]
pub extern "C" fn schematic_canonical_data_version() -> i32 {
    schematic_io::CANONICAL_DATA_VERSION
}

/// The version of the FXSE export input this module reads.
#[unsafe(no_mangle)]
pub extern "C" fn schematic_input_version() -> u32 {
    schematic_io::input::VERSION as u32
}

fn set_result(bytes: Vec<u8>) -> usize {
    RESULT.with(|r| {
        let mut r = r.borrow_mut();
        *r = bytes;
        r.len()
    })
}

fn error(message: &str) -> usize {
    let mut out = Vec::with_capacity(4 + message.len());
    out.extend_from_slice(b"FXER");
    out.extend_from_slice(message.as_bytes());
    set_result(out)
}

/// One `u32 length` + UTF-8 field of the metadata header, padded to 4; `at` moves past it.
fn header_text(input: &[u8], at: &mut usize) -> Result<String, String> {
    let start = *at;
    let len_end = start.checked_add(4).filter(|&end| end <= input.len()).ok_or("schematic_export: truncated header")?;
    let len = u32::from_le_bytes(input[start..len_end].try_into().unwrap()) as usize;
    let end = len_end.checked_add(len).filter(|&end| end <= input.len()).ok_or("schematic_export: truncated header")?;
    let text = std::str::from_utf8(&input[len_end..end]).map_err(|_| "schematic_export: header is not UTF-8")?;
    *at = end.div_ceil(4) * 4;
    Ok(text.to_owned())
}

#[unsafe(no_mangle)]
pub extern "C" fn schematic_export(ptr: *const u8, len: usize, format: u32, target_data_version: i32, now_ms: f64) -> usize {
    let input = unsafe { std::slice::from_raw_parts(ptr, len) };
    let format = match format {
        0 => schematic_io::ExportFormat::Litematic,
        1 => schematic_io::ExportFormat::Sponge,
        2 => schematic_io::ExportFormat::Structure,
        other => return error(&format!("Unsupported schematic export format: {other}")),
    };
    let mut at = 0;
    let (author, description) = match (header_text(input, &mut at), header_text(input, &mut at)) {
        (Ok(author), Ok(description)) => (author, description),
        (Err(e), _) | (_, Err(e)) => return error(&e),
    };
    if at > input.len() {
        return error("schematic_export: truncated header");
    }
    let mut schematic = match schematic_io::input::decode(&input[at..]) {
        Ok(s) => s,
        Err(e) => return error(&e),
    };
    if !author.is_empty() {
        schematic.meta.author = Some(author.as_str().into());
    }
    if !description.is_empty() {
        schematic.meta.description = Some(description.as_str().into());
    }
    match schematic_io::export(schematic, format, target_data_version, now_ms as i64) {
        Ok((file, losses)) => {
            let json = if losses.is_empty() { String::new() } else { losses.to_json() };
            let padded = json.len().div_ceil(4) * 4;
            let mut out = Vec::with_capacity(8 + padded + file.len());
            out.extend_from_slice(b"FXSX");
            out.extend_from_slice(&(json.len() as u32).to_le_bytes());
            out.extend_from_slice(json.as_bytes());
            out.resize(8 + padded, 0);
            out.extend_from_slice(&file);
            set_result(out)
        }
        Err(e) => error(&e.to_string()),
    }
}
