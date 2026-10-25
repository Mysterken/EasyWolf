#!/usr/bin/env node
// tools/atlas_check.js
// Headless browser checks of the parity atlas (docs/visual_parity_atlas.html): each named check
// opens the page in Chromium, drives it and asserts on what it shows and what it loads. The page
// and its data are git-ignored, so run `just golden-all` (or `just parity-report`) first.
//
//   NODE_PATH=<node_modules with playwright-core> node tools/atlas_check.js [--only a,b] [--page PATH]
//
// The page is served over http by `python3 -m http.server` from the repo root (the `file-protocol`
// check opens it from file:// itself). A check fails on a thrown error or on any console error it
// does not expect. Screenshots go to .targets/atlas_check/.
'use strict';

const { chromium } = require('playwright-core');
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const REPO = path.resolve(__dirname, '..');
const CHROME = process.env.ATLAS_CHROME
  || path.join(os.homedir(), '.cache/ms-playwright/chromium-1248/chrome-linux64/chrome');
const SHOTS = path.join(REPO, '.targets/atlas_check');

const args = process.argv.slice(2);
const flag = (name) => { const i = args.indexOf(name); return i >= 0 ? args[i + 1] : undefined; };
const only = flag('--only') ? flag('--only').split(',') : null;
const pagePath = flag('--page') || 'docs/visual_parity_atlas.html';

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

// --- helpers used by the checks -----------------------------------------------------------

/** Every image and script URL the page requests from now on. */
function requests(page) {
  const urls = [];
  page.on('request', (r) => { if (['image', 'script'].includes(r.resourceType())) urls.push(r.url()); });
  return urls;
}

/** Serves parity_manifest.js with `edit(data)` applied to window.PARITY_DATA. */
async function routeManifest(page, edit) {
  await page.route('**/parity_manifest.js*', async (route) => {
    const file = path.join(path.dirname(path.join(REPO, pagePath)), 'parity_manifest.js');
    const text = fs.readFileSync(file, 'utf8');
    const data = JSON.parse(text.slice(text.indexOf('=') + 1).trim().replace(/;$/, ''));
    edit(data);
    await route.fulfill({ contentType: 'text/javascript', body: 'window.PARITY_DATA = ' + JSON.stringify(data) + ';' });
  });
}

/** The page's manifest, as the checks' reference values. */
function manifest() {
  const text = fs.readFileSync(path.join(path.dirname(path.join(REPO, pagePath)), 'parity_manifest.js'), 'utf8');
  return JSON.parse(text.slice(text.indexOf('=') + 1).trim().replace(/;$/, ''));
}

async function settle(page) {
  await page.waitForLoadState('networkidle');
}

// --- checks -------------------------------------------------------------------------------

const checks = {
  async loads({ page, open }) {
    await open('');
    await settle(page);
    assert((await page.textContent('#vTitle')).trim().length > 0, 'no title');
    assert(await page.locator('#stageWrap img').count() > 0, 'no frame shown');
  },

  async 'maps-lazy'({ page, open, urls }) {
    await open('#mayoroba/c/01_title_screen');
    await settle(page);
    assert(!urls.some((u) => u.includes('parity_maps_')), 'map data loaded before the maps list was opened');
    await page.click('#listMaps');
    await page.waitForFunction(() => !document.querySelector('#rows').textContent.includes('Loading maps'));
    const loaded = urls.filter((u) => u.includes('parity_maps_'));
    assert(loaded.length === 1 && loaded[0].includes('parity_maps_mayoroba.js'), 'map data requests: ' + loaded.join(', '));
    assert(await page.locator('#rows button').count() > 100, 'a Wolf game maps not listed');
  },

  'maps-file-missing': {
    allowConsole: /parity_maps_sample|404|Failed to load resource/,
    async run({ page, open }) {
      await page.route('**/parity_maps_sample.js*', (route) => route.fulfill({ status: 404, body: '' }));
      await open('#sample/c/01_title_screen');
      await settle(page);
      await page.click('#listMaps');
      await page.waitForFunction(() => document.querySelector('#rows').textContent.includes('Map data not found'));
      await page.click('#listCheckpoints');
      assert(await page.locator('#rows button').count() > 0, 'checkpoints not listed after the failed map load');
      assert(await page.locator('#stageWrap img').count() > 0, 'no frame after the failed map load');
    },
  },

  async 'file-protocol'({ page }) {
    await page.goto('file://' + path.join(REPO, pagePath) + '#sample/c/01_title_screen');
    await page.click('#listMaps');
    await page.waitForFunction(() => document.querySelectorAll('#rows button').length > 0);
  },
};

// --- runner -------------------------------------------------------------------------------

function startServer() {
  return new Promise((resolve, reject) => {
    const server = spawn('python3', ['-u', '-m', 'http.server', '0', '--bind', '127.0.0.1', '-d', REPO],
      { stdio: ['ignore', 'pipe', 'pipe'] });
    const onData = (chunk) => {
      const m = String(chunk).match(/port (\d+)/);
      if (m) resolve({ server, port: Number(m[1]) });
    };
    server.stdout.on('data', onData);
    server.stderr.on('data', () => {});
    server.on('error', reject);
  });
}

async function main() {
  fs.mkdirSync(SHOTS, { recursive: true });
  const { server, port } = await startServer();
  const browser = await chromium.launch({ executablePath: CHROME });
  const base = `http://127.0.0.1:${port}/${pagePath}`;
  let failed = 0;
  try {
    for (const [name, entry] of Object.entries(checks)) {
      if (only && !only.includes(name)) continue;
      const check = typeof entry === 'function' ? { run: entry } : entry;
      const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, ...(check.context || {}) });
      const page = await context.newPage();
      const errors = [];
      page.on('console', (m) => { if (m.type() === 'error' && !(check.allowConsole && check.allowConsole.test(m.text()))) errors.push(m.text()); });
      page.on('pageerror', (e) => errors.push(String(e)));
      const urls = requests(page);
      const open = (hash) => page.goto(base + hash);
      try {
        await check.run({ page, context, open, urls, shot: (file) => page.screenshot({ path: path.join(SHOTS, file) }) });
        assert(errors.length === 0, 'console errors: ' + errors.join(' | '));
        console.log('ok   ' + name);
      } catch (error) {
        failed += 1;
        console.log('FAIL ' + name + ': ' + error.message.split('\n')[0]);
      }
      await context.close();
    }
  } finally {
    await browser.close();
    server.kill();
  }
  process.exit(failed ? 1 : 0);
}

module.exports = { assert, routeManifest, manifest, settle };
if (require.main === module) main();
