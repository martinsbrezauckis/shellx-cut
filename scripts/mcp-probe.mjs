#!/usr/bin/env node
// mcp-probe.mjs — MCP stdio probe (verifies initialize negotiation, exact tool
// inventory against schema/verbs.json, representative tool/resource schemas,
// and optional tools/list payload size budget). Same-engine proxying is checked
// separately by Settings > Agent control > Test MCP (`system.mcp_test`).
//
// Usage: node scripts/mcp-probe.mjs [--cutd /absolute/path/to/cutd] [--budget] [--max-percent 80]
import { spawn } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, isAbsolute, resolve } from "node:path";
import { safeJsonParse } from "./lib/safe-data.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const CUTD_REL = "./app/target/debug/cutd";
const MAX_TOOLS_LIST_BYTES = 384 * 1024;
const PROTOCOL_VERSION = "2024-11-05";
const SAMPLE_VERB = "edit.add_marker";
const SAMPLE_VERB_URI = `shellx-cut://verb/${SAMPLE_VERB}`;
const VERBS_URI = "shellx-cut://verbs";
let cutdPath = resolve(root, CUTD_REL);
let checkBudget = false;
let maxPercent = 80;

function fail(message) {
  process.stderr.write(`mcp-probe: ${message}\n`);
  process.exit(1);
}

function isPlainObject(value) {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function hasJsonRef(value) {
  if (Array.isArray(value)) return value.some(hasJsonRef);
  if (isPlainObject(value)) {
    return Object.hasOwn(value, "$ref") || Object.values(value).some(hasJsonRef);
  }
  return false;
}

function requireCondition(condition, message) {
  if (!condition) fail(message);
}

for (let i = 2; i < process.argv.length; i += 1) {
  const arg = process.argv[i];
  if (arg === "--cutd") {
    const value = process.argv[i + 1];
    if (!value || !isAbsolute(value)) {
      fail("expected --cutd with an absolute executable path");
    }
    cutdPath = value;
    i += 1;
  } else if (arg === "--budget") {
    checkBudget = true;
  } else if (arg === "--max-percent") {
    const raw = process.argv[i + 1];
    const parsed = Number(raw);
    if (!raw || !Number.isFinite(parsed) || parsed <= 0 || parsed > 100) {
      fail("expected --max-percent between 1 and 100");
    }
    maxPercent = parsed;
    checkBudget = true;
    i += 1;
  } else {
    fail(`unknown argument '${arg}'`);
  }
}
if (!existsSync(cutdPath) || !statSync(cutdPath).isFile()) {
  fail("selected cutd binary does not exist; build first with cargo build -p server");
}

const schema = safeJsonParse(readFileSync(resolve(root, "schema/verbs.json"), "utf8"));
const expectedVerbs = Array.isArray(schema?.verbs) ? schema.verbs.map((verb) => verb.name) : [];
requireCondition(expectedVerbs.length > 0, "schema/verbs.json contains no verbs");
const expectedTools = expectedVerbs.map((name) => name.replaceAll(".", "_"));
const expectedToolSet = new Set(expectedTools);
const expectedVerbSet = new Set(expectedVerbs);

function verifyInitialize(msg) {
  requireCondition(!msg.error, `initialize errored: ${JSON.stringify(msg.error)}`);
  const result = msg.result;
  requireCondition(isPlainObject(result), "initialize reply missing result object");
  requireCondition(
    result.protocolVersion === PROTOCOL_VERSION,
    `initialize protocolVersion mismatch: expected ${PROTOCOL_VERSION}, got ${JSON.stringify(result.protocolVersion)}`,
  );
  requireCondition(
    isPlainObject(result.capabilities?.tools) && isPlainObject(result.capabilities?.resources),
    `initialize missing tools/resources capabilities: ${JSON.stringify(result.capabilities)}`,
  );
  requireCondition(
    result.serverInfo?.name === "shellx-cut" && typeof result.serverInfo?.version === "string" && result.serverInfo.version.length > 0,
    `initialize invalid serverInfo: ${JSON.stringify(result.serverInfo)}`,
  );
  requireCondition(
    typeof result.instructions === "string"
      && result.instructions.includes(VERBS_URI)
      && result.instructions.includes("shellx-cut://verb/{name}"),
    "initialize instructions must advertise shellx-cut://verbs and shellx-cut://verb/{name}",
  );
  return result;
}

function verifyToolsList(msg) {
  requireCondition(!msg.error, `tools/list errored: ${JSON.stringify(msg.error)}`);
  const tools = msg.result?.tools;
  requireCondition(Array.isArray(tools), "tools/list missing tools array");
  const names = tools.map((tool) => tool?.name);
  const nameSet = new Set(names);
  requireCondition(nameSet.size === names.length, "tools/list contains duplicate tool names");
  const missing = expectedTools.filter((name) => !nameSet.has(name));
  const extra = names.filter((name) => !expectedToolSet.has(name));
  requireCondition(
    missing.length === 0 && extra.length === 0,
    `tools/list mismatch (missing=[${missing.slice(0, 8).join(", ")}] extra=[${extra.slice(0, 8).join(", ")}])`,
  );
  const byName = new Map();
  for (const tool of tools) {
    requireCondition(typeof tool.name === "string" && tool.name.length > 0, "tool missing name");
    requireCondition(typeof tool.description === "string" && tool.description.length > 0, `tool ${tool.name} missing description`);
    requireCondition(
      isPlainObject(tool.inputSchema) && tool.inputSchema.type === "object" && isPlainObject(tool.inputSchema.properties),
      `tool ${tool.name} missing object inputSchema with properties`,
    );
    requireCondition(!hasJsonRef(tool.inputSchema), `tool ${tool.name} inputSchema contains unresolved $ref`);
    if (tool.outputSchema !== undefined) {
      requireCondition(isPlainObject(tool.outputSchema) && !hasJsonRef(tool.outputSchema), `tool ${tool.name} outputSchema invalid`);
    }
    byName.set(tool.name, tool);
  }
  const marker = byName.get("edit_add_marker");
  requireCondition(
    Array.isArray(marker.inputSchema.required) && marker.inputSchema.required.includes("at_ms")
      && marker.inputSchema.properties.at_ms?.type === "integer"
      && marker.inputSchema.properties.request_id?.type === "string"
      && marker.inputSchema.properties.expected_revision?.type === "string",
    "representative tool edit_add_marker missing expected inputSchema fields",
  );
  const create = byName.get("project_create");
  requireCondition(
    Array.isArray(create.inputSchema.required) && create.inputSchema.required.includes("name")
      && create.inputSchema.properties.name?.type === "string",
    "representative tool project_create missing expected inputSchema fields",
  );
  const unpack = byName.get("project_package_unpack");
  requireCondition(
    ["path", "destination", "name"].every((key) => unpack.inputSchema.required?.includes(key)),
    "representative tool project_package_unpack missing required fields",
  );
  const configurePaused = byName.get("screen_record_configure_paused");
  requireCondition(
    ["capture_id", "settings_revision", "settings"].every((key) => configurePaused.inputSchema.required?.includes(key))
      && configurePaused.inputSchema.properties.settings?.type === "object",
    "representative tool screen_record_configure_paused missing expected inputSchema fields",
  );
  const cutToBeat = byName.get("edit_cut_to_beat");
  requireCondition(isPlainObject(cutToBeat.outputSchema), "representative tool edit_cut_to_beat missing inline outputSchema");
  return names;
}

function verifyResources(listMsg, templatesMsg, verbsMsg, verbMsg) {
  requireCondition(!listMsg.error, `resources/list errored: ${JSON.stringify(listMsg.error)}`);
  const resources = listMsg.result?.resources;
  requireCondition(Array.isArray(resources), "resources/list missing resources array");
  const verbsEntry = resources.find((entry) => entry?.uri === VERBS_URI);
  requireCondition(
    verbsEntry?.mimeType === "application/json" && typeof verbsEntry.name === "string" && typeof verbsEntry.description === "string",
    "resources/list missing shellx-cut://verbs entry",
  );

  requireCondition(!templatesMsg.error, `resources/templates/list errored: ${JSON.stringify(templatesMsg.error)}`);
  const templates = templatesMsg.result?.resourceTemplates;
  requireCondition(
    Array.isArray(templates) && templates.some((entry) => entry?.uriTemplate === "shellx-cut://verb/{name}" && entry?.mimeType === "application/json"),
    "resources/templates/list missing shellx-cut://verb/{name} template",
  );

  requireCondition(!verbsMsg.error, `resources/read(${VERBS_URI}) errored: ${JSON.stringify(verbsMsg.error)}`);
  const verbsContent = verbsMsg.result?.contents?.[0];
  requireCondition(
    verbsContent?.uri === VERBS_URI && verbsContent?.mimeType === "application/json" && typeof verbsContent?.text === "string",
    `resources/read(${VERBS_URI}) invalid contents`,
  );
  let parsedVerbs;
  try {
    parsedVerbs = safeJsonParse(verbsContent.text);
  } catch (error) {
    fail(`resources/read(${VERBS_URI}) returned invalid JSON: ${error.message}`);
  }
  const resourceVerbNames = Array.isArray(parsedVerbs?.verbs) ? parsedVerbs.verbs.map((entry) => entry?.name) : [];
  requireCondition(
    resourceVerbNames.length === expectedVerbs.length && expectedVerbs.every((name) => resourceVerbNames.includes(name))
      && resourceVerbNames.every((name) => expectedVerbSet.has(name)),
    `resources/read(${VERBS_URI}) verb list mismatch (got ${resourceVerbNames.length}, expected ${expectedVerbs.length})`,
  );

  requireCondition(!verbMsg.error, `resources/read(${SAMPLE_VERB_URI}) errored: ${JSON.stringify(verbMsg.error)}`);
  const verbContent = verbMsg.result?.contents?.[0];
  requireCondition(
    verbContent?.uri === SAMPLE_VERB_URI && verbContent?.mimeType === "application/json" && typeof verbContent?.text === "string",
    `resources/read(${SAMPLE_VERB_URI}) invalid contents`,
  );
  let parsedVerb;
  try {
    parsedVerb = safeJsonParse(verbContent.text);
  } catch (error) {
    fail(`resources/read(${SAMPLE_VERB_URI}) returned invalid JSON: ${error.message}`);
  }
  requireCondition(
    parsedVerb?.name === SAMPLE_VERB
      && parsedVerb?.mcp_tool_name === "edit_add_marker"
      && parsedVerb?.args?.type === "object"
      && parsedVerb?.args?.properties?.at_ms?.type === "integer"
      && typeof parsedVerb?.args?.properties?.request_id?.description === "string"
      && parsedVerb.args.properties.request_id.description.length > 0
      && isPlainObject(parsedVerb?.behavior)
      && typeof parsedVerb?.description === "string" && parsedVerb.description.length > 0
      && typeof parsedVerb?.result === "string" && parsedVerb.result.length > 0,
    `resources/read(${SAMPLE_VERB_URI}) missing expected untruncated verb contract fields`,
  );
  return resources.map((entry) => entry.uri);
}

const child = spawn(cutdPath, ["mcp"], { cwd: root, stdio: ["pipe", "pipe", "inherit"] });
child.on("error", (e) => { fail(`cannot spawn selected cutd: ${e.message}`); });

const timer = setTimeout(() => {
  process.stderr.write("mcp-probe: timeout — incomplete MCP replies in 15s (is `cutd mcp` reading stdin?)\n");
  child.kill();
  process.exit(1);
}, 15000);

const requests = [
  { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: PROTOCOL_VERSION, capabilities: {}, clientInfo: { name: "mcp-probe", version: "1" } } },
  { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} },
  { jsonrpc: "2.0", id: 3, method: "resources/list", params: {} },
  { jsonrpc: "2.0", id: 4, method: "resources/templates/list", params: {} },
  { jsonrpc: "2.0", id: 5, method: "resources/read", params: { uri: VERBS_URI } },
  { jsonrpc: "2.0", id: 6, method: "resources/read", params: { uri: SAMPLE_VERB_URI } },
];
for (const req of requests) {
  child.stdin.write(`${JSON.stringify(req)}\n`);
}

const replies = new Map();
let buf = "";
child.stdout.on("data", (chunk) => {
  buf += chunk;
  for (const line of buf.split("\n").slice(0, -1)) {
    let msg;
    try { msg = safeJsonParse(line); } catch { continue; }
    if (typeof msg?.id === "number") {
      replies.set(msg.id, { msg, line });
    }
    if (requests.every((req) => replies.has(req.id))) {
      clearTimeout(timer);
      child.kill();
      const initResult = verifyInitialize(replies.get(1).msg);
      const tools = verifyToolsList(replies.get(2).msg);
      const resources = verifyResources(
        replies.get(3).msg,
        replies.get(4).msg,
        replies.get(5).msg,
        replies.get(6).msg,
      );
      if (checkBudget) {
        const bytes = Buffer.byteLength(replies.get(2).line, "utf8");
        const percent = Number(((bytes * 100) / MAX_TOOLS_LIST_BYTES).toFixed(2));
        const ok = bytes * 100 < MAX_TOOLS_LIST_BYTES * maxPercent;
        process.stderr.write(
          `mcp-probe: tools/list is ${bytes}/${MAX_TOOLS_LIST_BYTES} bytes (${percent.toFixed(2)}%, target < ${maxPercent}%)\n`,
        );
        process.stdout.write(`${JSON.stringify({ tools, protocolVersion: initResult.protocolVersion, resources, bytes, maxBytes: MAX_TOOLS_LIST_BYTES, percent, maxPercent, ok })}\n`);
        process.exit(ok ? 0 : 1);
      }
      process.stdout.write(`${JSON.stringify({ tools, protocolVersion: initResult.protocolVersion, resources })}\n`);
      process.exit(0);
    }
  }
  buf = buf.slice(buf.lastIndexOf("\n") + 1);
});
child.on("exit", (code) => {
  clearTimeout(timer);
  fail(`cutd mcp exited (code ${code}) before answering all MCP probe requests`);
});
