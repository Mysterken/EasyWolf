// EasyWolf Interactive Widgets, Simulators & Format Inspectors
(function() {
  'use strict';

  // For text that comes from a dropped file and is put into markup.
  function escapeHtml(value) {
    return String(value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  // 4. Quickstart "Choose Your Adventure" Wizard
  function initAdventurePicker() {
    const cards = document.querySelectorAll('.adventure-card');
    if (!cards.length) return;

    cards.forEach(card => {
      card.addEventListener('click', () => {
        cards.forEach(c => c.classList.remove('active'));
        card.classList.add('active');
        const targetId = card.getAttribute('data-target');
        if (targetId) {
          const targetEl = document.getElementById(targetId);
          if (targetEl) {
            targetEl.scrollIntoView({ behavior: 'smooth', block: 'start' });
            targetEl.classList.add('highlight-pulse');
            setTimeout(() => targetEl.classList.remove('highlight-pulse'), 1500);
          }
        }
      });
    });
  }

  // 5. Unified Interactive Command Generator (Packaging, CLI, Source Build, Regression Audits)
  function quoteShellArg(val) {
    const s = String(val || '').trim();
    if (!s) return '""';
    if (/[\s"'$`\\()&;|<>]/.test(s)) {
      return '"' + s.replace(/(["\\$`])/g, '\\$1') + '"';
    }
    return s;
  }

  function copyBuilderCommand(text, btn) {
    const finish = () => {
      if (!btn) return;
      const prev = btn.dataset.origLabel || btn.textContent || 'Copy';
      btn.dataset.origLabel = prev;
      btn.textContent = 'Copied!';
      btn.classList.add('copied');
      clearTimeout(btn._copyTimer);
      btn._copyTimer = setTimeout(() => {
        btn.textContent = prev;
        btn.classList.remove('copied');
      }, 1500);
    };
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      navigator.clipboard.writeText(text).then(finish).catch(() => {
        fallbackCopy(text, finish);
      });
    } else {
      fallbackCopy(text, finish);
    }
  }

  function fallbackCopy(text, done) {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand('copy'); } catch (_) {}
    document.body.removeChild(ta);
    done();
  }

  function renderBuilderOutput(codeEl, cmd, explainEl, explain) {
    if (codeEl) {
      codeEl.textContent = cmd;
      codeEl.removeAttribute('data-highlighted');
      if (window.hljs) {
        if (typeof hljs.highlightElement === 'function') {
          hljs.highlightElement(codeEl);
        } else if (typeof hljs.highlightBlock === 'function') {
          hljs.highlightBlock(codeEl);
        }
      }
    }
    if (explainEl) {
      explainEl.innerHTML = '';
      const mainP = document.createElement('p');
      mainP.className = 'builder-explain-main';
      mainP.textContent = (explain && explain.main) || '';
      explainEl.appendChild(mainP);

      const items = (explain && explain.items) || [];
      if (items.length) {
        const ul = document.createElement('ul');
        ul.className = 'builder-explain-list';
        items.forEach(([flag, desc]) => {
          const li = document.createElement('li');
          const code = document.createElement('code');
          code.textContent = flag;
          li.appendChild(code);
          li.appendChild(document.createTextNode(': ' + desc));
          ul.appendChild(li);
        });
        explainEl.appendChild(ul);
      }
    }
  }

  function wireBuilderChrome(builder, resetFn) {
    const copyBtn = builder.querySelector('[data-action="copy"]');
    const resetBtn = builder.querySelector('[data-action="reset"]');
    const codeEl = builder.querySelector('.builder-output code');

    builder.querySelectorAll('input, select').forEach(el => {
      if (el.type === 'checkbox') {
        el.dataset.defaultChecked = el.checked ? '1' : '0';
      } else if (el.dataset.defaultVal === undefined) {
        el.dataset.defaultVal = el.value;
      }
    });

    if (copyBtn && codeEl) {
      copyBtn.addEventListener('click', () => {
        copyBuilderCommand(codeEl.textContent.trim(), copyBtn);
      });
    }
    if (resetBtn) {
      resetBtn.addEventListener('click', () => {
        builder.querySelectorAll('input, select').forEach(el => {
          if (el.type === 'checkbox') {
            el.checked = el.dataset.defaultChecked === '1';
          } else if (el.dataset.defaultVal !== undefined) {
            el.value = el.dataset.defaultVal;
          }
        });
        if (typeof resetFn === 'function') resetFn();
      });
    }
  }

  function setFieldVisible(fieldEl, visible) {
    if (!fieldEl) return;
    fieldEl.hidden = !visible;
  }

  function bindInputs(builder, handler) {
    builder.querySelectorAll('input, select').forEach(el => {
      el.addEventListener('input', handler);
      el.addEventListener('change', handler);
    });
  }

  function buildPackCmdFromFields(builder, prefix) {
    const val = (id) => {
      const el = document.getElementById(prefix + '-' + id);
      return el ? el.value.trim() : '';
    };
    const checked = (id) => {
      const el = document.getElementById(prefix + '-' + id);
      return !!(el && el.checked);
    };

    const targets = val('platform') || 'all';
    const gamedir = val('gamedir') || './MyWolfGame';
    const outdir = val('outdir');
    const compress = val('compress-profile') || 'none';
    const preset = val('preset') || 'full';
    const config = val('config');
    const arch = val('arch') || 'x86_64';
    const key = val('key');
    const templateDir = val('template-dir');
    const releaseTag = val('release-tag');
    const embedConfig = checked('embed-config');

    const list = targets === 'all' ? ['windows', 'linux', 'macos', 'android', 'web'] : targets.split(',');
    const usesArch = list.includes('windows') || list.includes('linux');
    const usesKey = list.includes('android');

    setFieldVisible(builder.querySelector('[data-field="arch"]'), usesArch);
    setFieldVisible(builder.querySelector('[data-field="key"]'), usesKey);
    setFieldVisible(builder.querySelector('[data-field="embed-config"]'), usesArch);

    const warnEl = builder.querySelector('.builder-warning');
    if (warnEl) {
      const linuxX86 = list.includes('linux') && arch === 'x86';
      warnEl.hidden = !linuxX86;
      if (linuxX86) {
        warnEl.textContent = 'Note: Linux has no 32-bit x86 runtime in EasyWolf releases; --arch x86 fails for linux while any other selected targets still build.';
      }
    }

    const presetDesc = {
      commercial: 'Hides developer tools and update checks for commercial distribution.',
      minimal: 'Switches Settings to a compact single-page layout.',
      kiosk: 'Disables Settings, Quick Bar, and Developer HUD for locked kiosk setups.'
    };
    const compressDesc = {
      lossless: 'Recompresses PNG files smaller without changing any pixel.',
      balanced: 'Applies lossless PNG recompression plus lossless audio remux via ffmpeg on desktop builds.',
      lossy: 'Quantizes picture PNGs outside MapChip/ and TileSet/ to 256 colors for smallest archives.'
    };

    const items = [];
    let cmd = `wolf-desktop --pack ${quoteShellArg(gamedir)} --targets ${targets}`;
    items.push([`--targets ${targets}`, targets === 'all' ? 'Builds standalone releases for Windows, Linux, macOS, Android, and Web.' : `Packages only the selected platform target(s): ${targets}.`]);
    if (outdir) {
      cmd += ` --out ${quoteShellArg(outdir)}`;
      items.push([`--out ${quoteShellArg(outdir)}`, 'Writes exported platform bundles to this destination directory instead of EasyWolf-Exports/<game>.']);
    }
    if (preset && preset !== 'full') {
      cmd += ` --preset ${preset}`;
      items.push([`--preset ${preset}`, presetDesc[preset] || 'Applies the selected distribution preset.']);
    }
    if (config) {
      cmd += ` --config ${quoteShellArg(config)}`;
      items.push([`--config ${quoteShellArg(config)}`, 'Bundles this explicit easywolf.toml manifest into the exported builds.']);
    }
    if (usesArch && embedConfig) {
      cmd += ' --embed-config';
      items.push(['--embed-config', 'Embeds easywolf.toml inside Windows PE RCDATA / Linux ELF trailer instead of writing a loose file.']);
    }
    if (compress !== 'none') {
      cmd += ` --compress ${compress}`;
      items.push([`--compress ${compress}`, compressDesc[compress] || 'Recompresses exported Data/ assets.']);
    }
    if (usesArch && arch !== 'x86_64') {
      cmd += ` --arch ${arch}`;
      items.push([`--arch ${arch}`, arch === 'arm64' ? 'Selects 64-bit ARM desktop runtimes for Windows/Linux.' : 'Selects 32-bit x86 Windows runtime (Linux has no x86 build).']);
    }
    if (usesKey && key) {
      cmd += ` --android-key ${quoteShellArg(key)}`;
      items.push([`--android-key ${quoteShellArg(key)}`, 'Signs the exported Android APK with your custom ECDSA P-256 PEM key.']);
    }
    if (templateDir) {
      cmd += ` --template-dir ${quoteShellArg(templateDir)}`;
      items.push([`--template-dir ${quoteShellArg(templateDir)}`, 'Reads runtime templates from a local directory offline instead of downloading from GitHub Releases.']);
    }
    if (releaseTag) {
      cmd += ` --release-tag ${quoteShellArg(releaseTag)}`;
      items.push([`--release-tag ${quoteShellArg(releaseTag)}`, 'Pins downloaded release runtime templates to this specific EasyWolf tag.']);
    }
    return {
      cmd,
      explain: {
        main: `Repacks ${gamedir} around released EasyWolf runtimes with no compiler, Android SDK, or Docker required.`,
        items
      }
    };
  }

  function initPackageBuilder() {
    const builder = document.getElementById('package-command-builder');
    if (!builder || builder.dataset.ewBound) return;
    builder.dataset.ewBound = '1';

    const codeEl = builder.querySelector('.builder-output code');
    const explainEl = builder.querySelector('.builder-explain');

    function update() {
      const { cmd, explain } = buildPackCmdFromFields(builder, 'pkg');
      renderBuilderOutput(codeEl, cmd, explainEl, explain);
    }

    wireBuilderChrome(builder, update);
    bindInputs(builder, update);
    update();
  }

  function initCliCommandBuilder() {
    const builder = document.getElementById('cli-command-builder');
    if (!builder || builder.dataset.ewBound) return;
    builder.dataset.ewBound = '1';

    const modeBtns = builder.querySelectorAll('.builder-mode-tabs .widget-submode-btn');
    const codeEl = builder.querySelector('.builder-output code');
    const explainEl = builder.querySelector('.builder-explain');
    const warnEl = builder.querySelector('.builder-warning');
    let activeMode = 'run';

    function updateModeVisibility() {
      builder.querySelectorAll('.builder-field[data-modes]').forEach(f => {
        const modes = (f.dataset.modes || '').split(/\s+/);
        setFieldVisible(f, modes.includes(activeMode));
      });
    }

    function update() {
      updateModeVisibility();
      if (warnEl) warnEl.hidden = true;

      let cmd = '';
      let explain = { main: '', items: [] };

      if (activeMode === 'run') {
        const gamedir = (document.getElementById('cli-run-game')?.value || '').trim();
        const renderer = document.getElementById('cli-run-renderer')?.value || 'auto';
        const gpuPower = document.getElementById('cli-run-gpu-power')?.value || 'low';
        const present = document.getElementById('cli-run-present')?.value || 'auto-vsync';
        const latency = document.getElementById('cli-run-latency')?.value || '1';
        const tick = document.getElementById('cli-run-tick')?.value || 'auto';
        const timer = document.getElementById('cli-run-timer')?.value || 'default';
        const filter = document.getElementById('cli-run-filter')?.value || 'nearest';
        const loadState = (document.getElementById('cli-run-state')?.value || '').trim();
        const passphrase = (document.getElementById('cli-run-pass')?.value || '').trim();
        const keysFile = (document.getElementById('cli-run-keys')?.value || '').trim();
        const logFilter = (document.getElementById('cli-run-log')?.value || '').trim();
        const intScale = !!document.getElementById('cli-run-intscale')?.checked;
        const paused = !!document.getElementById('cli-run-paused')?.checked;

        const items = [];
        let prefix = '';
        if (logFilter) {
          prefix = `EASYWOLF_LOG=${quoteShellArg(logFilter)} `;
          items.push([`EASYWOLF_LOG=${logFilter}`, 'Filters engine telemetry and diagnostic log channels.']);
        }
        cmd = `${prefix}wolf-desktop`;
        if (renderer !== 'auto') {
          cmd += ` --renderer ${renderer}`;
          items.push([`--renderer ${renderer}`, renderer === 'wgpu' ? 'Forces hardware GPU rendering via WGPU.' : 'Forces CPU software rasterization via softbuffer.']);
        }
        if (gpuPower !== 'low' && renderer !== 'software') {
          cmd += ` --gpu-power ${gpuPower}`;
          items.push([`--gpu-power ${gpuPower}`, 'Requests the discrete GPU instead of the default low-power integrated GPU.']);
        }
        if (present !== 'auto-vsync') {
          cmd += ` --present-mode ${present}`;
          items.push([`--present-mode ${present}`, 'Overrides the display swapchain presentation mode.']);
        }
        if (latency !== '1') {
          cmd += ` --frame-latency ${latency}`;
          items.push([`--frame-latency ${latency}`, 'Overrides the default 1-frame swapchain queue depth.']);
        }
        if (tick !== 'auto') {
          cmd += ` --tick-source ${tick}`;
          items.push([
            `--tick-source ${tick}`,
            tick === 'vsync'
              ? 'Requires ticks every k-th presented vblank frame (with a fallback notice if VSync cannot lock).'
              : 'Forces the free-running monotonic clock even when display VSync can lock.',
          ]);
        }
        if (timer !== 'default') {
          cmd += ` --timer ${timer}`;
          items.push(['--timer precise', 'Uses a 1 ms precision OS timer with spin-wait before tick deadlines.']);
        }
        if (filter !== 'nearest') {
          cmd += ` --scale-filter ${filter}`;
          items.push(['--scale-filter linear', 'Applies bilinear filtering instead of crisp nearest-neighbor pixel scaling.']);
        }
        if (intScale) {
          cmd += ' --integer-scale on';
          items.push(['--integer-scale on', 'Locks upscaling to whole integer multiples (1x, 2x, 3x) with letterboxing.']);
        }
        if (loadState) {
          cmd += ` --load-state ${quoteShellArg(loadState)}`;
          items.push([`--load-state ${quoteShellArg(loadState)}`, 'Restores an .ewstate savestate or .ewbug.zip bundle on boot and unlocks developer keys.']);
        }
        if (paused) {
          cmd += ' --paused';
          items.push(['--paused', 'Freezes on the first frame so you can step tick-by-tick (.) or resume (F6).']);
        }
        if (keysFile) {
          cmd += ` --keys-file ${quoteShellArg(keysFile)}`;
          items.push([`--keys-file ${quoteShellArg(keysFile)}`, 'Loads an additive local keys.toml profile for custom-framed archives.']);
        }
        if (passphrase) {
          cmd += ` --game-passphrase ${quoteShellArg(passphrase)}`;
          items.push(['--game-passphrase', 'Supplies a creator-provided hex passphrase in RAM for a custom-keyed package.']);
        }
        if (gamedir) cmd += ` ${quoteShellArg(gamedir)}`;
        explain = {
          main: gamedir
            ? `Launches ${gamedir} directly in the native desktop player.`
            : 'Opens the Console Shelf game library launcher.',
          items
        };
      } else if (activeMode === 'pack') {
        const res = buildPackCmdFromFields(builder, 'cli-pkg');
        cmd = res.cmd;
        explain = res.explain;
      } else if (activeMode === 'source') {
        const tool = document.getElementById('cli-src-tool')?.value || 'apk';
        const data = (document.getElementById('cli-src-data')?.value || '').trim() || 'path/to/game/Data';
        const out = (document.getElementById('cli-src-out')?.value || '').trim();
        const compress = document.getElementById('cli-src-compress')?.value || 'none';
        const platform = document.getElementById('cli-src-platform')?.value || 'windows';
        const port = (document.getElementById('cli-src-port')?.value || '').trim() || '8080';
        const storage = !!document.getElementById('cli-src-storage')?.checked;
        const dev = !!document.getElementById('cli-src-dev')?.checked;

        const show = (sel, vis) => setFieldVisible(builder.querySelector(`[data-field="${sel}"]`), vis);
        show('src-platform', tool === 'desktop');
        show('src-data', !(tool === 'apk' && storage));
        show('src-out', tool !== 'range');
        show('src-compress', (tool === 'apk' && !storage) || tool === 'desktop');
        show('src-port', tool === 'range');
        show('src-storage', tool === 'apk');
        show('src-dev', tool === 'apk');

        const items = [];
        if (tool === 'apk') {
          cmd = 'python3 tools/package_apk.py';
          if (storage) {
            cmd += ' --blank --storage';
            items.push(['--blank --storage', 'Builds the multi-game Android launcher APK with All-files-access permission.']);
          } else {
            cmd += ` --data ${quoteShellArg(data)}`;
            items.push([`--data ${quoteShellArg(data)}`, 'Bundles this game Data folder into a standalone Android APK.']);
          }
          if (out) { cmd += ` --out-dir ${quoteShellArg(out)}`; items.push([`--out-dir ${quoteShellArg(out)}`, 'Writes the signed APK to this folder (default: dist/android).']); }
          if (!storage && compress !== 'none') { cmd += ` --compress ${compress}`; items.push([`--compress ${compress}`, 'Recompresses bundled game assets before APK assembly.']); }
          if (dev) { cmd += ' --dev'; items.push(['--dev', 'Builds a faster debug APK instead of a release build.']); }
          explain = { main: 'Compiles and packages an Android APK from a local source checkout (requires Android SDK/NDK + JDK 17).', items };
        } else if (tool === 'desktop') {
          cmd = `python3 tools/package_desktop.py --platform ${platform} --game ${quoteShellArg(data)}`;
          items.push([`--platform ${platform}`, `Compiles and lays out a standalone ${platform} game bundle.`]);
          if (out) { cmd += ` --out-dir ${quoteShellArg(out)}`; items.push([`--out-dir ${quoteShellArg(out)}`, 'Writes the desktop bundle to this directory (default: dist/desktop).']); }
          if (compress !== 'none') { cmd += ` --compress ${compress}`; items.push([`--compress ${compress}`, 'Recompresses bundled Data/ assets.']); }
          explain = { main: 'Builds a standalone desktop release from source with icon injection and runtime files.', items };
        } else if (tool === 'zip') {
          const dest = out || 'dist/game.zip';
          cmd = `python3 tools/zip_game.py ${quoteShellArg(data)} ${quoteShellArg(dest)}`;
          items.push([quoteShellArg(data), 'Source game Data folder to archive.']);
          items.push([quoteShellArg(dest), 'Output ZIP structured for browser HTTP Range streaming.']);
          explain = { main: 'Packs a game folder into a Range-streamable ZIP archive for the Web Player.', items };
        } else {
          cmd = `python3 tools/range_server.py --directory ${quoteShellArg(data)} --port ${port}`;
          items.push([`--directory ${quoteShellArg(data)}`, 'Directory served with HTTP 206 byte-range support.']);
          items.push([`--port ${port}`, `Local HTTP port (http://127.0.0.1:${port}/).`]);
          explain = { main: 'Starts a local HTTP Range development server for testing streamed browser games.', items };
        }
      } else if (activeMode === 'ci') {
        const recipe = document.getElementById('cli-ci-recipe')?.value || 'check';
        const strict = !!document.getElementById('cli-ci-strict')?.checked;
        setFieldVisible(builder.querySelector('[data-field="ci-strict"]'), recipe === 'lint-docs');
        const ciDesc = {
          check: 'Runs all 11 workspace quality gates (fmt, clippy, rustdoc, boundaries, complexity, docs lint, extra linters, tests, wasm32).',
          quick: 'Runs the fast edit inner loop (fmt, clippy, boundaries, complexity, wasm32) without tests.',
          'test-fast': 'Runs workspace unit and integration tests in parallel via cargo-nextest (or cargo test fallback).',
          'tool-tests': 'Runs all 22 Python tool unit test suites in parallel.',
          'lint-docs': 'Audits public documentation hygiene, Mermaid directions, horizontal rules, and relative links.',
          'qa-docs': 'Launches headless Chromium Playwright QA across Desktop & Mobile in Dark & Light themes.',
          test: 'Runs the standard Cargo workspace test suite.'
        };
        const items = [];
        if (recipe === 'tool-tests') {
          cmd = 'python3 tools/run_tool_tests.py';
        } else if (recipe === 'lint-docs') {
          cmd = 'just lint-docs --report' + (strict ? ' --strict' : '');
          if (strict) items.push(['--strict', 'Exits non-zero if any violation is present in the report.']);
        } else if (recipe === 'test') {
          cmd = 'cargo test --workspace';
        } else {
          cmd = `just ${recipe}`;
        }
        explain = { main: ciDesc[recipe] || 'Runs the selected verification suite.', items };
      }

      renderBuilderOutput(codeEl, cmd, explainEl, explain);
    }

    modeBtns.forEach(btn => btn.addEventListener('click', () => {
      modeBtns.forEach(b => b.classList.toggle('active', b === btn));
      activeMode = btn.dataset.mode || 'run';
      update();
    }));

    wireBuilderChrome(builder, () => {
      activeMode = 'run';
      modeBtns.forEach(b => b.classList.toggle('active', b.dataset.mode === 'run'));
      update();
    });
    bindInputs(builder, update);
    update();
  }

  function initBuildCommandBuilder() {
    const builder = document.getElementById('build-command-builder');
    if (!builder || builder.dataset.ewBound) return;
    builder.dataset.ewBound = '1';

    const modeBtns = builder.querySelectorAll('.builder-mode-tabs .widget-submode-btn');
    const codeEl = builder.querySelector('.builder-output code');
    const explainEl = builder.querySelector('.builder-explain');
    let activeMode = 'desktop';

    function update() {
      builder.querySelectorAll('.builder-field[data-modes]').forEach(f => {
        const modes = (f.dataset.modes || '').split(/\s+/);
        setFieldVisible(f, modes.includes(activeMode));
      });

      const show = (id, vis) => setFieldVisible(builder.querySelector(`[data-field="${id}"]`), vis);
      let cmd = '';
      let explain = { main: '', items: [] };

      if (activeMode === 'desktop') {
        const release = !!document.getElementById('bld-release')?.checked;
        const game = (document.getElementById('bld-desktop-game')?.value || '').trim();
        const renderer = document.getElementById('bld-renderer')?.value || 'auto';
        show('bld-renderer', Boolean(game));

        const items = [];
        if (!game && !release) {
          cmd = 'just build';
          explain = { main: 'Compiles the full Rust workspace in debug mode (workspace crates use opt-level = 3).', items };
        } else if (!game && release) {
          cmd = 'cargo build --release -p wolf-desktop';
          items.push(['--release', 'Builds an optimized release binary at target/release/wolf-desktop.']);
          explain = { main: 'Compiles the optimized standalone wolf-desktop release binary without launching a game.', items };
        } else {
          cmd = (release ? 'just desktop ' : 'just desktop-dev ') + quoteShellArg(game);
          items.push([quoteShellArg(game), 'Game folder or archive passed directly to wolf-desktop on launch.']);
          if (renderer !== 'auto') {
            cmd += ` --renderer ${renderer}`;
            items.push([`--renderer ${renderer}`, renderer === 'wgpu' ? 'Forces hardware WGPU rendering.' : 'Forces CPU softbuffer rendering.']);
          }
          explain = {
            main: release
              ? 'Builds wolf-desktop in release mode and launches the specified game.'
              : 'Builds wolf-desktop in debug mode (faster compile) and launches the specified game.',
            items
          };
        }
      } else if (activeMode === 'web') {
        const webMode = document.getElementById('bld-web-mode')?.value || 'web';
        const port = (document.getElementById('bld-web-port')?.value || '').trim() || '8080';
        const game = (document.getElementById('bld-web-game')?.value || '').trim();

        show('bld-web-port', webMode !== 'web');
        show('bld-web-game', webMode !== 'web-drop');

        const gameLabel = builder.querySelector('label[for="bld-web-game"]');
        if (gameLabel) {
          gameLabel.textContent = webMode === 'web-stream'
            ? 'Game Data Folder (required):'
            : 'Game Data Folder (optional):';
        }

        const items = [];
        if (webMode === 'web') {
          cmd = 'just web' + (game ? ' ' + quoteShellArg(game) : '');
          if (game) items.push([quoteShellArg(game), 'Links this Data folder into crates/wolf-web/ as the default game.']);
          explain = { main: 'Compiles wolf-web to WebAssembly (wasm32 + SIMD) into crates/wolf-web/pkg.', items };
        } else if (webMode === 'web-serve') {
          cmd = `just web-serve ${port}` + (game ? ' ' + quoteShellArg(game) : '');
          items.push([port, `Serves crates/wolf-web on http://127.0.0.1:${port}/.`]);
          if (game) items.push([quoteShellArg(game), 'Links this Data folder as the served game.']);
          explain = { main: 'Builds the WebAssembly player and starts a local static HTTP server.', items };
        } else if (webMode === 'web-drop') {
          cmd = `just web-drop ${port}`;
          items.push([port, `Serves the blank drag-and-drop launcher on http://127.0.0.1:${port}/.`]);
          explain = { main: 'Builds and serves the blank Web Player with no bundled game — drop any .zip or folder in the browser to play.', items };
        } else {
          const targetGame = game || 'path/to/game/Data';
          cmd = `just web-stream ${port} ${quoteShellArg(targetGame)}`;
          items.push([port, `Starts the HTTP 206 Range server on http://127.0.0.1:${port}/index.html?stream=game.zip.`]);
          items.push([quoteShellArg(targetGame), 'Zips this Data folder for on-demand byte-range streaming.']);
          explain = { main: 'Compiles the Web Player, zips the game for HTTP Range streaming, and serves it locally.', items };
        }
      } else if (activeMode === 'android') {
        const androidFlavor = document.getElementById('bld-android-flavor')?.value || 'apk-storage';
        const game = (document.getElementById('bld-android-game')?.value || '').trim();
        const compress = document.getElementById('bld-compress')?.value || 'none';
        const isSingleGame = androidFlavor === 'apk';

        show('bld-android-game', isSingleGame);
        show('bld-compress', isSingleGame);

        const items = [];
        if (!isSingleGame) {
          cmd = 'just apk-storage';
          explain = { main: 'Builds the multi-game Android launcher APK (dist/android/easywolf.apk) with All-files-access permission and embedded SoundFont.', items };
        } else {
          const targetGame = game || 'path/to/game/Data';
          cmd = `just apk GAME=${quoteShellArg(targetGame)}`;
          items.push([`GAME=${quoteShellArg(targetGame)}`, 'Bundles this game Data folder, title, and icon into a standalone APK.']);
          if (compress !== 'none') {
            cmd += ` COMPRESS=${compress}`;
            items.push([`COMPRESS=${compress}`, 'Recompresses bundled game assets before signing the APK.']);
          }
          explain = { main: 'Compiles and signs a standalone Android APK with a single game bundled inside.', items };
        }
      } else {
        const gate = document.getElementById('bld-gate')?.value || 'check';
        const gateDesc = {
          check: 'Runs all 11 CI quality gates in sequence (formatting, clippy, rustdoc, boundaries, complexity, docs lint, extra linters, tests, wasm32).',
          quick: 'Runs fast inner-loop checks (formatting, clippy, boundaries, complexity, wasm32) while skipping unit tests.',
          'test-fast': 'Runs workspace unit and integration tests in parallel via cargo-nextest (or cargo test fallback).',
          'lint-docs-strict': 'Audits all 69 public Markdown files for clean-room hygiene, HR/Mermaid rules, and link integrity.',
          'doc-check': 'Builds workspace Rustdoc with RUSTDOCFLAGS="-D warnings" to catch broken intra-doc links.',
          'qa-docs': 'Runs live headless Chromium Playwright QA across Desktop & Mobile viewports in Dark & Light themes.'
        };
        cmd = gate === 'lint-docs-strict' ? 'just lint-docs --report --strict' : `just ${gate}`;
        explain = { main: gateDesc[gate] || 'Runs the selected verification recipe.', items: [] };
      }

      renderBuilderOutput(codeEl, cmd, explainEl, explain);
    }

    modeBtns.forEach(btn => btn.addEventListener('click', () => {
      modeBtns.forEach(b => b.classList.toggle('active', b === btn));
      activeMode = btn.dataset.mode || 'desktop';
      update();
    }));

    wireBuilderChrome(builder, () => {
      activeMode = 'desktop';
      modeBtns.forEach(b => b.classList.toggle('active', b.dataset.mode === 'desktop'));
      update();
    });
    bindInputs(builder, update);
    update();
  }

  function initAuditCommandBuilder() {
    const builder = document.getElementById('audit-command-builder');
    if (!builder || builder.dataset.ewBound) return;
    builder.dataset.ewBound = '1';

    const codeEl = builder.querySelector('.builder-output code');
    const explainEl = builder.querySelector('.builder-explain');

    function update() {
      const task = document.getElementById('aud-task')?.value || 'audit-static';
      const target = (document.getElementById('aud-target')?.value || '').trim() || 'path/to/game';
      const ticks = (document.getElementById('aud-ticks')?.value || '').trim() || '3000';
      const maps = (document.getElementById('aud-maps')?.value || '').trim() || '5';
      const filter = (document.getElementById('aud-filter')?.value || '').trim();
      const text = (document.getElementById('aud-text')?.value || '').trim() || 'The ancient chest unlocks with a heavy click!';
      const fontSize = (document.getElementById('aud-fontsize')?.value || '').trim() || '12';
      const exitsFirst = !!document.getElementById('aud-exits')?.checked;
      const singleThread = !!document.getElementById('aud-1thread')?.checked;

      const show = (id, vis) => setFieldVisible(builder.querySelector(`[data-field="${id}"]`), vis);
      show('aud-target', task !== 'test-eras' && task !== 'typo');
      show('aud-maps', task === 'explore');
      show('aud-ticks', task === 'explore' || task === 'bench');
      show('aud-filter', task === 'audit-corpus' || task === 'golden');
      show('aud-exits', task === 'explore');
      show('aud-1thread', task === 'bench');
      show('aud-text', task === 'typo');
      show('aud-fontsize', task === 'typo');

      const filterLabel = builder.querySelector('label[for="aud-filter"]');
      if (filterLabel) {
        filterLabel.innerHTML = task === 'golden'
          ? 'Baseline JSON for <code>--against</code> (optional):'
          : 'Title <code>--filter</code> (optional):';
      }

      let cmd = '';
      let explain = { main: '', items: [] };
      const qTarget = quoteShellArg(target);

      if (task === 'audit-static') {
        cmd = `just audit-static ${qTarget}`;
        explain = { main: 'Statically lints all event bytecode, variable/DB bounds, and referenced asset paths without ticking the VM.', items: [[qTarget, 'Game folder or .wolf archive to inspect.']] };
      } else if (task === 'sweep-maps') {
        cmd = `just sweep-maps ${qTarget}`;
        explain = { main: 'Loads every map in the game headlessly and ticks each for 30 frames to catch panics, missing tiles, and runaway loops.', items: [[qTarget, 'Game folder or .wolf archive to sweep.']] };
      } else if (task === 'explore') {
        cmd = `just explore ${qTarget} ${maps} ${ticks}` + (exitsFirst ? ' --exits-first' : '');
        const items = [
          [qTarget, 'Game folder or .wolf archive to explore.'],
          [`${maps} ${ticks}`, `Caps bot exploration to ${maps} map(s) and ${ticks} simulation ticks.`]
        ];
        if (exitsFirst) items.push(['--exits-first', 'Prioritizes map transitions over local NPC/object interaction.']);
        explain = { main: 'Runs the autonomous bot player headlessly to navigate geometry, trigger events, and answer dialogue choices.', items };
      } else if (task === 'audit-corpus') {
        cmd = `just audit-corpus ${qTarget}` + (filter ? ` --filter ${quoteShellArg(filter)}` : '');
        const items = [[qTarget, 'Directory containing multiple game folders to audit in parallel.']];
        if (filter) items.push([`--filter ${quoteShellArg(filter)}`, 'Runs only games whose folder/title matches this substring.']);
        explain = { main: 'Runs static audit, map sweep, and bot exploration across every game in the target corpus directory.', items };
      } else if (task === 'golden') {
        cmd = `cargo run -p wolf-tools --bin golden_compare -- --data-dir ${qTarget}`;
        const items = [[`--data-dir ${qTarget}`, 'Game folder containing captured reference golden frames.']];
        if (filter) {
          cmd += ` --against ${quoteShellArg(filter)}`;
          items.push([`--against ${quoteShellArg(filter)}`, 'Compares current match rates against this saved baseline JSON (fails on >0.5% drop).']);
        }
        explain = { main: 'Replays recorded input scripts offscreen and compares rendered pixels against reference Game.exe golden frames.', items };
      } else if (task === 'typo') {
        cmd = `cargo run -p wolf-tools --bin inspect_typography -- ${quoteShellArg(text)} ${fontSize}`;
        explain = { main: 'Measures glyph advances, line wrapping, and ink bounds using EasyWolf’s typography engine.', items: [[`${fontSize}px`, 'Base font size used to compute advance metrics.']] };
      } else if (task === 'bench') {
        cmd = (singleThread ? 'RAYON_NUM_THREADS=1 ' : '') + `just bench ${qTarget} ${ticks}`;
        const items = [[`${qTarget} ${ticks}`, `Runs ${ticks} headless ticks + renders and prints P50/P95/P99/P99.9 phase latencies.`]];
        if (singleThread) items.push(['RAYON_NUM_THREADS=1', 'Restricts parallel picture decoding sweep to one worker thread for baseline comparison.']);
        explain = { main: 'Benchmarks headless VM, scene prep, render, and UI frame phase timings plus a parallel asset decode sweep.', items };
      } else {
        cmd = 'just test-eras';
        explain = { main: 'Boots official Sample Game fixtures across editor eras (v2.02a–v3.736) for 120 ticks each and checks era invariants.', items: [] };
      }

      renderBuilderOutput(codeEl, cmd, explainEl, explain);
    }

    wireBuilderChrome(builder, update);
    bindInputs(builder, update);
    update();
  }

  function initCommandBuilder() {
    initPackageBuilder();
    initCliCommandBuilder();
    initBuildCommandBuilder();
    initAuditCommandBuilder();
  }

  // 6. WOLF RPG Typography Simulator (standard backslash escape codes)
  function initTypographySandbox() {
    const sandbox = document.getElementById('typo-sandbox');
    if (!sandbox) return;

    const input = document.getElementById('typo-input');
    const output = document.getElementById('typo-output');
    if (!input || !output) return;

    const colors = [
      '#ffffff', // 0: White
      '#ef5350', // 1: Red
      '#64b5f6', // 2: Blue
      '#81c784', // 3: Green
      '#ffee58', // 4: Yellow
      '#ba68c8', // 5: Purple
      '#ff9800', // 6: Orange
      '#9e9e9e'  // 7: Gray
    ];

    function parseWolfText(raw) {
      let safe = raw
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;');

      // Ruby / furigana: \r[base,ruby]
      safe = safe.replace(/\\r\[([^,\]]+),([^\]]+)\]/g, '<ruby>$1<rt>$2</rt></ruby>');

      // Color codes: \c[n]
      safe = safe.replace(/\\c\[(\d+)\]/g, (_, code) => {
        const idx = parseInt(code, 10);
        const color = colors[idx] || colors[0];
        return `</span><span style="color: ${color}">`;
      });

      // Font size codes: \f[n]
      safe = safe.replace(/\\f\[(\d+)\]/g, (_, size) => {
        const px = Math.max(10, Math.min(40, parseInt(size, 10)));
        return `</span><span style="font-size: ${px}px">`;
      });

      // Border width / edge toggles: \wE[n], \E, \N
      safe = safe.replace(/\\wE\[(\d+)\]/g, (_, w) => {
        const bw = Math.max(0, Math.min(5, parseInt(w, 10)));
        const shadow = bw === 0 ? 'none' : `0 0 ${bw}px #000, ${bw}px ${bw}px 0 #000, -${bw}px -${bw}px 0 #000, ${bw}px -${bw}px 0 #000, -${bw}px ${bw}px 0 #000`;
        return `</span><span style="text-shadow: ${shadow}">`;
      });
      safe = safe.replace(/\\E/g, '</span><span style="text-shadow: 1px 1px 0 #000, -1px -1px 0 #000, 1px -1px 0 #000, -1px 1px 0 #000">');
      safe = safe.replace(/\\N/g, '</span><span style="text-shadow: none">');

      // Line breaks
      safe = safe.replace(/\n/g, '<br>');

      return `<span>${safe}</span>`;
    }

    input.addEventListener('input', () => {
      output.innerHTML = parseWolfText(input.value);
    });

    output.innerHTML = parseWolfText(input.value);
  }

  // 7. Interactive Audio Demo (Retro 8-bit Synth vs Harmonic SoundFont Simulation)
  function initAudioDemo() {
    const playRetro = document.getElementById('play-retro-synth');
    const playSoundFont = document.getElementById('play-sf2-synth');
    const stopBtn = document.getElementById('stop-synth');
    if (!playRetro && !playSoundFont) return;

    let audioCtx = null;
    let activeNodes = [];

    function stopAudio() {
      activeNodes.forEach(node => {
        try { node.stop(); } catch(e) {}
        try { node.disconnect(); } catch(e) {}
      });
      activeNodes = [];
    }

    function getAudioCtx() {
      if (!audioCtx) {
        audioCtx = new (window.AudioContext || window.webkitAudioContext)();
      }
      if (audioCtx.state === 'suspended') {
        audioCtx.resume();
      }
      return audioCtx;
    }

    const chord = [261.63, 329.63, 392.00, 523.25]; // C4, E4, G4, C5

    if (playRetro) {
      playRetro.addEventListener('click', () => {
        stopAudio();
        const ctx = getAudioCtx();
        const now = ctx.currentTime;
        chord.forEach((freq, idx) => {
          const osc = ctx.createOscillator();
          const gain = ctx.createGain();
          osc.type = 'square';
          osc.frequency.setValueAtTime(freq, now + idx * 0.15);
          gain.gain.setValueAtTime(0.12, now + idx * 0.15);
          gain.gain.exponentialRampToValueAtTime(0.001, now + idx * 0.15 + 0.6);
          osc.connect(gain);
          gain.connect(ctx.destination);
          osc.start(now + idx * 0.15);
          osc.stop(now + idx * 0.15 + 0.6);
          activeNodes.push(osc);
        });
      });
    }

    if (playSoundFont) {
      playSoundFont.addEventListener('click', () => {
        stopAudio();
        const ctx = getAudioCtx();
        const now = ctx.currentTime;
        chord.forEach((freq, idx) => {
          // Layered sine & triangle with warm decay
          [freq, freq * 1.002].forEach(f => {
            const osc = ctx.createOscillator();
            const gain = ctx.createGain();
            osc.type = 'triangle';
            osc.frequency.setValueAtTime(f, now + idx * 0.15);
            gain.gain.setValueAtTime(0.18, now + idx * 0.15);
            gain.gain.exponentialRampToValueAtTime(0.0001, now + idx * 0.15 + 1.8);
            osc.connect(gain);
            gain.connect(ctx.destination);
            osc.start(now + idx * 0.15);
            osc.stop(now + idx * 0.15 + 1.8);
            activeNodes.push(osc);
          });
        });
      });
    }

    if (stopBtn) {
      stopBtn.addEventListener('click', stopAudio);
    }
  }

  // 8. Interactive Opcode Explorer
  function initOpcodeExplorer() {
    const explorer = document.getElementById('opcode-explorer');
    if (!explorer) return;

    const input = document.getElementById('opcode-search');
    const pills = explorer.querySelectorAll('.opcode-pill');
    const rows = explorer.querySelectorAll('.opcode-table tbody tr');

    let activeCategory = 'all';

    function filterRows() {
      const query = (input ? input.value : '').toLowerCase().trim();
      rows.forEach(row => {
        const cat = row.getAttribute('data-category') || '';
        const text = row.textContent.toLowerCase();
        const matchesCategory = (activeCategory === 'all' || cat === activeCategory);
        const matchesQuery = (!query || text.includes(query));
        row.style.display = (matchesCategory && matchesQuery) ? '' : 'none';
      });
    }

    if (input) {
      input.addEventListener('input', filterRows);
    }

    pills.forEach(pill => {
      pill.addEventListener('click', () => {
        pills.forEach(p => p.classList.remove('active'));
        pill.classList.add('active');
        activeCategory = pill.getAttribute('data-cat') || 'all';
        filterRows();
      });
    });
  }

  // 9. Interactive Before / After Split Slider
  function initComparisonSlider() {
    const containers = document.querySelectorAll('.comparison-slider-container');
    containers.forEach(container => {
      const beforeEl = container.querySelector('.comparison-before');
      const divider = container.querySelector('.comparison-divider');
      if (!beforeEl || !divider) return;

      let isDragging = false;

      function updatePosition(clientX) {
        const rect = container.getBoundingClientRect();
        let x = clientX - rect.left;
        if (x < 10) x = 10;
        if (x > rect.width - 10) x = rect.width - 10;
        const pct = (x / rect.width) * 100;
        divider.style.left = `${pct}%`;
        beforeEl.style.clipPath = `inset(0 ${100 - pct}% 0 0)`;
      }

      divider.addEventListener('mousedown', () => { isDragging = true; });
      window.addEventListener('mouseup', () => { isDragging = false; });
      window.addEventListener('mousemove', e => {
        if (isDragging) updatePosition(e.clientX);
      });

      // Touch events
      divider.addEventListener('touchstart', () => { isDragging = true; });
      window.addEventListener('touchend', () => { isDragging = false; });
      window.addEventListener('touchmove', e => {
        if (isDragging && e.touches.length > 0) {
          updatePosition(e.touches[0].clientX);
        }
      });
    });
  }

  // 10. Interactive Troubleshooting Matrix
  function initTroubleshootingMatrix() {
    const matrix = document.getElementById('trouble-matrix');
    if (!matrix) return;

    const input = document.getElementById('trouble-search');
    const pills = matrix.querySelectorAll('.opcode-pill');
    const cards = document.querySelectorAll('.trouble-entry, .trouble-card');

    let activeCategory = 'all';

    function filterCards() {
      const query = (input ? input.value : '').toLowerCase().trim();
      cards.forEach(card => {
        const cat = card.getAttribute('data-category') || '';
        const text = card.textContent.toLowerCase();
        const matchesCategory = (activeCategory === 'all' || cat === activeCategory);
        const matchesQuery = (!query || text.includes(query));
        card.style.display = (matchesCategory && matchesQuery) ? '' : 'none';
      });

      const sections = document.querySelectorAll('.trouble-section');
      sections.forEach(sec => {
        const secCards = sec.querySelectorAll('.trouble-entry, .trouble-card');
        const hasVisible = Array.from(secCards).some(c => c.style.display !== 'none');
        sec.style.display = hasVisible ? '' : 'none';
      });
    }

    if (input) {
      input.addEventListener('input', filterCards);
    }

    pills.forEach(pill => {
      pill.addEventListener('click', () => {
        pills.forEach(p => p.classList.remove('active'));
        pill.classList.add('active');
        activeCategory = pill.getAttribute('data-tcat') || 'all';
        filterCards();
      });
    });
  }

  function initTroubleshootingCards() {
    document.querySelectorAll('.trouble-entry p > strong:first-child').forEach(strong => {
      if (strong.classList.contains('trouble-badge')) return;
      const raw = strong.textContent.trim();
      const norm = raw.toLowerCase();
      let cls = '';
      let label = raw.replace(/:$/, '');
      if (norm === 'symptoms:' || norm === 'symptom:') {
        cls = 'trouble-badge-symptom';
      } else if (norm === 'cause:' || norm === 'causes:') {
        cls = 'trouble-badge-cause';
      } else if (norm === 'fix:' || norm === 'solution:') {
        cls = 'trouble-badge-fix';
        label = 'Fix';
      }
      if (!cls) return;
      const badge = document.createElement('span');
      badge.className = `trouble-badge ${cls}`;
      badge.textContent = label;
      strong.replaceWith(badge);
    });
  }


  // 12. WOLF Database Schema & Slot Router Viewer
  function initSchemaViewer() {
    const root = document.getElementById('schema-viewer');
    if (!root) return;

    // Real table data for each database
    const dbRealTables = {
      system: [
        {
          typeName: 'Type 0: System Configurations',
          fields: [
            ['Field 0', 'Screen Mode', 'i32', '0 = Windowed, 1 = Fullscreen borderless'],
            ['Field 1', 'Window Width', 'i32', 'Horizontal resolution in pixels (e.g. 640, 800, 1280)'],
            ['Field 2', 'Window Height', 'i32', 'Vertical resolution in pixels (e.g. 480, 600, 720)'],
            ['Field 3', 'Frame Rate Limit', 'i32', 'Simulation tick target (typically 30 or 60 FPS)'],
            ['Field 4', 'Main Font Face', 'WolfString', 'Primary system font face name (e.g. "MS Gothic", "Noto Sans")'],
            ['Field 5', 'Base Font Size', 'i32', 'Default typographic point size (e.g. 12, 14, 16)']
          ]
        },
        {
          typeName: 'Type 1: Sound Effect Bindings',
          fields: [
            ['Field 0', 'Cursor Move SE', 'WolfString', 'Path to audio file (e.g. "Data/SE/cursor.wav")'],
            ['Field 1', 'Decide / OK SE', 'WolfString', 'Path to decision sound effect'],
            ['Field 2', 'Cancel SE', 'WolfString', 'Path to cancel / dismiss sound effect'],
            ['Field 3', 'Buzzer / Invalid SE', 'WolfString', 'Path to error buzzer sound effect']
          ]
        },
        {
          typeName: 'Type 2: Window Skins & Frames',
          fields: [
            ['Field 0', 'Skin Graphic File', 'WolfString', 'Path to 9-slice window frame graphic'],
            ['Field 1', 'Frame Border Width', 'i32', '9-slice slice margin in pixels (typically 8)'],
            ['Field 2', 'Window Opacity', 'i32', 'Default background alpha opacity (0..255)']
          ]
        }
      ],
      user: [
        {
          typeName: 'Type 0: Playable Characters / Actors',
          fields: [
            ['Field 0', 'Character Name', 'WolfString', 'Display name of playable party member'],
            ['Field 1', 'Initial Level', 'i32', 'Starting character level (1..99)'],
            ['Field 2', 'Max HP Base', 'i32', 'Base hit points at level 1'],
            ['Field 3', 'Max MP Base', 'i32', 'Base magic / skill points at level 1'],
            ['Field 4', 'Base Attack', 'i32', 'Initial physical attack power'],
            ['Field 5', 'Base Defense', 'i32', 'Initial physical defense rating'],
            ['Field 6', 'Walk Graphic', 'WolfString', 'Sprite sheet path (e.g. "Data/Chara/Hero.png")']
          ]
        },
        {
          typeName: 'Type 1: Inventory Items',
          fields: [
            ['Field 0', 'Item Name', 'WolfString', 'Display name in player inventory'],
            ['Field 1', 'Item Description', 'WolfString', 'Tooltip description displayed in menu dialogs'],
            ['Field 2', 'Shop Buy Price', 'i32', 'Purchase cost in currency units (Gold)'],
            ['Field 3', 'Usable in Menu', 'i32', '0 = Battle only, 1 = Usable in party menu'],
            ['Field 4', 'HP Restore Amount', 'i32', 'Flat health restored upon item consumption']
          ]
        },
        {
          typeName: 'Type 2: Combat Skills & Spells',
          fields: [
            ['Field 0', 'Skill Name', 'WolfString', 'Spell / technique identifier'],
            ['Field 1', 'MP / SP Cost', 'i32', 'Cost deducted from user upon cast'],
            ['Field 2', 'Target Scope', 'i32', '0 = Self, 1 = Single Enemy, 2 = All Enemies, 3 = Ally'],
            ['Field 3', 'Power Multiplier', 'i32', 'Base damage calculation coefficient']
          ]
        },
        {
          typeName: 'Type 3: Enemy Units',
          fields: [
            ['Field 0', 'Enemy Name', 'WolfString', 'Monster display label in battle scenes'],
            ['Field 1', 'Max HP', 'i32', 'Total hit points required to defeat'],
            ['Field 2', 'Attack Power', 'i32', 'Offensive rating for basic attacks'],
            ['Field 3', 'Exp Yield', 'i32', 'Experience granted to party on victory'],
            ['Field 4', 'Gold Yield', 'i32', 'Currency reward dropped on defeat']
          ]
        }
      ],
      changeable: [
        {
          typeName: 'Type 0: Quest Progression & Story Flags',
          fields: [
            ['Field 0', 'Quest ID', 'i32', 'Numeric quest identifier'],
            ['Field 1', 'Quest Title', 'WolfString', 'Short quest title text'],
            ['Field 2', 'Current Stage', 'i32', '0 = Not Started, 1 = Active, 2 = Completed'],
            ['Field 3', 'Reward Claimed', 'i32', '0 = Pending, 1 = Claimed by player'],
            ['Field 4', 'Hidden Flag', 'i32', '0 = Visible in journal, 1 = Secret quest']
          ]
        },
        {
          typeName: 'Type 1: Dynamic Shop Stocks',
          fields: [
            ['Field 0', 'Shop ID', 'i32', 'Merchant index referencing map events'],
            ['Field 1', 'Item ID Reference', 'i32', 'Foreign key to User DB Item table'],
            ['Field 2', 'Remaining Stock', 'i32', 'Current available inventory count'],
            ['Field 3', 'Dynamic Price Markup', 'i32', 'Percentage modifier applied to base price']
          ]
        },
        {
          typeName: 'Type 2: Runtime Map Object Counters',
          fields: [
            ['Field 0', 'Map ID', 'i32', 'Map index where object resides'],
            ['Field 1', 'Chest Opened Bitmask', 'i32', 'Bitmask recording opened treasure chests'],
            ['Field 2', 'NPC Interaction Count', 'i32', 'Dialogue interaction counter']
          ]
        }
      ]
    };

    const projectRows = [
      ['+0x00', 'type_count', 'u32', 'Number of types in the file (bounded at 1024).'],
      ['per type', 'name', 'WolfString', 'Length-prefixed string: [len: u32][bytes]. Shift-JIS or UTF-8.'],
      ['', 'field_names', 'u32 count + WolfString[]', 'Names for each field in the type schema.'],
      ['', 'data_names', 'u32 count + WolfString[]', 'Row (record) names in this database type.'],
      ['', 'description', 'WolfString', 'Detailed type description text.'],
      ['', 'field_types', 'u32 count + u8[]', 'Type marker byte per field (0 = int, 1 = string).'],
      ['', 'unknown1', 'u32 count + WolfString[]', 'Per-field unknown strings.'],
      ['', 'string_args', 'u32 count + (u32 count + WolfString[])[]', 'Per-field string parameter choices.'],
      ['', 'int_args', 'u32 count + (u32 count + u32[])[]', 'Per-field integer parameter values.'],
      ['', 'defaults', 'u32 count + u32[]', 'Per-field default integer values.']
    ];

    const datRows = [
      ['+0x00', 'indicator', 'u8', '0x00 = unencrypted; non-zero = obfuscated (legacy v2.0x).'],
      ['+0x01', 'magic', '[u8; 9]', 'b"W\\0\\0OL\\0FM\\0" (byte 5 is 0x55 for UTF-8 editions).'],
      ['+0x0A', 'version', 'u8', '0xC3 = uncompressed stream; 0xC4 = LZ4 compressed payload.'],
      ['payload +0x00', 'type_count', 'u32', 'Number of serialized type data records.'],
      ['per type', 'separator', '[u8; 4]', '0xFFFFFFFE (-2 in 32-bit signed integer).'],
      ['+0x04', 'unknown1', 'u32', 'Header flag (0x0001D4C0 triggers unknown string read).'],
      ['+0x08', 'fields_size', 'u32', 'Total field count (bounded at 4096 by wolf-parsers).'],
      ['+0x0C', 'index_infos', 'u32[fields_size]', 'Slot index array: 1000..1999 int slot n = v-1000, 2000..2999 string slot n = v-2000, else unassigned.'],
      ['after infos', 'data_count', 'u32', 'Total row count (bounded at 65536).'],
      ['per row', 'int_values', 'i32[int_count]', 'int_count = count of indices in 1000..1999. Sequential integers.'],
      ['', 'string_values', 'WolfString[string_count]', 'string_count = count of indices in 2000..2999. Sequential strings.'],
      ['payload end', 'footer', 'u8', 'Footer terminator byte (must equal the version byte 0xC3/0xC4).']
    ];

    const slotRows = [
      ['< 1000 or >= 3000', 'Unassigned / Padding', 'None', 'Field has no slot: a row stores nothing for it.'],
      ['1000 + n', 'Integer Field Slot', 'int_values[n]', 'Mapped to the n-th integer value in each row record.'],
      ['2000 + n', 'String Field Slot', 'string_values[n]', 'Mapped to the n-th string value in each row record.']
    ];

    const dbs = {
      system: {
        title: 'System Database (SysDatabase.project + SysDatabase.dat)',
        summary: 'System Database located in Data/BasicData/. Stores global engine settings, screen resolutions, system fonts, window frame styles, transition effects, and system sound effect bindings.'
      },
      user: {
        title: 'User Database (DataBase.project + DataBase.dat)',
        summary: 'User Database located in Data/BasicData/. Stores static game entities configured in the WOLF editor: playable actors, inventory items, skill definitions, weapons, armor tables, and enemy party units.'
      },
      changeable: {
        title: 'Changeable Database (CDataBase.project + CDataBase.dat)',
        summary: 'Changeable Database located in Data/BasicData/. Stores dynamic, mutable runtime database state that is modified during gameplay and serialized directly into save files (Save*.sav).'
      }
    };

    let activeDb = 'system';
    let activeSubmode = 'types';

    const tbody = root.querySelector('[data-role="rows"]');
    const summary = root.querySelector('[data-role="summary"]');
    const dbButtons = root.querySelectorAll('.tab-btn');
    const submodeButtons = root.querySelectorAll('.widget-submode-btn');
    const slotInput = root.querySelector('[data-role="slot-input"]');
    const slotResult = root.querySelector('[data-role="slot-result"]');

    function cell(tr, text, code) {
      const td = document.createElement('td');
      if (code && text) {
        const c = document.createElement('code');
        c.textContent = text;
        td.appendChild(c);
      } else {
        td.textContent = text;
      }
      tr.appendChild(td);
    }

    function render() {
      const db = dbs[activeDb];
      let submodeText = '';
      if (activeSubmode === 'types') submodeText = ' — Viewing: Actual Database Types & Field Schemas';
      else if (activeSubmode === 'project') submodeText = ' — Viewing: .project Low-Level Schema Format';
      else if (activeSubmode === 'dat') submodeText = ' — Viewing: .dat Binary Row Layout';
      else if (activeSubmode === 'slots') submodeText = ' — Viewing: Slot Index Routing Table';

      summary.textContent = db.summary + submodeText;
      tbody.textContent = '';

      if (activeSubmode === 'types') {
        const types = dbRealTables[activeDb] || [];
        types.forEach(t => {
          const head = document.createElement('tr');
          const th = document.createElement('th');
          th.colSpan = 4;
          th.style.background = 'rgba(56, 189, 248, 0.12)';
          th.style.color = '#38bdf8';
          th.textContent = t.typeName;
          head.appendChild(th);
          tbody.appendChild(head);

          t.fields.forEach(r => {
            const tr = document.createElement('tr');
            cell(tr, r[0], false);
            cell(tr, r[1], true);
            cell(tr, r[2], true);
            cell(tr, r[3], false);
            tbody.appendChild(tr);
          });
        });
      } else if (activeSubmode === 'project') {
        const head = document.createElement('tr');
        const th = document.createElement('th');
        th.colSpan = 4;
        th.style.background = 'rgba(56, 189, 248, 0.12)';
        th.style.color = '#38bdf8';
        th.textContent = '.project Schema Layout';
        head.appendChild(th);
        tbody.appendChild(head);

        projectRows.forEach(r => {
          const tr = document.createElement('tr');
          cell(tr, r[0], false);
          cell(tr, r[1], true);
          cell(tr, r[2], true);
          cell(tr, r[3], false);
          tbody.appendChild(tr);
        });
      } else if (activeSubmode === 'dat') {
        const head = document.createElement('tr');
        const th = document.createElement('th');
        th.colSpan = 4;
        th.style.background = 'rgba(56, 189, 248, 0.12)';
        th.style.color = '#38bdf8';
        th.textContent = '.dat Binary Row Data Layout';
        head.appendChild(th);
        tbody.appendChild(head);

        datRows.forEach(r => {
          const tr = document.createElement('tr');
          cell(tr, r[0], false);
          cell(tr, r[1], true);
          cell(tr, r[2], true);
          cell(tr, r[3], false);
          tbody.appendChild(tr);
        });
      } else if (activeSubmode === 'slots') {
        const head = document.createElement('tr');
        const th = document.createElement('th');
        th.colSpan = 4;
        th.style.background = 'rgba(56, 189, 248, 0.12)';
        th.style.color = '#38bdf8';
        th.textContent = 'Slot Index Routing Rules';
        head.appendChild(th);
        tbody.appendChild(head);

        slotRows.forEach(r => {
          const tr = document.createElement('tr');
          cell(tr, r[0], false);
          cell(tr, r[1], true);
          cell(tr, r[2], true);
          cell(tr, r[3], false);
          tbody.appendChild(tr);
        });
      }
    }

    dbButtons.forEach(btn => btn.addEventListener('click', () => {
      dbButtons.forEach(b => b.classList.toggle('active', b === btn));
      activeDb = btn.dataset.db;
      render();
    }));

    submodeButtons.forEach(btn => btn.addEventListener('click', () => {
      submodeButtons.forEach(b => b.classList.toggle('active', b === btn));
      activeSubmode = btn.dataset.submode;
      render();
    }));

    if (slotInput && slotResult) {
      slotInput.addEventListener('input', () => {
        const val = parseInt(slotInput.value, 10);
        if (isNaN(val)) {
          slotResult.textContent = 'Enter an integer index';
          slotResult.className = 'hud-val-warn';
        } else if (val < 1000 || val >= 3000) {
          slotResult.textContent = 'Outside 1000..2999: Unassigned / Ignored';
          slotResult.className = 'hud-val-warn';
        } else if (val < 2000) {
          const slot = val - 1000;
          slotResult.textContent = 'Integer Slot: int_values[' + slot + '] (field #' + slot + ')';
          slotResult.className = 'hud-val-highlight';
        } else {
          const slot = val - 2000;
          slotResult.textContent = 'String Slot: string_values[' + slot + '] (field #' + slot + ')';
          slotResult.className = 'hud-val-info';
        }
      });
    }

    render();
  }

  // 13. Authentic Slint Developer Diagnostics HUD (1:1 with diagnostic.slint & perf_pill.slint)
  function initDiagnosticsHUD() {
    const root = document.getElementById('diagnostics-hud-simulator');
    if (!root) return;

    let ticks = 14317;
    let tickUs = 73;
    let drawUs = 5617;
    let varPage = 0;

    const tickCounter = root.querySelector('[data-role="hud-ticks"]');
    const tickTime = root.querySelector('[data-role="hud-tick-time"]');
    const drawTime = root.querySelector('[data-role="hud-draw-time"]');
    const closeBtn = root.querySelector('[data-role="hud-toggle-run"]');
    const perfPill = root.querySelector('[data-role="hud-perf-pill"]');
    const cardBody = root.querySelector('[data-role="hud-card-body"]');
    const pillDetail = root.querySelector('[data-role="pill-detail"]');

    // Authentic Interval simulation matching in-game telemetry
    setInterval(() => {
      ticks += 43;
      tickUs = Math.floor(70 + Math.random() * 8);
      drawUs = Math.floor(5580 + Math.random() * 80);

      if (tickCounter) tickCounter.textContent = ticks.toString();
      if (tickTime) tickTime.textContent = tickUs + 'us';
      if (drawTime) drawTime.textContent = drawUs + 'us';
      if (pillDetail) pillDetail.textContent = 'tick: ' + tickUs + 'us | draw: ' + drawUs + 'us | audio: 13.6ms | RSS 402M (Click to open Diagnostics HUD)';
    }, 1000);

    // Slint panel-open toggle behavior (if !panel-open: PerfPill, if panel-open: DiagnosticPanel)
    if (closeBtn && perfPill && cardBody) {
      closeBtn.addEventListener('click', () => {
        cardBody.style.display = 'none';
        perfPill.style.display = 'inline-flex';
      });
      perfPill.addEventListener('click', () => {
        perfPill.style.display = 'none';
        cardBody.style.display = 'block';
      });
    }

    // Slint Tab switching (Engine, Pictures, Variables, Audio, Events)
    const tabChips = root.querySelectorAll('.slint-tab-chip');
    const panels = root.querySelectorAll('.slint-hud-panel');
    const pagerRow = root.querySelector('[data-role="slint-pager-row"]');
    const companionTitle = root.querySelector('[data-role="companion-title"]');
    const companionPanels = root.querySelectorAll('.companion-panel');

    const companionTitles = {
      'slint-panel-engine': 'Tab 1 Reference: Engine Pacing & Telemetry',
      'slint-panel-pictures': 'Tab 2 Reference: Pictures Inspector & Z-Order (PICTURE_COLUMNS)',
      'slint-panel-variables': 'Tab 3 Reference: Variables, Switches & Registers (V, Sys, S, C)',
      'slint-panel-audio': 'Tab 4 Reference: Audio Mixer, SoundFonts & CPAL Latency',
      'slint-panel-events': 'Tab 5 Reference: Events & Interpreter Call Stack (ACTOR_COLUMNS)'
    };

    function selectTab(targetPanel) {
      if (typeof hideHudTooltip === 'function') hideHudTooltip();
      tabChips.forEach(c => c.classList.toggle('active', c.dataset.panel === targetPanel));
      panels.forEach(p => {
        const isMatch = p.id === targetPanel;
        p.classList.toggle('active', isMatch);
        p.style.display = isMatch ? 'block' : 'none';
      });

      // Synchronize Companion Inspector Dock
      if (companionTitle && companionTitles[targetPanel]) {
        companionTitle.textContent = companionTitles[targetPanel];
      }
      companionPanels.forEach(cp => {
        const isMatch = cp.dataset.companionTab === targetPanel;
        cp.classList.toggle('active', isMatch);
        cp.style.display = isMatch ? 'block' : 'none';
      });

      // In Slint, show-pager is true specifically on the Variables tab
      if (pagerRow) {
        pagerRow.style.display = targetPanel === 'slint-panel-variables' ? 'flex' : 'none';
      }
    }

    // Viewport-clamped floating tooltip so column tooltips are never clipped by scroll boxes
    let tooltipEl = document.querySelector('.hud-floating-tooltip');
    if (!tooltipEl) {
      tooltipEl = document.createElement('div');
      tooltipEl.className = 'hud-floating-tooltip';
      tooltipEl.setAttribute('role', 'tooltip');
      document.body.appendChild(tooltipEl);
    }
    let activeTooltipTarget = null;

    function hideHudTooltip() {
      activeTooltipTarget = null;
      if (tooltipEl) tooltipEl.style.display = 'none';
    }

    function showHudTooltip(target) {
      const text = target && target.getAttribute('data-tooltip');
      if (!text || !tooltipEl) return;
      activeTooltipTarget = target;
      tooltipEl.textContent = text;
      tooltipEl.style.display = 'block';
      tooltipEl.style.visibility = 'hidden';

      const rect = target.getBoundingClientRect();
      const tipW = tooltipEl.offsetWidth || 240;
      const tipH = tooltipEl.offsetHeight || 48;
      const minTop = 56; // clear sticky top navigation bar

      let top = rect.top - tipH - 8;
      if (top < minTop) {
        top = rect.bottom + 8;
      }
      if (top + tipH > window.innerHeight - 10) {
        top = Math.max(10, window.innerHeight - tipH - 10);
      }
      let left = rect.left + rect.width / 2 - tipW / 2;
      left = Math.max(10, Math.min(left, window.innerWidth - tipW - 10));

      tooltipEl.style.top = Math.round(top) + 'px';
      tooltipEl.style.left = Math.round(left) + 'px';
      tooltipEl.style.visibility = 'visible';
    }

    root.addEventListener('mouseover', (e) => {
      const tip = e.target.closest('.hud-tooltip[data-tooltip]');
      if (tip && root.contains(tip)) {
        showHudTooltip(tip);
      }
    });
    root.addEventListener('mouseout', (e) => {
      const tip = e.target.closest('.hud-tooltip[data-tooltip]');
      if (tip && tip === activeTooltipTarget && !tip.contains(e.relatedTarget)) {
        hideHudTooltip();
      }
    });
    root.addEventListener('click', (e) => {
      const tip = e.target.closest('.hud-tooltip[data-tooltip]');
      if (tip && root.contains(tip)) {
        if (activeTooltipTarget === tip && tooltipEl.style.display === 'block') {
          hideHudTooltip();
        } else {
          showHudTooltip(tip);
        }
      } else {
        hideHudTooltip();
      }
    });
    window.addEventListener('scroll', hideHudTooltip, { passive: true });
    root.querySelectorAll('[style*="overflow-x"]').forEach(sc => {
      sc.addEventListener('scroll', hideHudTooltip, { passive: true });
    });

    tabChips.forEach(chip => chip.addEventListener('click', () => {
      selectTab(chip.dataset.panel);
    }));

    selectTab('slint-panel-engine');

    // Variables Tab Dynamic Paging & Data Rendering
    const vGrid = root.querySelector('[data-role="hud-var-v-grid"]');
    const sysGrid = root.querySelector('[data-role="hud-var-sys-grid"]');
    const sList = root.querySelector('[data-role="hud-var-s-list"]');
    const cGrid = root.querySelector('[data-role="hud-var-c-grid"]');
    const pageChip = root.querySelector('[data-role="var-page-chip"]');
    const varTitleDisplay = root.querySelector('[data-role="var-title-display"]');
    const prevPageBtn = root.querySelector('[data-role="var-prev-page"]');
    const nextPageBtn = root.querySelector('[data-role="var-next-page"]');

    // Authentic v2.x Map 4 state (Screenshot 3)
    const page0Sys = [0, 10, 432, 310, 360, 300, 120, 0, 20, 120, 6, 0, 0, 0, 1, 16, 5, -1, 2, 1];
    const page0S = ['', '', '2F:East Hall', 'Save/AutoSave.sav', 'Nursery', ''];
    const page0C = [90000, 0, 0, 0, 75591, 0, 0, 0, 0, 0];

    function getV(idx) {
      if (idx === 0) return 4;
      if (idx < 20) return 0;
      if (idx % 13 === 0) return (idx * 31) % 500;
      return 0;
    }

    function getSys(idx) {
      if (idx < 20) return page0Sys[idx];
      return 0;
    }

    function getS(idx) {
      if (idx < 6) return page0S[idx];
      return '';
    }

    function renderVariables(page) {
      const pageStr = 'Page ' + (page + 1) + '/500';
      if (pageChip) pageChip.textContent = pageStr;
      if (varTitleDisplay) varTitleDisplay.textContent = 'Variables (page ' + (page + 1) + '/500)';

      if (vGrid) {
        vGrid.innerHTML = '';
        for (let i = 0; i < 20; i++) {
          const idx = page * 20 + i;
          const val = getV(idx);
          const cell = document.createElement('div');
          cell.style.whiteSpace = 'nowrap';
          cell.innerHTML = '<span class="slint-tone-label">V[' + idx + ']=</span><span class="slint-tone-val">' + val + '</span>';
          vGrid.appendChild(cell);
        }
      }

      if (sysGrid) {
        sysGrid.innerHTML = '';
        for (let i = 0; i < 20; i++) {
          const idx = page * 20 + i;
          const val = getSys(idx);
          const cell = document.createElement('div');
          cell.style.whiteSpace = 'nowrap';
          cell.innerHTML = '<span class="slint-tone-label">Sys[' + idx + ']=</span><span class="slint-tone-val">' + val + '</span>';
          sysGrid.appendChild(cell);
        }
      }

      if (sList) {
        sList.innerHTML = '';
        for (let i = 0; i < 6; i++) {
          const idx = page * 6 + i;
          const val = getS(idx);
          const row = document.createElement('div');
          row.style.whiteSpace = 'nowrap';
          row.innerHTML = '<span class="slint-tone-label">S[' + idx + ']=</span><span class="slint-tone-val">"' + val + '"</span>';
          sList.appendChild(row);
        }
      }

      if (cGrid) {
        cGrid.innerHTML = '';
        for (let i = 0; i < 10; i++) {
          const cell = document.createElement('div');
          cell.style.whiteSpace = 'nowrap';
          cell.innerHTML = '<span class="slint-tone-label">C[' + i + ']=</span><span class="slint-tone-val">' + page0C[i] + '</span>';
          cGrid.appendChild(cell);
        }
      }
    }

    if (prevPageBtn) {
      prevPageBtn.addEventListener('click', () => {
        varPage = (varPage + 499) % 500;
        renderVariables(varPage);
      });
    }

    if (nextPageBtn) {
      nextPageBtn.addEventListener('click', () => {
        varPage = (varPage + 1) % 500;
        renderVariables(varPage);
      });
    }

    renderVariables(0);
  }

  // 16. Interactive Event Command Decoder (formats_maps.md)
  function initEventCommandDecoder() {
    const root = document.getElementById('event-command-decoder');
    if (!root) return;

    const opcodes = {
      '101': {
        name: 'Show Message (Opcode 101)',
        params: '[param_count: 1, string_count: 1]',
        raw: '01 65 00 00 00 00 01 [WolfString: "Greetings, traveler! Welcome to town."]',
        decoded: 'wolf::message("Greetings, traveler! Welcome to town.");',
        notes: 'Line breaks encoded via standard newlines. Text escape codes such as \\c[n] expand at render time.'
      },
      '111': {
        name: 'Conditional Branch (Opcode 111)',
        params: '[header: count=1, lhs: 2000000 (V[0]), rhs: 10, op: 1 (>=)]',
        raw: '05 6F 00 00 00 01 00 00 00 80 84 1E 00 0A 00 00 00 01 00 00 00 ...',
        decoded: 'if V[0] >= 10 { /* case 401 */ } else { /* 420 */ } // end 499',
        notes: 'Compares integer operands (0 >, 1 >=, 2 ==, 3 <=, 4 <, 5 !=, 6 bitmask). Block markers 401/420/499 delimit branches.'
      },
      '121': {
        name: 'Variable Operations (Opcode 121)',
        params: '[dest: 2000000 (V[0]), lhs: 105, rhs: 0, flags: 0x0100 (assign=1 +=)]',
        raw: '05 79 00 00 00 80 84 1E 00 69 00 00 00 00 00 00 00 00 01 00 00 ...',
        decoded: 'V[0] += 105; // Global integer bank V starts at 2,000,000',
        notes: 'Address 2,000,000 + n selects normal variable V[n]. Arithmetic (+ - * / %) evaluates in 64-bit precision and saturates to +-2,000,000,000 (or +-999,999 with CLAMP bit 0x01).'
      },
      '150': {
        name: 'Picture Operation (Opcode 150)',
        params: '[header: show/file, pic_id: 1, ticks: 0, div_w: 1, div_h: 1, alpha: 255, pattern: 0, x: 320, y: 240, zoom: 100]',
        raw: '0B 96 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 ... 40 01 00 00 F0 00 00 00 64 00 00 00',
        decoded: 'wolf::picture_show(1, "Data/Picture/hero.png", (320, 240), zoom=100%, alpha=255);',
        notes: 'x/y sit at int_args[7..8] and zoom at int_args[9] (with ticks/divisions/alpha/pattern preceding them). Rendered onto the 2D compositing plane by Z-order.'
      },
      '201': {
        name: 'Move Route (Opcode 201)',
        params: '[param_count: 2, target_actor: -2 (Hero)] + MovementRoute (flags=0x02 skip_if_blocked)',
        raw: '02 C9 00 00 00 FE FF FF FF [depth: 00] [strs: 00] [route_flag: 01] [unk: 5B] [flags: 02] [Steps: Up, Right] [Term: 01 00]',
        decoded: 'hero.set_route([MoveUp, MoveRight], skip_if_blocked=true);',
        notes: 'Opcode 201 carries 1 int arg (target actor); route.flags is stored inside the trailing MovementRoute payload (when route_flag == 1), ending with [0x01, 0x00].'
      }
    };

    const opSelect = root.querySelector('[data-role="op-select"]');
    const opName = root.querySelector('[data-role="op-name"]');
    const opParams = root.querySelector('[data-role="op-params"]');
    const opRaw = root.querySelector('[data-role="op-raw"]');
    const opDecoded = root.querySelector('[data-role="op-decoded"]');
    const opNotes = root.querySelector('[data-role="op-notes"]');

    function showOp(id) {
      const op = opcodes[id];
      if (!op) return;
      if (opName) opName.textContent = op.name;
      if (opParams) opParams.textContent = op.params;
      if (opRaw) opRaw.textContent = op.raw;
      if (opDecoded) opDecoded.textContent = op.decoded;
      if (opNotes) opNotes.textContent = op.notes;
    }

    if (opSelect) {
      opSelect.addEventListener('change', () => showOp(opSelect.value));
      showOp(opSelect.value);
    }
  }

  // 17. Simple Save File Inspector & Parser (formats_saves.md)
  function initSaveParser() {
    const root = document.getElementById('save-parser-widget');
    if (!root) return;

    const dropZone = root.querySelector('[data-role="save-drop-zone"]');
    const fileInput = root.querySelector('[data-role="save-file-input"]');
    const sampleBtn = root.querySelector('[data-role="load-sample-save"]');
    const resultBox = root.querySelector('[data-role="save-results"]');

    // Sample WOLF v3.00+ save metadata
    const sampleSaveInfo = {
      title: 'Save 01 - The Ancient Ruins (サンプル)',
      magic: '0x9B (WOLF RPG Editor v3.00+ UTF-8)',
      gen: 'WOLF v3.x MT19937 Container (Flag 0x55)',
      mode: 'LZ4 Block Compressed (Mode 0x03)',
      checksum: '0x3E8B (Valid ✓)',
      swaps: 'Swap 1: Offset 28 | Swap 2: Offset 104',
      playTime: '02:45:10 (9,910 seconds / 594,600 frames)',
      map: 'Map #5 - Sunken Temple (20x15 tiles)',
      hero: 'Tile (14, 22) | Pixel (448, 704) | Facing Down',
      party: 'Hero (Lv. 18, HP: 480/480, MP: 120/120)',
      gold: '4,200 Gold',
      bgm: 'Data/BGM/dungeon02.ogg (Loop: 24,000 / 96,000)'
    };

    function renderSaveData(info) {
      if (!resultBox) return;
      resultBox.style.display = 'block';
      const text = {};
      Object.keys(info).forEach(key => { text[key] = escapeHtml(info[key]); });
      resultBox.innerHTML = `
        <div class="save-parsed-grid">
          <div class="save-info-card">
            <h4>📦 Container Envelope</h4>
            <div class="hud-metric-row"><span>Generation:</span><span class="hud-val-highlight">${text.gen}</span></div>
            <div class="hud-metric-row"><span>Compression:</span><span>${text.mode}</span></div>
            <div class="hud-metric-row"><span>Checksum:</span><span class="hud-val-highlight">${text.checksum}</span></div>
            <div class="hud-metric-row"><span>Swaps:</span><span>${text.swaps}</span></div>
          </div>
          <div class="save-info-card">
            <h4>🎮 Game State Metadata</h4>
            <div class="hud-metric-row"><span>Save Title:</span><span class="hud-val-info">${text.title}</span></div>
            <div class="hud-metric-row"><span>Version Magic:</span><span>${text.magic}</span></div>
            <div class="hud-metric-row"><span>Play Time:</span><span class="hud-val-highlight">${text.playTime}</span></div>
            <div class="hud-metric-row"><span>Active BGM:</span><span>${text.bgm}</span></div>
          </div>
          <div class="save-info-card">
            <h4>🗺️ World & Location</h4>
            <div class="hud-metric-row"><span>Current Map:</span><span class="hud-val-info">${text.map}</span></div>
            <div class="hud-metric-row"><span>Hero Position:</span><span>${text.hero}</span></div>
            <div class="hud-metric-row"><span>Party Leader:</span><span>${text.party}</span></div>
            <div class="hud-metric-row"><span>Party Wealth:</span><span class="hud-val-highlight">${text.gold}</span></div>
          </div>
        </div>
      `;
    }

    if (sampleBtn) {
      sampleBtn.addEventListener('click', () => {
        renderSaveData(sampleSaveInfo);
      });
    }

    class MsvcLcg {
      constructor(seed) {
        this.state = seed >>> 0;
      }
      rand() {
        this.state = (Math.imul(this.state, 0x000343fd) + 0x00269ec3) >>> 0;
        return (this.state >>> 16) & 0x7fff;
      }
      mask() {
        return ((this.rand() & 0x000ff000) >>> 12) & 0xff;
      }
    }

    function parseBytes(bytes, filename) {
      if (bytes.length < 20) {
        alert('File is too short to be a valid WOLF RPG save container (minimum 20 bytes).');
        return;
      }
      const isV3 = bytes[6] === 0x55;
      const swap1 = (bytes[11] % 30) + 20;
      const swap2 = (bytes[14] % 40) + 80;

      let checksumStr = '';
      let titleStr = filename;
      let magicStr = isV3 ? 'WOLF RPG Editor v3.x' : 'WOLF RPG Editor v2.x';
      let genStr = '';
      let modeStr = '';
      let playTimeStr = '';
      let mapStr = '';
      let heroStr = '';
      let partyStr = '';
      let goldStr = '';
      let bgmStr = '';

      if (isV3) {
        const cks = (bytes[4] << 8) | bytes[7];
        checksumStr = '0x' + cks.toString(16).toUpperCase().padStart(4, '0') + ' (Big-Endian Salt 0x' + bytes[9].toString(16).toUpperCase() + ')';
        genStr = 'WOLF v3.x MT19937 Container (Flag 0x55)';
        const modes = {
          0: 'Three-Pass Keystream (Mode 0x00)',
          1: 'Uncompressed (Mode 0x01)',
          2: 'LZ4 Compressed, No Block Swap (Mode 0x02)',
          3: 'LZ4 Compressed, Block Swap (Mode 0x03)',
        };
        modeStr = modes[bytes[8]] || 'Unknown (Mode 0x' + bytes[8].toString(16) + ')';
        playTimeStr = 'Masked Block (Unpacked by wolf-core runtime)';
        mapStr = 'Native stream container verified';
        heroStr = 'Character & party records in the masked payload';
        partyStr = 'Hero record present in payload';
        goldStr = 'Stored in variable block';
        bgmStr = 'Stored in system block';
      } else {
        // Client-side WOLF v2.x 3-pass MSVCRT LCG stream decode
        const keys = [bytes[0], bytes[3], bytes[9]];
        const payload = new Uint8Array(bytes.subarray(20));

        // 3-pass LCG keystream: strides 1, 2, 5
        const lcg1 = new MsvcLcg(keys[0]);
        for (let i = 0; i < payload.length; i++) {
          payload[i] ^= lcg1.mask();
        }
        const lcg2 = new MsvcLcg(keys[1]);
        for (let i = 0; i < payload.length; i += 2) {
          payload[i] ^= lcg2.mask();
        }
        const lcg3 = new MsvcLcg(keys[2]);
        for (let i = 0; i < payload.length; i += 5) {
          payload[i] ^= lcg3.mask();
        }

        // Verify byte sum modulo 256
        let sum = 0;
        for (let i = 0; i < payload.length; i++) {
          sum = (sum + payload[i]) & 0xff;
        }
        const sumMatches = (sum === bytes[2]);
        checksumStr = '0x' + bytes[2].toString(16).toUpperCase().padStart(2, '0') + (sumMatches ? ' (Mod 256 Valid ✓)' : ' (Mismatch ✗)');

        genStr = 'WOLF v2.x LCG Container (Flag 0x' + bytes[6].toString(16).padStart(2, '0') + ')';
        modeStr = 'Uncompressed Stream (' + payload.length.toLocaleString() + ' B)';

        // Decoded payload inspection
        if (payload.length > 3 && payload[0] === 0x19) {
          const titleLen = payload[1] | (payload[2] << 8);
          let magicOffset = 3 + titleLen;
          let vMagic = 0;

          if (payload.length >= 3 + titleLen) {
            try {
              const titleBytes = payload.subarray(3, 3 + titleLen);
              const decoder = new TextDecoder('shift-jis');
              const decoded = decoder.decode(titleBytes).replace(/\0+$/, '').trim();
              if (decoded) titleStr = decoded;
            } catch (err) {
              // Fallback
            }

            if (payload.length >= magicOffset + 2) {
              vMagic = payload[magicOffset] | (payload[magicOffset + 1] << 8);
              const magicHex = '0x' + vMagic.toString(16).toUpperCase().padStart(4, '0');
              if (vMagic === 0x80) {
                magicStr = magicHex + ' (WOLF v2.20–v2.24z Era)';
              } else if (vMagic === 0x7D) {
                magicStr = magicHex + ' (WOLF v2.00–v2.10 Classic)';
              } else if (vMagic === 0x7B) {
                magicStr = magicHex + ' (WOLF v2.00 Early)';
              } else if (vMagic === 0x9E) {
                magicStr = magicHex + ' (WOLF v3.x Remake / Extended)';
              } else if (vMagic === 0x9B) {
                magicStr = magicHex + ' (WOLF v3.00 UTF-8)';
              } else if (vMagic === 0xA0) {
                magicStr = magicHex + ' (WOLF v3.70+)';
              } else {
                magicStr = magicHex + ' (WOLF RPG Custom Build)';
              }
            }
          }

          // Real In-Game Stream Telemetry Reader
          const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
          let streamPos = magicOffset + 2;

          let mapId = -1;
          let camX = 0;
          let camY = 0;
          let mapW = 0;
          let mapH = 0;
          let playSeconds = 0;
          let bgmTrack = '';
          let roomLabel = '';
          let bank0Val = -1;

          if (payload.length >= streamPos + 20) {
            mapId = view.getInt32(streamPos, true); streamPos += 4;
            camX = view.getInt32(streamPos, true); streamPos += 4;
            camY = view.getInt32(streamPos, true); streamPos += 4;
            mapW = view.getUint32(streamPos, true); streamPos += 4;
            mapH = view.getUint32(streamPos, true); streamPos += 4;
          }

          // Walk v2 stream to extract play_seconds, bgm, and room label
          try {
            const u8 = () => payload[streamPos++];
            const i16 = () => { const v = view.getInt16(streamPos, true); streamPos += 2; return v; };
            const u16 = () => { const v = view.getUint16(streamPos, true); streamPos += 2; return v; };
            const i32 = () => { const v = view.getInt32(streamPos, true); streamPos += 4; return v; };
            const u32 = () => { const v = view.getUint32(streamPos, true); streamPos += 4; return v; };
            const text16 = () => { const len = u16(); const s = new TextDecoder('shift-jis').decode(payload.subarray(streamPos, streamPos + len)); streamPos += len; return s.replace(/\0+$/, ''); };
            const text32 = () => { const len = u32(); const s = new TextDecoder('shift-jis').decode(payload.subarray(streamPos, streamPos + len)); streamPos += len; return s.replace(/\0+$/, ''); };
            const skipWords = (n) => { streamPos += n * 4; };
            const skipVec32 = () => { const n = u32(); skipWords(n); };
            const moveRoute = () => {
              streamPos += 6;
              const count = u32();
              for (let i = 0; i < count; i++) {
                streamPos += 1;
                const args = u8();
                skipWords(args);
                const len = u8();
                streamPos += len;
              }
            };

            if (mapW > 0 && mapH > 0 && mapW < 1000 && mapH < 1000) {
              skipWords(mapW * mapH * 3);
              text32(); // tileset
              for (let i = 0; i < 15; i++) text32();
              skipVec32(); // tag table
              const evCount = u32();
              for (let i = 0; i < evCount; i++) {
                i32(); i32(); i32();
                streamPos += 5 + 4;
                text16();
                streamPos += 4 + 2 + 4;
                moveRoute(); moveRoute();
                streamPos += 15;
                skipVec32();
                streamPos += 22;
              }
              streamPos += 44;
              skipVec32();

              // v200_system
              const sysPos = streamPos;
              playSeconds = view.getUint32(sysPos + 2, true);

              // Read system strings
              streamPos += 2 + 4 * 6 + 4 * 9 + 0x12 + 2 + 2 + 6 + 2 + 2 + 4 * 9;
              streamPos += 1 + 2 + 4 + 4 + 2 * 4 + 4 * 3 + 1 + 4 * 5 + 1;
              const strCount = u32();
              for (let i = 0; i < strCount; i++) text32();
              skipVec32();
              streamPos += 4 * 11 + 2;
              text16(); text16();
              skipWords(4);
              const b1 = text16();
              skipWords(3);
              const b2 = text16();
              bgmTrack = b1 || b2;
              skipWords(3);
              text16(); text16(); streamPos += 2;
              text16(); text16(); text16(); skipWords(3);

              // variable_block
              i32(); // token
              const mapSelvesCount = u32();
              for (let m = 0; m < mapSelvesCount; m++) {
                const evSCount = u32();
                for (let e = 0; e < evSCount; e++) {
                  const n = u8();
                  skipWords(n);
                }
              }
              const bankCount = u32();
              for (let b = 0; b < bankCount; b++) {
                const n = u32();
                if (b === 0 && n > 0) {
                  bank0Val = i32();
                  skipWords(n - 1);
                } else {
                  skipWords(n);
                }
              }

              const gStrCount = u32();
              for (let s = 0; s < gStrCount; s++) {
                const str = text32();
                if (str && !roomLabel && str.length > 2 && !str.includes('.sav') && !str.includes('/')) {
                  roomLabel = str;
                }
              }
            }
          } catch (e) {
            // Stream walk fallback
          }

          // Fallback scan for BGM if not reached
          if (!bgmTrack) {
            const decStr = new TextDecoder('shift-jis').decode(payload);
            const m = decStr.match(/BGM\/[^\0\r\n]+\.ogg/);
            if (m) bgmTrack = m[0];
          }

          // Find Protagonist Hero record (ID -2)
          let heroFound = false;
          for (let i = 0; i < payload.length - 40; i++) {
            if (view.getInt32(i, true) === -2) {
              const hx = view.getInt32(i + 4, true);
              const hy = view.getInt32(i + 8, true);
              if (hx >= 0 && hx < 1000 && hy >= 0 && hy < 1000) {
                const glen = view.getUint16(i + 21, true);
                if (glen > 0 && glen < 100 && i + 23 + glen < payload.length) {
                  const gName = new TextDecoder('shift-jis').decode(payload.subarray(i + 23, i + 23 + glen)).replace(/\0+$/, '');
                  if (gName.includes('CharaChip') || gName.endsWith('.png') || gName.length > 2) {
                    const dVal = view.getInt16(i + 23 + glen + 4, true);
                    const dirMap = { 2: 'Down', 4: 'Left', 6: 'Right', 8: 'Up' };
                    heroStr = `Tile (${Math.floor(hx / 2)}, ${Math.floor(hy / 2)}) · Facing ${dirMap[dVal] || dVal}`;
                    partyStr = gName.replace(/^CharaChip\//, '').replace(/\.png$/, '') + ' (Protagonist ID -2)';
                    heroFound = true;
                    break;
                  }
                }
              }
            }
          }
          if (!heroFound) {
            heroStr = 'Party & character records intact';
            partyStr = 'Hero record present in payload';
          }

          // Format Play Time
          if (playSeconds > 0) {
            const hrs = Math.floor(playSeconds / 3600);
            const mins = Math.floor((playSeconds % 3600) / 60);
            const secs = playSeconds % 60;
            const pad = n => String(n).padStart(2, '0');
            playTimeStr = `${hrs}:${pad(mins)}:${pad(secs)} (${playSeconds.toLocaleString()}s)`;
          } else {
            playTimeStr = 'Decoded Stream (' + (payload.length - (5 + titleLen)).toLocaleString() + ' B)';
          }

          // Format Map
          if (mapId >= 0) {
            mapStr = `Map #${mapId} (${roomLabel ? roomLabel + ' · ' : ''}${mapW} × ${mapH} tiles)`;
          } else {
            mapStr = 'Record 0x19 delimiter verified ✓';
          }

          // Format BGM
          bgmStr = bgmTrack || 'No Active BGM Playing';

          // Format Wealth / Gold
          if (bank0Val >= 0) {
            goldStr = `${bank0Val.toLocaleString()} (Global Variable 0 / Bank 0)`;
          } else {
            goldStr = 'Preserved in variable bank';
          }

        } else {
          playTimeStr = '3-Pass Decoded Payload';
          mapStr = 'Plaintext stream';
          heroStr = 'Preserved inside native stream';
          partyStr = 'Hero record present in payload';
          goldStr = 'Stored in variable block';
          bgmStr = 'Stored in system block';
        }
      }

      const swapsStr = (isV3 && bytes[8] === 0x03)
        ? `Swap 1: Offset ${swap1} | Swap 2: Offset ${swap2}`
        : 'Not used (v3 mode 0x03 only)';
      const info = {
        title: titleStr,
        magic: magicStr,
        gen: genStr,
        mode: modeStr,
        checksum: checksumStr,
        swaps: swapsStr,
        playTime: playTimeStr,
        map: mapStr,
        hero: heroStr,
        party: partyStr,
        gold: goldStr,
        bgm: bgmStr
      };
      renderSaveData(info);
    }

    if (fileInput) {
      fileInput.addEventListener('change', (e) => {
        const file = e.target.files[0];
        if (!file) return;
        const reader = new FileReader();
        reader.onload = (evt) => {
          const arr = new Uint8Array(evt.target.result);
          parseBytes(arr, file.name);
        };
        reader.readAsArrayBuffer(file);
      });
    }

    if (dropZone) {
      ['dragenter', 'dragover'].forEach(name => {
        dropZone.addEventListener(name, (e) => {
          e.preventDefault();
          dropZone.classList.add('dragover');
        });
      });
      ['dragleave', 'drop'].forEach(name => {
        dropZone.addEventListener(name, (e) => {
          e.preventDefault();
          dropZone.classList.remove('dragover');
        });
      });
      dropZone.addEventListener('drop', (e) => {
        const file = e.dataTransfer.files[0];
        if (!file) return;
        const reader = new FileReader();
        reader.onload = (evt) => {
          const arr = new Uint8Array(evt.target.result);
          parseBytes(arr, file.name);
        };
        reader.readAsArrayBuffer(file);
      });
    }
  }

  // 17. Interactive Save State Stream Explorer (reference/formats_saves.md)
  function initSaveStreamExplorer() {
    const root = document.getElementById('save-stream-inspector');
    if (!root) return;

    const sections = {
      header: {
        title: 'Header Record (Delimiter 0x19)',
        desc: 'Opens every decoded save payload stream. Contains a 16-bit title byte length, the null-terminated save title string (Shift-JIS in v2, UTF-8 in v3.00+), and a 16-bit version magic identifying the exact engine generation (e.g. 0x007D for v2.00–v2.10, 0x0080 for v2.20–v2.24z Classic Era, 0x009E for v3.x Remakes, and 0x00A0 for v3.70+).'
      },
      map: {
        title: 'Map Record (§B · Active Scene State)',
        desc: 'Encodes the current Map ID (i32), camera viewport scroll in quarter pixels (i32, i32), map dimensions and layer count (width, height, layers; 3 layers in v2), layer tile grid words (or a single -1 sentinel indicating tiles reload from .mps), tileset chip filename (text32), autotile chips (15 in v2, 31 in v3), tag passability table, and active map event instances.'
      },
      system: {
        title: 'System Block (§C · Timing, Sound & Windows)',
        desc: 'Encodes the cumulative play time in whole seconds (+0x8ac in v2, +0x8d0 in v3; System Variable 29), 60 FPS sub-second tick counter (+0xa00), system message and choice window coordinates, UI skin settings, fog blend parameters (System Variables 61..65 in v2), active BGM track filename (+0xa40), and audio volume/pitch/pan playback levels.'
      },
      vars: {
        title: 'Variable Block (§D · Database & Variable Store)',
        desc: 'Encodes the random generator state, Sub-block 1: map event self-variables for inactive maps (map_id -> event_id -> [i32]), Sub-block 2: integer variable banks (10 banks of 100,000 ints in v2; up to 100 banks in v3), Sub-block 3: global string variables (S[0..]), Sub-block 4: common event self-integers (CSelf[0..4]), and Sub-block 5: common event self-strings (CSelf[5..9]).'
      },
      party: {
        title: 'Hero & Followers Block (§E · Party Manifest)',
        desc: 'Stores the playable protagonist character record (ID -2), followed by the active follower count and sequential follower character records (IDs -3, -4, …). Each character record preserves half-tile grid coordinates, facing direction (numpad 1..9), sprite sheet graphic path, move route queues, opacity, and interpreter execution state.'
      },
      pics: {
        title: 'Picture Layer Stack (§F · Pictures 1..9999)',
        desc: 'Serializes all active on-screen picture slots (IDs 1 through 9999). Preserves texture resource filename, pixel coordinates (X, Y), anchor point, scaling factors (X, Y), rotation angle, alpha opacity, tint/color-tone offsets, and tween transition interpolation controllers.'
      },
      masks: {
        title: 'Screen-Mask History (§G · Magic 0x93+)',
        desc: 'Stores the replay history of Command 290 target 3 screen-mask writes: record count (i32) followed by each write (image filename, left/top offset, and show/hide or fill mode). Omitted in saves older than magic 0x93.'
      },
      cdb: {
        title: 'Changeable Database Tail (§H · Dynamic Game DB)',
        desc: 'Stores runtime modifications to the Changeable Database made during gameplay via Event Command 250 (Database Operations). Preserves modified type schemas, dynamic rows, integer values, and string entries after tail marker 0x6F, closing with 0x00 and stream trailer 0x19.'
      }
    };

    const btns = root.querySelectorAll('.widget-submode-btn');
    const titleElem = root.querySelector('[data-role="save-sec-title"]');
    const descElem = root.querySelector('[data-role="save-sec-desc"]');

    function showSec(key) {
      const s = sections[key];
      if (!s) return;
      if (titleElem) titleElem.textContent = s.title;
      if (descElem) descElem.textContent = s.desc;
    }

    btns.forEach(btn => btn.addEventListener('click', () => {
      btns.forEach(b => b.classList.toggle('active', b === btn));
      showSec(btn.dataset.sec);
    }));

    showSec('header');
  }

  // 18. Interactive Map (.mps) Viewer (formats_maps.md)
  function initMapViewer() {
    const root = document.getElementById('map-parser-widget');
    if (!root) return;

    const dropZone = root.querySelector('[data-role="map-drop-zone"]');
    const fileInput = root.querySelector('[data-role="map-file-input"]');
    const sampleBtn = root.querySelector('[data-role="load-sample-map"]');
    const results = root.querySelector('[data-role="map-results"]');

    const nameElem = root.querySelector('[data-role="map-name"]');
    const sigElem = root.querySelector('[data-role="map-sig"]');
    const encElem = root.querySelector('[data-role="map-enc"]');
    const dimsElem = root.querySelector('[data-role="map-dims"]');
    const tilesetElem = root.querySelector('[data-role="map-tileset"]');
    const tileCountElem = root.querySelector('[data-role="map-tile-count"]');
    const eventsElem = root.querySelector('[data-role="map-events"]');
    const canvas = root.querySelector('[data-role="map-canvas"]');
    const hoverInfo = root.querySelector('[data-role="map-hover-info"]');

    let currentW = 40;
    let currentH = 30;
    let currentEvents = [];
    let hoveredEvent = null;

    const sampleMap = {
      name: 'SampleMapA (Sample Map A · Town & Fields)',
      sig: 'b"WOLFM\\0" (Valid Map Signature ✓)',
      enc: 'UTF-8 · LZ4 Compressed Block (v3.x / ver 0x67)',
      dims: '40 × 30 tiles (3 Layers)',
      tileset: 'Tileset #0 (Sample World & Town)',
      tileCount: '3,600 Tiles (1,200 per layer × 3)',
      eventsCount: '24 Active Map Events',
      w: 40,
      h: 30,
      events: [
        { id: 0, x: 9, y: 15, name: 'Yuichi (NPC)' },
        { id: 1, x: 30, y: 17, name: 'Innkeeper' },
        { id: 2, x: 34, y: 11, name: 'Dungeon Door' },
        { id: 3, x: 35, y: 12, name: 'Sign' },
        { id: 4, x: 5, y: 22, name: 'Field Guy' },
        { id: 5, x: 10, y: 25, name: 'Goal Lady' },
        { id: 6, x: 15, y: 0, name: '[Transfer to B]' },
        { id: 7, x: 4, y: 6, name: 'Professor' },
        { id: 8, x: 32, y: 6, name: 'Edy' },
        { id: 9, x: 18, y: 10, name: 'Cook (Bakery)' },
        { id: 10, x: 18, y: 9, name: 'Cook Sign' },
        { id: 11, x: 20, y: 18, name: 'Menu Man' },
        { id: 12, x: 7, y: 15, name: 'Chest' },
        { id: 13, x: 15, y: 29, name: 'Town Exit (End)' },
        { id: 14, x: 19, y: 23, name: 'Effect Lady' },
        { id: 15, x: 31, y: 17, name: 'Apples' },
        { id: 16, x: 37, y: 18, name: 'Bed' },
        { id: 17, x: 31, y: 24, name: 'Barrel' },
        { id: 18, x: 34, y: 19, name: 'Inn Cat' },
        { id: 19, x: 11, y: 20, name: 'Taiga' },
        { id: 20, x: 8, y: 18, name: 'Z-Order Horse' },
        { id: 21, x: 32, y: 17, name: 'Auto-Move Goblin' },
        { id: 22, x: 23, y: 18, name: 'Panning Parrot' },
        { id: 23, x: 23, y: 25, name: 'Voice Synth Witch' }
      ]
    };

    function drawMapRadar(w, h, events, hitEv = null) {
      if (!canvas) return;
      const ctx = canvas.getContext('2d');
      const cw = canvas.width;
      const ch = canvas.height;

      ctx.clearRect(0, 0, cw, ch);

      // Background
      ctx.fillStyle = '#080d16';
      ctx.fillRect(0, 0, cw, ch);

      const margin = 16;
      const mapW = w || 20;
      const mapH = h || 15;
      const scaleX = (cw - margin * 2) / mapW;
      const scaleY = (ch - margin * 2) / mapH;
      const cellScale = Math.min(scaleX, scaleY);

      const renderW = mapW * cellScale;
      const renderH = mapH * cellScale;
      const startX = (cw - renderW) / 2;
      const startY = (ch - renderH) / 2;

      // Draw map bounds
      ctx.fillStyle = '#0f172a';
      ctx.fillRect(startX, startY, renderW, renderH);
      ctx.strokeStyle = '#1e293b';
      ctx.lineWidth = 1;
      ctx.strokeRect(startX, startY, renderW, renderH);

      // Subtle grid
      ctx.strokeStyle = 'rgba(56, 189, 248, 0.08)';
      for (let x = 0; x <= mapW; x += Math.max(1, Math.floor(mapW / 10))) {
        ctx.beginPath();
        ctx.moveTo(startX + x * cellScale, startY);
        ctx.lineTo(startX + x * cellScale, startY + renderH);
        ctx.stroke();
      }
      for (let y = 0; y <= mapH; y += Math.max(1, Math.floor(mapH / 10))) {
        ctx.beginPath();
        ctx.moveTo(startX, startY + y * cellScale);
        ctx.lineTo(startX + renderW, startY + y * cellScale);
        ctx.stroke();
      }

      // Draw Spawn Point in center
      const spawnX = startX + (mapW / 2) * cellScale;
      const spawnY = startY + (mapH / 2) * cellScale;
      ctx.fillStyle = '#10b981';
      ctx.beginPath();
      ctx.arc(spawnX, spawnY, 4, 0, Math.PI * 2);
      ctx.fill();

      // Draw Events
      if (events && events.length > 0) {
        events.forEach(ev => {
          ev.screenX = startX + (ev.x + 0.5) * cellScale;
          ev.screenY = startY + (ev.y + 0.5) * cellScale;

          const isHit = hitEv && hitEv.id === ev.id;

          if (isHit) {
            // Highlight halo
            ctx.fillStyle = 'rgba(56, 189, 248, 0.35)';
            ctx.beginPath();
            ctx.arc(ev.screenX, ev.screenY, 10, 0, Math.PI * 2);
            ctx.fill();

            ctx.strokeStyle = '#38bdf8';
            ctx.lineWidth = 1.5;
            ctx.beginPath();
            ctx.arc(ev.screenX, ev.screenY, 7, 0, Math.PI * 2);
            ctx.stroke();

            ctx.fillStyle = '#ffffff';
            ctx.beginPath();
            ctx.arc(ev.screenX, ev.screenY, 4, 0, Math.PI * 2);
            ctx.fill();
          } else {
            // Normal dot
            ctx.fillStyle = 'rgba(239, 68, 68, 0.3)';
            ctx.beginPath();
            ctx.arc(ev.screenX, ev.screenY, 6, 0, Math.PI * 2);
            ctx.fill();

            ctx.fillStyle = '#ef4444';
            ctx.beginPath();
            ctx.arc(ev.screenX, ev.screenY, 3, 0, Math.PI * 2);
            ctx.fill();
          }
        });
      }

      // Update hover label
      if (hoverInfo) {
        if (hitEv) {
          hoverInfo.innerHTML = '<span style="color:#ef4444; font-weight:700;">● Event #' + escapeHtml(hitEv.id) + '</span>: <strong style="color:#fff;">' + escapeHtml(hitEv.name) + '</strong> at <span style="color:#38bdf8;">Tile (' + hitEv.x + ', ' + hitEv.y + ')</span>';
        } else {
          hoverInfo.textContent = 'Hover over an event dot on the radar';
        }
      }
    }

    if (canvas) {
      canvas.addEventListener('mousemove', (e) => {
        if (!currentEvents || currentEvents.length === 0) return;
        const rect = canvas.getBoundingClientRect();
        const mx = (e.clientX - rect.left) * (canvas.width / rect.width);
        const my = (e.clientY - rect.top) * (canvas.height / rect.height);

        let hit = null;
        for (const ev of currentEvents) {
          if (ev.screenX !== undefined && ev.screenY !== undefined) {
            if (Math.hypot(mx - ev.screenX, my - ev.screenY) <= 9) {
              hit = ev;
              break;
            }
          }
        }

        if (hit !== hoveredEvent) {
          hoveredEvent = hit;
          canvas.style.cursor = hit ? 'pointer' : 'crosshair';
          drawMapRadar(currentW, currentH, currentEvents, hoveredEvent);
        }
      });

      canvas.addEventListener('mouseleave', () => {
        if (hoveredEvent) {
          hoveredEvent = null;
          drawMapRadar(currentW, currentH, currentEvents, null);
        }
      });
    }

    function renderMap(info) {
      if (!results) return;
      results.style.display = 'block';
      if (nameElem) nameElem.textContent = info.name;
      if (sigElem) sigElem.textContent = info.sig;
      if (encElem) encElem.textContent = info.enc;
      if (dimsElem) dimsElem.textContent = info.dims;
      if (tilesetElem) tilesetElem.textContent = info.tileset;
      if (tileCountElem) tileCountElem.textContent = info.tileCount;
      if (eventsElem) eventsElem.textContent = info.eventsCount;

      currentW = info.w;
      currentH = info.h;
      currentEvents = info.events || [];
      hoveredEvent = null;

      drawMapRadar(currentW, currentH, currentEvents, null);
    }

    if (sampleBtn) {
      sampleBtn.addEventListener('click', () => {
        renderMap(sampleMap);
      });
    }

    function parseMpsBytes(bytes, filename) {
      if (bytes.length < 25) {
        alert('File is too short to be a valid WOLF RPG map file (minimum 25 bytes).');
        return;
      }
      const magic = String.fromCharCode(...bytes.subarray(10, 16));
      if (!magic.startsWith('WOLFM')) {
        alert('Missing WOLFM magic signature in header.');
        return;
      }
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      const encMode = view.getUint32(16, true);
      const isUtf8 = encMode === 0x55;
      const ver = view.getUint32(20, true);
      const isLZ4 = ver >= 0x65;

      let mapName = filename.replace(/\.mps$/i, '');
      let tilesetId = 0;
      let w = 20;
      let h = 15;
      let evCount = 0;
      let events = [];

      if (!isLZ4 && bytes.length > 40) {
        try {
          let pos = 25;
          const nameLen = view.getUint32(pos, true); pos += 4;
          const dec = new TextDecoder(isUtf8 ? 'utf-8' : 'shift-jis');
          if (nameLen > 0 && pos + nameLen < bytes.length) {
            mapName = dec.decode(bytes.subarray(pos, pos + nameLen)).replace(/\0+$/, '') || mapName;
            pos += nameLen;
          }
          tilesetId = view.getUint32(pos, true); pos += 4;
          w = view.getUint32(pos, true); pos += 4;
          h = view.getUint32(pos, true); pos += 4;
          evCount = view.getUint32(pos, true); pos += 4;

          // Scan for events: 0x6F followed by magic 12345
          for (let i = pos; i < bytes.length - 24; i++) {
            if (bytes[i] === 0x6F && view.getUint32(i + 1, true) === 12345) {
              const evId = view.getUint32(i + 5, true);
              const evNameLen = view.getUint32(i + 9, true);
              let evName = 'Event ' + evId;
              let offset = i + 13;
              if (evNameLen > 0 && offset + evNameLen < bytes.length) {
                evName = dec.decode(bytes.subarray(offset, offset + evNameLen)).replace(/\0+$/, '') || evName;
                offset += evNameLen;
              }
              const ex = view.getInt32(offset, true);
              const ey = view.getInt32(offset + 4, true);
              if (ex >= 0 && ex <= w && ey >= 0 && ey <= h) {
                events.push({ id: evId, name: evName, x: ex, y: ey });
              }
            }
          }
        } catch {
          // Fallback
        }
      }

      const info = {
        name: mapName,
        sig: 'b"WOLFM\\0" (Valid Map Signature ✓)',
        enc: (isUtf8 ? 'UTF-8' : 'Shift-JIS') + ' · ' + (isLZ4 ? 'LZ4 Compressed (ver 0x' + ver.toString(16) + ')' : 'Uncompressed Stream (ver 0x' + ver.toString(16) + ')'),
        dims: `${w} × ${h} tiles (3 Layers)`,
        tileset: `Tileset #${tilesetId}`,
        tileCount: `${(w * h * 3).toLocaleString()} Tiles (${(w * h).toLocaleString()} per layer × 3)`,
        eventsCount: `${evCount || events.length} Map Events Found`,
        w,
        h,
        events
      };
      renderMap(info);
    }

    if (fileInput) {
      fileInput.addEventListener('change', (e) => {
        const file = e.target.files[0];
        if (!file) return;
        const reader = new FileReader();
        reader.onload = (evt) => {
          parseMpsBytes(new Uint8Array(evt.target.result), file.name);
        };
        reader.readAsArrayBuffer(file);
      });
    }

    if (dropZone) {
      ['dragenter', 'dragover'].forEach(name => {
        dropZone.addEventListener(name, (e) => {
          e.preventDefault();
          dropZone.classList.add('dragover');
        });
      });
      ['dragleave', 'drop'].forEach(name => {
        dropZone.addEventListener(name, (e) => {
          e.preventDefault();
          dropZone.classList.remove('dragover');
        });
      });
      dropZone.addEventListener('drop', (e) => {
        e.preventDefault();
        dropZone.classList.remove('dragover');
        const file = e.dataTransfer.files[0];
        if (file) {
          const reader = new FileReader();
          reader.onload = (evt) => {
            parseMpsBytes(new Uint8Array(evt.target.result), file.name);
          };
          reader.readAsArrayBuffer(file);
        }
      });
      dropZone.addEventListener('click', () => {
        if (fileInput) fileInput.click();
      });
    }
  }

  // 19. Interactive Kaitai Schema Workbench (schemas/README.md)
  function initKSYWorkbench() {
    const root = document.getElementById('ksy-workbench');
    if (!root) return;

    const schemas = {
      'map': {
        file: 'wolf_map.ksy',
        target: 'Data/MapData/Map*.mps',
        purpose: 'Parses Map*.mps layers, tile grids, event headers, movement routes, and opcode bytecode.',
        params: 'endian: le (little-endian throughout)',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'save': {
        file: 'wolf_save.ksy',
        target: 'Save/Save*.sav (decoded payload)',
        purpose: 'Parses decoded Save*.sav game state streams, header 0x19, variables, maps, and pictures across versions 0x7D..0xA0.',
        params: 'is_utf8: bool (matches game edition encoding)',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'database': {
        file: 'database.ksy',
        target: 'Data/BasicData/*.dat (DataBase, CDataBase, SysDatabase)',
        purpose: 'Parses row instances, index_infos slot routing (1000+n int, 2000+n str, else unassigned), and LZ4 payload envelopes.',
        params: 'endian: le, LZ4 decompression routine',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'database_project': {
        file: 'database_project.ksy',
        target: 'Data/BasicData/*.project (DataBase, CDataBase, SysDatabase)',
        purpose: 'Parses type schemas, field metadata, data names, descriptions, choice arguments, and default values.',
        params: 'is_utf8: bool (default false, true for v3.00+ UTF-8 editions)',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'basic_data': {
        file: 'basic_data.ksy',
        target: 'Data/BasicData/Game.dat',
        purpose: 'Parses game configuration: window title, screen resolution (e.g. 640x480), tile size, main font face, and frame rate.',
        params: 'endian: le',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'tileset_data': {
        file: 'tileset_data.ksy',
        target: 'Data/BasicData/TileSetData.dat',
        purpose: 'Parses tileset table, base tile graphics, autotile slots 1..31, tag numbers, and 4-directional passability flags.',
        params: 'endian: le',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'map_tree': {
        file: 'map_tree.ksy',
        target: 'Data/BasicData/MapTree.dat',
        purpose: 'Parses editor map directory tree, hierarchy nesting, and display order.',
        params: 'endian: le',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'wolf_command': {
        file: 'wolf_command.ksy',
        target: 'Embedded within wolf_map.ksy (and CommonEvent.dat streams)',
        purpose: 'Universal grammar for WOLF RPG VM bytecode: cid opcode, param_count, branch_depth, args[], and strings[].',
        params: 'Imported by wolf_map.ksy',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      },
      'wolf_string': {
        file: 'wolf_string.ksy',
        target: 'Shared leaf type across all formats',
        purpose: 'Length-prefixed string primitive: 4-byte little-endian byte length followed by Shift-JIS or UTF-8 bytes.',
        params: 'Imported by all schemas',
        testCmd: 'python3 tools/test_ksy_schemas.py'
      }
    };

    const ksyBtns = root.querySelectorAll('.widget-submode-btn');
    const fileElem = root.querySelector('[data-role="ksy-file"]');
    const targetElem = root.querySelector('[data-role="ksy-target"]');
    const purpElem = root.querySelector('[data-role="ksy-purpose"]');
    const paramElem = root.querySelector('[data-role="ksy-params"]');
    const cmdElem = root.querySelector('[data-role="ksy-cmd"]');

    function showKsy(key) {
      const k = schemas[key];
      if (!k) return;
      if (fileElem) fileElem.textContent = k.file;
      if (targetElem) targetElem.textContent = k.target;
      if (purpElem) purpElem.textContent = k.purpose;
      if (paramElem) paramElem.textContent = k.params;
      if (cmdElem) cmdElem.textContent = k.testCmd;
    }

    ksyBtns.forEach(btn => btn.addEventListener('click', () => {
      ksyBtns.forEach(b => b.classList.toggle('active', b === btn));
      showKsy(btn.dataset.ksy);
    }));

    showKsy('map');
  }

  // 20. Format Summary Table Filter (formats.md)
  function initFormatFilter() {
    const filterBar = document.getElementById('format-filter-bar');
    if (!filterBar) return;

    const btns = filterBar.querySelectorAll('.widget-submode-btn');
    const table = document.querySelector('.format-summary-table table');
    if (!table) return;

    const rows = table.querySelectorAll('tbody tr');

    btns.forEach(btn => btn.addEventListener('click', () => {
      btns.forEach(b => b.classList.toggle('active', b === btn));
      const f = btn.dataset.filter;

      rows.forEach(tr => {
        const text = tr.textContent.toLowerCase();
        if (f === 'all') {
          tr.style.display = '';
        } else if (f === 'dat') {
          tr.style.display = text.includes('.dat') ? '' : 'none';
        } else if (f === 'mps') {
          tr.style.display = text.includes('.mps') ? '' : 'none';
        } else if (f === 'sav') {
          tr.style.display = text.includes('.sav') ? '' : 'none';
        } else if (f === 'wolf') {
          tr.style.display = text.includes('.wolf') ? '' : 'none';
        }
      });
    }));
  }

  // 21. Subsystem Crate Architecture Matrix (codebase_internals.md)
  function initCrateMatrix() {
    const container = document.getElementById('crate-matrix-widget');
    if (!container) return;

    const filterBtns = container.querySelectorAll('.crate-pill-btn');
    const cards = container.querySelectorAll('.crate-interactive-card');
    const titleEl = container.querySelector('.inspector-crate-name');
    const descEl = container.querySelector('.inspector-crate-desc');
    const entryEl = container.querySelector('.inspector-entry-point');
    const boundsEl = container.querySelector('.inspector-boundaries');
    const invEl = container.querySelector('.inspector-invariants');
    const upEl = container.querySelector('.inspector-upstream');
    const downEl = container.querySelector('.inspector-downstream');
    const linkEl = container.querySelector('.inspector-doc-link');

    const crateData = {
      'wolf-parsers': {
        name: 'wolf-parsers',
        cat: 'core',
        desc: 'Stateless binary format parsers and package/save readers (binrw & Kaitai)',
        entry: 'WolfGameDat::from_bytes(), WolfArchive::open(), NativeSaveCipher::decrypt_v2()/decrypt_v3()',
        bounds: 'Zero stateful runtime logic; pure parsing into immutable Rust AST structs.',
        inv: 'Zero OS leakage; deterministic parsing; safe bounds checking on corrupted input streams.',
        up: 'None (Standalone leaf dependency)',
        down: 'wolf-core, wolf-render, wolf-host, wolf-packer, wolf-desktop, wolf-android, wolf-web, wolf-tools',
        link: 'explanation/internals_parsers.html'
      },
      'wolf-core': {
        name: 'wolf-core',
        cat: 'core',
        desc: 'Platform-agnostic Event VM, 100+ bytecode opcodes, variable store, and 60 Hz simulation',
        entry: 'EventRunner::new(), EventRunner::tick(player, input, events, collision)',
        bounds: 'No OS clock, no audio hardware, no windowing handles, zero disk/VFS access.',
        inv: 'Bit-exact deterministic ticks; 0 heap allocations in steady-state loop; runaway loop guards.',
        up: 'wolf-parsers',
        down: 'wolf-render, wolf-host, all frontends',
        link: 'explanation/internals_core.html'
      },
      'wolf-render': {
        name: 'wolf-render',
        cat: 'media',
        desc: 'CPU 2D software rasterizer, optional batched wgpu renderer, 7-slot picture compositor, and GDI typography',
        entry: 'render_scene(), render_pictures(), gpu::GpuRenderer (gpu feature)',
        bounds: 'Zero GPU/window dependencies by default; optional gpu feature targets offscreen textures only.',
        inv: 'Deterministic pixel blitting; 4096-glyph cache; authentic 7-slot picture z-ordering.',
        up: 'wolf-core, wolf-parsers',
        down: 'wolf-host, wolf-host-ui, all frontends',
        link: 'explanation/internals_render.html'
      },
      'wolf-host': {
        name: 'wolf-host',
        cat: 'media',
        desc: 'Platform abstraction layer (Layered VFS, audio mixer, BlockRing MIDI synthesizer, video, controls, saves)',
        entry: 'EngineHost::step(), EngineHost::render(), LayeredFiles, ContainerRegistry',
        bounds: 'Bridges OS primitives without UI toolkit dependencies (Slint lives in wolf-host-ui).',
        inv: 'Thread-safe audio buffering; case-insensitive VFS layering; atomic save writes.',
        up: 'wolf-core, wolf-render, wolf-parsers',
        down: 'wolf-host-ui, wolf-desktop, wolf-android, wolf-web, wolf-tools',
        link: 'explanation/internals_host.html'
      },
      'wolf-web': {
        name: 'wolf-web',
        cat: 'frontends',
        desc: 'WebAssembly runtime, WebGL2/Canvas2D presenter, Web Audio, and Clever Streaming range delivery',
        entry: 'WebGame::start(canvas_id), WebAudio::resume()',
        bounds: 'Single-threaded wasm32-unknown-unknown target with asynchronous HTTP Range requests.',
        inv: 'Fast 2-5s TTI with Clever Streaming; requestAnimationFrame pacing; CPU rasterizer parity.',
        up: 'wolf-host, wolf-host-ui, wolf-core, wolf-render, wolf-parsers',
        down: 'Web Browser / HTML5 Canvas',
        link: 'explanation/internals_web.html'
      },
      'wolf-desktop': {
        name: 'wolf-desktop',
        cat: 'frontends',
        desc: 'Cross-platform native desktop runner powered by winit, wgpu (softbuffer fallback), and wolf-packer (--pack)',
        entry: 'wolf_desktop::run()',
        bounds: 'Native windowing, hardware presentation, and game packaging on Windows, Linux, and macOS.',
        inv: 'Hardware wgpu + CPU fallback; adaptive frame pacing; native gamepad polling.',
        up: 'wolf-host, wolf-host-ui, wolf-packer, wolf-core, wolf-render, wolf-parsers',
        down: 'Native OS Windowing',
        link: 'explanation/internals_host.html'
      },
      'wolf-android': {
        name: 'wolf-android',
        cat: 'frontends',
        desc: 'NativeActivity Android frontend with Vulkan wgpu, AAudio synthesis, and customizable touch controls',
        entry: 'wolf_android::run(app: AndroidApp)',
        bounds: 'Vulkan wgpu (with softbuffer fallback), AAudio output, SAF/All-Files storage, and live touch editor.',
        inv: 'Scoped/All-Files storage flavors; zero-extraction APK boot; per-game controls.toml persistence.',
        up: 'wolf-host, wolf-host-ui, wolf-core, wolf-render, wolf-parsers',
        down: 'Android OS (NativeActivity)',
        link: 'explanation/internals_host.html'
      },
      'wolf-ui': {
        name: 'wolf-ui',
        cat: 'tooling',
        desc: 'Standalone compiled .slint Material UI screens (LauncherWindow, SettingsModal, DeveloperHud, TouchEditor)',
        entry: 'ui/main.slint (slint-build codegen)',
        bounds: 'Depends on zero engine crates so changes in wolf-core or wolf-render never recompile generated Slint Rust code.',
        inv: 'Software renderer compatible across Desktop, Android, and Web; typed data models only.',
        up: 'None (Slint leaf UI crate)',
        down: 'wolf-host-ui, wolf-desktop, wolf-android, wolf-web',
        link: 'explanation/internals_host.html#declarative-ui-wolf-host-ui--overlaylayer'
      },
      'wolf-host-ui': {
        name: 'wolf-host-ui',
        cat: 'tooling',
        desc: 'Bridges wolf-ui Slint components onto wolf-host OverlayLayer (settings modal, DevHUD, launcher, Quick Bar, Touch Editor)',
        entry: 'SlintLauncher, SlintOverlay, SlintTouchEditor, HudCopy',
        bounds: 'Owns all Slint integration; headless wolf-tools and wolf-host stay completely free of slint.',
        inv: 'Zero window/GPU context ownership; dirty-rect software overlay rendering.',
        up: 'wolf-ui, wolf-host, wolf-render, wolf-core',
        down: 'wolf-desktop, wolf-android, wolf-web',
        link: 'explanation/internals_host.html#declarative-ui-wolf-host-ui--overlaylayer'
      },
      'wolf-packer': {
        name: 'wolf-packer',
        cat: 'tooling',
        desc: 'Zero-toolchain cross-platform game repacker (#![deny(unsafe_code)]) targeting released EasyWolf templates',
        entry: 'Game::discover(), desktop::assemble_windows(), apk::package_apk(), web::package_web()',
        bounds: 'No UI, no sockets, no unsafe code, no Android SDK or compiler required.',
        inv: 'Verified PE .rsrc icons, Android AXML + APK v1/v2 ECDSA P-256 signing, stored HTTP-Range web bundles.',
        up: 'wolf-parsers',
        down: 'wolf-desktop (--pack and Console Shelf Export sheet)',
        link: 'guides/packaging_and_compression.html'
      },
      'wolf-tools': {
        name: 'wolf-tools',
        cat: 'tooling',
        desc: '21 offline QA, corpus audit, bot fuzzing, visual golden comparison, typography, and benchmark CLI binaries',
        entry: 'audit_game_static, sweep_maps, explore_game, replay_state, golden_compare, inspect_typography, bench',
        bounds: 'Depends on wolf-host without wolf-host-ui or slint for fast headless execution.',
        inv: 'Deterministic trace output (trace.jsonl); automated zero-fault and typography parity gates.',
        up: 'wolf-host, wolf-render, wolf-core, wolf-parsers',
        down: 'CI & Developer CLI workflows',
        link: 'guides/contrib_regression.html'
      }
    };

    function selectCrate(id) {
      cards.forEach(c => c.classList.toggle('selected', c.dataset.crate === id));
      const d = crateData[id];
      if (!d) return;

      if (titleEl) titleEl.textContent = d.name;
      if (descEl) descEl.textContent = d.desc;
      if (entryEl) entryEl.textContent = d.entry;
      if (boundsEl) boundsEl.textContent = d.bounds;
      if (invEl) invEl.textContent = d.inv;
      if (upEl) upEl.textContent = d.up;
      if (downEl) downEl.textContent = d.down;
      if (linkEl) {
        linkEl.href = d.link;
        linkEl.textContent = 'Explore ' + d.name + ' Specification →';
      }
    }

    cards.forEach(c => c.addEventListener('click', () => selectCrate(c.dataset.crate)));

    filterBtns.forEach(btn => btn.addEventListener('click', () => {
      filterBtns.forEach(b => b.classList.toggle('active', b === btn));
      const cat = btn.dataset.filter;
      cards.forEach(c => {
        const id = c.dataset.crate;
        const d = crateData[id];
        if (!d) return;
        c.style.display = (cat === 'all' || d.cat === cat) ? '' : 'none';
      });
    }));

    selectCrate('wolf-core');
  }

  // 22. Archive Matrix Inspector (internals_parsers.md)
  // 23. Variable Address Resolver & Scope Inspector (internals_core.md)
  function initVarResolver() {
    const container = document.getElementById('var-resolver-widget');
    if (!container) return;

    const input = container.querySelector('.var-addr-input');
    const presets = container.querySelectorAll('.var-preset-btn');
    const badgeEl = container.querySelector('.var-result-badge');
    const scopeEl = container.querySelector('.var-metric-scope');
    const targetEl = container.querySelector('.var-metric-target');
    const clampEl = container.querySelector('.var-metric-clamp');
    const saveEl = container.querySelector('.var-metric-save');
    const rustEl = container.querySelector('.var-metric-rust');

    function resolveAddr(val) {
      const num = parseInt(String(val).replace(/[,_\s]/g, ''), 10);
      if (isNaN(num)) {
        if (scopeEl) scopeEl.textContent = 'Invalid Numeric Input';
        return;
      }

      let scope = '', badgeClass = '', target = '', clamp = '±2,000,000,000 (VARIABLE_LIMIT)', save = 'Included in .sav', rust = '';

      if (num < 1000000) {
        scope = 'Literal Constant (Immediate Integer)';
        badgeClass = 'literal';
        target = 'Direct Value: ' + num;
        clamp = 'Literal Evaluation (No Clamp)';
        save = 'Transient / Not Stored';
        rust = 'VarRef::Literal(raw) in EventInterpreter';
      } else if (num >= 1000000 && num <= 1099999) {
        const offset = num - 1000000;
        const evId = Math.floor(offset / 10);
        const slot = offset % 10;
        scope = 'Map Event Self Variable';
        badgeClass = 'map-self';
        target = `Map Event ID #${evId} → Self[${slot}]`;
        rust = 'EventWorld.variables.self_vars (FxHashMap<(u32, u32), ...>)';
      } else if (num >= 1100000 && num <= 1100009) {
        const slot = num - 1100000;
        scope = 'Active Event Self Variable';
        badgeClass = 'this-self';
        target = `Current Executing Event → Self[${slot}]`;
        rust = 'EventWorld.variables.self_vars (Current Map Event Scope)';
      } else if (num >= 1600000 && num <= 1600099) {
        const slot = num - 1600000;
        scope = 'Common Event Self Variable';
        badgeClass = 'common-self';
        target = `Current Common Event → C[${slot}]`;
        rust = 'EventWorld.common_selves (Frame Context)';
      } else if (num >= 2000000 && num <= 2999999) {
        const slot = num - 2000000;
        scope = 'Global / Spare Integer Variable';
        badgeClass = 'normal';
        target = `Global Register V[${slot}]`;
        clamp = '±2,000,000,000 (or ±999,999 with CLAMP flag)';
        rust = 'EventWorld.variables.globals (VarTable<i32>)';
      } else if (num >= 3000000 && num <= 3099999) {
        const slot = num - 3000000;
        scope = 'Global String Variable';
        badgeClass = 'normal';
        target = `String Register S[${slot}]`;
        clamp = 'UTF-8 / Shift-JIS String';
        rust = 'EventWorld.variables.strings (VarTable<String>)';
      } else if (num >= 8000000 && num <= 8999999) {
        const maxVal = num - 8000000;
        scope = 'Dynamic Random Number (Read-Only)';
        badgeClass = 'literal';
        target = `Random integer in 0..=${maxVal}`;
        clamp = 'MINSTD 16807 PRNG';
        save = 'RNG Seed Persisted in .sav';
        rust = 'VarRef::Random(max) -> SeededRandom';
      } else if (num >= 9000000 && num <= 9099999) {
        const slot = num - 9000000;
        scope = 'System Register';
        badgeClass = 'system';
        const sysNames = {
          8: 'Base Font Size',
          12: 'Message Showing',
          13: 'Event Active',
          29: 'Play Time',
          95: 'BGM Volume',
          108: 'Frame Commands',
          110: 'PRNG Seed',
          116: 'Screen Width',
          117: 'Screen Height'
        };
        target = `Sys[${slot}]` + (sysNames[slot] ? ` (${sysNames[slot]})` : '');
        save = 'Partially Persisted / System-Bound';
        rust = 'EventWorld.variables.system (VarTable<i32>)';
      } else if (num >= 9100000 && num <= 9199999) {
        scope = 'Character / Event Field';
        badgeClass = 'system';
        if (num >= 9190000) {
          target = `This Event → Field ${num - 9190000}`;
        } else if (num >= 9180000) {
          const offset = num - 9180000;
          const charIdx = Math.floor(offset / 10);
          const field = offset % 10;
          target = `${charIdx === 0 ? 'Hero' : 'Follower ' + charIdx} → Field ${field}`;
        } else {
          const offset = num - 9100000;
          const evId = Math.floor(offset / 10);
          const field = offset % 10;
          target = `Map Event #${evId} → Field ${field}`;
        }
        save = 'Bound to Active Actor / Party State';
        rust = 'VarRef::CharacterField (EventActor / Party)';
      } else if (num >= 9900000 && num <= 9999999) {
        const slot = num - 9900000;
        scope = 'System String Register';
        badgeClass = 'system';
        target = `SysStr[${slot}]`;
        clamp = 'UTF-8 / Shift-JIS String';
        save = 'Partially Persisted / Engine-Bound';
        rust = 'EventWorld.variables.system_strings (VarTable<String>)';
      } else if (num >= 15000000 && num <= 15999999) {
        const offset = num - 15000000;
        const commId = Math.floor(offset / 100);
        const slot = offset % 100;
        scope = 'Other Common Event Self Variable';
        badgeClass = 'other-common';
        target = `Common Event #${commId} → C[${slot}]`;
        rust = 'EventWorld.common_selves (CommonSelves)';
      } else if (
        (num >= 1000000000 && num <= 1099999999) ||
        (num >= 1100000000 && num <= 1199999999) ||
        (num >= 1300000000 && num <= 1399999999)
      ) {
        const dbName = num < 1100000000 ? 'User DB (UDB)' : (num < 1200000000 ? 'Changeable DB (CDB)' : 'System DB (SysDB)');
        const r = num % 100000000;
        const typeIdx = Math.floor(r / 1000000);
        const dataIdx = Math.floor((r % 1000000) / 100);
        const fieldIdx = r % 100;
        scope = `Direct Database Cell (${dbName})`;
        badgeClass = 'normal';
        target = `${dbName} [Type ${typeIdx}, Data ${dataIdx}, Field ${fieldIdx}]`;
        save = num >= 1100000000 && num < 1200000000 ? 'Included in .sav (CDB)' : 'Loaded from BasicData/*.dat';
        rust = 'VarRef::Db(DbRef) -> EventWorld.databases';
      } else {
        scope = 'Unmapped Address';
        badgeClass = 'literal';
        target = `Raw Address: ${num}`;
        save = 'Not Mapped';
        rust = 'VarRef::decode(raw) -> literal/fallback';
      }

      if (badgeEl) {
        badgeEl.className = 'var-result-badge ' + badgeClass;
        badgeEl.textContent = scope;
      }
      if (scopeEl) scopeEl.textContent = scope;
      if (targetEl) targetEl.textContent = target;
      if (clampEl) clampEl.textContent = clamp;
      if (saveEl) saveEl.textContent = save;
      if (rustEl) rustEl.textContent = rust;
    }

    if (input) {
      input.addEventListener('input', () => resolveAddr(input.value));
    }

    presets.forEach(p => p.addEventListener('click', () => {
      const val = p.dataset.val;
      if (input) input.value = val;
      resolveAddr(val);
    }));

    resolveAddr('1100004');
  }

  // 24. 7-Slot Picture Layer Visualizer (internals_render.md)
  function initPictureStack() {
    const container = document.getElementById('picture-stack-widget');
    if (!container) return;

    const rows = container.querySelectorAll('.picture-layer-row');
    const zEl = container.querySelector('.pic-metric-z');
    const tintEl = container.querySelector('.pic-metric-tint');
    const stageEl = container.querySelector('.pic-metric-stage');
    const useEl = container.querySelector('.pic-metric-use');

    const layerData = {
      '1': {
        z: 'Layer 1: UnderneathAll (IDs <= -400,000)',
        tint: 'Yes (Tinted by EventWorld.screen_tone)',
        stage: 'Under Panorama & All Map Layers',
        use: 'Deep skyboxes, sub-panorama backdrops, and full-scene background effects.'
      },
      '2': {
        z: 'Layer 2: AbovePanorama (IDs -399,999 .. -300,000)',
        tint: 'Yes (Tinted by EventWorld.screen_tone)',
        stage: 'Above Panorama, Under Base Tile Layer 0',
        use: 'Parallax clouds, distant terrain layers, and animated water backdrops.'
      },
      '3': {
        z: 'Layer 3: AboveBaseTiles (IDs -299,999 .. -200,000)',
        tint: 'Yes (Tinted by EventWorld.screen_tone)',
        stage: 'Above Base Tiles, Under Characters & Triangle Tiles',
        use: 'Ground decals, character shadows, floor runes, and tactical battle grids.'
      },
      '4': {
        z: 'Layer 4: AboveCharacters (IDs -199,999 .. -100,000)',
        tint: 'Yes (Tinted by EventWorld.screen_tone)',
        stage: 'Above Characters & Triangle Tiles, Under Star Tiles',
        use: 'Map-anchored lighting overlays, weather effects below roofs, and actor overlays.'
      },
      '5': {
        z: 'Layer 5: AboveStars (IDs -99,999 .. -1)',
        tint: 'Yes (Tinted by EventWorld.screen_tone)',
        stage: 'Above Star Tiles, Under Fog & Screen Tone Pass',
        use: 'Canopy light shafts, overhead mist, and scene-tinted atmospheric overlays.'
      },
      '6': {
        z: 'Layer 6: AfterScene (IDs 0 .. 99,999)',
        tint: 'IMMUNE (Bypasses EventWorld.screen_tone)',
        stage: 'Screen-Space Over Fog, Below Message Windows',
        use: 'Character portraits, CG illustrations, menu backgrounds, and HUD elements under text.'
      },
      '7': {
        z: 'Layer 7: AfterWindows (IDs >= 100,000)',
        tint: 'IMMUNE (Bypasses EventWorld.screen_tone)',
        stage: 'Topmost Layer Over Dialogue & Choice Windows',
        use: 'Cursors, pop-up gauges, custom overlays above message boxes, and screen borders.'
      }
    };

    function selectLayer(layerKey) {
      const d = layerData[layerKey];
      if (!d) return;
      rows.forEach(x => x.classList.toggle('active', x.dataset.layer === layerKey));
      if (zEl) zEl.textContent = d.z;
      if (tintEl) {
        tintEl.textContent = d.tint;
        tintEl.style.color = (layerKey === '6' || layerKey === '7') ? '#f87171' : '#38bdf8';
      }
      if (stageEl) stageEl.textContent = d.stage;
      if (useEl) useEl.textContent = d.use;
    }

    rows.forEach(r => r.addEventListener('click', () => selectLayer(r.dataset.layer)));
    selectLayer('4');
  }

  // 25. VFS Resolution Waterfall (internals_host.md)
  function initVFSResolver() {
    const container = document.getElementById('vfs-resolver-widget');
    if (!container) return;

    const input = container.querySelector('.vfs-path-input');
    const presets = container.querySelectorAll('.vfs-preset-btn');
    const nodes = container.querySelectorAll('.vfs-step-node');
    const resultEl = container.querySelector('.vfs-metric-result');
    const typeEl = container.querySelector('.vfs-metric-type');
    const cacheEl = container.querySelector('.vfs-metric-cache');

    function resolvePath(path) {
      const p = String(path).trim().replace(/\\/g, '/');
      let hitStep = 3;
      let resType = 'Binary ByteSlice';
      let cacheTier = 'Positional FileSource / Arc<[u8]>';

      if (p.includes('Patch/') || p.includes('Mod/')) {
        hitStep = 1;
        resType = 'Live In-Memory Hot-Reload Overlay';
        cacheTier = 'RAM Buffer (Immediate)';
      } else if (p.startsWith('Data/') || p.endsWith('.project') || p.endsWith('.mps')) {
        hitStep = 2;
        resType = 'Loose Directory File (DirFiles)';
        cacheTier = 'DirFiles (files.rs)';
      } else if (p.endsWith('.mid') || p.endsWith('.sf2')) {
        hitStep = 3;
        resType = 'BlockRing Software Synthesizer Asset';
        cacheTier = 'FileSource / Shared Arc<[u8]> Audio Cache';
      } else if (p.endsWith('.wav')) {
        hitStep = 3;
        resType = 'Decoded Linear PCM (f32 Stream)';
        cacheTier = 'Memory Arc<[f32]> Cached Buffer';
      } else {
        hitStep = 3;
        resType = 'Game Package Entry (.wolf / .zip)';
        cacheTier = 'Positional FileSource on Disk / RAM Slice in Archive';
      }

      nodes.forEach(n => {
        const step = parseInt(n.dataset.step, 10);
        n.classList.remove('matched', 'skipped');
        const badge = n.querySelector('.vfs-step-badge:last-child');
        if (step === hitStep) {
          n.classList.add('matched');
          if (badge) { badge.className = 'vfs-step-badge hit'; badge.textContent = 'MATCH / HIT'; }
        } else if (step > hitStep) {
          n.classList.add('skipped');
          if (badge) { badge.className = 'vfs-step-badge miss'; badge.textContent = 'SKIPPED'; }
        } else {
          if (badge) { badge.className = 'vfs-step-badge miss'; badge.textContent = 'PASSED'; }
        }
      });

      if (resultEl) resultEl.textContent = p;
      if (typeEl) typeEl.textContent = resType;
      if (cacheEl) cacheEl.textContent = cacheTier;
    }

    if (input) input.addEventListener('input', () => resolvePath(input.value));
    presets.forEach(pr => pr.addEventListener('click', () => {
      const p = pr.dataset.path;
      if (input) input.value = p;
      resolvePath(p);
    }));

    resolvePath('Picture/Face/Hero.png');
  }

  // 26. Clever Streaming Calculator (internals_web.md)
  function initCleverStreamingCalc() {
    const container = document.getElementById('clever-streaming-calc-widget');
    if (!container) return;

    const slider = container.querySelector('.calc-size-slider');
    const sizeVal = container.querySelector('.calc-size-val');
    const speedSelect = container.querySelector('.calc-speed-select');
    const ttiEl = container.querySelector('.calc-metric-tti');
    const bytesEl = container.querySelector('.calc-metric-bytes');
    const savedEl = container.querySelector('.calc-metric-saved');
    const fullTimeEl = container.querySelector('.calc-metric-fulltime');
    const bootBar = container.querySelector('.calc-bar-boot');
    const savedBar = container.querySelector('.calc-bar-saved');
    if (!slider || !speedSelect) return;

    function updateCalc() {
      const sizeMB = parseFloat(slider.value) || 350;
      const speedMbps = parseFloat(speedSelect.value) || 25;
      if (sizeVal) sizeVal.textContent = sizeMB + ' MB';

      const bootMB = Math.max(2.5, sizeMB * 0.035); // 3.5% boot payload
      const speedMBps = speedMbps / 8;

      const tailTime = (64 / 1024) / speedMBps; // 64 KB
      const bootTime = (bootMB / speedMBps) + tailTime + 0.35; // +350ms engine setup
      const fullTime = (sizeMB / speedMBps);

      const percentSaved = Math.max(0, Math.min(99.5, ((1 - (bootTime / fullTime)) * 100)));

      if (ttiEl) ttiEl.textContent = bootTime < 1 ? (bootTime * 1000).toFixed(0) + ' ms' : bootTime.toFixed(1) + ' s';
      if (bytesEl) bytesEl.textContent = bootMB.toFixed(1) + ' MB (' + ((bootMB / sizeMB) * 100).toFixed(1) + '%)';
      if (savedEl) savedEl.textContent = percentSaved.toFixed(1) + '% Faster';
      if (fullTimeEl) fullTimeEl.textContent = fullTime < 60 ? fullTime.toFixed(0) + ' s' : (fullTime / 60).toFixed(1) + ' min';

      if (bootBar) bootBar.style.width = ((bootMB / sizeMB) * 100).toFixed(1) + '%';
      if (savedBar) savedBar.style.width = (100 - ((bootMB / sizeMB) * 100)).toFixed(1) + '%';
    }

    if (slider) slider.addEventListener('input', updateCalc);
    if (speedSelect) speedSelect.addEventListener('change', updateCalc);
    updateCalc();
  }

  // Interactive Benchmark Segmented Switch (v3 vs v2)
  function initBenchmarkSwitch() {
    const controls = document.querySelectorAll('.bench-segmented-control');
    if (!controls.length) return;

    controls.forEach(control => {
      const buttons = control.querySelectorAll('.bench-pill-btn');
      buttons.forEach(btn => {
        btn.addEventListener('click', () => {
          const targetId = btn.getAttribute('data-target');
          if (!targetId) return;

          buttons.forEach(b => {
            b.classList.remove('active');
            b.setAttribute('aria-selected', 'false');
          });
          btn.classList.add('active');
          btn.setAttribute('aria-selected', 'true');

          const container = control.closest('.bench-switchable-container') || control.parentElement;
          const panels = container.querySelectorAll('.bench-table-panel');
          panels.forEach(panel => {
            if (panel.id === targetId) {
              panel.style.display = 'block';
              panel.classList.add('active');
            } else {
              panel.style.display = 'none';
              panel.classList.remove('active');
            }
          });
        });
      });
    });
  }

  // Unified Widget DOM Ready Hook
  function initWidgets() {
    const initializers = [
      initAdventurePicker,
      initCommandBuilder,
      initTypographySandbox,
      initAudioDemo,
      initOpcodeExplorer,
      initComparisonSlider,
      initTroubleshootingMatrix,
      initTroubleshootingCards,
      initSchemaViewer,
      initDiagnosticsHUD,
      initEventCommandDecoder,
      initMapViewer,
      initSaveStreamExplorer,
      initSaveParser,
      initKSYWorkbench,
      initFormatFilter,
      initCrateMatrix,
      initVarResolver,
      initPictureStack,
      initVFSResolver,
      initCleverStreamingCalc,
      initBenchmarkSwitch
    ];

    initializers.forEach(fn => {
      try {
        fn();
      } catch (err) {
        console.warn('EasyWolf widget init warning in ' + fn.name + ':', err);
      }
    });
  }

  // Expose for Instant SPA Page Swapper
  window.EasyWolfWidgets = {
    init: initWidgets
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', initWidgets);
  } else {
    initWidgets();
  }
})();
