//! Minimal C ABI for the future Rime translator/filter bridge.
//!
//! The bridge intentionally exposes only decoded candidate records as UTF-8 TSV:
//! `text\thint\tconsumed\tpredicted\n`.
//! All lifecycle and candidate semantics stay in the Rust core.

use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::ptr;

use crate::core::{Decoder, DecoderConfig};

#[repr(C)]
pub struct CoxhupSession {
    decoder: Decoder,
}

/// Open a decoder session from a data directory.
///
/// Expected files in `data_dir`: `base_table.tsv`, `char_freq.tsv`,
/// `word_lexicon.tsv`; optional `prefix_tree.bin` and `user_memory.tsv`.
/// `user_memory_path` may be null, in which case `data_dir/user_memory.tsv`
/// is used.
#[no_mangle]
pub extern "C" fn coxhup_open(
    data_dir: *const c_char,
    user_memory_path: *const c_char,
) -> *mut CoxhupSession {
    if data_dir.is_null() {
        return ptr::null_mut();
    }
    let Ok(data_dir) = (unsafe { CStr::from_ptr(data_dir) }).to_str() else {
        return ptr::null_mut();
    };
    let data_dir = PathBuf::from(data_dir);
    let tree_path = data_dir.join("prefix_tree.bin");
    let tree = if tree_path.exists() {
        Some(tree_path.as_path())
    } else {
        None
    };
    let user_path = if user_memory_path.is_null() {
        data_dir.join("user_memory.tsv")
    } else {
        let Ok(path) = (unsafe { CStr::from_ptr(user_memory_path) }).to_str() else {
            return ptr::null_mut();
        };
        PathBuf::from(path)
    };
    match Decoder::load_with_index(
        &data_dir.join("base_table.tsv"),
        &data_dir.join("char_freq.tsv"),
        &data_dir.join("word_lexicon.tsv"),
        tree,
        Some(user_path.as_path()),
        DecoderConfig::default(),
    ) {
        Ok(decoder) => Box::into_raw(Box::new(CoxhupSession { decoder })),
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn coxhup_close(session: *mut CoxhupSession) {
    if !session.is_null() {
        unsafe {
            drop(Box::from_raw(session));
        }
    }
}

/// Query candidates for `input` at byte `caret`. Returns a newly allocated
/// UTF-8 TSV string, or null on invalid arguments. Free with
/// `coxhup_free_string`.
#[no_mangle]
pub extern "C" fn coxhup_query(
    session: *mut CoxhupSession,
    input: *const c_char,
    caret: usize,
) -> *mut c_char {
    if session.is_null() || input.is_null() {
        return ptr::null_mut();
    }
    let Ok(input) = (unsafe { CStr::from_ptr(input) }).to_str() else {
        return ptr::null_mut();
    };
    let session = unsafe { &*session };
    let mut out = String::new();
    for candidate in session.decoder.query_at(input, caret) {
        // Candidate text is data from the lexicon/user layer; tab/newline would
        // corrupt the TSV bridge, so skip such malformed entries.
        if candidate
            .text
            .bytes()
            .any(|b| b == b'\t' || b == b'\n' || b == b'\r')
        {
            continue;
        }
        out.push_str(&candidate.text);
        out.push('\t');
        if let Some(hint) = candidate.hint.as_deref() {
            out.push_str(hint);
        }
        out.push('\t');
        out.push_str(&candidate.consumed.to_string());
        out.push('\t');
        if let Some(predicted) = candidate.predicted.as_deref() {
            out.push_str(predicted);
        }
        out.push('\n');
    }
    match CString::new(out) {
        Ok(value) => value.into_raw(),
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn coxhup_free_string(value: *mut c_char) {
    if !value.is_null() {
        unsafe {
            drop(CString::from_raw(value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SERIAL: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn ffi_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "coxhup-ffi-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("base_table.tsv"), "比\tbi\tbb\t1\n如\tru\tnk\t1\n").unwrap();
        fs::write(dir.join("char_freq.tsv"), "比\t100\n如\t50\n").unwrap();
        fs::write(dir.join("word_lexicon.tsv"), "比如\tbi ru\t100\n").unwrap();

        let dir_c = CString::new(dir.to_string_lossy().as_ref()).unwrap();
        let session = coxhup_open(dir_c.as_ptr(), ptr::null());
        assert!(!session.is_null());
        let query = CString::new("bi").unwrap();
        let result = coxhup_query(session, query.as_ptr(), 2);
        assert!(!result.is_null());
        let text = unsafe { CStr::from_ptr(result) }
            .to_str()
            .unwrap()
            .to_string();
        assert!(text.contains("比\t"), "ffi output: {text:?}");
        coxhup_free_string(result);
        coxhup_close(session);
        let _ = fs::remove_dir_all(&dir);
    }
}
