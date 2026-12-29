import json
import os
import sys
from urllib.parse import quote

source_path = sys.argv[1]
other_path = sys.argv[2]
document_versions = {}
document_texts = {}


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
        response(
            message,
            {
                "capabilities": {
                    "textDocumentSync": 1,
                    "completionProvider": {"triggerCharacters": ["."]},
                    "definitionProvider": True,
                    "hoverProvider": True,
                    "signatureHelpProvider": {"triggerCharacters": ["(", ","]},
                    "referencesProvider": True,
                    "renameProvider": True,
                    "codeActionProvider": True,
                    "documentFormattingProvider": True,
                },
                "serverInfo": {"name": "mock-lsp", "version": "1.0"},
            },
        )
    elif method == "textDocument/didOpen":
        document = message["params"]["textDocument"]
        document_versions[document["uri"]] = document["version"]
        document_texts[document["uri"]] = document["text"]
        write_message(
            {
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {
                    "uri": document["uri"],
                    "version": document["version"],
                    "diagnostics": [
                        {
                            "range": {
                                "start": {"line": 0, "character": 0},
                                "end": {"line": 0, "character": 3},
                            },
                            "severity": 1,
                            "code": "TS0001",
                            "source": "mock",
                            "message": "mock diagnostic",
                        }
                    ],
                },
            }
        )
    elif method == "textDocument/didChange":
        if os.environ.get("MOCK_CRASH_ON_CHANGE") == "1":
            os._exit(1)
        document = message["params"]["textDocument"]
        document_versions[document["uri"]] = document["version"]
        document_texts[document["uri"]] = message["params"]["contentChanges"][-1]["text"]
        write_message(
            {
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": {
                    "uri": document["uri"],
                    "version": document["version"],
                    "diagnostics": [],
                },
            }
        )
    elif method == "textDocument/completion":
        response(
            message,
            {
                "isIncomplete": False,
                "items": [
                    {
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
                    },
                    {
                        "label": "imported",
                        "kind": 6,
                        "additionalTextEdits": [
                            {
                                "range": {
                                    "start": {"line": 0, "character": 0},
                                    "end": {"line": 0, "character": 0},
                                },
                                "newText": "import x from 'x';\n",
                            }
                        ],
                    },
                ],
            },
        )
    elif method == "textDocument/definition":
        response(
            message,
            [
                {
                    "targetUri": file_uri(other_path),
                    "targetRange": {
                        "start": {"line": 0, "character": 13},
                        "end": {"line": 0, "character": 19},
                    },
                    "targetSelectionRange": {
                        "start": {"line": 0, "character": 13},
                        "end": {"line": 0, "character": 19},
                    },
                }
            ],
        )
    elif method == "textDocument/hover":
        position = message["params"]["position"]
        response(
            message,
            {
                "contents": {
                    "kind": "markdown",
                    "value": "```typescript\nconst value: number\n```",
                },
                "range": {
                    "start": {"line": position["line"], "character": 0},
                    "end": {"line": position["line"], "character": 3},
                },
            },
        )
    elif method == "textDocument/signatureHelp":
        context = message["params"].get("context") or {}
        position = message["params"]["position"]
        uri = message["params"]["textDocument"]["uri"]
        lines = document_texts.get(uri, "").split("\n")
        line = lines[position["line"]] if position["line"] < len(lines) else ""
        prefix = line[: position["character"]]
        active_parameter = (
            1 if context.get("triggerCharacter") == "," else 0
        )
        if "(" in prefix:
            active_parameter = prefix.rsplit("(", 1)[1].count(",")
        response(
            message,
            {
                "signatures": [
                    {
                        "label": "print(value: string, count?: number): void",
                        "documentation": {
                            "kind": "markdown",
                            "value": "打印文本到标准输出",
                        },
                        "parameters": [
                            {
                                "label": "value: string",
                                "documentation": "要打印的文本",
                            },
                            {"label": "count?: number"},
                        ],
                    },
                    {
                        "label": "print(values: string[]): void",
                        "documentation": {"kind": "plaintext", "value": "逐行打印"},
                        "parameters": [
                            {
                                "label": "values: string[]",
                                "documentation": "要打印的文本列表",
                            }
                        ],
                    },
                ],
                "activeSignature": 0,
                "activeParameter": active_parameter,
            },
        )
    elif method == "textDocument/formatting":
        response(
            message,
            [
                {
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 1, "character": 0},
                    },
                    "newText": "print\n",
                }
            ],
        )
    elif method == "textDocument/references":
        response(
            message,
            [
                {
                    "uri": file_uri(source_path),
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 3},
                    },
                },
                {
                    "uri": file_uri(other_path),
                    "range": {
                        "start": {"line": 0, "character": 13},
                        "end": {"line": 0, "character": 19},
                    },
                },
            ],
        )
    elif method == "textDocument/rename":
        renamed = message["params"]["newName"]
        rename_mode = os.environ.get("MOCK_RENAME_MODE", "")
        if rename_mode == "unsupported":
            response(
                message,
                {
                    "documentChanges": [
                        {
                            "kind": "rename",
                            "oldUri": file_uri(source_path),
                            "newUri": file_uri(other_path),
                        }
                    ]
                },
            )
        else:
            source_uri = file_uri(source_path)
            response(
                message,
                {
                    "documentChanges": [
                        {
                            "textDocument": {
                                "uri": source_uri,
                                "version": document_versions.get(source_uri),
                            },
                            "edits": [
                                {
                                    "range": {
                                        "start": {"line": 0, "character": 0},
                                        "end": {"line": 0, "character": 3},
                                    },
                                    "newText": renamed,
                                }
                            ],
                        },
                        {
                            "textDocument": {
                                "uri": file_uri(other_path),
                                "version": None,
                            },
                            "edits": [
                                {
                                    "range": {
                                        "start": {"line": 0, "character": 13},
                                        "end": {"line": 0, "character": 19},
                                    },
                                    "newText": renamed,
                                }
                            ],
                        },
                    ],
                    "changes": {
                        source_uri: [
                            {
                                "range": {
                                    "start": {"line": 0, "character": 0},
                                    "end": {"line": 0, "character": 1},
                                },
                                "newText": "duplicate",
                            }
                        ]
                    },
                },
            )
    elif method == "textDocument/codeAction":
        diagnostics = message["params"]["context"]["diagnostics"]
        if not diagnostics:
            response(message, [])
        else:
            source_uri = file_uri(source_path)
            response(
                message,
                [
                    {
                        "title": "Fix mock diagnostic",
                        "kind": "quickfix",
                        "isPreferred": True,
                        "edit": {
                            "documentChanges": [
                                {
                                    "textDocument": {
                                        "uri": source_uri,
                                        "version": document_versions.get(source_uri),
                                    },
                                    "edits": [
                                        {
                                            "range": {
                                                "start": {"line": 0, "character": 0},
                                                "end": {"line": 0, "character": 3},
                                            },
                                            "newText": "print",
                                        }
                                    ],
                                }
                            ]
                        },
                    },
                    {"title": "Run server command", "command": "mock.run"},
                    {
                        "title": "Create file",
                        "edit": {
                            "documentChanges": [
                                {"kind": "create", "uri": file_uri(other_path)}
                            ]
                        },
                    },
                ],
            )
    elif method == "shutdown":
        response(message, None)
    elif method == "exit":
        running = False
