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
// does not expect. Screenshots go to `ATLAS_SHOTS` (defaults to a temporary directory).
'use strict';

const { chromium } = require('playwright-core');
const { spawn } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const REPO = path.resolve(__dirname, '..');
const CHROME = process.env.ATLAS_CHROME
  || path.join(os.homedir(), '.cache/ms-playwright/chromium-1248/chrome-linux64/chrome');
const SHOTS = process.env.ATLAS_SHOTS || path.join(os.tmpdir(), 'easywolf-atlas-check');

const args = process.argv.slice(2);
const flag = (name) => { const i = args.indexOf(name); return i >= 0 ? args[i + 1] : undefined; };
const only = flag('--only') ? flag('--only').split(',') : null;
const pagePath = flag('--page') || 'docs/visual_parity_atlas.html';
// A folder holding an older visual_parity_atlas.html and parity_manifest.js to serve instead
// (weight-report's "before" figures).
const baseline = flag('--baseline');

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

/** The image requests among `urls` from index `from` on, as decoded paths. */
const imagesSince = (urls, from) => urls.slice(from).filter((u) => /\.png(\?|$)/.test(u)).map((u) => decodeURIComponent(u));

/** A game's map list, from its parity_maps_<target>.js. */
function mapsOf(tid) {
  const file = path.join(path.dirname(path.join(REPO, pagePath)), `parity_maps_${tid}.js`);
  const text = fs.readFileSync(file, 'utf8');
  return JSON.parse(text.slice(text.lastIndexOf('] = ') + 4).trim().replace(/;$/, ''));
}

/** The first two maps of the UTF-8 3.x game with a split export, the first with events. */
function layeredMaps() {
  const maps = mapsOf('v300_utf8').filter((m) => m.layers && m.layers.length);
  const withEvents = maps.find((m) => m.event_count > 0 && m.layers.some((l) => l.kind === 'events'));
  return [withEvents, maps.find((m) => m !== withEvents)];
}

/** The checkpoint ids of a target, in list order. */
const checkpointIds = (tid) => manifest().targets[tid].checkpoints.map((c) => c.id);

/** The path of an image ref (without its version). */
const refPath = (ref) => ref.split('?v=')[0];

/** Sum of the response sizes the page receives while `action` runs and the network settles. */
async function bytesDuring(page, action) {
  let total = 0;
  const onResponse = async (r) => { try { total += (await r.body()).length; } catch (e) { /* redirects have no body */ } };
  page.on('response', onResponse);
  await action();
  await settle(page);
  await page.waitForTimeout(200);
  page.off('response', onResponse);
  return total;
}

// --- checks -------------------------------------------------------------------------------

const checks = {
  async loads({ page, open }) {
    await open('#v300_utf8/c/01_title_screen');
    await settle(page);
    assert((await page.textContent('#vTitle')).trim().length > 0, 'no title');
    assert(await page.locator('#stageWrap img').count() > 0, 'no frame shown');
  },

  async 'maps-lazy'({ page, open, urls }) {
    await open('#v300_utf8/c/01_title_screen');
    await settle(page);
    assert(!urls.some((u) => u.includes('parity_maps_')), 'map data loaded before the maps list was opened');
    await page.click('#listMaps');
    await page.waitForFunction(() => !document.querySelector('#rows').textContent.includes('Loading maps'));
    const loaded = urls.filter((u) => u.includes('parity_maps_'));
    assert(loaded.length === 1 && loaded[0].includes('parity_maps_v300_utf8.js'), 'map data requests: ' + loaded.join(', '));
    assert(await page.locator('#rows button').count() > 100, 'UTF-8 3.x game maps not listed');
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
      await page.waitForSelector('#stageWrap img', { timeout: 5000 });
    },
  },

  async 'mode-switch-no-request'({ page, open, urls }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    const from = urls.length;
    for (const key of ['1', '2', '3', '4', '2', '1']) {
      await page.keyboard.press(key);
      await page.waitForTimeout(80);
    }
    await settle(page);
    const fresh = imagesSince(urls, from);
    assert(fresh.length === 0, 'switching views requested ' + fresh.join(', '));
  },

  async 'neighbour-preloaded'({ page, open, urls }) {
    const ids = checkpointIds('sample');
    const i = ids.indexOf('05_main_menu');
    const next = manifest().targets.sample.checkpoints[i + 1];
    await open('#sample/c/05_main_menu');
    await settle(page);
    const seen = imagesSince(urls, 0);
    for (const ref of [next.engine_rel, next.native_rel]) {
      assert(seen.some((u) => u.includes(refPath(ref))), 'neighbour not preloaded: ' + refPath(ref));
    }
    const from = urls.length;
    await page.keyboard.press('ArrowDown');
    await settle(page);
    const again = imagesSince(urls, from).filter((u) => [next.engine_rel, next.native_rel].some((r) => u.includes(refPath(r))));
    assert(again.length === 0, 'neighbour requested again: ' + again.join(', '));
    assert((await page.textContent('#vTitle')).trim() === next.name, 'title is not the next checkpoint');
  },

  async 'rapid-navigation'({ page, open }) {
    const cps = manifest().targets.sample.checkpoints;
    await open('#sample/c/' + cps[0].id);
    await settle(page);
    for (let k = 0; k < 5; k += 1) await page.keyboard.press('ArrowDown');
    await settle(page);
    await page.waitForTimeout(300);
    const want = cps[5];
    assert((await page.textContent('#vTitle')).trim() === want.name, 'title is not ' + want.name);
    const engine = await page.getAttribute('#stageWrap .stage > .cell img[data-layer="engine"]', 'src');
    assert(engine && decodeURIComponent(engine).includes(refPath(want.engine_rel)), 'engine frame is ' + engine);
  },

  async 'resize-keeps-stage'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    const before = await page.$('#stageWrap .stage');
    assert(before, 'no stage');
    await page.setViewportSize({ width: 1000, height: 700 });
    await page.waitForTimeout(400);
    assert(await before.evaluate((n) => n.isConnected), 'the stage was rebuilt on resize');
    const fits = await page.evaluate(() => {
      const s = document.querySelector('#stageWrap .stage').getBoundingClientRect();
      const w = document.querySelector('#stageWrap').getBoundingClientRect();
      return s.width <= w.width + 1 && s.height <= w.height + 1 && s.width > 100;
    });
    assert(fits, 'the stage does not fit the stage area');
  },

  async 'weight-report'({ page, open }) {
    if (baseline) {
      await page.route('**/docs/visual_parity_atlas.html*', (route) => route.fulfill({ path: path.join(baseline, 'visual_parity_atlas.html') }));
      await page.route('**/docs/parity_manifest.js*', (route) => route.fulfill({ path: path.join(baseline, 'parity_manifest.js') }));
    }
    const startup = await bytesDuring(page, () => open('#sample/c/01_title_screen'));
    const one = await bytesDuring(page, () => page.click('#rows li:nth-child(3) button'));
    console.log(`     weight${baseline ? ' (baseline)' : ''}: startup ${(startup / 1024).toFixed(0)} KB, next checkpoint ${(one / 1024).toFixed(0)} KB`);
  },

  async 'footer-wording'({ page, open }) {
    await open('#sample/c/02_message_window');
    await settle(page);
    const foot = await page.textContent('#vFoot');
    for (const want of ['Native reference', 'Engine frame', 'Native runs (noise mask)', 'Score at the planned tick', 'Tick offset']) {
      assert(foot.includes(want), 'footer lacks ' + want);
    }
    for (const gone of ['Single-tick score', 'Engine tick vs plan', 'Native captures:']) {
      assert(!foot.includes(gone), 'footer still says ' + gone);
    }
    await open('#v200/c/02_nursery_entry');
    await page.waitForFunction(() => document.querySelector('#vFoot').textContent.includes('a single capture'));
    assert((await page.textContent('#vFoot')).includes('at the planned tick (no search)'), 'v2 game engine frame wording');
  },

  async 'tooltip-allowance'({ page, open }) {
    await open('#sample/c/02_message_window');
    await settle(page);
    const term = page.locator('#vFoot [data-term="allowance"]');
    await term.hover();
    await page.waitForSelector('#tip:not([hidden])', { timeout: 2000 });
    const text = await page.textContent('#tip');
    assert(text.includes('4×4') && text.includes('12 levels'), 'tooltip text: ' + text);
    await page.mouse.move(5, 5);
    await page.waitForSelector('#tip', { state: 'hidden', timeout: 2000 });
    await term.focus();
    await page.waitForSelector('#tip:not([hidden])', { timeout: 2000 });
    await page.keyboard.press('Escape');
    await page.waitForSelector('#tip', { state: 'hidden', timeout: 2000 });
  },

  async 'glossary-dialog'({ page, open }) {
    await open('#sample/c/02_message_window');
    await settle(page);
    await page.keyboard.press('?');
    await page.waitForSelector('#glossary[open]', { timeout: 2000 });
    const listed = await page.$$eval('#glossary dt', (dts) => dts.map((d) => d.textContent.trim()));
    const labels = await page.evaluate(() => [...document.querySelectorAll('#glossary dt')].length);
    assert(labels > 15, 'glossary lists ' + labels + ' terms');
    assert(listed.includes('Without the font allowance') && listed.includes('Tick offset'), 'glossary lacks terms');
    await page.keyboard.press('Escape');
    await page.waitForSelector('#glossary:not([open])', { state: 'attached', timeout: 2000 });
  },

  async 'no-null-text'({ page, open }) {
    await open('');
    await settle(page);
    const bad = /\bnull\b|undefined|NaN/;
    for (const [tid, t] of Object.entries(manifest().targets)) {
      for (const c of t.checkpoints) {
        await page.evaluate((h) => { location.hash = h; }, `#${tid}/c/${c.id}`);
        await page.waitForFunction((name) => document.querySelector('#vTitle').textContent.trim() === name, c.name);
        const text = await page.evaluate(() => document.body.innerText);
        const found = text.match(bad);
        assert(!found, `${tid}/${c.id}: page text has ` + (found && found[0]));
        const tips = await page.evaluate(() => [...document.querySelectorAll('[data-term]')].map((n) => {
          n.dispatchEvent(new FocusEvent('focus'));
          return n.dataset.term + ': ' + document.querySelector('#tip').textContent;
        }));
        const wrong = tips.find((s) => bad.test(s));
        assert(!wrong, `${tid}/${c.id}: tooltip ` + wrong);
      }
    }
  },

  async 'scene-notes'({ page, open }) {
    await open('');
    await settle(page);
    for (const [tid, t] of Object.entries(manifest().targets)) {
      for (const c of t.checkpoints) {
        await page.evaluate((h) => { location.hash = h; }, `#${tid}/c/${c.id}`);
        await page.waitForFunction((name) => document.querySelector('#vTitle').textContent.trim() === name, c.name);
        const note = await page.textContent('#vNote');
        for (const want of ['Scene', 'Observed difference', 'Cause']) assert(note.includes(want), `${tid}/${c.id}: no ${want} row`);
        assert(note.includes(c.scene.scene), `${tid}/${c.id}: scene text missing`);
      }
    }
  },

  async 'scene-stale'({ page, open }) {
    await routeManifest(page, (d) => { d.targets.sample.checkpoints.forEach((c) => { if (c.scene) { c.scene.stale = true; c.scene.written_at = 12.5; } }); });
    await open('#sample/c/02_message_window');
    await settle(page);
    assert((await page.textContent('#vNote')).includes('Written when the score was 12.5 %; may be stale.'), 'no stale line');
  },

  async 'checkpoint-grid'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.keyboard.press('g');
    await page.waitForTimeout(100);
    const grid = page.locator('#stageWrap .stage > .overlays .grid-overlay');
    assert(await grid.isVisible(), 'no tile grid on the checkpoint');
    const size = await grid.evaluate((n) => n.style.backgroundSize);
    assert(size === '5% 6.66667%', 'grid size ' + size);
  },

  async 'cluster-boxes'({ page, open }) {
    const c = manifest().targets.sample.checkpoints.find((x) => x.id === '05_main_menu');
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.keyboard.press('4');
    await page.waitForTimeout(150);
    const boxes = await page.locator('#stageWrap .cluster-box').count();
    assert(boxes === c.clusters.length, `${boxes} boxes for ${c.clusters.length} clusters`);
    const [px, x0, y0, x1, y1] = c.clusters[0];
    const foot = await page.textContent('#vFoot');
    assert(foot.includes(`#1 ${px} px at (${x0},${y0})-(${x1},${y1})`), 'footer lacks cluster #1');
    await page.click('#vFoot [data-cluster="0"]');
    await page.waitForTimeout(400);
    assert(await page.getAttribute('#zooms [data-zoom="2"]', 'aria-pressed') === 'true', 'zoom is not 2x');
    const visible = await page.evaluate(() => {
      const b = document.querySelector('#stageWrap .cluster-box').getBoundingClientRect();
      const w = document.querySelector('#stageWrap').getBoundingClientRect();
      return b.left >= w.left - 1 && b.right <= w.right + 1 && b.top >= w.top - 1 && b.bottom <= w.bottom + 1;
    });
    assert(visible, 'cluster #1 is not scrolled into view');
  },

  async 'mask-overlay'({ page, open, urls }) {
    const c = manifest().targets.sample.checkpoints.find((x) => x.id === '05_main_menu');
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.keyboard.press('m');
    await page.waitForTimeout(150);
    const mask = page.locator('#stageWrap .stage > img[data-layer="mask"]');
    assert(await mask.isVisible(), 'mask not shown');
    const requested = urls.filter((u) => decodeURIComponent(u).includes(refPath(c.mask_rel)));
    assert(requested.length === 1, 'mask requested ' + requested.length + ' times');
    await page.evaluate(() => { const r = document.querySelector('#maskOpacity'); r.value = '30'; r.dispatchEvent(new Event('input')); });
    const opacity = await mask.evaluate((n) => getComputedStyle(n).opacity);
    assert(Math.abs(Number(opacity) - 0.3) < 0.01, 'mask opacity ' + opacity);
    await page.keyboard.press('m');
    await page.waitForTimeout(150);
    assert(!(await mask.isVisible()), 'mask still shown');
  },

  async 'worst-tile-hover'({ page, open }) {
    const c = manifest().targets.sample.checkpoints.find((x) => x.id === '05_main_menu');
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.hover('#vFoot [data-row="worst_tile"]');
    const box = page.locator('#stageWrap .worst-tile-box');
    await box.waitFor({ state: 'visible', timeout: 2000 });
    const left = await box.evaluate((n) => n.style.left);
    assert(left === `${(c.worst_tile.x / c.width) * 100}%`, 'worst tile box at ' + left);
  },

  async 'save-catalog'({ page, open }) {
    await open('');
    await settle(page);
    const labels = await page.locator('#catalogs button').allTextContents();
    assert(/^Scripted Goldens \(\d+\)$/.test(labels[0]) && /^Save Catalog \(\d+\)$/.test(labels[1]) && /^Full Maps \(\d+\)$/.test(labels[2]), 'catalog toggle: ' + labels.join(' | '));
    await page.click('#listSaves');
    await page.waitForSelector('#saveBadges .badge');
    const total = Number(labels[1].match(/\d+/)[0]);
    assert(await page.locator('#rows button').count() === total, 'the catalog lists ' + total + ' checkpoints');
    assert(/^#[^/]+\/s\//.test(await page.evaluate(() => location.hash)), 'catalog hash');
    // the verdict filter narrows the list to the scored checkpoints that fail
    await page.click('#saveVerdict [data-v="fail"]');
    await page.waitForTimeout(100);
    const failed = await page.locator('#rows button .verdict').allTextContents();
    assert(failed.length > 0 && failed.every((v) => v === 'Below threshold'), 'verdict filter: ' + failed.join(','));
    await page.click('#saveAction [data-v="talk"]');
    await page.waitForTimeout(100);
    const sub = await page.locator('#rows button .row-sub').allTextContents();
    assert(sub.every((s) => s.includes('Talk')), 'action filter: ' + sub.join(','));
    // the viewer opens side by side with the class mask and the clusters over the native frame
    assert(await page.locator('#stageWrap .stage.mode-side.over').count() === 1, 'side-by-side stage');
    // a pending checkpoint says why it has no frames
    await page.click('#saveVerdict [data-v="pending"]');
    await page.waitForTimeout(100);
    await page.locator('#rows button').first().click();
    await page.waitForSelector('#stageWrap .save-status');
    // back to the walkthrough list
    await page.click('#listCheckpoints');
    await page.waitForSelector('#stageWrap img');
  },

  async 'legacy-manifest'({ page, open }) {
    await routeManifest(page, (d) => {
      for (const t of Object.values(d.targets)) {
        for (const c of t.checkpoints) { delete c.clusters; delete c.mask_rel; delete c.tick_slack; delete c.native_frames; }
      }
    });
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.keyboard.press('4');
    await page.waitForTimeout(150);
    assert(await page.locator('#stageWrap .stage > img[data-layer="diff"]').isVisible(), 'diff image not shown');
    assert(!(await page.locator('#clustersControl').isVisible()), 'clusters control shown');
    assert(!(await page.locator('#maskControl').isVisible()), 'mask control shown');
  },

  async 'wipe-keys'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    const handle = page.locator('#stageWrap .handle');
    const now = async () => Number(await handle.getAttribute('aria-valuenow'));
    await handle.focus();
    await page.keyboard.press('Home');
    assert(await now() === 0, 'Home: ' + await now());
    await page.keyboard.press('End');
    assert(await now() === 100, 'End: ' + await now());
    await page.keyboard.press('Shift+ArrowLeft');
    assert(await now() === 90, 'Shift+ArrowLeft: ' + await now());
    await page.keyboard.press('ArrowLeft');
    assert(await now() === 88, 'ArrowLeft: ' + await now());
    await handle.dblclick();
    // pointer moves land on the next animation frame
    await page.waitForFunction(() => document.querySelector('#stageWrap .handle').getAttribute('aria-valuenow') === '50', null, { timeout: 1000 })
      .catch(() => {});
    assert(await now() === 50, 'double-click: ' + await now());
  },

  async 'wipe-follow'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.keyboard.press('f');
    const r = await page.locator('#stageWrap .stage > .cell.engine').boundingBox();
    await page.mouse.move(r.x + r.width * 0.25, r.y + r.height / 2);
    await page.waitForTimeout(100);
    const now = Number(await page.getAttribute('#stageWrap .handle', 'aria-valuenow'));
    assert(Math.abs(now - 25) <= 1, 'follow: ' + now);
  },

  async 'wipe-orientation'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.keyboard.press('o');
    await page.waitForTimeout(100);
    assert(await page.locator('#stageWrap .stage.wipe-h').count() === 1, 'no wipe-h class');
    const clip = await page.locator('#stageWrap .stage > .cell.native').evaluate((n) => getComputedStyle(n).clipPath);
    assert(/^inset\(50%( 0(px)?){1,3}\)$/.test(clip), 'clip-path ' + clip);
  },

  async 'wipe-labels-fade'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    const opacity = (sel) => page.locator(sel).evaluate((n) => Number(getComputedStyle(n).opacity));
    assert(await opacity('#stageWrap .stage > .cell.engine .tag') === 1, 'engine tag faded at 50');
    assert(await opacity('#stageWrap .stage > .cell.native .tag') === 1, 'native tag faded at 50');
    await page.locator('#stageWrap .handle').focus();
    await page.keyboard.press('Home');
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('ArrowRight');
    await page.waitForTimeout(400);
    assert(await opacity('#stageWrap .stage > .cell.engine .tag') < 0.5, 'engine tag not faded at 4');
  },

  blink: {
    async run({ page, open }) {
      const shownTag = () => page.evaluate(() => [...document.querySelectorAll('#stageWrap .stage > .cell .tag')]
        .filter((n) => getComputedStyle(n).display !== 'none' && getComputedStyle(n.parentElement).visibility !== 'hidden')
        .map((n) => n.textContent).join(','));
      await open('#sample/c/05_main_menu');
      await settle(page);
      await page.keyboard.press('5');
      await page.waitForTimeout(50);
      if (await page.isChecked('#blinkAuto')) await page.click('#blinkAuto');
      await page.evaluate(() => document.activeElement.blur());
      const first = await shownTag();
      await page.keyboard.press('Space');
      await page.waitForTimeout(50);
      const second = await shownTag();
      assert(new Set([first, second]).size === 2 && [first, second].every((s) => ['EASYWolf', 'Game.exe'].includes(s)), `tags ${first} / ${second}`);
      await page.click('#blinkAuto');
      const a = await shownTag();
      await page.waitForFunction((before) => {
        const shown = [...document.querySelectorAll('#stageWrap .stage > .cell .tag')]
          .filter((n) => getComputedStyle(n).display !== 'none' && getComputedStyle(n.parentElement).visibility !== 'hidden')
          .map((n) => n.textContent).join(',');
        return shown !== before;
      }, a, { timeout: 600 });
    },
  },

  'blink-reduced-motion': {
    context: { reducedMotion: 'reduce' },
    async run({ page, open }) {
      await open('#sample/c/05_main_menu');
      await settle(page);
      await page.keyboard.press('5');
      await page.waitForTimeout(50);
      assert(!(await page.isChecked('#blinkAuto')), 'Auto is on under reduced motion');
    },
  },

  async loupe({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.keyboard.press('l');
    const r = await page.locator('#stageWrap .stage > .cell.engine').boundingBox();
    await page.mouse.move(r.x + 100, r.y + 80);
    await page.waitForTimeout(100);
    const loupe = page.locator('#stageWrap .loupe');
    const box = await loupe.boundingBox();
    assert(box && Math.abs(box.width - 160) < 2 && Math.abs(box.height - 160) < 2, 'loupe size ' + JSON.stringify(box));
    assert(Math.abs(box.x + 80 - (r.x + 100)) < 2 && Math.abs(box.y + 80 - (r.y + 80)) < 2, 'loupe not centred on the pointer');
  },

  async 'overview-landing'({ page, open }) {
    const o = manifest().overview;
    await open('');
    await settle(page);
    assert(await page.locator('#overview').isVisible(), 'Overview not shown on a page without a hash');
    const text = await page.textContent('#overview');
    assert(text.includes(`${o.passed} / ${o.checkpoints}`), 'pass count tile');
    assert(text.includes(o.parity_index.toFixed(2)), 'parity index tile');
    assert(text.includes('read it with the pass count'), 'parity index caveat');
  },

  async 'overview-strip-click'({ page, open }) {
    const cps = manifest().targets.sample.checkpoints;
    const lowest = cps.reduce((a, b) => (b.similarity < a.similarity ? b : a));
    await open('#overview');
    await settle(page);
    await page.click(`#overview [data-dot="sample/${lowest.id}"]`, { force: true });
    await page.waitForFunction((id) => location.hash === '#sample/c/' + id, lowest.id);
    await page.waitForFunction((name) => document.querySelector('#vTitle').textContent.trim() === name, lowest.name);
  },

  async 'overview-health-filter'({ page, open }) {
    const all = Object.values(manifest().targets).flatMap((t) => t.checkpoints);
    const want = all.filter((c) => c.timing_suspect).length;
    await open('#overview');
    await settle(page);
    await page.click('#overview [data-health="timing_suspect"]');
    await page.waitForFunction(() => !document.querySelector('#overview') || document.querySelector('#overview').hidden);
    const rows = await page.locator('#rows button').count();
    assert(rows === want, `${rows} rows for ${want} timing suspects`);
  },

  async 'overview-history-empty'({ page, open }) {
    await routeManifest(page, (d) => { d.history = []; });
    await open('#overview');
    await settle(page);
    assert((await page.textContent('#overview')).includes('History starts with the next run.'), 'no empty-history text');
  },

  async 'overview-missing-data'({ page, open }) {
    await routeManifest(page, (d) => { delete d.overview; });
    await open('#overview');
    await settle(page);
    assert((await page.textContent('#overview')).includes('Overview data missing'), 'no message without overview data');
  },

  async 'overview-no-comparable'({ page, open }) {
    await routeManifest(page, (d) => {
      Object.assign(d.overview, { passed: 0, checkpoints: 0, parity_index: null, strict_index: null, shortfall: 0, pixel_perfect: 0, per_target: {}, by_class: {}, allowance_top: [] });
      d.overview.health.lowest_judged = null;
    });
    await open('#overview');
    await settle(page);
    const text = await page.textContent('#overview');
    assert(text.includes('0 / 0') && text.includes('n/a') && !/NaN|undefined|null/.test(text), 'overview text: ' + text.slice(0, 200));
  },

  'overview-phone': {
    context: { viewport: { width: 390, height: 800 } },
    async run({ page, open, shot }) {
      await open('#overview');
      await settle(page);
      const fits = await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth);
      await shot('overview-phone.png');
      assert(fits, 'horizontal scroll at phone width');
    },
  },

  async 'map-preview-first'({ page, open, urls }) {
    const [m] = layeredMaps();
    await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
    await settle(page);
    const seen = imagesSince(urls, 0);
    assert(seen.some((u) => u.includes(refPath(m.preview_rel))), 'preview not loaded');
    assert(!seen.some((u) => /\/layers\/[^?]*\/layer\d/.test(u)), 'layer images loaded at Fit: ' + seen.filter((u) => /layer\d/.test(u)).join(', '));
  },

  async 'map-layers-lazy'({ page, open, urls }) {
    const [m, other] = layeredMaps();
    await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
    await settle(page);
    await page.click('#layersToggle');
    await settle(page);
    const shown = m.layers.filter((l) => l.kind !== 'collision');
    for (const l of shown) {
      const n = imagesSince(urls, 0).filter((u) => u.includes(refPath(l.rel))).length;
      assert(n === 1, `${l.id} requested ${n} times`);
    }
    const collision = m.layers.find((l) => l.kind === 'collision');
    assert(!imagesSince(urls, 0).some((u) => u.includes(refPath(collision.rel))), 'collision loaded while hidden');
    await page.check('#layersPanel [data-layer-row="collision"] input[type="checkbox"]');
    await settle(page);
    assert(imagesSince(urls, 0).filter((u) => u.includes(refPath(collision.rel))).length === 1, 'collision not loaded once');
    await page.evaluate((h) => { location.hash = h; }, '#v300_utf8/m/' + encodeURIComponent(other.filename));
    await settle(page);
    const left = await page.$$eval('#stageWrap img[data-layer-id]', (imgs) => imgs.map((i) => i.getAttribute('src')));
    assert(!left.some((s) => m.layers.some((l) => decodeURIComponent(s).includes(refPath(l.rel)))), 'previous map layers still in the page');
  },

  async 'map-solo-isolate'({ page, open }) {
    const [m] = layeredMaps();
    await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
    await settle(page);
    await page.click('#layersToggle');
    await settle(page);
    const visible = () => page.$$eval('#stageWrap img[data-layer-id]', (imgs) => imgs.filter((i) => getComputedStyle(i).display !== 'none').map((i) => i.dataset.layerId));
    await page.click('#layersPanel [data-layer-row="layer1"] [data-solo]');
    const solo = await visible();
    assert(solo.length === 1 && solo[0] === 'layer1', 'solo shows ' + solo.join(','));
    await page.click('#layersPanel [data-layer-row="layer1"] [data-solo]');
    await page.hover('#layersPanel [data-layer-row="layer0"]');
    await page.waitForTimeout(600); // the layers fade over 0.4 s
    const opacities = await page.$$eval('#stageWrap img[data-layer-id]', (imgs) => imgs.filter((i) => getComputedStyle(i).display !== 'none')
      .map((i) => [i.dataset.layerId, Number(getComputedStyle(i).opacity)]));
    assert(opacities.every(([id, o]) => (id === 'layer0' ? o === 1 : Math.abs(o - 0.25) < 0.01)), 'isolate: ' + JSON.stringify(opacities));
  },

  async 'map-event-hover'({ page, open, urls }) {
    const [m] = layeredMaps();
    await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
    await settle(page);
    await page.click('#layersToggle');
    await settle(page);
    const detail = await page.evaluate((key) => window.PARITY_MAP_DETAIL && window.PARITY_MAP_DETAIL[key], 'v300_utf8/' + m.stem);
    assert(detail && detail.events.length, 'no map detail loaded');
    const e = detail.events[0];
    const box = await page.locator('#stageWrap .stage.mp').boundingBox();
    await page.mouse.move(box.x + ((e.x + 0.5) / detail.width) * box.width, box.y + ((e.y + 0.5) / detail.height) * box.height);
    await page.waitForSelector('#tip:not([hidden])', { timeout: 2000 });
    const text = await page.textContent('#tip');
    assert(text.includes(`#${e.id}`) && text.includes(e.name), 'tooltip: ' + text);
    assert(urls.filter((u) => u.includes(refPath(m.detail_rel))).length === 1, 'map.js not requested once');
  },

  async 'map-opacity-keys'({ page, open }) {
    const [m] = layeredMaps();
    await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
    await settle(page);
    await page.click('#layersToggle');
    await settle(page);
    const slider = '#layersPanel [data-layer-row="layer0"] input[type="range"]';
    await page.focus(slider);
    for (let k = 0; k < 10; k += 1) await page.keyboard.press('ArrowLeft');
    const state = await page.evaluate((sel) => {
      const r = document.querySelector(sel);
      return { value: r.value, focused: document.activeElement === r };
    }, slider);
    assert(state.value === '90' && state.focused, 'slider after 10 steps: ' + JSON.stringify(state));
    const opacity = await page.$eval('#stageWrap img[data-layer-id="layer0"]', (i) => i.style.opacity);
    assert(opacity === '0.9', 'layer0 opacity ' + opacity);
  },

  async 'map-autotile-play'({ page, open }) {
    const m = mapsOf('sample').find((x) => x.layers && Object.keys(x.frames || {}).length);
    assert(m, 'no Sample map with animated autotiles');
    await open('#sample/m/' + encodeURIComponent(m.filename));
    await settle(page);
    await page.click('#layersToggle');
    await settle(page);
    const row = await page.$('#layersPanel [data-layer-row="layer0"]');
    const before = await page.textContent('#autotileFrame');
    await page.click('#autotilePlay');
    await page.waitForFunction((b) => document.querySelector('#autotileFrame').textContent !== b, before, { timeout: 3000 });
    assert(await row.evaluate((n) => n.isConnected), 'the panel was rebuilt while playing');
    assert((await page.textContent('#autotilePlay')).trim() === 'Pause', 'play button not toggled');
  },

  'map-build-up': {
    context: { reducedMotion: 'reduce' },
    async run({ page, open }) {
      const [m] = layeredMaps();
      await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
      await settle(page);
      await page.click('#layersToggle');
      await settle(page);
      await page.click('#buildUp');
      const want = m.layers.filter((l) => l.kind !== 'collision').map((l) => l.id);
      await page.waitForFunction((ids) => ids.every((id) => {
        const img = document.querySelector(`#stageWrap img[data-layer-id="${id}"]`);
        return img && getComputedStyle(img).display !== 'none' && Number(getComputedStyle(img).opacity) === 1;
      }), want, { timeout: 5000 });
      const transition = await page.$eval('#stageWrap img[data-layer-id]', (i) => getComputedStyle(i).transitionDuration);
      assert(/^0s(, 0s)*$/.test(transition), 'transition under reduced motion: ' + transition);
    },
  },

  async 'map-flat-fallback'({ page, open }) {
    await page.route('**/parity_maps_v300_utf8.js*', async (route) => {
      const file = path.join(path.dirname(path.join(REPO, pagePath)), 'parity_maps_v300_utf8.js');
      await route.fulfill({ contentType: 'text/javascript', body: fs.readFileSync(file, 'utf8').replace(/"layers":\[[^\]]*\]/g, '"layers":null') });
    });
    const [m] = layeredMaps();
    await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
    await settle(page);
    assert(await page.locator('#stageWrap img').count() >= 1, 'no flat image');
    assert((await page.textContent('#vFoot')).includes('Flat render only: run just render-all-maps'), 'no fallback text');
  },

  async 'shortcut-modifiers'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    for (const key of ['Control+c', 'Control+f', 'Meta+m', 'Alt+g']) await page.keyboard.press(key);
    await page.waitForTimeout(100);
    const toggles = await page.evaluate(() => ['clustersToggle', 'followToggle', 'maskToggle', 'grid'].map((id) => document.getElementById(id).checked));
    assert(toggles.every((on) => !on), 'a modified key toggled ' + JSON.stringify(toggles));
    const [m] = layeredMaps();
    await open('#v300_utf8/m/' + encodeURIComponent(m.filename));
    await settle(page);
    await page.click('#layersToggle');
    await page.focus('#layersPanel [data-layer-row="layer0"] select');
    await page.keyboard.press('g');
    assert(!(await page.isChecked('#grid')), 'a key typed in a select toggled the grid');
  },

  async 'diff-term-wording'({ page, open }) {
    await open('#sample/c/05_main_menu');
    await settle(page);
    await page.focus('#modes [data-mode="diff"]');
    const text = await page.textContent('#tip');
    assert(text.includes('engine frame') && !text.includes('native frame dimmed'), 'Differences explanation: ' + text);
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
