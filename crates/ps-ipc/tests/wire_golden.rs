//! Golden wire fixtures behind the OmniRepere GUI protocol contract (audit P1-09).
//!
//! `apps/ps-gui-native` re-implements this codec in C++/WinRT.  Two independent
//! implementations agree only while the message types, the postcard variant
//! discriminants and the frame layout stay pinned somewhere both ends read, so this
//! test pins them twice:
//!
//! * `tests/fixtures/wire/constants.txt` -- every protocol constant as the backend
//!   sees it, including the declaration-order discriminants of `Request`,
//!   `Response`, `IndexAction` and `SearchFilter` (ADR-IPC-WIRE-002).
//! * `tests/fixtures/wire/requests.txt` -- one byte-exact request frame per request
//!   the GUI sends, produced by the real `write_frame` and the real `postcard`
//!   serializer with the request id column zeroed (the client owns that field).
//!
//! `apps/ps-gui-native/tests/LogicProbe.cpp` case `protocol` drives the production
//! `SearchClient` methods against an in-process named pipe, captures the frames the
//! GUI actually writes and compares them with these files, so a one-sided protocol
//! change fails on both sides rather than at runtime against a live daemon.
//!
//! Regenerate after an approved protocol change:
//!
//! ```text
//! $env:PS_IPC_GOLDEN = "write"; cargo test -p ps-ipc --test wire_golden
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use ps_ipc::codec::{
    HEADER_LEN, MAGIC, MAX_PAYLOAD_LEN, PROTOCOL_MAJOR, PROTOCOL_MINOR, write_frame,
};
// Glob rather than a list: the catalog names the router constant of every request it
// pins, and `messages.rs` defines 98 of them.
use ps_ipc::messages::*;
use serde::Serialize;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> PathBuf {
    manifest_dir()
        .join("tests")
        .join("fixtures")
        .join("wire")
        .join(name)
}

fn regenerate() -> bool {
    std::env::var("PS_IPC_GOLDEN").is_ok_and(|mode| mode == "write")
}

/// Compare against the committed fixture, or rewrite it in regenerate mode.  The
/// committed file is what the C++ probe reads, so it ships with the repository and
/// a drift here is a broken contract on the other side of the pipe.
fn sync(path: &PathBuf, generated: &str) {
    if regenerate() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create fixture directory");
        }
        fs::write(path, generated).expect("write fixture");
        return;
    }
    let committed = fs::read_to_string(path).unwrap_or_else(|error| {
        panic!(
            "{} is missing ({error}): run PS_IPC_GOLDEN=write",
            path.display()
        )
    });
    assert_eq!(
        committed,
        generated,
        "{} drifted from the backend protocol",
        path.display()
    );
}

/// Drop line comments and literals so a brace inside doc text can never move a
/// discriminant count.
fn strip_noise(source: &str) -> String {
    let mut kept = String::with_capacity(source.len());
    for line in source.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") || trimmed.starts_with("#!") || trimmed.starts_with("#[") {
            kept.push('\n');
            continue;
        }
        let mut in_string = false;
        let mut escaped = false;
        for ch in line.chars() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
                kept.push(' ');
                continue;
            }
            if ch == '"' {
                in_string = true;
                kept.push(' ');
                continue;
            }
            if ch == '/' {
                // A `//` tail comment ends the line for brace counting purposes.
                break;
            }
            kept.push(ch);
        }
        kept.push('\n');
    }
    kept
}
/// The text between `pub enum <name> {` and its matching brace.
fn enum_body<'a>(cleaned: &'a str, enum_name: &str) -> &'a str {
    // The trailing space keeps `Request` from matching `RequestValidationError`.
    let header = format!("pub enum {enum_name} ");
    let found = cleaned
        .find(&header)
        .unwrap_or_else(|| panic!("messages.rs no longer declares {enum_name}"));
    let open = cleaned[found..]
        .find('{')
        .unwrap_or_else(|| panic!("{enum_name} has no body"))
        + found;
    let bytes = cleaned.as_bytes();
    let mut depth = 0usize;
    let mut index = open;
    while index < bytes.len() {
        match bytes[index] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &cleaned[open + 1..index];
                }
            }
            _ => {}
        }
        index += 1;
    }
    panic!("{enum_name} body is not terminated");
}

fn leading_identifier(segment: &str) -> Option<String> {
    let trimmed = segment.trim_start();
    let end = trimmed
        .find(|ch: char| !(ch.is_ascii_alphabetic() || ch == '_' || ch.is_ascii_alphanumeric()))
        .unwrap_or(trimmed.len());
    let name = &trimmed[..end];
    if name.is_empty() || name.chars().next()?.is_ascii_digit() {
        return None;
    }
    Some(name.to_string())
}

/// postcard encodes an enum variant as a varint of its declaration index, so the
/// declaration order in messages.rs IS the wire discriminant.  Reading the order
/// from the source keeps every variant covered instead of only the ones this test
/// happens to be able to construct; `variant_indices_match_postcard` below proves
/// the equivalence on the variants that are constructible here.
fn variant_order(cleaned: &str, enum_name: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut depth = 0usize;
    let mut segment = String::new();
    for ch in enum_body(cleaned, enum_name).chars() {
        match ch {
            '{' | '(' | '[' | '<' => {
                depth += 1;
                segment.push(ch);
            }
            '}' | ')' | ']' | '>' => {
                depth = depth.checked_sub(1).expect("unbalanced enum body");
                segment.push(ch);
            }
            ',' if depth == 0 => {
                if let Some(name) = leading_identifier(&segment) {
                    names.push(name);
                }
                segment.clear();
                continue;
            }
            _ => segment.push(ch),
        }
    }
    if let Some(name) = leading_identifier(&segment) {
        names.push(name);
    }
    assert!(!names.is_empty(), "{enum_name} produced no variants");
    names
}

/// `pub const NAME: u16 = 42;` map, used so the fixtures name message types
/// instead of duplicating their numbers.
fn public_u16_constants(cleaned: &str, prefix: &str) -> BTreeMap<String, u16> {
    let mut found = BTreeMap::new();
    for line in cleaned.lines() {
        let Some(rest) = line.trim_start().strip_prefix("pub const ") else {
            continue;
        };
        let Some((name, tail)) = rest.split_once(": u16 =") else {
            continue;
        };
        if !name.starts_with(prefix) {
            continue;
        }
        let value = tail
            .trim()
            .trim_end_matches(';')
            .parse::<u16>()
            .unwrap_or_else(|_| panic!("{} is not a plain u16 literal", name));
        assert!(
            found.insert(name.to_string(), value).is_none(),
            "duplicate constant {name}"
        );
    }
    found
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The varint postcard writes for an enum discriminant.
fn varint_prefix(bytes: &[u8]) -> u64 {
    let mut value = 0u64;
    let mut shift = 0u32;
    for byte in bytes {
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return value;
        }
        shift += 7;
        assert!(shift < 64, "variant varint is not bounded");
    }
    panic!("variant varint did not terminate");
}
fn insert_constant(table: &mut BTreeMap<String, String>, name: String, value: &str) {
    assert!(
        table.insert(name.clone(), value.to_string()).is_none(),
        "duplicate constant {name}"
    );
}

/// Every protocol constant exactly as the backend defines it, keyed the way the
/// C++ side names its own counterpart.
///
/// Message types and variant indices are read out of `messages.rs` instead of
/// being written down a second time: postcard encodes an enum variant as the varint
/// of its DECLARATION INDEX (ADR-IPC-WIRE-002), so the Rust declaration order IS
/// the wire contract, and the only honest way to pin it is to read it back from the
/// source the daemon is built from.  `variant_indices_match_postcard` proves the
/// equivalence for every variant this file can construct, and
/// `golden_constants_match_backend_protocol` re-reads the committed fixture, so the
/// numbers `apps/ps-gui-native/ipc/ProtocolContract.h` compiles against are checked
/// against this crate rather than against a comment.
fn protocol_constants() -> BTreeMap<String, String> {
    let source = fs::read_to_string(manifest_dir().join("src").join("messages.rs"))
        .expect("messages.rs ships with this crate");
    let cleaned = strip_noise(&source);
    let mut table: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in public_u16_constants(&cleaned, "MSG_") {
        insert_constant(&mut table, name, &value.to_string());
    }
    for (prefix, enum_name) in [
        ("REQUEST_VARIANT_", "Request"),
        ("RESPONSE_VARIANT_", "Response"),
        ("INDEX_ACTION_", "IndexAction"),
        ("INDEX_MODE_", "IndexMode"),
        ("SEARCH_FILTER_", "SearchFilter"),
    ] {
        let order = variant_order(&cleaned, enum_name);
        assert!(
            order.len() <= 512,
            "{enum_name} has an implausible variant count"
        );
        for (index, variant) in order.into_iter().enumerate() {
            insert_constant(&mut table, format!("{prefix}{variant}"), &index.to_string());
        }
    }
    for (name, value) in [
        ("MAGIC", String::from_utf8_lossy(&MAGIC).to_string()),
        ("HEADER_LEN", HEADER_LEN.to_string()),
        ("MAX_PAYLOAD_LEN", MAX_PAYLOAD_LEN.to_string()),
        ("PROTOCOL_MAJOR", PROTOCOL_MAJOR.to_string()),
        ("PROTOCOL_MINOR", PROTOCOL_MINOR.to_string()),
        ("MAX_QUERY_LEN", MAX_QUERY_LEN.to_string()),
        ("MAX_TOP_K", MAX_TOP_K.to_string()),
        ("MAX_PATH_LEN", MAX_PATH_LEN.to_string()),
        ("MAX_NOTE_BODY", MAX_NOTE_BODY.to_string()),
        ("MAX_LABEL_LEN", MAX_LABEL_LEN.to_string()),
        ("MAX_URL_LEN", MAX_URL_LEN.to_string()),
        ("MAX_ROOTS", MAX_ROOTS.to_string()),
        ("MAX_EXCLUDE_RULES", MAX_EXCLUDE_RULES.to_string()),
        ("MAX_EXTENSION_LEN", MAX_EXTENSION_LEN.to_string()),
        ("MAX_SEARCH_FILTERS", MAX_SEARCH_FILTERS.to_string()),
        (
            "MAX_SEARCH_FILTER_EXPR_NODES",
            MAX_SEARCH_FILTER_EXPR_NODES.to_string(),
        ),
        ("MAX_FILTER_KIND_LEN", MAX_FILTER_KIND_LEN.to_string()),
        ("MAX_FILE_TAG_LEN", MAX_FILE_TAG_LEN.to_string()),
        ("MAX_SMART_VIEW_LEN", MAX_SMART_VIEW_LEN.to_string()),
        (
            "MAX_TIME_NEIGHBOR_WINDOW_MS",
            MAX_TIME_NEIGHBOR_WINDOW_MS.to_string(),
        ),
        ("MAX_STREAM_FRAMES", MAX_STREAM_FRAMES.to_string()),
        ("MAX_PREVIEW_CHARS", MAX_PREVIEW_CHARS.to_string()),
        ("MAX_PREVIEW_SEGMENTS", MAX_PREVIEW_SEGMENTS.to_string()),
        (
            "MAX_PREVIEW_SECTION_LEN",
            MAX_PREVIEW_SECTION_LEN.to_string(),
        ),
        (
            "SCENES_PER_EVIDENCE_MAX",
            SCENES_PER_EVIDENCE_MAX.to_string(),
        ),
        (
            "SEARCH_HIT_DUPLICATE_SAMPLE_MAX",
            SEARCH_HIT_DUPLICATE_SAMPLE_MAX.to_string(),
        ),
    ] {
        insert_constant(&mut table, name.to_string(), &value);
    }
    table
}

fn constants_text() -> String {
    let mut out = String::from(
        "# Backend protocol truth for the OmniRepere GUI contract probe (audit P1-09).\n\
         # Regenerate: PS_IPC_GOLDEN=write cargo test -p ps-ipc --test wire_golden\n",
    );
    for (key, value) in protocol_constants() {
        out.push_str(&key);
        out.push('=');
        out.push_str(&value);
        out.push('\n');
    }
    out
}

/// One request the GUI is able to put on the pipe, together with the flat argument
/// list the C++ probe replays through the matching production `SearchClient`
/// method.  `args` is built from the same constants as `request`, so the probe
/// exercises the encoder with the values this file framed rather than with values it
/// invented; a field the table forgot to name makes the C++ encode different bytes.
struct Fixture {
    name: &'static str,
    variant: &'static str,
    message_type: u16,
    args: String,
    request: Request,
}

/// `key=value` pairs joined with `,`.  The probe splits on `,` and on the first `=`,
/// so a value containing either would silently change the request it describes.
fn arg(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (index, (key, value)) in pairs.iter().enumerate() {
        assert!(
            !value.contains(',') && !value.contains('=') && !value.contains('|'),
            "fixture argument {key} contains a separator the probe cannot parse"
        );
        if index > 0 {
            out.push(',');
        }
        out.push_str(key);
        out.push('=');
        out.push_str(value);
    }
    out
}
// Deliberately hostile argument values: CJK, a 4-byte emoji, backslashes and long
// names.  The GUI encodes UTF-16 user text into UTF-8, so an argument set that is
// pure ASCII would leave the whole conversion path unpinned on both sides.
const PATH_DOC: &str = "D:\\\u{6D4B}\u{8BD5}\\\u{5B63}\u{5EA6}\u{62A5}\u{544A}.docx";
const PATH_PHOTO: &str = "C:\\Pictures\\trip-0001.jpg";
const QUERY: &str = "\u{62A5}\u{544A}";
const NOTE_TITLE: &str = "\u{5B63}\u{5EA6}";
const NOTE_BODY: &str = "\u{91CD}\u{8981}\u{FF1A}\u{4E0B}\u{5468}\u{FF01}\u{1F642}";
const TAG: &str = "\u{4E2D}\u{6587}tag";
const ROOT_PATH: &str = "D:\\\u{6D4B}\u{8BD5}";
const ROOT_LABEL: &str = "\u{5DE5}\u{4F5C}";
const SETTING_KEY: &str = "omnirepere.ui.theme";
const SETTING_VALUE: &str = "azure";
const COLLECTION_TITLE: &str = "\u{6536}\u{85CF}";
/// The `client_version` the settings-window lifecycle probe sends.  A fixed literal
/// rather than a parameter keeps the golden frame byte-exact; the C++ driver re-reads
/// `wire::PingClientVersion` and refuses a row whose arg disagrees with it.
const PING_CLIENT_VERSION: &str = "omnirepere-gui";

const EXCLUDE_FIRST: &str = "D:\\Windows";
const EXCLUDE_SECOND: &str = "D:\\\u{6D4B}\u{8BD5}\\Cache";
const EXTENSION: &str = "pdf";
const KIND: &str = "file";
const ROOT_ID: u64 = 7;
const OBJECT_ID: u64 = 1234;
const COLLECTION_ID: i64 = 3;
const ROW_ID: i64 = 9;
const TOP_K: usize = 50;
const MTIME_START: i64 = 1_700_000_000_000;
const MTIME_END: i64 = 1_800_000_000_000;
const WINDOW_MS: i64 = 3_600_000;
// PR-2 preview fixture: a max-budget text read of the body segment of a
// document whose indexed identity still matches the row on screen.
const PREVIEW_SIZE: u64 = 524_288;
const PREVIEW_MTIME_MS: i64 = 1_728_000_000_000;
const PREVIEW_PAGE: u32 = 17;
const PREVIEW_MAX_CHARS: u32 = 8_192;
const CANCEL_TARGET: u64 = 770;
const TOKEN: [u8; 32] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 30, 31,
];

/// The filter set `search_filtered` carries, in the order
/// `apps/ps-gui-native/ipc/SearchClient.cpp:PlanSearchFilters` emits it (extensions,
/// kinds, root, window start, window end, path prefix).  The daemon treats a
/// `Vec<SearchFilter>` as an unordered AND/OR bag, but a byte-exact golden needs one
/// order, and it has to be the order the GUI actually writes.
fn fixture_filters() -> Vec<SearchFilter> {
    vec![
        SearchFilter::Extension(EXTENSION.to_string()),
        SearchFilter::Kind(KIND.to_string()),
        SearchFilter::RootId(ROOT_ID),
        SearchFilter::MTimeStart(MTIME_START),
        SearchFilter::MTimeEnd(MTIME_END),
        SearchFilter::PathPrefix(PATH_DOC.to_string()),
    ]
}

fn fixture_filter_args() -> Vec<String> {
    vec![
        format!("Extension:{EXTENSION}"),
        format!("Kind:{KIND}"),
        format!("RootId:{ROOT_ID}"),
        format!("MTimeStart:{MTIME_START}"),
        format!("MTimeEnd:{MTIME_END}"),
        format!("PathPrefix:{PATH_DOC}"),
    ]
}
/// Every request the GUI can put on the pipe.  Adding a request type to
/// `SearchClient` without adding a row here fails `drivers_cover_every_fixture`.
fn fixtures() -> Vec<Fixture> {
    let top = TOP_K.to_string();
    let root = ROOT_ID.to_string();
    let object = OBJECT_ID.to_string();
    let collection = COLLECTION_ID.to_string();
    let row = ROW_ID.to_string();
    let window = WINDOW_MS.to_string();
    let cancel = CANCEL_TARGET.to_string();
    let preview_size = PREVIEW_SIZE.to_string();
    let preview_mtime = PREVIEW_MTIME_MS.to_string();
    let preview_chars = PREVIEW_MAX_CHARS.to_string();
    let locator = format!("page:{PREVIEW_PAGE}");
    let token = hex(&TOKEN);
    let filters = fixture_filters();
    let filter_args = fixture_filter_args();
    let mut filter_pairs: Vec<(&str, &str)> = vec![
        ("query", QUERY),
        ("top_k", top.as_str()),
        ("fuzzy", "1"),
        ("semantic", "0"),
    ];
    for value in &filter_args {
        filter_pairs.push(("filter", value.as_str()));
    }
    let full_args = arg(&filter_pairs);
    let dirs_arg = format!("{EXCLUDE_FIRST};{EXCLUDE_SECOND}");
    let mut plain_pairs: Vec<(&str, &str)> = vec![("query", QUERY), ("top_k", top.as_str())];
    for value in &filter_args {
        plain_pairs.push(("filter", value.as_str()));
    }
    let plain_args = arg(&plain_pairs);
    vec![
        Fixture {
            name: "ping",
            variant: "Ping",
            message_type: MSG_PING,
            args: arg(&[("client_version", PING_CLIENT_VERSION)]),
            request: Request::Ping {
                client_version: PING_CLIENT_VERSION.to_string(),
            },
        },
        Fixture {
            name: "shutdown",
            variant: "Shutdown",
            message_type: MSG_SHUTDOWN,
            args: String::new(),
            request: Request::Shutdown,
        },
        Fixture {
            name: "list_roots",
            variant: "ListRoots",
            message_type: MSG_LIST_ROOTS,
            args: String::new(),
            request: Request::ListRoots,
        },
        Fixture {
            name: "index_status",
            variant: "IndexStatus",
            message_type: MSG_INDEX_STATUS,
            args: String::new(),
            request: Request::IndexStatus,
        },
        Fixture {
            name: "get_setting",
            variant: "GetSetting",
            message_type: MSG_GET_SETTING,
            args: arg(&[("key", SETTING_KEY)]),
            request: Request::GetSetting {
                key: SETTING_KEY.to_string(),
            },
        },
        Fixture {
            name: "put_setting",
            variant: "PutSetting",
            message_type: MSG_PUT_SETTING,
            args: arg(&[("key", SETTING_KEY), ("value", SETTING_VALUE)]),
            request: Request::PutSetting {
                key: SETTING_KEY.to_string(),
                value: SETTING_VALUE.to_string(),
            },
        },
        Fixture {
            name: "delete_setting",
            variant: "DeleteSetting",
            message_type: MSG_DELETE_SETTING,
            args: arg(&[("key", SETTING_KEY)]),
            request: Request::DeleteSetting {
                key: SETTING_KEY.to_string(),
            },
        },
        Fixture {
            name: "add_root",
            variant: "AddRoot",
            message_type: MSG_ADD_ROOT,
            args: arg(&[("root", ROOT_PATH), ("label", ROOT_LABEL)]),
            request: Request::AddRoot {
                root: ROOT_PATH.to_string(),
                label: ROOT_LABEL.to_string(),
            },
        },
        Fixture {
            name: "remove_root",
            variant: "RemoveRoot",
            message_type: MSG_REMOVE_ROOT,
            args: arg(&[("id", root.as_str())]),
            request: Request::RemoveRoot { id: 7 },
        },
        Fixture {
            name: "set_root_enabled",
            variant: "SetRoot",
            message_type: MSG_SET_ROOT,
            args: arg(&[("id", root.as_str()), ("enabled", "1")]),
            request: Request::SetRoot {
                id: 7,
                enabled: true,
            },
        },
        Fixture {
            name: "set_root_disabled",
            variant: "SetRoot",
            message_type: MSG_SET_ROOT,
            args: arg(&[("id", root.as_str()), ("enabled", "0")]),
            request: Request::SetRoot {
                id: 7,
                enabled: false,
            },
        },
        Fixture {
            name: "index_pause",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "pause")]),
            request: Request::IndexControl {
                action: IndexAction::Pause,
            },
        },
        Fixture {
            name: "index_resume",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "resume")]),
            request: Request::IndexControl {
                action: IndexAction::Resume,
            },
        },
        Fixture {
            name: "index_rescan_root",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "rescan_root"), ("root_id", root.as_str())]),
            request: Request::IndexControl {
                action: IndexAction::RescanRoot(7),
            },
        },
        Fixture {
            name: "index_reconcile_root",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "reconcile_root"), ("root_id", root.as_str())]),
            request: Request::IndexControl {
                action: IndexAction::ReconcileRoot(7),
            },
        },
        Fixture {
            name: "index_include_hidden",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "include_hidden"), ("value", "1")]),
            request: Request::IndexControl {
                action: IndexAction::SetIncludeHidden(true),
            },
        },
        Fixture {
            name: "index_exclude_dirs",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "exclude_dirs"), ("dirs", dirs_arg.as_str())]),
            request: Request::IndexControl {
                action: IndexAction::SetExcludeDirs(vec![
                    EXCLUDE_FIRST.to_string(),
                    EXCLUDE_SECOND.to_string(),
                ]),
            },
        },
        Fixture {
            name: "index_mode_quiet",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "mode"), ("mode", "quiet")]),
            request: Request::IndexControl {
                action: IndexAction::SetIndexMode(IndexMode::Quiet),
            },
        },
        Fixture {
            name: "index_mode_auto",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[("action", "mode"), ("mode", "auto")]),
            request: Request::IndexControl {
                action: IndexAction::SetIndexMode(IndexMode::Auto),
            },
        },
        Fixture {
            name: "index_analysis_lanes",
            variant: "IndexControl",
            message_type: MSG_INDEX_CONTROL,
            args: arg(&[
                ("action", "analysis_lanes"),
                ("l2", "1"),
                ("l2_clip", "0"),
                ("video_frames", "1"),
                ("video_asr_seconds", "600"),
                ("concepts", "1"),
            ]),
            request: Request::IndexControl {
                action: IndexAction::SetAnalysisLanes {
                    l2: true,
                    l2_clip: false,
                    video_frames: true,
                    video_asr_seconds: 600,
                    concepts: true,
                },
            },
        },
        Fixture {
            name: "cancel_search",
            variant: "CancelSearch",
            message_type: MSG_CANCEL_SEARCH,
            args: arg(&[("request_id", cancel.as_str())]),
            request: Request::CancelSearch {
                request_id: CANCEL_TARGET,
            },
        },
        Fixture {
            name: "capabilities",
            variant: "Capabilities",
            message_type: MSG_CAPABILITIES,
            args: String::new(),
            request: Request::Capabilities,
        },
        Fixture {
            name: "clear_preview_cache",
            variant: "ClearPreviewCache",
            message_type: MSG_CLEAR_PREVIEW_CACHE,
            args: String::new(),
            request: Request::ClearPreviewCache,
        },
        Fixture {
            name: "put_file_note",
            variant: "PutFileNote",
            message_type: MSG_PUT_FILE_NOTE,
            args: arg(&[
                ("path", PATH_DOC),
                ("title", NOTE_TITLE),
                ("body", NOTE_BODY),
            ]),
            request: Request::PutFileNote {
                path: PATH_DOC.to_string(),
                title: NOTE_TITLE.to_string(),
                body: NOTE_BODY.to_string(),
            },
        },
        Fixture {
            name: "get_file_note",
            variant: "GetFileNote",
            message_type: MSG_GET_FILE_NOTE,
            args: arg(&[("path", PATH_DOC)]),
            request: Request::GetFileNote {
                path: PATH_DOC.to_string(),
            },
        },
        Fixture {
            name: "delete_file_note",
            variant: "DeleteFileNote",
            message_type: MSG_DELETE_FILE_NOTE,
            args: arg(&[("path", PATH_DOC)]),
            request: Request::DeleteFileNote {
                path: PATH_DOC.to_string(),
            },
        },
        Fixture {
            name: "put_file_favorite",
            variant: "PutFileFavorite",
            message_type: MSG_PUT_FILE_FAVORITE,
            args: arg(&[("path", PATH_DOC), ("favorite", "1")]),
            request: Request::PutFileFavorite {
                path: PATH_DOC.to_string(),
                favorite: true,
            },
        },
        Fixture {
            name: "clear_file_favorite",
            variant: "PutFileFavorite",
            message_type: MSG_PUT_FILE_FAVORITE,
            args: arg(&[("path", PATH_DOC), ("favorite", "0")]),
            request: Request::PutFileFavorite {
                path: PATH_DOC.to_string(),
                favorite: false,
            },
        },
        Fixture {
            name: "get_file_favorite",
            variant: "GetFileFavorite",
            message_type: MSG_GET_FILE_FAVORITE,
            args: arg(&[("path", PATH_DOC)]),
            request: Request::GetFileFavorite {
                path: PATH_DOC.to_string(),
            },
        },
        Fixture {
            name: "put_file_tag",
            variant: "PutFileTag",
            message_type: MSG_PUT_FILE_TAG,
            args: arg(&[("path", PATH_DOC), ("tag", TAG)]),
            request: Request::PutFileTag {
                path: PATH_DOC.to_string(),
                tag: TAG.to_string(),
            },
        },
        Fixture {
            name: "delete_file_tag",
            variant: "DeleteFileTag",
            message_type: MSG_DELETE_FILE_TAG,
            args: arg(&[("path", PATH_DOC), ("tag", TAG)]),
            request: Request::DeleteFileTag {
                path: PATH_DOC.to_string(),
                tag: TAG.to_string(),
            },
        },
        Fixture {
            name: "get_file_tags",
            variant: "GetFileTags",
            message_type: MSG_GET_FILE_TAGS,
            args: arg(&[("path", PATH_DOC)]),
            request: Request::GetFileTags {
                path: PATH_DOC.to_string(),
            },
        },
        Fixture {
            name: "list_collections",
            variant: "ListCollections",
            message_type: MSG_LIST_COLLECTIONS,
            args: String::new(),
            request: Request::ListCollections,
        },
        Fixture {
            name: "get_file_collections",
            variant: "GetFileCollections",
            message_type: MSG_GET_FILE_COLLECTIONS,
            args: arg(&[("path", PATH_DOC)]),
            request: Request::GetFileCollections {
                path: PATH_DOC.to_string(),
            },
        },
        Fixture {
            name: "add_file_to_collection",
            variant: "AddFileToCollection",
            message_type: MSG_ADD_FILE_TO_COLLECTION,
            args: arg(&[("collection_id", collection.as_str()), ("path", PATH_DOC)]),
            request: Request::AddFileToCollection {
                collection_id: COLLECTION_ID,
                path: PATH_DOC.to_string(),
            },
        },
        Fixture {
            name: "remove_file_from_collection",
            variant: "RemoveFileFromCollection",
            message_type: MSG_REMOVE_FILE_FROM_COLLECTION,
            args: arg(&[("collection_id", collection.as_str()), ("path", PATH_DOC)]),
            request: Request::RemoveFileFromCollection {
                collection_id: COLLECTION_ID,
                path: PATH_DOC.to_string(),
            },
        },
        // The GUI has no description field for a collection: SearchClient::CreateCollection
        // sends the empty string on purpose, because an invented description would be text
        // the person then has to delete.  The golden frames the frame the GUI actually
        // writes, and the surviving zero-length prefix is what pins the third field.
        Fixture {
            name: "create_collection",
            variant: "CreateCollection",
            message_type: MSG_CREATE_COLLECTION,
            args: arg(&[("title", COLLECTION_TITLE)]),
            request: Request::CreateCollection {
                title: COLLECTION_TITLE.to_string(),
                description: String::new(),
            },
        },
        Fixture {
            name: "list_smart_collections",
            variant: "ListSmartCollections",
            message_type: MSG_LIST_SMART_COLLECTIONS,
            args: String::new(),
            request: Request::ListSmartCollections,
        },
        Fixture {
            name: "put_smart_collection",
            variant: "PutSmartCollection",
            message_type: MSG_PUT_SMART_COLLECTION,
            args: arg(&[
                ("title", NOTE_TITLE),
                ("query", QUERY),
                ("filter", "Kind:file"),
                ("view", "details"),
            ]),
            request: Request::PutSmartCollection {
                title: NOTE_TITLE.to_string(),
                query: QUERY.to_string(),
                filter: Some("Kind:file".to_string()),
                view: Some("details".to_string()),
                type_filter: None,
                builder: None,
                builder_expr: None,
            },
        },
        Fixture {
            name: "put_smart_collection_bare",
            variant: "PutSmartCollection",
            message_type: MSG_PUT_SMART_COLLECTION,
            args: arg(&[("title", NOTE_TITLE), ("query", QUERY)]),
            request: Request::PutSmartCollection {
                title: NOTE_TITLE.to_string(),
                query: QUERY.to_string(),
                filter: None,
                view: None,
                type_filter: None,
                builder: None,
                builder_expr: None,
            },
        },
        Fixture {
            name: "delete_smart_collection",
            variant: "DeleteSmartCollection",
            message_type: MSG_DELETE_SMART_COLLECTION,
            args: arg(&[("id", row.as_str())]),
            request: Request::DeleteSmartCollection { id: ROW_ID },
        },
        Fixture {
            name: "duplicates",
            variant: "Duplicates",
            message_type: MSG_DUPLICATES,
            args: arg(&[
                ("root_id", root.as_str()),
                ("object_id", object.as_str()),
                ("top_k", top.as_str()),
            ]),
            request: Request::Duplicates {
                root_id: ROOT_ID,
                object_id: OBJECT_ID,
                top_k: TOP_K,
            },
        },
        Fixture {
            name: "similar_to",
            variant: "SimilarTo",
            message_type: MSG_SIMILAR_TO,
            args: arg(&[
                ("root_id", root.as_str()),
                ("object_id", object.as_str()),
                ("top_k", top.as_str()),
            ]),
            request: Request::SimilarTo {
                root_id: ROOT_ID,
                object_id: OBJECT_ID,
                top_k: TOP_K,
            },
        },
        Fixture {
            name: "photo_similar",
            variant: "PhotoSimilar",
            message_type: MSG_PHOTO_SIMILAR,
            args: arg(&[
                ("root_id", root.as_str()),
                ("object_id", object.as_str()),
                ("top_k", top.as_str()),
            ]),
            request: Request::PhotoSimilar {
                root_id: ROOT_ID,
                object_id: OBJECT_ID,
                top_k: TOP_K,
            },
        },
        Fixture {
            name: "video_similar",
            variant: "VideoSimilar",
            message_type: MSG_VIDEO_SIMILAR,
            args: arg(&[
                ("root_id", root.as_str()),
                ("object_id", object.as_str()),
                ("top_k", top.as_str()),
            ]),
            request: Request::VideoSimilar {
                root_id: ROOT_ID,
                object_id: OBJECT_ID,
                top_k: TOP_K,
            },
        },
        Fixture {
            name: "photo_preview",
            variant: "PhotoPreview",
            message_type: MSG_PHOTO_PREVIEW,
            args: arg(&[("path", PATH_PHOTO)]),
            request: Request::PhotoPreview {
                path: PATH_PHOTO.to_string(),
            },
        },
        Fixture {
            name: "document_preview",
            variant: "DocumentPreview",
            message_type: MSG_DOCUMENT_PREVIEW,
            args: arg(&[
                ("root_id", root.as_str()),
                ("object_id", object.as_str()),
                ("path", PATH_DOC),
                ("expected_size", preview_size.as_str()),
                ("expected_mtime_ms", preview_mtime.as_str()),
                ("segment_id", ""),
                ("locator", locator.as_str()),
                ("mode", "text"),
                ("max_chars", preview_chars.as_str()),
            ]),
            request: Request::DocumentPreview {
                root_id: ROOT_ID,
                object_id: OBJECT_ID,
                path: PATH_DOC.to_string(),
                expected_size: Some(PREVIEW_SIZE),
                expected_mtime_ms: Some(PREVIEW_MTIME_MS),
                segment_id: None,
                locator: PreviewLocator::Page(PREVIEW_PAGE),
                mode: PreviewMode::TextContext,
                max_chars: PREVIEW_MAX_CHARS,
            },
        },
        Fixture {
            name: "reanalyze_object",
            variant: "ReanalyzeObject",
            message_type: MSG_REANALYZE_OBJECT,
            args: arg(&[("root_id", root.as_str()), ("object_id", object.as_str())]),
            request: Request::ReanalyzeObject {
                root_id: ROOT_ID,
                object_id: OBJECT_ID,
            },
        },
        Fixture {
            name: "content_group",
            variant: "ContentGroup",
            message_type: MSG_CONTENT_GROUP,
            args: arg(&[("token", token.as_str()), ("top_k", top.as_str())]),
            request: Request::ContentGroup {
                token: TOKEN,
                top_k: TOP_K,
            },
        },
        Fixture {
            name: "hierarchy_dirs",
            variant: "HierarchyDirs",
            message_type: MSG_HIERARCHY_DIRS,
            args: arg(&[("query", QUERY), ("top_k", top.as_str())]),
            request: Request::HierarchyDirs {
                query: QUERY.to_string(),
                top_k: TOP_K,
            },
        },
        Fixture {
            name: "model_status",
            variant: "ModelStatus",
            message_type: MSG_MODEL_STATUS,
            args: String::new(),
            request: Request::ModelStatus,
        },
        Fixture {
            name: "model_download_start",
            variant: "ModelDownloadStart",
            message_type: MSG_MODEL_DOWNLOAD_START,
            args: "ids=bge_model;bge_tokenizer,source=modelscope,mirror=".to_owned(),
            request: Request::ModelDownloadStart {
                ids: vec!["bge_model".to_owned(), "bge_tokenizer".to_owned()],
                source: DownloadSource {
                    kind: "modelscope".to_owned(),
                    mirror_template: String::new(),
                },
            },
        },
        Fixture {
            name: "model_download_cancel",
            variant: "ModelDownloadCancel",
            message_type: MSG_MODEL_DOWNLOAD_CANCEL,
            args: "ids=clip_vision;vlm_q4".to_owned(),
            request: Request::ModelDownloadCancel {
                ids: vec!["clip_vision".to_owned(), "vlm_q4".to_owned()],
            },
        },
        Fixture {
            name: "model_download_status",
            variant: "ModelDownloadStatus",
            message_type: MSG_MODEL_DOWNLOAD_STATUS,
            args: String::new(),
            request: Request::ModelDownloadStatus,
        },
        Fixture {
            name: "time_neighbors",
            variant: "TimeNeighbors",
            message_type: MSG_TIME_NEIGHBORS,
            args: arg(&[
                ("root_id", root.as_str()),
                ("object_id", object.as_str()),
                ("window_ms", window.as_str()),
                ("top_k", top.as_str()),
            ]),
            request: Request::TimeNeighbors {
                root_id: ROOT_ID,
                object_id: OBJECT_ID,
                window_ms: WINDOW_MS,
                top_k: TOP_K,
            },
        },
        Fixture {
            name: "search_filtered",
            variant: "SearchFiltered",
            message_type: MSG_SEARCH_FILTERED,
            args: plain_args.clone(),
            request: Request::SearchFiltered {
                query: QUERY.to_string(),
                top_k: TOP_K,
                filters: filters.clone(),
            },
        },
        Fixture {
            name: "stream_search_filtered",
            variant: "StreamSearchFilteredOptions",
            message_type: MSG_STREAM_SEARCH_FILTERED_OPTIONS,
            args: full_args,
            request: Request::StreamSearchFilteredOptions {
                query: QUERY.to_string(),
                top_k: TOP_K,
                filters,
                options: SearchOptions {
                    fuzzy: true,
                    semantic: false,
                },
            },
        },
    ]
}
/// `name|message_type|args|payload_hex|frame_hex`, one GUI request per line.
///
/// The bytes come from the real serializer and the real `write_frame`, so the
/// fixture is the daemon's own output rather than a hand-transcribed expectation.
/// The request id column is zeroed because the client owns that field; the probe
/// masks the same eight bytes on the frame it captures.
fn requests_text() -> String {
    let constants = protocol_constants();
    let mut out = String::from(
        "# Backend-framed request goldens for the OmniRepere GUI contract probe (P1-09).\n\
         # name|message_type|args|payload_hex|frame_hex -- request id bytes stay zero.\n\
         # Regenerate: PS_IPC_GOLDEN=write cargo test -p ps-ipc --test wire_golden\n",
    );
    for fixture in fixtures() {
        let payload = postcard::to_allocvec(&fixture.request).expect("request serializes");
        let claimed = &constants[&format!("REQUEST_VARIANT_{}", fixture.variant)];
        assert_eq!(
            varint_prefix(&payload).to_string(),
            *claimed,
            "{} payload does not carry variant {}",
            fixture.name,
            fixture.variant
        );
        assert_eq!(
            message_type_of_request(&fixture.request),
            fixture.message_type,
            "{} frame type disagrees with the daemon router",
            fixture.name
        );
        let mut frame = Vec::new();
        write_frame(&mut frame, fixture.message_type, 0, &payload).expect("frame writes");
        assert_eq!(frame.len(), HEADER_LEN + payload.len());
        out.push_str(&format!(
            "{}|{}|{}|{}|{}\n",
            fixture.name,
            fixture.message_type,
            fixture.args,
            hex(&payload),
            hex(&frame)
        ));
    }
    out
}

/// A representative `RootStatus` whose trailing hash counters differ per root,
/// so a decoder that forgets to consume them reads the next root's id as the
/// sample count and the whole `Vec<RootStatus>` desynchronises.
fn golden_root_status(
    id: i64,
    path: &str,
    hash_samples: u64,
    hash_failures: u64,
    excluded_files: u64,
) -> RootStatus {
    RootStatus {
        id,
        path: path.into(),
        enabled: true,
        needs_reconcile: false,
        indexed_files: 1_200,
        watcher_alive: true,
        permission_denied_skipped: 0,
        hash_reuses: 40,
        hash_computes: 77,
        offline: false,
        offline_since_ms: 0,
        expected_files: 2_000,
        skipped_files: 13,
        excluded_files,
        hash_samples,
        hash_failures,
    }
}

/// Byte-compatible pre-v43 RootStatus.  Kept as a test-only mirror so the
/// `index_status_v42_multi_root` fixture exercises a real v42 daemon payload;
/// a v43 decoder must stop before the new excluded-files tail.
#[derive(Serialize)]
struct LegacyRootStatusV42 {
    id: i64,
    path: String,
    enabled: bool,
    needs_reconcile: bool,
    indexed_files: u64,
    watcher_alive: bool,
    permission_denied_skipped: u64,
    hash_reuses: u64,
    hash_computes: u64,
    offline: bool,
    offline_since_ms: u64,
    expected_files: u64,
    skipped_files: u64,
    hash_samples: u64,
    hash_failures: u64,
}

/// Byte-compatible pre-v43 IndexStatus with the same trailing groups the C++
/// decoder consumes.  Only the root records differ from v43.
#[derive(Serialize)]
struct LegacyIndexStatusV42 {
    roots: Vec<LegacyRootStatusV42>,
    object_docs: u64,
    content_docs: u64,
    pending_changes: u64,
    paused: bool,
    heavy_pending: u64,
    object_generation: u64,
    content_generation: u64,
    include_hidden: bool,
    exclude_dirs: Vec<String>,
    index_mode: IndexMode,
    on_battery: Option<bool>,
    user_uninterruptible: Option<bool>,
    l2: bool,
    l2_clip: bool,
    video_frames: bool,
    video_asr_seconds: u64,
    concepts: bool,
    heavy_pending_saturated: bool,
    heavy_in_flight: u64,
    heavy_enabled: bool,
    heavy_done: u64,
    heavy_done_saturated: bool,
    census_settled: bool,
    parse_failures: u64,
    parse_failures_saturated: bool,
    extract_errors_session: u64,
    idle_only: bool,
    idle_wait: bool,
    cpu_busy_percent: Option<u8>,
    idle_probe_interval_secs: u64,
    heavy_dropped_oldest: u64,
    sample_backfill_pending_roots: u64,
    sample_backfill_roots_total: u64,
    heavy_backfill_pending_roots: u64,
    heavy_backfill_roots_total: u64,
}

fn legacy_root_status(
    id: i64,
    path: &str,
    hash_samples: u64,
    hash_failures: u64,
) -> LegacyRootStatusV42 {
    LegacyRootStatusV42 {
        id,
        path: path.into(),
        enabled: true,
        needs_reconcile: false,
        indexed_files: 1_200,
        watcher_alive: true,
        permission_denied_skipped: 0,
        hash_reuses: 40,
        hash_computes: 77,
        offline: false,
        offline_since_ms: 0,
        expected_files: 2_000,
        skipped_files: 13,
        hash_samples,
        hash_failures,
    }
}

/// `name|payload_hex`, one byte-exact MSG_INDEX_STATUS payload per line.
///
/// These are *responses*, produced by the real `postcard` serializer and the real
/// `Response::IndexInfo` model, so the C++ decoder can be driven with backend
/// bytes rather than a hand-transcribed guess.  `index_status_multi_root` is the
/// regression for the RC8 desync: two roots whose trailing hash pairs must be
/// consumed before the second root starts.
fn responses_text() -> String {
    let empty = IndexStatus::default();
    let single = IndexStatus {
        roots: vec![golden_root_status(1, "z:\\", 7, 2, 5)],
        ..IndexStatus::default()
    };
    let multi = IndexStatus {
        roots: vec![
            golden_root_status(1, "z:\\", 7, 2, 5),
            golden_root_status(2, "w:\\downloads\\complete\\", 13, 0, 3),
        ],
        ..IndexStatus::default()
    };
    let media_status = IndexStatus {
        media_tools_known: true,
        ffmpeg_available: true,
        ffprobe_available: true,
        ffmpeg_path: Some("C:\\OmniRepere\\tpa\\ffmpeg.exe".to_owned()),
        ffprobe_path: Some("C:\\OmniRepere\\tpa\\ffprobe.exe".to_owned()),
        ..IndexStatus::default()
    };
    let multi_v43 = IndexStatus {
        roots: vec![
            golden_root_status(1, "z:\\", 7, 2, 5),
            golden_root_status(2, "w:\\downloads\\complete\\", 13, 0, 3),
        ],
        ..IndexStatus::default()
    };
    let multi_v42 = LegacyIndexStatusV42 {
        roots: vec![
            legacy_root_status(1, "z:\\", 7, 2),
            legacy_root_status(2, "w:\\downloads\\complete\\", 13, 0),
        ],
        object_docs: 0,
        content_docs: 0,
        pending_changes: 0,
        paused: false,
        heavy_pending: 0,
        object_generation: 0,
        content_generation: 0,
        include_hidden: false,
        exclude_dirs: Vec::new(),
        index_mode: IndexMode::Auto,
        on_battery: None,
        user_uninterruptible: None,
        l2: false,
        l2_clip: false,
        video_frames: false,
        video_asr_seconds: 0,
        concepts: false,
        heavy_pending_saturated: false,
        heavy_in_flight: 0,
        heavy_enabled: true,
        heavy_done: 0,
        heavy_done_saturated: false,
        census_settled: false,
        parse_failures: 0,
        parse_failures_saturated: false,
        extract_errors_session: 0,
        idle_only: false,
        idle_wait: false,
        cpu_busy_percent: None,
        idle_probe_interval_secs: 300,
        heavy_dropped_oldest: 0,
        sample_backfill_pending_roots: 0,
        sample_backfill_roots_total: 0,
        heavy_backfill_pending_roots: 0,
        heavy_backfill_roots_total: 0,
    };
    let mut out = String::from(
        "# Backend MSG_INDEX_STATUS payload goldens for the GUI contract probe.\n\
         # name|payload_hex\n\
         # Regenerate: PS_IPC_GOLDEN=write cargo test -p ps-ipc --test wire_golden\n",
    );
    for (name, status) in [
        ("index_status_empty", empty),
        ("index_status_single_root", single),
        ("index_status_multi_root", multi),
        ("index_status_media_tools", media_status),
    ] {
        let payload = postcard::to_allocvec(&Response::IndexInfo { status })
            .expect("index status response serializes");
        out.push_str(&format!("{name}|{}\n", hex(&payload)));
    }
    // A v43 daemon ends the payload before the media-tool tail.  Serialize a
    // real v44 status, then prove the suffix is exactly the five default media
    // fields before cutting them off.  The result is byte-identical to what a
    // v43 daemon wrote: every preceding field is unchanged by v44.
    let mut v43_payload = postcard::to_allocvec(&Response::IndexInfo { status: multi_v43 })
        .expect("v43 index response serializes");
    let media_tail = postcard::to_allocvec(&(
        false,
        false,
        false,
        Option::<String>::None,
        Option::<String>::None,
    ))
    .expect("default media tail serializes");
    assert!(v43_payload.ends_with(&media_tail));
    v43_payload.truncate(v43_payload.len() - media_tail.len());
    out.push_str(&format!(
        "index_status_v43_multi_root|{}\n",
        hex(&v43_payload)
    ));
    // A v42 daemon has no excluded-files field.  Reuse the real response
    // variant prefix, then append the legacy status bytes, so this fixture
    // cannot drift from the production enum discriminant.
    let empty_response = postcard::to_allocvec(&Response::IndexInfo {
        status: IndexStatus::default(),
    })
    .expect("empty index response serializes");
    let empty_status =
        postcard::to_allocvec(&IndexStatus::default()).expect("empty index status serializes");
    let prefix_len = empty_response
        .len()
        .checked_sub(empty_status.len())
        .expect("response prefix precedes status");
    let legacy_status = postcard::to_allocvec(&multi_v42).expect("legacy index status serializes");
    let mut legacy_payload = empty_response[..prefix_len].to_vec();
    legacy_payload.extend_from_slice(&legacy_status);
    out.push_str(&format!(
        "index_status_v42_multi_root|{}\n",
        hex(&legacy_payload)
    ));
    out
}

#[test]
fn golden_response_payloads_match_encoder() {
    sync(&fixture("responses.txt"), &responses_text());
}
#[test]
fn golden_constants_match_backend_protocol() {
    sync(&fixture("constants.txt"), &constants_text());
}

#[test]
fn golden_request_frames_match_encoder() {
    sync(&fixture("requests.txt"), &requests_text());
}

/// The load-bearing assumption of the whole contract: postcard's variant index is
/// the declaration order parsed out of the source.  Checked for every request the
/// GUI can send plus every nested enum the GUI writes a tag into.
#[test]
fn variant_indices_match_postcard() {
    let constants = protocol_constants();
    let mut checked = 0usize;
    let look_up = |key: String| constants[&key].parse::<u64>().expect("variant index");
    for fixture in fixtures() {
        let payload = postcard::to_allocvec(&fixture.request).expect("request serializes");
        assert_eq!(
            varint_prefix(&payload),
            look_up(format!("REQUEST_VARIANT_{}", fixture.variant)),
            "{} variant index drifted",
            fixture.name
        );
        checked += 1;
    }
    for (value, name) in [
        (IndexAction::Pause, "Pause"),
        (IndexAction::Resume, "Resume"),
        (IndexAction::RescanRoot(7), "RescanRoot"),
        (IndexAction::ReconcileRoot(7), "ReconcileRoot"),
        (IndexAction::SetIncludeHidden(true), "SetIncludeHidden"),
        (IndexAction::SetExcludeDirs(Vec::new()), "SetExcludeDirs"),
        (IndexAction::SetIndexMode(IndexMode::Fast), "SetIndexMode"),
    ] {
        let payload = postcard::to_allocvec(&value).expect("index action serializes");
        assert_eq!(
            varint_prefix(&payload),
            look_up(format!("INDEX_ACTION_{name}")),
            "IndexAction::{name} index drifted"
        );
        checked += 1;
    }
    for (mode, name) in [
        (IndexMode::Auto, "Auto"),
        (IndexMode::Quiet, "Quiet"),
        (IndexMode::Fast, "Fast"),
    ] {
        let payload = postcard::to_allocvec(&mode).expect("index mode serializes");
        assert_eq!(
            varint_prefix(&payload),
            look_up(format!("INDEX_MODE_{name}")),
            "IndexMode::{name} index drifted"
        );
        checked += 1;
    }
    for (filter, name) in [
        (SearchFilter::Extension("pdf".to_string()), "Extension"),
        (SearchFilter::RootId(7), "RootId"),
        (SearchFilter::Kind("file".to_string()), "Kind"),
        (SearchFilter::MTimeStart(1), "MTimeStart"),
        (SearchFilter::MTimeEnd(2), "MTimeEnd"),
        (SearchFilter::SizeMin(3), "SizeMin"),
        (SearchFilter::SizeMax(4), "SizeMax"),
        (SearchFilter::PathPrefix("D:/x".to_string()), "PathPrefix"),
        (
            SearchFilter::NotPathPrefix("D:/x".to_string()),
            "NotPathPrefix",
        ),
        (SearchFilter::HasDuplicates, "HasDuplicates"),
        (SearchFilter::HasNotes, "HasNotes"),
        (SearchFilter::InAnyCollection, "InAnyCollection"),
        (SearchFilter::HasOcr, "HasOcr"),
        (SearchFilter::HasAsr, "HasAsr"),
        (SearchFilter::HasImageSemantic, "HasImageSemantic"),
    ] {
        let payload = postcard::to_allocvec(&filter).expect("search filter serializes");
        assert_eq!(
            varint_prefix(&payload),
            look_up(format!("SEARCH_FILTER_{name}")),
            "SearchFilter::{name} index drifted"
        );
        checked += 1;
    }
    assert!(checked >= 70, "the variant sweep got thinner: {checked}");
}

/// A duplicated fixture name would silently drop a request from the C++ driver
/// table, and a fixture whose args cannot round-trip through the flat grammar would
/// make the probe encode a different request than the one that was framed.
#[test]
fn fixture_catalog_is_well_formed() {
    let mut names = Vec::new();
    let mut covered = 0usize;
    for fixture in fixtures() {
        assert!(
            fixture.args.is_empty() || fixture.args.split(',').all(|pair| pair.contains('=')),
            "{} arg is not a key=value list",
            fixture.name
        );
        assert!(
            !names.contains(&fixture.name),
            "duplicate fixture {}",
            fixture.name
        );
        names.push(fixture.name);
        covered += 1;
    }
    assert!(covered >= 40, "the request catalog got thinner: {covered}");
    let constants = protocol_constants();
    for fixture in fixtures() {
        assert!(
            constants
                .values()
                .any(|value| *value == fixture.message_type.to_string()),
            "{} names a message type the backend never defines",
            fixture.name
        );
    }
}
