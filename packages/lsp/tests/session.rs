use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use deveco_lsp::{
    LspCommand, LspDiagnosticSeverity, LspEvent, LspPosition, LspRuntime, LspServerSpec,
    LspSignatureTrigger,
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

const MOCK_SERVER: &str = r#"
import json
import sys
from urllib.parse import quote

source_path = sys.argv[1]
other_path = sys.argv[2]

def read_message():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            if length is not None:
                break
            continue
        name, _, value = line.decode("ascii").partition(":")
        if name.lower() == "content-length":
            length = int(value.strip())
    return json.loads(sys.stdin.buffer.read(length))

def write_message(message):
    body = json.dumps(message, separators=(",", ":")).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii"))
    sys.stdout.buffer.write(body)
    sys.stdout.buffer.flush()

def file_uri(path):
    normalized = path.replace("\\", "/")
    if normalized.startswith("//?/"):
        normalized = normalized[4:]
    if not normalized.startswith("/"):
        normalized = "/" + normalized
    return "file://" + quote(normalized, safe="/:")

def response(request, result):
    write_message({"jsonrpc": "2.0", "id": request["id"], "result": result})

running = True
while running:
    message = read_message()
    if message is None:
        break
    method = message.get("method")
    if method == "initialize":
        response(message, {
            "capabilities": {
                "textDocumentSync": 1,
                "completionProvider": {"triggerCharacters": ["."]},
                "definitionProvider": True,
                "hoverProvider": True,
                "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
                "referencesProvider": True,
                "renameProvider": True,
            },
            "serverInfo": {"name": "mock-lsp", "version": "1.0"},
        })
    elif method == "textDocument/didOpen":
        document = message["params"]["textDocument"]
        write_message({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": document["uri"],
                "version": document["version"],
                "diagnostics": [{
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 5},
                    },
                    "severity": 1,
                    "code": "TS0001",
                    "source": "mock",
                    "message": "mock diagnostic",
                }],
            },
        })
    elif method == "textDocument/didChange":
        document = message["params"]["textDocument"]
        write_message({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": document["uri"],
                "version": document["version"],
                "diagnostics": [],
            },
        })
    elif method == "textDocument/completion":
        if message["params"]["position"]["character"] == 99:
            write_message({
                "jsonrpc": "2.0",
                "id": message["id"],
                "error": {"code": -32603, "message": "completion boom"},
            })
        else:
            response(message, {
                "isIncomplete": False,
                "items": [{
                    "label": "print",
                    "kind": 3,
                    "detail": "(value)",
                    "textEdit": {
                        "range": {
                            "start": {"line": 0, "character": 0},
                            "end": {"line": 0, "character": 3},
                        },
                        "newText": "print(${1:value})",
                    },
                    "insertTextFormat": 2,
                }, {
                    "label": "imported",
                    "kind": 6,
                    "additionalTextEdits": [{"range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 0},
                    }, "newText": "import x from 'x';\n"}],
                }],
            })
    elif method == "textDocument/definition":
        response(message, [{
            "targetUri": file_uri(other_path),
            "targetRange": {
                "start": {"line": 9, "character": 4},
                "end": {"line": 9, "character": 12},
            },
            "targetSelectionRange": {
                "start": {"line": 9, "character": 4},
                "end": {"line": 9, "character": 12},
            },
        }])
    elif method == "textDocument/hover":
        response(message, {
            "contents": {"kind": "markdown", "value": "```ts\nconst value: number\n```"},
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": 0, "character": 5},
            },
        })
    elif method == "textDocument/signatureHelp":
        context = message["params"].get("context") or {}
        if message["params"]["position"]["character"] == 7:
            response(message, {
                "signatures": [{
                    "label": "print(value: string, count?: number): void",
                    "documentation": {"kind": "markdown", "value": "打印文本"},
                    "parameters": [
                        {"label": "value: string", "documentation": "要打印的文本"},
                        {"label": "count?: number"},
                    ],
                }],
                "activeSignature": 0,
                "activeParameter": 1 if context.get("triggerCharacter") == "," else 0,
            })
        else:
            response(message, None)
    elif method == "textDocument/references":
        response(message, [{
            "uri": file_uri(source_path),
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": 0, "character": 3},
            },
        }, {
            "uri": file_uri(other_path),
            "range": {
                "start": {"line": 9, "character": 4},
                "end": {"line": 9, "character": 12},
            },
        }])
    elif method == "textDocument/rename":
        renamed = message["params"]["newName"]
        response(message, {
            "documentChanges": [{
                "textDocument": {
                    "uri": file_uri(source_path),
                    "version": 1,
                },
                "edits": [{
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 3},
                    },
                    "newText": renamed,
                }],
            }, {
                "textDocument": {
                    "uri": file_uri(other_path),
                    "version": None,
                },
                "edits": [{
                    "range": {
                        "start": {"line": 9, "character": 4},
                        "end": {"line": 9, "character": 12},
                    },
                    "newText": renamed,
                }],
            }],
            "changes": {
                file_uri(source_path): [{
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 1},
                    },
                    "newText": "duplicate",
                }],
            },
        })
    elif method == "shutdown":
        response(message, None)
    elif method == "exit":
        running = False
"#;

fn python_available() -> bool {
    Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn canonical_test_path(path: &Path) -> PathBuf {
    let canonical = fs::canonicalize(path).expect("canonical path");
    #[cfg(windows)]
    {
        if let Some(text) = canonical.to_str() {
            if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = text.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    canonical
}

fn wait_for(
    runtime: &LspRuntime,
    label: &str,
    mut matches: impl FnMut(&LspEvent) -> bool,
) -> LspEvent {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Some(event) = runtime.try_event() {
            if let LspEvent::Failed(error) = &event {
                panic!("unexpected LSP failure while waiting for {label}: {error}");
            }
            if matches(&event) {
                return event;
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    panic!("timed out waiting for {label}");
}

#[test]
fn drives_a_real_stdio_language_server_through_documents_diagnostics_completion_definition_and_hover()
 {
    if !python_available() {
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "deveco-rune-lsp-session-{}-{} 项目",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).expect("create workspace");
    let root = canonical_test_path(&root);
    let server_path = root.join("mock_server.py");
    let source_path = root.join("main 文件.ts");
    let other_path = root.join("other.ts");
    fs::write(&server_path, MOCK_SERVER).expect("write mock server");
    fs::write(&source_path, "pri\n").expect("write source");
    fs::write(&other_path, "export const target = 1;\n").expect("write target");
    let spec = LspServerSpec {
        name: "Mock LSP".to_owned(),
        command: "python3".to_owned(),
        args: vec![
            server_path.display().to_string(),
            source_path.display().to_string(),
            other_path.display().to_string(),
        ],
        env: Default::default(),
        extensions: [(".ts".to_owned(), "typescript".to_owned())].into(),
        initialization_options: None,
    };
    let mut runtime = LspRuntime::launch(&spec, &root, Arc::new(|| {})).expect("launch server");
    wait_for(&runtime, "ready", |event| matches!(event, LspEvent::Ready));

    runtime.send(LspCommand::DidOpen {
        path: source_path.clone(),
        language_id: "typescript".to_owned(),
        version: 1,
        text: "pri\n".to_owned(),
    });
    let diagnostic = wait_for(&runtime, "diagnostic", |event| {
        matches!(
            event,
            LspEvent::Diagnostics {
                version: Some(1),
                ..
            }
        )
    });
    let LspEvent::Diagnostics {
        path, diagnostics, ..
    } = diagnostic
    else {
        unreachable!()
    };
    assert_eq!(path, source_path);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].severity, LspDiagnosticSeverity::Error);
    assert_eq!(diagnostics[0].code.as_deref(), Some("TS0001"));
    assert_eq!(diagnostics[0].message, "mock diagnostic");

    runtime.send(LspCommand::Completion {
        request_id: 41,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 3,
        },
    });
    let completion = wait_for(&runtime, "completion", |event| {
        matches!(event, LspEvent::Completion { request_id: 41, .. })
    });
    let LspEvent::Completion { path, items, .. } = completion else {
        unreachable!()
    };
    assert_eq!(path, source_path);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "print");
    assert_eq!(items[0].insert_text, "print(value)");
    assert_eq!(
        items[0]
            .text_edit
            .as_ref()
            .map(|edit| edit.range.end.character),
        Some(3)
    );

    runtime.send(LspCommand::Completion {
        request_id: 44,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 99,
        },
    });
    let failure = wait_for(&runtime, "completion error", |event| {
        matches!(event, LspEvent::RequestError { request_id: 44, .. })
    });
    assert!(matches!(
        failure,
        LspEvent::RequestError { message, .. } if message.contains("completion boom")
    ));

    runtime.send(LspCommand::Definition {
        request_id: 42,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 1,
        },
    });
    let definition = wait_for(&runtime, "definition", |event| {
        matches!(event, LspEvent::Definition { request_id: 42, .. })
    });
    let LspEvent::Definition { locations, .. } = definition else {
        unreachable!()
    };
    assert_eq!(locations.len(), 1);
    assert_eq!(locations[0].path, other_path);
    assert_eq!(locations[0].range.start.line, 9);
    assert_eq!(locations[0].range.start.character, 4);

    runtime.send(LspCommand::Hover {
        request_id: 43,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 1,
        },
    });
    let hover = wait_for(&runtime, "hover", |event| {
        matches!(event, LspEvent::Hover { request_id: 43, .. })
    });
    assert!(matches!(
        hover,
        LspEvent::Hover { hover: Some(hover), .. } if hover.contents.contains("const value")
    ));

    runtime.send(LspCommand::SignatureHelp {
        request_id: 47,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 7,
        },
        trigger: Some(LspSignatureTrigger::Invoked),
    });
    let signature = wait_for(&runtime, "signature help", |event| {
        matches!(event, LspEvent::SignatureHelp { request_id: 47, .. })
    });
    let LspEvent::SignatureHelp { help, .. } = signature else {
        unreachable!()
    };
    let help = help.expect("signature help");
    assert_eq!(help.active_signature, Some(0));
    assert_eq!(help.active_parameter, Some(0));
    assert_eq!(
        help.signatures[0].label,
        "print(value: string, count?: number): void"
    );
    assert_eq!(help.signatures[0].parameters[0].label, "value: string");
    assert_eq!(
        help.signatures[0].documentation.as_deref(),
        Some("打印文本")
    );

    runtime.send(LspCommand::SignatureHelp {
        request_id: 48,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 7,
        },
        trigger: Some(LspSignatureTrigger::TriggerCharacter(',')),
    });
    let signature = wait_for(&runtime, "signature help trigger character", |event| {
        matches!(event, LspEvent::SignatureHelp { request_id: 48, .. })
    });
    assert!(matches!(
        signature,
        LspEvent::SignatureHelp { help: Some(help), .. } if help.active_parameter == Some(1)
    ));

    runtime.send(LspCommand::SignatureHelp {
        request_id: 49,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 1,
        },
        trigger: Some(LspSignatureTrigger::ContentChange),
    });
    let signature = wait_for(&runtime, "empty signature help", |event| {
        matches!(event, LspEvent::SignatureHelp { request_id: 49, .. })
    });
    assert!(matches!(
        signature,
        LspEvent::SignatureHelp { help: None, .. }
    ));

    runtime.send(LspCommand::References {
        request_id: 45,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 1,
        },
        include_declaration: true,
    });
    let references = wait_for(&runtime, "references", |event| {
        matches!(event, LspEvent::References { request_id: 45, .. })
    });
    let LspEvent::References { locations, .. } = references else {
        unreachable!()
    };
    assert_eq!(locations.len(), 2);
    assert_eq!(locations[0].path, source_path);
    assert_eq!(locations[1].path, other_path);

    runtime.send(LspCommand::Rename {
        request_id: 46,
        path: source_path.clone(),
        version: 1,
        position: LspPosition {
            line: 0,
            character: 1,
        },
        new_name: "renamed".to_owned(),
    });
    let rename = wait_for(&runtime, "rename", |event| {
        matches!(event, LspEvent::Rename { request_id: 46, .. })
    });
    let LspEvent::Rename { edit, .. } = rename else {
        unreachable!()
    };
    let edit = edit.expect("workspace edit");
    assert_eq!(edit.files.len(), 2);
    assert_eq!(edit.files[0].path, source_path);
    assert_eq!(edit.files[0].version, Some(1));
    assert_eq!(edit.files[0].edits[0].new_text, "renamed");
    assert_eq!(edit.files[1].path, other_path);
    assert_eq!(edit.files[1].version, None);

    runtime.send(LspCommand::DidChange {
        path: source_path.clone(),
        version: 2,
        text: "print(value)\n".to_owned(),
    });
    let cleared = wait_for(&runtime, "cleared diagnostics", |event| {
        matches!(
            event,
            LspEvent::Diagnostics {
                version: Some(2),
                diagnostics,
                ..
            } if diagnostics.is_empty()
        )
    });
    assert!(matches!(cleared, LspEvent::Diagnostics { .. }));

    runtime.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn missing_server_command_reports_an_actionable_error() {
    let root = PathBuf::from("/tmp");
    let spec = LspServerSpec {
        name: "Missing LSP".to_owned(),
        command: "/definitely/missing/deveco-rune-language-server".to_owned(),
        args: Vec::new(),
        env: Default::default(),
        extensions: [(".rs".to_owned(), "rust".to_owned())].into(),
        initialization_options: None,
    };
    let error = match LspRuntime::launch(&spec, Path::new(&root), Arc::new(|| {})) {
        Ok(_) => panic!("missing server should not launch"),
        Err(error) => error,
    };
    assert!(error.contains("无法启动语言服务器"));
    assert!(error.contains("Missing LSP"));
}
