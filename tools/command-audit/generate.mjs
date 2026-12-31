// Mirror the registered Tauri commands. Unsupported signature syntax must
// fail here instead of silently turning into an optional or untyped argument.
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { rustCode } from "./rust-code.mjs";

const root = fileURLToPath(new URL("../../apps/desktop/", import.meta.url));
const read = path => readFileSync(path, "utf8").replaceAll("\r\n", "\n");
const generated = join(root, "src/generated");
const rust = join(root, "src-tauri/src");
const out = join(generated, "commands.ts");

function split(value) {
  let depth = 0, start = 0;
  const items = [];
  for (let i = 0; i < value.length; i++) {
    if ("(<[".includes(value[i])) depth++;
    if (")>]".includes(value[i])) depth--;
    if (depth < 0) throw Error("Unbalanced signature " + value);
    if (!depth && value[i] === ",") {
      items.push(value.slice(start, i).trim());
      start = i + 1;
    }
  }
  if (depth) throw Error("Unbalanced signature " + value);
  const last = value.slice(start).trim();
  if (last) items.push(last);
  return items;
}

function wireType(value) {
  const ty = value.trim();
  if (ty === "()" || !ty) return "void";
  if (ty.startsWith("(")) return "[" + split(ty.slice(1, -1)).map(wireType).join(", ") + "]";
  const match = /^(?:\w+::)*(\w+)(?:<([\s\S]*)>)?$/.exec(ty);
  if (!match) throw Error("Unrecognized wire type " + ty);
  const [, name, inner] = match;
  if (name === "Option") return wireType(inner) + " | null";
  if (name === "Vec") return "Array<" + wireType(inner) + ">";
  if (["CmdResult", "Result"].includes(name)) return wireType(split(inner)[0]);
  if (inner) throw Error("Unknown generic " + ty);
  if (/^(?:[iu](?:size|8|16|32|64)|f(?:32|64))$/.test(name)) return "number";
  const types = { String: "string", char: "string", bool: "boolean", Value: "unknown",
    SharePreview: "Share.SharePreview", ShareOptions: "Share.ShareOptions", ShareStatus: "Share.ShareStatus" };
  return types[name] ?? "Wire." + name;
}

export function commands(registry, files) {
  const block = rustCode(registry).match(/generate_handler!\[([\s\S]*?)\]/)?.[1];
  if (!block) throw Error("Missing registered command list");
  const names = split(block).map(x => x.split("::").at(-1));
  if (new Set(names).size !== names.length) throw Error("Duplicate command registration");
  const declarations = new Map();
  for (const source of files) {
    const pattern = /#\[tauri::command\]\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)(?:<[^>]*>)?\s*\(([\s\S]*?)\)\s*(?:->\s*([^{]+))?\s*\{/g;
    for (const [, name, raw, result] of rustCode(source).matchAll(pattern)) {
      if (!names.includes(name)) continue;
      if (declarations.has(name)) throw Error("Ambiguous command " + name);
      const fields = [];
      for (const param of split(raw)) {
        const match = /^(?:mut\s+)?(\w+)\s*:\s*([\s\S]+)$/.exec(param);
        if (!match) throw Error(name + " invalid parameter " + param);
        const [, key, ty] = match;
        if (/^(?:tauri::)?(?:State|AppHandle|WebviewWindow)(?:<|$)/.test(ty)) continue;
        const camel = key.replace(/_([a-z0-9])/g, (_, c) => c.toUpperCase());
        fields.push(camel + (ty.startsWith("Option<") ? "?" : "") + ": " + wireType(ty));
      }
      const response = wireType(result ?? "");
      const structured = /\bActionError\s*,?\s*>\s*$/.test(result ?? "");
      declarations.set(name, { fields, response, ...(structured && { structured }) });
    }
  }
  return names.sort().map(name => {
    const signature = declarations.get(name);
    if (!signature) throw Error("Missing command declaration for " + name);
    return { name, ...signature };
  });
}

// What follows the call that starts at `from`.
function afterCall(source, from) {
  let depth = 0;
  for (let i = source.indexOf("(", from); i < source.length; i++) {
    if (source[i] === "(") depth++;
    if (source[i] === ")" && !--depth) return source.slice(i + 1);
  }
  throw Error("Unbalanced call in the IPC wrappers");
}

// The wrapper module has one typed invoke helper. Only count direct calls
// with literal command names. Comments and strings cannot stand in for code.
//
// Tauri rejects with the error as Rust serialised it. An ActionError is an
// object, and a page that prints one shows "[object Object]", so its wrapper
// has to end in actionFailure. No type says so: a rejection has none.
export function checkWrappers(specs, source) {
  const structured = new Set(specs.filter(spec => spec.structured).map(spec => spec.name));
  const calls = /\/\/[^\n]*|\/\*[\s\S]*?\*\/|"(?:\\[\s\S]|[^"\\])*"|'(?:\\[\s\S]|[^'\\])*'|\x60(?:\\[\s\S]|[^\x60\\])*\x60|(?<![\w$.])invoke\s*\(\s*(?:(["'])(\w+)\1\s*(?=[,)])|())/g;
  const used = new Set();
  for (const match of source.matchAll(calls)) {
    const [, , name, dynamic] = match;
    if (dynamic !== undefined) throw Error("IPC wrappers must invoke a literal command");
    if (name) used.add(name);
    if (structured.has(name) && !/^\s*\.catch\(actionFailure\)/.test(afterCall(source, match.index))) {
      throw Error("The wrapper for " + name + " must end in .catch(actionFailure), because it can fail with an ActionError");
    }
  }
  for (const { name } of specs) {
    if (!used.delete(name)) throw Error("No renderer wrapper for registered command " + name);
  }
  if (used.size) throw Error("Unknown command(s) " + [...used].join(", "));
}

export function generate() {
  const files = readdirSync(rust, { recursive: true }).filter(x => x.endsWith(".rs")).map(x => read(join(rust, x)));
  const specs = commands(read(join(rust, "lib.rs")), files);
  checkWrappers(specs, read(join(root, "src/lib/ipc.ts")));
  const lines = [
    "// Generated by node tools/command-audit/generate.mjs from Rust. Do not edit.",
    'import type * as Wire from "./ipc-types.js";',
    'import type * as Share from "./sharing-types.js";',
    "", "export type Commands = {",
    ...specs.map(({name, fields, response}) => "  " + name + ": { args: { " + fields.join("; ") + " }; result: " + response + " };"),
    "};", "",
  ];
  return lines.join("\n");
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const text = generate();
  if (process.argv.includes("--check")) {
    if (read(out) !== text) throw Error("IPC contracts changed. Run node tools/command-audit/generate.mjs and typecheck.");
  } else writeFileSync(out, text);
}
