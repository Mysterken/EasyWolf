#!/usr/bin/env node
// Loads the built browser player in a headless Chrome and checks what only a browser can show:
// the overlay is copied to its canvas only when it changes, both canvases come back after a lost
// graphics context or a hidden page, the two panels over a game open, scroll, resize and close and
// keep their moments across a reload, an archive's byte ranges skip the browser's HTTP cache, and a
// folder's files are fetched at addresses that name their contents.
//
// Build first (crates/wolf-web/build.sh), then: node tools/web_check.mjs [PAGE_DIR]
// PAGE_DIR holds index.html and pkg/ (default crates/wolf-web).
// Needs Node 22 or newer and an installed Chrome, Chromium or Edge (set CHROME to choose one).
// It serves the page and a few made-up files on 127.0.0.1 and downloads nothing.

import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32 } from "node:zlib";

const WEB = resolve(process.argv[2] ?? join(dirname(fileURLToPath(import.meta.url)), "../crates/wolf-web"));
const TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".wasm": "application/wasm" };
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** A zip holding one stored file. */
function zipOf(name, bytes) {
  const path = Buffer.from(name);
  const sizes = (header, at) => {
    header.writeUInt32LE(crc32(bytes), at);
    header.writeUInt32LE(bytes.length, at + 4);
    header.writeUInt32LE(bytes.length, at + 8);
    header.writeUInt16LE(path.length, at + 12);
  };
  const local = Buffer.alloc(30);
  local.writeUInt32LE(0x04034b50, 0);
  sizes(local, 14);
  const central = Buffer.alloc(46);
  central.writeUInt32LE(0x02014b50, 0);
  sizes(central, 16);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(central.length + path.length, 12);
  end.writeUInt32LE(local.length + path.length + bytes.length, 16);
  return Buffer.concat([local, path, bytes, central, path, end]);
}

const file = Buffer.from("not a game, only bytes to fetch");
const made = new Map([
  ["/zip/game.zip", zipOf("Data/readme.txt", file)],
  ["/folder/manifest.json", Buffer.from('["readme.txt"]')],
  ["/folder/versions.json", Buffer.from(JSON.stringify({
    "readme.txt": createHash("sha256").update(file).digest("hex").slice(0, 16),
  }))],
  ["/folder/Data/readme.txt", file],
]);

/** What the server was asked, as `{ url, headers }`. */
const asked = [];
const server = createServer((request, response) => {
  const url = new URL(request.url, "http://127.0.0.1");
  asked.push({ url: url.pathname + url.search, headers: request.headers });
  let body = made.get(url.pathname);
  if (!body) {
    const path = join(WEB, url.pathname === "/" ? "index.html" : url.pathname);
    if (path.startsWith(WEB) && extname(path) !== "" && existsSync(path)) body = readFileSync(path);
  }
  if (!body) return response.writeHead(404).end();
  const range = /^bytes=(\d+)-(\d+)$/.exec(request.headers.range ?? "");
  const headers = { "content-type": TYPES[extname(url.pathname) || ".html"] ?? "application/octet-stream" };
  let status = 200;
  if (range) {
    const [start, last] = [Number(range[1]), Math.min(Number(range[2]), body.length - 1)];
    headers["content-range"] = `bytes ${start}-${last}/${body.length}`;
    body = body.subarray(start, last + 1);
    status = 206;
  }
  headers["content-length"] = body.length;
  response.writeHead(status, headers).end(request.method === "HEAD" ? undefined : body);
});

function chromePath() {
  const found = [
    process.env.CHROME,
    "C:/Program Files/Google/Chrome/Application/chrome.exe",
    "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  ].find((path) => path && existsSync(path));
  if (!found) throw new Error("no Chrome, Chromium or Edge found; set CHROME to its path");
  return found;
}

/** A headless browser with one page, spoken to over the DevTools protocol. */
async function browser(profile) {
  const child = spawn(chromePath(), [
    "--headless=new", `--user-data-dir=${profile}`, "--remote-debugging-port=0", "--no-first-run",
    "--no-default-browser-check", "--mute-audio", "--window-size=800,600",
    // WebGL2 on a machine without a graphics card.
    "--enable-unsafe-swiftshader", "about:blank",
  ], { stdio: "ignore" });
  const portFile = join(profile, "DevToolsActivePort");
  for (let i = 0; i < 400 && !existsSync(portFile); i++) await sleep(25);
  await sleep(100);
  const [port, path] = readFileSync(portFile, "utf8").split("\n");
  const socket = new WebSocket(`ws://127.0.0.1:${port}${path.trim()}`);
  await new Promise((done, fail) => { socket.onopen = done; socket.onerror = fail; });
  let id = 0;
  const waiting = new Map();
  socket.onmessage = (message) => {
    const data = JSON.parse(message.data);
    const call = waiting.get(data.id);
    if (!call) return;
    waiting.delete(data.id);
    if (data.error) call.fail(new Error(data.error.message));
    else call.done(data.result);
  };
  const send = (method, params = {}, sessionId) => new Promise((done, fail) => {
    waiting.set(++id, { done, fail });
    socket.send(JSON.stringify({ id, method, params, sessionId }));
  });
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => send(method, params, sessionId);
  const evaluate = async (expression) =>
    (await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;
  const close = async () => {
    await send("Browser.close").catch(() => {});
    await sleep(500);
    child.kill();
  };
  const screenshot = async () => (await page("Page.captureScreenshot", { format: "png" })).data;
  /** Puts another tab in front of the page for as long as `whileHidden` takes. */
  const hide = async (whileHidden) => {
    const other = await send("Target.createTarget", { url: "about:blank" });
    await send("Target.activateTarget", { targetId: other.targetId });
    await whileHidden();
    await send("Target.closeTarget", { targetId: other.targetId });
    await send("Target.activateTarget", { targetId });
  };
  return { page, evaluate, screenshot, hide, close };
}

/** Waits until `condition` holds, for at most 20 seconds. */
async function until(what, condition) {
  for (let i = 0; i < 400; i++) {
    if (await condition()) return;
    await sleep(50);
  }
  throw new Error(`timed out waiting for ${what}`);
}

const failures = [];
const check = (holds, what) => {
  console.log(`${holds ? "ok  " : "FAIL"} ${what}`);
  if (!holds) failures.push(what);
};

/** The screen once it has stopped changing. */
async function settled(chrome) {
  let last = "";
  await until("a still screen", async () => {
    await sleep(200);
    const [before, now] = [last, await chrome.screenshot()];
    last = now;
    return before === now;
  });
  return last;
}

/** Whether the screen comes to equal `wanted`. */
const shows = (chrome, wanted) => until("the picture", async () => (await chrome.screenshot()) === wanted)
  .then(() => true, () => false);

// A browser that drops a hidden page's or a lost context's pixels drops the overlay's too, which
// a headless one does not by itself.
const WIPE_OVERLAY = `{ const overlay = document.getElementById("wolf-overlay");
  overlay.getContext("2d").clearRect(0, 0, overlay.width, overlay.height); }`;

/** Both canvases are as before after a lost graphics context and after a hidden page. */
async function repaints(chrome, state) {
  const before = await settled(chrome);
  const lost = await chrome.evaluate(`(() => {
    const gl = document.getElementById("wolf-canvas").getContext("webgl2");
    window.__context = gl?.getExtension("WEBGL_lose_context");
    window.__context?.loseContext();
    return Boolean(window.__context);
  })()`);
  if (!lost) return check(false, "the game is drawn with WebGL2");
  await sleep(300);
  await chrome.evaluate(WIPE_OVERLAY);
  const gone = (await chrome.screenshot()) !== before;
  await chrome.evaluate("window.__context.restoreContext()");
  check(gone && await shows(chrome, before), `the screen is back after a lost context, settings ${state}`);

  let hidden = false;
  await chrome.hide(async () => {
    await sleep(300);
    hidden = await chrome.evaluate(`document.visibilityState === "hidden"`);
    await chrome.evaluate(WIPE_OVERLAY);
  });
  check(hidden && await shows(chrome, before), `the screen is back after a hidden page, settings ${state}`);
}

/** Presses the key `code` once. */
async function press(chrome, code, keyCode) {
  for (const type of ["keyDown", "keyUp"]) {
    await chrome.page("Input.dispatchKeyEvent", { type, code, key: code, windowsVirtualKeyCode: keyCode });
  }
}

/** The moments the page keeps. */
const KEPT = `caches.keys().then(async (names) => {
  let count = 0;
  for (const name of names.filter((name) => name.startsWith("easywolf-moments:"))) {
    count += (await (await caches.open(name)).keys()).length;
  }
  return count;
})`;

/**
 * "Save anywhere" and "Message history" over the built-in room: each opens, is repainted like the
 * settings and closes back to the game, and the moments saved are kept across a reload.
 */
async function panels(chrome, open) {
  const closed = await settled(chrome);
  for (const [name, code, keyCode] of [["message history", "PageUp", 33], ["save anywhere", "PageDown", 34]]) {
    await press(chrome, code, keyCode);
    const opened = await settled(chrome);
    check(opened !== closed, `${code} opens ${name}`);
    await repaints(chrome, `${name} open`);
    await press(chrome, code, keyCode);
    check(await shows(chrome, closed), `${name} closes back to the game`);
  }

  await press(chrome, "PageDown", 34);
  const empty = await settled(chrome);
  await press(chrome, "ArrowDown", 40);
  for (let count = 1; count <= 6; count++) {
    await press(chrome, "Enter", 13);
    await until(`moment ${count}`, async () => (await chrome.evaluate(KEPT)) >= count);
    await settled(chrome);
  }
  check((await settled(chrome)) !== empty, "a saved moment is listed");

  const copies = await chrome.evaluate("window.__copies");
  await chrome.page("Emulation.setDeviceMetricsOverride",
    { width: 400, height: 640, deviceScaleFactor: 1, mobile: false });
  const redrawn = await until("a copy after a resize",
    async () => (await chrome.evaluate("window.__copies")) > copies).then(() => true, () => false);
  check(redrawn, "an open panel is drawn again after a resize, with no input");
  const tall = await settled(chrome);
  await chrome.page("Input.dispatchMouseEvent",
    { type: "mouseWheel", x: 200, y: 480, deltaX: 0, deltaY: 400 });
  check((await settled(chrome)) !== tall, "the list scrolls on a resized page");
  await repaints(chrome, "sheet scrolled");
  await chrome.page("Emulation.clearDeviceMetricsOverride");

  await open("?game=/room/&soundfont=&font=");
  await until("the overlay", () => chrome.evaluate("window.__copies > 0"));
  await settled(chrome);
  check((await chrome.evaluate(KEPT)) === 6, "the moments are kept after a reload");
  await press(chrome, "PageDown", 34);
  check((await settled(chrome)) !== empty, "and are listed after a reload");
  await press(chrome, "PageDown", 34);
}

async function main() {
  if (!existsSync(join(WEB, "pkg/wolf_web_bg.wasm"))) {
    throw new Error("crates/wolf-web/pkg is not built; run crates/wolf-web/build.sh first");
  }
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const base = `http://127.0.0.1:${server.address().port}/`;
  const profile = mkdtempSync(join(tmpdir(), "easywolf-web-check-"));
  const chrome = await browser(profile);
  try {
    await chrome.page("Page.enable");
    await chrome.page("Page.addScriptToEvaluateOnNewDocument", { source: `
      window.__copies = 0;
      const put = CanvasRenderingContext2D.prototype.putImageData;
      CanvasRenderingContext2D.prototype.putImageData = function (...args) {
        if (this.canvas.id === "wolf-overlay") window.__copies++;
        return put.apply(this, args);
      };` });
    const open = (query) => chrome.page("Page.navigate", { url: base + query });

    // No manifest at the folder named: the page runs its built-in room, which stands still.
    await open("?game=/room/&soundfont=&font=");
    await until("the overlay", () => chrome.evaluate("window.__copies > 0"));
    await sleep(1000);
    const before = await chrome.evaluate("window.__copies");
    await sleep(1000);
    const still = (await chrome.evaluate("window.__copies")) - before;
    check(still <= 5, `a still overlay is not copied again (${still} copies in a second)`);
    await repaints(chrome, "closed");
    const f2 = async () => {
      for (const type of ["keyDown", "keyUp"]) {
        await chrome.page("Input.dispatchKeyEvent", { type, code: "F2", key: "F2", windowsVirtualKeyCode: 113 });
      }
    };
    const closed = await settled(chrome);
    await f2();
    check((await settled(chrome)) !== closed, "F2 opens the settings");
    await repaints(chrome, "open");
    await f2();
    await settled(chrome);
    const copied = await chrome.evaluate("window.__copies");
    await chrome.page("Emulation.setDeviceMetricsOverride",
      { width: 640, height: 480, deviceScaleFactor: 1, mobile: false });
    const resized = await until("a copy after a resize",
      async () => (await chrome.evaluate("window.__copies")) > copied).then(() => true, () => false);
    check(resized, "a resized overlay is copied again");
    await chrome.page("Emulation.clearDeviceMetricsOverride");
    await panels(chrome, open);

    asked.length = 0;
    await open("?stream=/zip/game.zip&soundfont=&font=");
    const ranges = () => asked.filter((request) => request.headers.range);
    await until("a byte range", () => ranges().length > 0);
    await sleep(500);
    check(ranges().every((request) => request.headers["cache-control"] === "no-cache"),
      `byte ranges skip the HTTP cache (${ranges().length} asked)`);

    asked.length = 0;
    await open("?game=/folder/&soundfont=&font=");
    const files = () => asked.filter((request) => request.url.startsWith("/folder/Data/"));
    await until("the folder's file", () => files().length > 0);
    check(/\?v=[0-9a-f]{16}$/.test(files()[0].url),
      `a file's address names its contents (${files()[0].url})`);
  } finally {
    await chrome.close();
    server.close();
    server.closeAllConnections();
    rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
}

await main();
process.exit(failures.length === 0 ? 0 : 1);
