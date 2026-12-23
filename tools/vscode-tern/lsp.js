// A small JSON-RPC client for `tern lsp`. It has no dependencies and does not know about VS Code,
// so it can be tried with plain Node.
"use strict";

const childProcess = require("child_process");

class Client {
  // handlers: { notification(method, params), stderr(text), exit(reason) }
  constructor(command, args, handlers) {
    this.handlers = handlers;
    this.pending = new Map();
    this.nextId = 1;
    this.buffer = Buffer.alloc(0);
    this.closed = false;
    this.process = childProcess.spawn(command, args, { windowsHide: true });
    this.process.stdout.on("data", (chunk) => this.receive(chunk));
    this.process.stderr.on("data", (chunk) => handlers.stderr(chunk.toString()));
    this.process.stdin.on("error", () => {});
    this.process.on("error", (error) => this.close(error.message));
    this.process.on("exit", (code, signal) => this.close(`exit ${signal || code}`));
  }

  close(reason) {
    if (this.closed) {
      return;
    }
    this.closed = true;
    for (const { reject } of this.pending.values()) {
      reject(new Error(reason));
    }
    this.pending.clear();
    this.handlers.exit(reason);
  }

  receive(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    for (;;) {
      const headerEnd = this.buffer.indexOf("\r\n\r\n");
      if (headerEnd < 0) {
        return;
      }
      const header = this.buffer.toString("ascii", 0, headerEnd);
      const match = /content-length: *(\d+)/i.exec(header);
      const start = headerEnd + 4;
      if (!match) {
        this.buffer = this.buffer.subarray(start);
        continue;
      }
      const end = start + Number(match[1]);
      if (this.buffer.length < end) {
        return;
      }
      const body = this.buffer.toString("utf8", start, end);
      this.buffer = this.buffer.subarray(end);
      try {
        this.dispatch(JSON.parse(body));
      } catch (error) {
        this.handlers.stderr(`bad message from the server: ${error.message}\n`);
      }
    }
  }

  dispatch(message) {
    if (message.method) {
      this.handlers.notification(message.method, message.params);
      return;
    }
    const waiting = this.pending.get(message.id);
    if (!waiting) {
      return;
    }
    this.pending.delete(message.id);
    if (message.error) {
      waiting.reject(new Error(message.error.message));
    } else {
      waiting.resolve(message.result);
    }
  }

  send(message) {
    if (this.closed) {
      return;
    }
    const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }), "utf8");
    this.process.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
    this.process.stdin.write(body);
  }

  notify(method, params) {
    this.send({ method, params });
  }

  request(method, params) {
    if (this.closed) {
      return Promise.reject(new Error("the language server is not running"));
    }
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.send({ id, method, params });
    });
  }

  async stop() {
    const timer = setTimeout(() => this.process.kill(), 2000);
    this.process.once("exit", () => clearTimeout(timer));
    try {
      await this.request("shutdown", null);
      this.notify("exit");
    } catch {
      this.process.kill();
    }
  }
}

module.exports = { Client };
