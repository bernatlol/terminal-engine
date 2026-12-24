// The VS Code side: it starts `tern lsp` and passes documents and what the editor asks about them to it.
"use strict";

const fs = require("fs");
const path = require("path");
const vscode = require("vscode");
const { Client } = require("./lsp");

let client = null;
let diagnostics = null;
let output = null;
let extensionFolder = "";

function serverPath() {
  const configured = vscode.workspace.getConfiguration("tern").get("serverPath");
  if (configured) {
    return configured;
  }
  const name = process.platform === "win32" ? "tern.exe" : "tern";
  const bundled = path.join(extensionFolder, "bin", name);
  return fs.existsSync(bundled) ? bundled : "tern";
}

const isTern = (document) => document.languageId === "tern";
const identify = (document) => ({ uri: document.uri.toString() });

function open(document) {
  if (client && isTern(document)) {
    client.notify("textDocument/didOpen", {
      textDocument: {
        ...identify(document),
        languageId: "tern",
        version: document.version,
        text: document.getText(),
      },
    });
  }
}

const toRange = (range) =>
  new vscode.Range(range.start.line, range.start.character, range.end.line, range.end.character);

const at = (document, position) => ({
  textDocument: identify(document),
  position: { line: position.line, character: position.character },
});

// A completion of the server as one of VS Code, whose kinds are those of the protocol counted from 0.
function completionItem(item) {
  const completion = new vscode.CompletionItem(item.label, item.kind - 1);
  completion.detail = item.detail;
  completion.documentation = item.documentation;
  return completion;
}

function showDiagnostics({ uri, diagnostics: list }) {
  diagnostics.set(
    vscode.Uri.parse(uri),
    list.map((item) => {
      const diagnostic = new vscode.Diagnostic(
        toRange(item.range),
        item.message,
        vscode.DiagnosticSeverity.Error
      );
      diagnostic.source = item.source;
      return diagnostic;
    })
  );
}

function start() {
  const command = serverPath();
  const started = new Client(command, ["lsp"], {
    notification(method, params) {
      if (method === "textDocument/publishDiagnostics") {
        showDiagnostics(params);
      }
    },
    stderr(text) {
      output.append(text);
    },
    exit(reason) {
      if (client !== started) {
        return;
      }
      client = null;
      diagnostics.clear();
      output.appendLine(`'${command} lsp' stopped: ${reason}`);
      vscode.window.showWarningMessage(
        "The Tern language server stopped: colors keep working, errors and completion do not. " +
          "Check the setting 'tern.serverPath' and run 'Tern: Restart Language Server'."
      );
    },
  });
  client = started;
  started
    .request("initialize", { processId: process.pid, rootUri: null, capabilities: {} })
    .then(() => {})
    .catch((error) => output.appendLine(`initialize: ${error.message}`));
  started.notify("initialized", {});
  vscode.workspace.textDocuments.forEach(open);
}

async function stop() {
  const old = client;
  client = null;
  if (diagnostics) {
    diagnostics.clear();
  }
  if (old) {
    await old.stop();
  }
}

// A request whose failure must not bother the person typing.
async function ask(method, params) {
  if (!client) {
    return null;
  }
  try {
    return await client.request(method, params);
  } catch (error) {
    output.appendLine(`${method}: ${error.message}`);
    return null;
  }
}

function activate(context) {
  extensionFolder = context.extensionPath;
  output = vscode.window.createOutputChannel("Tern");
  diagnostics = vscode.languages.createDiagnosticCollection("tern");
  context.subscriptions.push(
    output,
    diagnostics,
    vscode.workspace.onDidOpenTextDocument(open),
    vscode.workspace.onDidChangeTextDocument((event) => {
      if (client && isTern(event.document) && event.contentChanges.length > 0) {
        client.notify("textDocument/didChange", {
          textDocument: { ...identify(event.document), version: event.document.version },
          contentChanges: [{ text: event.document.getText() }],
        });
      }
    }),
    vscode.workspace.onDidCloseTextDocument((document) => {
      if (client && isTern(document)) {
        client.notify("textDocument/didClose", { textDocument: identify(document) });
      }
      diagnostics.delete(document.uri);
    }),
    vscode.languages.registerCompletionItemProvider(
      "tern",
      {
        async provideCompletionItems(document, position) {
          const items = await ask("textDocument/completion", at(document, position));
          return (items || []).map(completionItem);
        },
      },
      "."
    ),
    vscode.languages.registerHoverProvider("tern", {
      async provideHover(document, position) {
        const hover = await ask("textDocument/hover", at(document, position));
        if (!hover) {
          return null;
        }
        const text = new vscode.MarkdownString(hover.contents.value);
        return new vscode.Hover(text, toRange(hover.range));
      },
    }),
    vscode.languages.registerDefinitionProvider("tern", {
      async provideDefinition(document, position) {
        const found = await ask("textDocument/definition", at(document, position));
        return found ? new vscode.Location(vscode.Uri.parse(found.uri), toRange(found.range)) : null;
      },
    }),
    vscode.languages.registerDocumentFormattingEditProvider("tern", {
      async provideDocumentFormattingEdits(document, options) {
        const edits = await ask("textDocument/formatting", {
          textDocument: identify(document),
          options: { tabSize: options.tabSize, insertSpaces: options.insertSpaces },
        });
        return (edits || []).map((e) => vscode.TextEdit.replace(toRange(e.range), e.newText));
      },
    }),
    vscode.commands.registerCommand("tern.restartServer", async () => {
      await stop();
      start();
    })
  );
  start();
}

function deactivate() {
  return stop();
}

module.exports = { activate, deactivate };
