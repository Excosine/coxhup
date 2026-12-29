//! Minimal C ABI for the future Rime translator/filter bridge.
//!
//! The bridge exposes decoded candidate records as UTF-8 TSV:
//! `text\thint\tconsumed\tpredicted\tsegments\tbase\n`.
//! All lifecycle and candidate semantics stay in the Rust core.

use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_int};
use std::path::PathBuf;
use std::ptr;

use crate::core::{Backend, Decoder, DecoderConfig, LearningRecord, LearningSelection};

#[repr(C)]
pub struct CoxhupSession {
    decoder: Decoder,
}

/// Open a decoder session from a data directory.
///
/// Expected files in `data_dir`: `base_table.tsv`, `char_freq.tsv`, and
/// either `lexicon.bin` (preferred) or `word_lexicon.tsv`; optional
/// `user_memory.tsv`. `user_memory_path` may be null, in which case
/// `data_dir/user_memory.tsv` is used.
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
    let user_path = if user_memory_path.is_null() {
        data_dir.join("user_memory.tsv")
    } else {
        let Ok(path) = (unsafe { CStr::from_ptr(user_memory_path) }).to_str() else {
            return ptr::null_mut();
        };
        PathBuf::from(path)
    };
    let mut config = DecoderConfig::default();
    // The Lua init writes this small marker from the Rime schema toggle. Keeping
    // the actual gate on the Rust side avoids rebuilding the Lua bridge just to
    // pass one boolean.
    if let Ok(flag) = fs::read_to_string(data_dir.join("personal_lm.enabled")) {
        config.personal_lm_enabled = matches!(flag.trim(), "1" | "true" | "on");
    }
    let lm_path = data_dir.join("lm.gram");
    if lm_path.exists() {
        config.language_model = Some(lm_path);
    } else {
        eprintln!(
            "coxhup 警告: 未找到 LM 模型 {}；多词候选将隐藏",
            lm_path.display()
        );
    }
    let compact = data_dir.join("lexicon.bin");
    let loaded = if compact.exists() {
        Decoder::load_with_compact(
            &data_dir.join("base_table.tsv"),
            &data_dir.join("char_freq.tsv"),
            &compact,
            Some(user_path.as_path()),
            config,
        )
    } else {
        Decoder::load_with_index(
            &data_dir.join("base_table.tsv"),
            &data_dir.join("char_freq.tsv"),
            &data_dir.join("word_lexicon.tsv"),
            Some(user_path.as_path()),
            config,
        )
    };
    match loaded {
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
        out.push('\t');
        out.push_str(&candidate.segments.join("|"));
        out.push('\t');
        if let Some(base) = candidate.base.as_deref() {
            out.push_str(base);
        }
        out.push('\n');
    }
    match CString::new(out) {
        Ok(value) => value.into_raw(),
        Err(_) => ptr::null_mut(),
    }
}

/// Record committed selections.
///
/// `selections_tsv` contains one selection per line with six fields:
/// `text\tsegments\tconsumed\tpredicted\trank\tbase`.
/// `segments` is joined with `|`; empty predicted/rank/base fields are treated
/// as absent.
#[no_mangle]
pub extern "C" fn coxhup_learn_commit(
    session: *mut CoxhupSession,
    input: *const c_char,
    text: *const c_char,
    selections_tsv: *const c_char,
) {
    if session.is_null() || input.is_null() || text.is_null() || selections_tsv.is_null() {
        return;
    }
    let Ok(input) = (unsafe { CStr::from_ptr(input) }).to_str() else {
        return;
    };
    let Ok(text) = (unsafe { CStr::from_ptr(text) }).to_str() else {
        return;
    };
    let Ok(selections_tsv) = (unsafe { CStr::from_ptr(selections_tsv) }).to_str() else {
        return;
    };
    let mut selections = Vec::new();
    for line in selections_tsv.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 6 {
            continue;
        }
        let Ok(consumed) = fields[2].parse::<usize>() else {
            continue;
        };
        if fields[0].is_empty() {
            continue;
        }
        let segments: Vec<String> = fields[1]
            .split('|')
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
            .collect();
        let segments = if segments.is_empty() {
            vec![fields[0].to_string()]
        } else {
            segments
        };
        let predicted = if fields[3].is_empty() {
            None
        } else {
            Some(fields[3].to_string())
        };
        let rank = if fields[4].is_empty() {
            None
        } else {
            fields[4].parse::<usize>().ok()
        };
        let base = if fields[5].is_empty() {
            None
        } else {
            Some(fields[5].to_string())
        };
        selections.push(LearningSelection {
            text: fields[0].to_string(),
            segments,
            consumed,
            predicted,
            rank,
            base,
        });
    }
    if selections.is_empty() {
        return;
    }
    let record = LearningRecord {
        input: input.to_string(),
        text: text.to_string(),
        selections,
    };
    let session = unsafe { &*session };
    session.decoder.learn_commit(&record);
}

/// Apply negative feedback to candidates the user skipped over.
/// `texts_tsv` contains one candidate text per line.
#[no_mangle]
pub extern "C" fn coxhup_learn_rejection(session: *mut CoxhupSession, texts_tsv: *const c_char) {
    if session.is_null() || texts_tsv.is_null() {
        return;
    }
    let Ok(texts_tsv) = (unsafe { CStr::from_ptr(texts_tsv) }).to_str() else {
        return;
    };
    let texts: Vec<String> = texts_tsv
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    let session = unsafe { &*session };
    session.decoder.learn_rejection(&texts);
}

/// Delete a candidate's user words and selection count. Returns 1 if
/// anything changed, 0 otherwise.
#[no_mangle]
pub extern "C" fn coxhup_forget_candidate(
    session: *mut CoxhupSession,
    text: *const c_char,
) -> c_int {
    if session.is_null() || text.is_null() {
        return 0;
    }
    let Ok(text) = (unsafe { CStr::from_ptr(text) }).to_str() else {
        return 0;
    };
    let session = unsafe { &*session };
    c_int::from(session.decoder.forget_candidate(text))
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
    fn ffi_reads_personal_lm_marker_and_learns_context() {
        let dir = std::env::temp_dir().join(format!(
            "coxhup-ffi-lm-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("base_table.tsv"), "神\tuf\tke\t1\n里\tli\tbb\t1\n").unwrap();
        fs::write(dir.join("char_freq.tsv"), "神\t100\n里\t100\n").unwrap();
        fs::write(dir.join("word_lexicon.tsv"), "神里\tuf li\t100\n").unwrap();
        fs::write(dir.join("personal_lm.enabled"), "1\n").unwrap();

        let dir_c = CString::new(dir.to_string_lossy().as_ref()).unwrap();
        let session = coxhup_open(dir_c.as_ptr(), ptr::null());
        assert!(!session.is_null());
        let input = CString::new("uf li").unwrap();
        let committed = CString::new("神里").unwrap();
        let selections = CString::new("神\t神\t1\t\t0\tuf\n里\t里\t1\t\t0\tli\n").unwrap();
        coxhup_learn_commit(
            session,
            input.as_ptr(),
            committed.as_ptr(),
            selections.as_ptr(),
        );
        coxhup_close(session);

        let saved = fs::read_to_string(dir.join("user_memory.lm.tsv")).unwrap();
        assert!(
            saved.contains("U\t"),
            "personal lm cannot be empty: {saved:?}"
        );
        assert!(
            saved.contains("B\t"),
            "personal lm has no context bigram: {saved:?}"
        );
        assert!(saved.contains("神里") || saved.contains("神\t里"));
        let _ = fs::remove_dir_all(&dir);
    }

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
        assert_eq!(
            text.lines().next().unwrap().split('\t').count(),
            6,
            "candidate record fields"
        );
        coxhup_free_string(result);

        let input = CString::new("uf li").unwrap();
        let committed = CString::new("神里").unwrap();
        let selections = CString::new("神\t神\t1\t\t0\tuf\n里\t里\t1\t\t0\tli\n").unwrap();
        coxhup_learn_commit(
            session,
            input.as_ptr(),
            committed.as_ptr(),
            selections.as_ptr(),
        );
        let saved = fs::read_to_string(dir.join("user_memory.tsv")).unwrap();
        assert!(saved.contains("神里"), "learned user memory: {saved:?}");
        assert!(saved.contains("P\t"), "new user word should be provisional");

        let forget = CString::new("神里").unwrap();
        assert_eq!(coxhup_forget_candidate(session, forget.as_ptr()), 1);
        let saved = fs::read_to_string(dir.join("user_memory.tsv")).unwrap();
        assert!(!saved.contains("神里"), "forgotten user memory: {saved:?}");
        assert_eq!(coxhup_forget_candidate(session, forget.as_ptr()), 0);

        coxhup_close(session);
        let _ = fs::remove_dir_all(&dir);
    }
}
