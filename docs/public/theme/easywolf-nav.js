// EasyWolf Core Documentation Navigation, Theme & TOC Helper
(function() {
  'use strict';
  function resolveActiveNav(pathname) {
    const path = pathname || window.location.pathname;
    if (path.includes('/play/')) return 'play';
    if (path.includes('/api/')) return 'api';
    if (path.includes('/coverage/')) return 'coverage';
    if (path.includes('/reference/llms')) return 'llms';
    return 'manual';
  }

  function updateGlobalNavActive(pathname) {
    const activeNav = resolveActiveNav(pathname);
    document.querySelectorAll('.easywolf-nav-item').forEach(el => {
      const href = el.getAttribute('href') || '';
      let key = 'manual';
      if (href.includes('/play/')) key = 'play';
      else if (href.includes('/api/')) key = 'api';
      else if (href.includes('/coverage/')) key = 'coverage';
      else if (href.includes('/reference/llms')) key = 'llms';
      el.classList.toggle('active', key === activeNav);
    });
  }

  // 1. Navigation bar initialization
  function initNav() {
    if (!document.querySelector('.easywolf-global-nav')) {
      document.body.classList.add('easywolf-mdbook');

      const activeNav = resolveActiveNav(window.location.pathname);

      const header = document.createElement('header');
      header.className = 'easywolf-global-nav';
      header.innerHTML = `
        <div class="easywolf-nav-left">
          <a href="/EasyWolf/" class="easywolf-nav-brand">
            <svg class="easywolf-logo" width="22" height="22" viewBox="0 0 108 108" fill="none" xmlns="http://www.w3.org/2000/svg" aria-label="EasyWolf Logo"><rect width="108" height="108" rx="24" fill="#101216"/><polygon points="54,38 63,39 76,28 78,49 81,61 71,67 65,76 54,81 43,76 37,67 27,61 30,49 32,28 45,39" fill="#F1F5F9"/><polygon points="35,34 44,42 33,48" fill="#64748B"/><polygon points="73,34 64,42 75,48" fill="#64748B"/><polygon points="30,49 39,53 37,67 27,61" fill="#64748B"/><polygon points="78,49 69,53 71,67 81,61" fill="#64748B"/><polygon points="39,54 48,57 44,61" fill="#F59E0B"/><polygon points="69,54 60,57 64,61" fill="#F59E0B"/><polygon points="49,70 59,70 54,76" fill="#101216"/></svg> EasyWolf
          </a>
          <nav class="easywolf-nav-links">
            <a href="/EasyWolf/" class="easywolf-nav-item ${activeNav === 'manual' ? 'active' : ''}">
              <span>📖</span><span class="nav-text"> Manual</span>
            </a>
            <a href="/EasyWolf/play/" class="easywolf-nav-item ${activeNav === 'play' ? 'active' : ''}">
              <span>🎮</span><span class="nav-text"> Play Online</span>
            </a>
            <a href="/EasyWolf/api/" class="easywolf-nav-item ${activeNav === 'api' ? 'active' : ''}">
              <span>🦀</span><span class="nav-text"> API Docs</span>
            </a>
            <a href="/EasyWolf/coverage/" class="easywolf-nav-item ${activeNav === 'coverage' ? 'active' : ''}">
              <span>📊</span><span class="nav-text"> Coverage</span>
            </a>
            <a href="/EasyWolf/reference/llms.html" class="easywolf-nav-item ${activeNav === 'llms' ? 'active' : ''}">
              <span>🤖</span><span class="nav-text"> LLMs</span>
            </a>
          </nav>
        </div>
        <div class="easywolf-nav-right">
          <a href="https://github.com/Mysterken/EasyWolf" target="_blank" rel="noopener" class="easywolf-nav-github">
            <svg height="16" width="16" viewBox="0 0 16 16" fill="currentColor"><path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z"></path></svg>
            <span class="gh-text">GitHub</span>
          </a>
        </div>
      `;
      document.body.insertBefore(header, document.body.firstChild);
    } else {
      document.body.classList.add('easywolf-mdbook');
      updateGlobalNavActive(window.location.pathname);
    }
  }

  // 2. GitHub-style callouts: > [!NOTE], > [!TIP], > [!IMPORTANT], > [!WARNING], > [!CAUTION]
  function initAdmonitions() {
    const blockquotes = document.querySelectorAll('.content blockquote');
    const typeMap = {
      '[!NOTE]': { cls: 'admonition-note', icon: 'ℹ️', title: 'Note' },
      '[!TIP]': { cls: 'admonition-tip', icon: '💡', title: 'Tip' },
      '[!IMPORTANT]': { cls: 'admonition-important', icon: '📌', title: 'Important' },
      '[!WARNING]': { cls: 'admonition-warning', icon: '⚠️', title: 'Warning' },
      '[!CAUTION]': { cls: 'admonition-caution', icon: '🛑', title: 'Caution' }
    };

    blockquotes.forEach(bq => {
      const p = bq.querySelector('p');
      if (!p) return;
      const text = p.innerHTML.trim();
      for (const [tag, meta] of Object.entries(typeMap)) {
        if (text.startsWith(tag)) {
          const div = document.createElement('div');
          div.className = `admonition ${meta.cls}`;
          div.innerHTML = `
            <div class="admonition-title"><span class="admonition-icon">${meta.icon}</span> ${meta.title}</div>
            <div class="admonition-content"></div>
          `;
          const contentDiv = div.querySelector('.admonition-content');
          const remainingText = text.substring(tag.length).replace(/^<br\s*\/?>/i, '').trim();
          if (remainingText) {
            p.innerHTML = remainingText;
          } else {
            p.remove();
          }
          while (bq.firstChild) {
            contentDiv.appendChild(bq.firstChild);
          }
          bq.parentNode.replaceChild(div, bq);
          break;
        }
      }
    });
  }

  // 3. Dynamic Reading Time Calculator
  function initReadingTime() {
    const main = document.querySelector('main');
    if (!main) return;

    // Do not inject on landing page or play portal
    if (main.querySelector('.adventure-picker') || document.body.classList.contains('play-portal')) {
      return;
    }

    // Extract text content while excluding widgets, bars, and navigation elements
    const clone = main.cloneNode(true);
    const ignoreSelectors = [
      '.doc-meta-bar',
      '.page-toc',
      '.interactive-command-builder',
      '.typo-sandbox',
      '.audio-player',
      '.audio-demo',
      '.opcode-explorer',
      '.schema-viewer',
      'nav',
      'button',
      'select'
    ];
    ignoreSelectors.forEach(sel => {
      clone.querySelectorAll(sel).forEach(el => el.remove());
    });

    const text = clone.textContent || '';
    // Count Latin/alphanumeric words and CJK characters (~2 characters per word equivalent)
    const cjkMatches = text.match(/[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/g) || [];
    const latinMatches = text.replace(/[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/g, ' ')
      .trim().split(/\s+/).filter(Boolean);
    const totalWords = latinMatches.length + Math.round(cjkMatches.length / 2);

    // Reading speed: ~200 words per minute for technical documentation
    const minutes = Math.max(1, Math.round(totalWords / 200));

    // Update existing meta bar or create one if the page has a main heading
    let metaBar = main.querySelector('.doc-meta-bar');
    if (!metaBar) {
      const h1 = main.querySelector('h1');
      if (h1 && totalWords >= 50) {
        metaBar = document.createElement('div');
        metaBar.className = 'doc-meta-bar';
        h1.insertAdjacentElement('afterend', metaBar);
      }
    }

    if (metaBar) {
      let timeItem = Array.from(metaBar.querySelectorAll('.doc-meta-item')).find(el =>
        el.textContent.includes('min read') || el.textContent.includes('⏱️')
      );
      if (!timeItem) {
        timeItem = document.createElement('span');
        timeItem.className = 'doc-meta-item';
        metaBar.insertBefore(timeItem, metaBar.firstChild);
      }
      timeItem.textContent = `⏱️ ${minutes} min read`;
    }
  }

  // 4. Multi-platform tab switcher with scoped persistent preference
  function initPlatformTabs() {
    function getStorageKey(tabGroup) {
      const sync = tabGroup.getAttribute('data-sync');
      if (!sync || sync === 'platform') {
        return 'easywolf-preferred-platform';
      }
      return 'easywolf-tab-' + sync;
    }

    function switchGroup(tabGroup, targetTabId) {
      const buttons = tabGroup.querySelectorAll('.tab-btn');
      const contents = tabGroup.querySelectorAll('.tab-content');
      
      let effectiveId = targetTabId;
      let matched = false;
      buttons.forEach(btn => {
        if (btn.getAttribute('data-tab') === targetTabId) {
          btn.classList.add('active');
          matched = true;
        } else {
          btn.classList.remove('active');
        }
      });

      // If targetTabId not found in this group, fallback to first button
      if (!matched && buttons.length > 0) {
        effectiveId = buttons[0].getAttribute('data-tab');
        buttons[0].classList.add('active');
      }

      contents.forEach(content => {
        if (content.getAttribute('data-tab') === effectiveId) {
          content.classList.add('active');
        } else {
          content.classList.remove('active');
        }
      });

      return effectiveId;
    }

    function activateTab(tabGroup, tabId) {
      const storageKey = getStorageKey(tabGroup);
      const syncGroup = tabGroup.getAttribute('data-sync');
      
      localStorage.setItem(storageKey, tabId);

      // If tabGroup participates in data-sync, synchronize all matching tab groups
      if (syncGroup) {
        document.querySelectorAll(`.platform-tabs[data-sync="${syncGroup}"]`).forEach(group => {
          switchGroup(group, tabId);
        });
      } else {
        switchGroup(tabGroup, tabId);
      }
    }

    document.querySelectorAll('.platform-tabs').forEach(tabGroup => {
      const storageKey = getStorageKey(tabGroup);
      const defaultTab = tabGroup.querySelector('.tab-btn.active')?.getAttribute('data-tab') ||
                         tabGroup.querySelector('.tab-btn')?.getAttribute('data-tab') || 'linux';
      const initialTab = localStorage.getItem(storageKey) || defaultTab;

      switchGroup(tabGroup, initialTab);

      tabGroup.querySelectorAll('.tab-btn').forEach(btn => {
        btn.addEventListener('click', () => {
          const tabId = btn.getAttribute('data-tab');
          activateTab(tabGroup, tabId);
        });
      });
    });
  }


  // 11. Automatic / Dynamic Table of Contents Generator
  function initAutoTOC() {
    let toc = document.querySelector('.page-toc');
    const content = document.querySelector('.content main') || document.querySelector('main');
    if (!content) return;

    // Find all primary section headings in main content
    const headings = Array.from(content.querySelectorAll('h2[id]')).filter(h => {
      return !h.closest('.modal') && !h.closest('template') && h.offsetParent !== null;
    });

    if (headings.length < 2) return;

    // If no .page-toc exists, create one and insert after the first lead paragraph
    if (!toc) {
      const firstHeading = content.querySelector('h1');
      if (!firstHeading) return;
      let insertPoint = firstHeading.nextElementSibling;
      while (insertPoint && (insertPoint.tagName === 'P' || insertPoint.classList.contains('doc-meta'))) {
        insertPoint = insertPoint.nextElementSibling;
      }
      if (!insertPoint) insertPoint = firstHeading.nextElementSibling;

      toc = document.createElement('details');
      toc.className = 'page-toc';
      toc.open = true;
      toc.innerHTML = '<summary>Table of Contents</summary>';
      firstHeading.parentNode.insertBefore(toc, insertPoint);
    }

    // Check if the TOC already has a list
    let list = toc.querySelector('ul');
    if (!list) {
      list = document.createElement('ul');
      toc.appendChild(list);
    }

    // If the list is empty (or has no local anchor links), populate it dynamically
    const existingLinks = list.querySelectorAll('a[href^="#"]');
    if (existingLinks.length === 0) {
      headings.forEach(h => {
        const li = document.createElement('li');
        const a = document.createElement('a');
        a.href = `#${h.id}`;
        // Clean heading text (strip leading # and spaces)
        a.textContent = h.textContent.replace(/^#+\s*/, '').trim();
        li.appendChild(a);
        list.appendChild(li);
      });
    }
  }

  // 12. Scrollspy for the inline TOC
  function initScrollspy() {
    const toc = document.querySelector('.page-toc');
    if (!toc) return;

    const links = toc.querySelectorAll('a[href^="#"]');
    const headings = [];

    links.forEach(link => {
      const id = link.getAttribute('href').substring(1);
      const heading = document.getElementById(id);
      if (heading) {
        headings.push({ el: heading, link: link });
      }
    });

    if (headings.length === 0) return;

    function onScroll() {
      const scrollPos = window.scrollY + 100;
      let current = null;

      for (let i = 0; i < headings.length; i++) {
        if (headings[i].el.offsetTop <= scrollPos) {
          current = headings[i];
        } else {
          break;
        }
      }

      links.forEach(l => l.classList.remove('active'));
      if (current) {
        current.link.classList.add('active');
      }
    }

    window.addEventListener('scroll', onScroll, { passive: true });
  }

  // 11. Mermaid.js Lazy Loading & Initialization
  let mermaidRenderEpoch = 0;

  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function initMermaid() {
    const main = document.querySelector('#content main') || document.querySelector('main');
    if (!main) return;

    // Convert raw markdown code blocks to .mermaid containers
    const codeBlocks = main.querySelectorAll('pre code.language-mermaid, pre code.mermaid');
    codeBlocks.forEach(codeEl => {
      const preEl = codeEl.closest('pre');
      if (!preEl) return;
      const mermaidDiv = document.createElement('div');
      mermaidDiv.className = 'mermaid';
      const rawText = codeEl.textContent.trim();
      mermaidDiv.dataset.mermaidSource = rawText;
      mermaidDiv.dataset.rendered = 'false';
      mermaidDiv.textContent = rawText;
      preEl.parentNode.replaceChild(mermaidDiv, preEl);
    });

    // Check if there are any unrendered diagrams in main
    const unrendered = main.querySelectorAll('.mermaid:not([data-rendered="true"])');
    if (unrendered.length === 0) return;

    function ensureMermaidLoaded(onReady) {
      if (window.mermaid) {
        onReady();
        return;
      }
      let script = document.querySelector('script[data-mermaid-lazy]');
      if (!script) {
        script = document.createElement('script');
        script.src = 'https://cdn.jsdelivr.net/npm/mermaid@10/dist/mermaid.min.js';
        script.setAttribute('data-mermaid-lazy', 'true');
        script.async = true;
        document.head.appendChild(script);
      }
      script.addEventListener('load', onReady, { once: true });
    }

    async function renderMermaid() {
      if (!window.mermaid) return;
      const myEpoch = ++mermaidRenderEpoch;

      // Clean up any stray error elements Mermaid may have injected into document.body
      document.querySelectorAll('body > div[id^="dmermaid_"], body > div[id^="mermaid_diag_"]').forEach(el => el.remove());

      const cl = document.documentElement.classList;
      const isDark = cl.contains('coal') || cl.contains('navy') || cl.contains('ayu') || !cl.contains('light');

      try {
        window.mermaid.initialize({
          startOnLoad: false,
          suppressErrorRendering: true,
          theme: 'base',
          securityLevel: 'loose',
          flowchart: {
            curve: 'basis',
            htmlLabels: true,
            nodeSpacing: 32,
            rankSpacing: 38,
            padding: 16,
            subGraphTitleMargin: { top: 10, bottom: 18 }
          },
          themeVariables: isDark ? {
            darkMode: true,
            background: 'transparent',
            fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif',
            fontSize: '12px',
            primaryColor: '#1a1d27',
            primaryTextColor: '#f0f2f8',
            primaryBorderColor: 'rgba(100, 181, 246, 0.45)',
            lineColor: '#64b5f6',
            secondaryColor: '#1e2230',
            tertiaryColor: '#12141c',
            clusterBkg: 'rgba(22, 26, 37, 0.65)',
            clusterBorder: 'rgba(100, 181, 246, 0.25)',
            edgeLabelBackground: '#0b0e14',
            nodeBorder: 'rgba(100, 181, 246, 0.45)',
            titleColor: '#f0f2f8',
            actorBkg: '#1a1d27',
            actorBorder: 'rgba(100, 181, 246, 0.45)',
            actorTextColor: '#ffffff',
            actorLineColor: 'rgba(255, 255, 255, 0.2)',
            signalColor: '#64b5f6',
            signalTextColor: '#ffffff',
            labelBoxBkgColor: '#0b0e14',
            labelBoxBorderColor: 'rgba(100, 181, 246, 0.45)',
            labelTextColor: '#ffffff',
            noteBkgColor: '#1e2230',
            noteBorderColor: 'rgba(255, 255, 255, 0.15)',
            noteTextColor: '#f0f2f8',
            classText: '#f0f2f8'
          } : {
            darkMode: false,
            background: 'transparent',
            fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif',
            fontSize: '12px',
            primaryColor: '#ffffff',
            primaryTextColor: '#0f172a',
            primaryBorderColor: '#0284c7',
            lineColor: '#0284c7',
            secondaryColor: '#f8fafc',
            tertiaryColor: '#f1f5f9',
            clusterBkg: 'rgba(0, 0, 0, 0.02)',
            clusterBorder: 'rgba(0, 0, 0, 0.12)',
            edgeLabelBackground: '#ffffff',
            nodeBorder: '#0284c7',
            titleColor: '#0f172a',
            actorBkg: '#ffffff',
            actorBorder: '#0284c7',
            actorTextColor: '#0f172a',
            actorLineColor: 'rgba(0, 0, 0, 0.2)',
            signalColor: '#0284c7',
            signalTextColor: '#0f172a',
            labelBoxBkgColor: '#f8fafc',
            labelBoxBorderColor: 'rgba(0, 0, 0, 0.15)',
            labelTextColor: '#0f172a',
            noteBkgColor: '#f8fafc',
            noteBorderColor: 'rgba(0, 0, 0, 0.15)',
            noteTextColor: '#0f172a',
            classText: '#0f172a'
          }
        });
      } catch (e) {}

      const targets = Array.from(main.querySelectorAll('.mermaid:not([data-rendered="true"])'));
      for (let idx = 0; idx < targets.length; idx++) {
        if (myEpoch !== mermaidRenderEpoch) break;

        const el = targets[idx];
        if (!el.isConnected) continue;

        if (el.querySelector('svg')) {
          el.dataset.rendered = 'true';
          continue;
        }

        const source = el.dataset.mermaidSource || el.textContent.trim();
        if (!source) continue;

        const id = 'mermaid_diag_' + myEpoch + '_' + idx + '_' + Math.random().toString(36).slice(2, 6);
        try {
          const { svg } = await window.mermaid.render(id, source);
          if (myEpoch === mermaidRenderEpoch && el.isConnected) {
            el.innerHTML = svg;
            el.dataset.rendered = 'true';
          }
        } catch (e) {
          console.warn('Mermaid render error for diagram ' + idx + ':', e);
          const stray = document.getElementById('d' + id) || document.getElementById(id);
          if (stray && stray.parentNode === document.body) stray.remove();

          if (myEpoch === mermaidRenderEpoch && el.isConnected) {
            el.dataset.rendered = 'error';
            el.innerHTML = `<div class="mermaid-error-notice">⚠️ Diagram Syntax Preview:</div><pre class="mermaid-error-code"><code>${escapeHtml(source)}</code></pre>`;
          }
        }
      }

      if (myEpoch === mermaidRenderEpoch) {
        document.querySelectorAll('#content .mermaid svg .edgeLabel').forEach(label => {
          if (!label.textContent.trim()) {
            label.style.display = 'none';
          }
        });
        initMermaidZoom();
      }
    }

    ensureMermaidLoaded(renderMermaid);
  }


  // 12. Mermaid Click-to-Zoom Lightbox & Diagram Inspector
  function initMermaidZoom() {
    let modal = document.querySelector('.mermaid-modal-backdrop');
    if (!modal) {
      modal = document.createElement('div');
      modal.className = 'mermaid-modal-backdrop';
      modal.setAttribute('role', 'dialog');
      modal.setAttribute('aria-modal', 'true');
      modal.setAttribute('aria-label', 'Zoomed diagram preview');
      modal.innerHTML = `
        <div class="mermaid-modal-dialog">
          <div class="mermaid-modal-header">
            <span class="mermaid-modal-title">🔍 Diagram Inspector</span>
            <div class="mermaid-modal-controls">
              <button class="mermaid-modal-btn" data-action="zoom-in" title="Zoom In (+)">➕ Zoom In</button>
              <button class="mermaid-modal-btn" data-action="zoom-out" title="Zoom Out (-)">➖ Zoom Out</button>
              <button class="mermaid-modal-btn" data-action="reset" title="Reset Scale">⟲ Reset</button>
              <button class="mermaid-modal-btn mermaid-modal-close-btn" data-action="close" title="Close (Esc)">✕ Close</button>
            </div>
          </div>
          <div class="mermaid-modal-body"></div>
        </div>
      `;
      document.body.appendChild(modal);

      let currentScale = 1.0;
      const modalBody = modal.querySelector('.mermaid-modal-body');

      const applyScale = (s) => {
        currentScale = Math.min(Math.max(0.4, s), 3.5);
        const svg = modalBody.querySelector('svg');
        if (svg) {
          svg.style.transform = `scale(${currentScale})`;
        }
      };

      const open = () => {
        document.body.style.overflow = 'hidden';
        modal.classList.add('active');
      };

      const close = () => {
        modal.classList.remove('active');
        document.body.style.overflow = '';
        currentScale = 1.0;
      };

      modal.querySelector('[data-action="close"]').addEventListener('click', close);
      modal.querySelector('[data-action="zoom-in"]').addEventListener('click', () => applyScale(currentScale + 0.25));
      modal.querySelector('[data-action="zoom-out"]').addEventListener('click', () => applyScale(currentScale - 0.25));
      modal.querySelector('[data-action="reset"]').addEventListener('click', () => applyScale(1.0));

      modal.addEventListener('click', (e) => {
        if (e.target === modal) close();
      });
      document.addEventListener('keydown', (e) => {
        if (e.key === 'Escape' && modal.classList.contains('active')) close();
      });

      // Prevent background scroll bleed when modal is open
      modal.addEventListener('wheel', (e) => {
        e.preventDefault();
      }, { passive: false });

      modal.addEventListener('touchmove', (e) => {
        if (e.target === modal) e.preventDefault();
      }, { passive: false });

      // Mouse wheel zoom inside modal body
      modalBody.addEventListener('wheel', (e) => {
        e.preventDefault();
        e.stopPropagation();
        const delta = e.deltaY < 0 ? 0.15 : -0.15;
        applyScale(currentScale + delta);
      }, { passive: false });
    }

    const modalBody = modal.querySelector('.mermaid-modal-body');

    document.querySelectorAll('#content .mermaid').forEach(container => {
      if (container.dataset.zoomInit) return;
      const svg = container.querySelector('svg');
      if (!svg) return;
      container.dataset.zoomInit = 'true';

      if (!container.querySelector('.mermaid-zoom-hint')) {
        const hint = document.createElement('div');
        hint.className = 'mermaid-zoom-hint';
        hint.textContent = '🔍 Click to expand';
        container.appendChild(hint);
      }

      container.addEventListener('click', () => {
        const selection = window.getSelection();
        if (selection && selection.toString().length > 0) return;

        const svg = container.querySelector('svg');
        if (!svg) return;

        // Clone SVG and strip restrictive max-width / width inline constraints
        const clone = svg.cloneNode(true);
        clone.removeAttribute('style');
        clone.style.width = '100%';
        clone.style.height = '100%';
        clone.style.maxWidth = '100%';
        clone.style.maxHeight = '100%';
        clone.style.transform = 'scale(1)';
        clone.style.display = 'block';

        modalBody.innerHTML = '';
        modalBody.appendChild(clone);
        document.body.style.overflow = 'hidden';
        modal.classList.add('active');
      });
    });
  }


  // 13. Semantic Inline Code Classifier & Colorizer
  function initSemanticInlineCode() {
    const codeTokens = document.querySelectorAll('.content main :not(pre) > code, main :not(pre) > code');
    
    // Strict priority regular expressions
    const reQuotedString = /^["'][^"']+["']$/;
    const reFunction = /^(?:[a-zA-Z0-9_]+::)*[a-z0-9_]+\s*\([^)]*\)$/;
    const reHex = /^0x[0-9a-fA-F_]+$/;
    const reNumeric = /^-?\d+(?:\.\d+)?(?:ms|s|µs|us|fps|Hz|kHz|px|MB|MiB|KB|KiB|GB|%|×)?$/;
    const reBoolNull = /^(?:true|false|None|Some\(.*\)|Ok\(.*\)|Err\(.*\)|null|nil|undefined|ON|OFF)$/;
    const reCliFlag = /^--?[a-zA-Z0-9_\-]+(?:=.*)?$/;
    const reEnvVar = /^[A-Z][A-Z0-9_]{3,}$/;
    const reCliTool = /^(?:cargo(?:-apk|-llvm-cov)?|just|git|python3?|pip3?|rustc|mdbook|adb|wine|dxvk)$/;
    const rePrimitiveType = /^(?:u8|u16|u32|u64|u128|usize|i8|i16|i32|i64|i128|isize|f32|f64|bool|char|str|String|Option|Result|Vec|Path|PathBuf|Box|Arc|Rc|RefCell|Mutex)$/;
    const rePascalType = /^[A-Z][a-zA-Z0-9_]*(?:<.*>)?(?:::.*)?$/;
    const reFileExt = /\.(?:wolf|dat|project|mps|sav|png|jpg|jpeg|gif|bmp|webp|ico|mid|midi|wav|ogg|mp3|flac|m4a|sf2|zip|7z|rar|tar(?:\.gz)?|toml|json|yaml|yml|ksy|txt|md|html|css|js|ts|apk|exe|ini|log|rs|bak|patch|diff)$/i;

    codeTokens.forEach(el => {
      // Don't override if inside a link already styled with cyan link symbols
      if (el.parentElement.tagName === 'A' && !el.parentElement.classList.contains('header')) return;
      
      const txt = el.textContent.trim();
      if (!txt) return;

      // Priority 1: Functions and method invocations (ends with () or contains call syntax)
      if (reFunction.test(txt) || txt.endsWith('()') || (txt.includes('::') && txt.includes('('))) {
        el.classList.add('code-fn');
      }
      // Priority 2: Quoted string literal
      else if (reQuotedString.test(txt)) {
        el.classList.add('code-val');
      }
      // Priority 3: Numeric literals, hex, units, booleans, and null constants
      else if (reHex.test(txt) || reNumeric.test(txt) || reBoolNull.test(txt)) {
        el.classList.add('code-val');
      }
      // Priority 4: CLI flags, command-line tool names, and environment variables
      else if (reCliFlag.test(txt) || reCliTool.test(txt) || reEnvVar.test(txt)) {
        el.classList.add('code-flag');
      }
      // Priority 5: Rust primitive types and standard collections
      else if (rePrimitiveType.test(txt)) {
        el.classList.add('code-type');
      }
      // Priority 6: PascalCase types, structs, enums, traits
      else if (rePascalType.test(txt)) {
        el.classList.add('code-type');
      }
      // Priority 7: Concrete file paths, directories, and known file extensions
      else if (reFileExt.test(txt) || txt.endsWith('/') || txt.startsWith('crates/') || txt.startsWith('tools/') || txt.startsWith('Data/') || txt.startsWith('dist/') || txt.includes('/')) {
        el.classList.add('code-file');
      }
      // Everything else remains calm, legible neutral slate styling
    });
  }


  // 14. Instant SPA Navigation & Background Prefetching
  const pageCache = new Map();
  let progressBar = null;

  function getProgressBar() {
    if (!progressBar) {
      progressBar = document.createElement('div');
      progressBar.className = 'easywolf-nav-progress';
      document.body.appendChild(progressBar);
    }
    return progressBar;
  }

  function startProgress() {
    const bar = getProgressBar();
    bar.classList.add('active');
    bar.style.width = '35%';
  }

  function finishProgress() {
    const bar = getProgressBar();
    bar.style.width = '100%';
    setTimeout(() => {
      bar.classList.remove('active');
      bar.style.width = '0%';
    }, 150);
  }

  function isInternalManualLink(a) {
    if (!a) return false;
    const href = a.getAttribute('href');
    if (!href || href.startsWith('#') || href.startsWith('javascript:') || href.startsWith('mailto:') || href.startsWith('tel:')) {
      return false;
    }
    if (a.target && a.target !== '_self') return false;
    if (a.hasAttribute('download')) return false;

    try {
      const url = normalizeDocUrl(a.href, window.location.href);
      if (!url || url.origin !== window.location.origin) return false;
      // Do not intercept external sub-portals
      const p = url.pathname;
      if (p.includes('/play/') || p.includes('/api/') || p.includes('/coverage/') || p.includes('print.html')) {
        return false;
      }
      // Must look like an mdBook page or root
      if (p.endsWith('.html') || p.endsWith('/')) {
        return true;
      }
      return false;
    } catch (e) {
      return false;
    }
  }

  function prefetchUrl(urlStr) {
    try {
      const url = normalizeDocUrl(urlStr, window.location.href);
      if (!url) return;
      const cleanUrl = url.origin + url.pathname;
      if (pageCache.has(cleanUrl)) return;
      pageCache.set(cleanUrl, fetch(cleanUrl, { credentials: 'same-origin' }).then(res => {
        if (!res.ok) throw new Error('HTTP ' + res.status);
        return res.text();
      }).catch(err => {
        pageCache.delete(cleanUrl);
        return null;
      }));
    } catch (e) {}
  }

  function updateSidebarActive(cleanUrl) {
    const sidebar = document.getElementById('sidebar');
    if (!sidebar) return;
    const targetPath = new URL(cleanUrl, window.location.origin).pathname;
    const links = sidebar.querySelectorAll('a');
    let found = null;
    links.forEach(link => {
      link.classList.remove('active');
      try {
        const linkPath = new URL(link.href, window.location.origin).pathname;
        if (linkPath === targetPath) {
          found = link;
        }
      } catch (e) {}
    });
    if (found) {
      found.classList.add('active');
      const scrollBox = sidebar.querySelector('.sidebar-scrollbox');
      if (scrollBox) {
        const rect = found.getBoundingClientRect();
        const boxRect = scrollBox.getBoundingClientRect();
        if (rect.top < boxRect.top + 30 || rect.bottom > boxRect.bottom - 30) {
          found.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
        }
      }
    }
  }

  function normalizeDocUrl(rawUrl, baseUrl) {
    try {
      const u = new URL(rawUrl, baseUrl || window.location.href);
      while (/\/(guides|tutorials|explanation|reference)\/\1\//.test(u.pathname)) {
        u.pathname = u.pathname.replace(/\/(guides|tutorials|explanation|reference)\/\1\//g, (m, g1) => '/' + g1 + '/');
      }
      return u;
    } catch (e) {
      return null;
    }
  }

  function canonicalizeLinks(container, baseTargetUrl) {
    if (!container) return;
    container.querySelectorAll('a').forEach(a => {
      const href = a.getAttribute('href');
      if (!href || href.startsWith('#') || href.startsWith('http://') || href.startsWith('https://') || href.startsWith('//') || href.startsWith('javascript:') || href.startsWith('mailto:')) {
        return;
      }
      try {
        const u = normalizeDocUrl(href, baseTargetUrl);
        if (u && u.origin === window.location.origin) {
          const canonical = u.pathname + u.search + u.hash;
          a.setAttribute('href', canonical);
          a.href = canonical;
        }
      } catch (e) {}
    });
  }

  let isNavigating = false;

  async function loadPage(targetHref, pushState) {
    if (isNavigating) return;
    isNavigating = true;

    const normUrl = normalizeDocUrl(targetHref, window.location.href);
    if (!normUrl) {
      isNavigating = false;
      return;
    }

    const cleanUrl = normUrl.origin + normUrl.pathname;
    const targetFullHref = normUrl.href;
    const hash = normUrl.hash;

    startProgress();

    try {
      let fetchPromise = pageCache.get(cleanUrl);
      if (!fetchPromise) {
        fetchPromise = fetch(cleanUrl, { credentials: 'same-origin' }).then(res => {
          if (!res.ok) throw new Error('HTTP ' + res.status);
          return res.text();
        });
        pageCache.set(cleanUrl, fetchPromise);
      }

      const html = await fetchPromise;
      if (!html) {
        window.location.href = targetFullHref;
        return;
      }

      const parser = new DOMParser();
      const newDoc = parser.parseFromString(html, 'text/html');

      const newContent = newDoc.querySelector('#content');
      const curContent = document.querySelector('#content');

      if (!newContent || !curContent) {
        window.location.href = targetFullHref;
        return;
      }

      // Canonicalize links in all incoming components against cleanUrl
      canonicalizeLinks(newContent, cleanUrl);
      canonicalizeLinks(newDoc.querySelector('.nav-wide-wrapper'), cleanUrl);
      canonicalizeLinks(newDoc.querySelector('#sidebar'), cleanUrl);

      // Update Document Title
      const newTitle = newDoc.querySelector('title')?.textContent;
      if (newTitle) {
        document.title = newTitle;
      }

      // Pin favicon hrefs to resolved absolute URLs before pushState changes document base URL
      document.querySelectorAll('link[rel*="icon"]').forEach(link => {
        if (link.href) link.setAttribute('href', link.href);
      });

      // Push history state early so window.location is immediately in sync
      if (pushState) {
        window.history.pushState({ easywolfUrl: targetFullHref }, newTitle || '', targetFullHref);
      }

      // Replace #content (contains main + mobile .nav-wrapper)
      curContent.innerHTML = newContent.innerHTML;
      const curMain = curContent.querySelector('main');
      if (curMain) {
        curMain.classList.remove('easywolf-swapped');
        void curMain.offsetWidth;
        curMain.classList.add('easywolf-swapped');
      }

      // Replace wide navigation controls
      const oldWideNav = document.querySelector('.nav-wide-wrapper');
      const newWideNav = newDoc.querySelector('.nav-wide-wrapper');
      if (oldWideNav && newWideNav) {
        oldWideNav.innerHTML = newWideNav.innerHTML;
      }

      // Refresh sidebar scrollbox
      const oldSidebarScroll = document.querySelector('#sidebar .sidebar-scrollbox');
      const newSidebarScroll = newDoc.querySelector('#sidebar .sidebar-scrollbox');
      if (oldSidebarScroll && newSidebarScroll) {
        const prevScroll = oldSidebarScroll.scrollTop;
        oldSidebarScroll.innerHTML = newSidebarScroll.innerHTML;
        oldSidebarScroll.scrollTop = prevScroll;
      }
      updateSidebarActive(cleanUrl);
      updateGlobalNavActive(normUrl.pathname);

      // Handle scroll position
      if (hash) {
        const anchor = document.getElementById(hash.slice(1));
        if (anchor) {
          anchor.scrollIntoView({ behavior: 'smooth' });
        } else {
          window.scrollTo(0, 0);
        }
      } else {
        window.scrollTo(0, 0);
      }

      // 1. Convert any raw markdown mermaid code blocks into .mermaid containers first
      initMermaid();

      // 2. Re-run code highlighting if highlight.js exists (mdBook v10.1.1 uses highlightBlock)
      if (window.hljs) {
        document.querySelectorAll('#content main pre code').forEach(block => {
          if (block.classList.contains('language-mermaid') || block.classList.contains('mermaid')) {
            return;
          }
          try {
            if (typeof window.hljs.highlightElement === 'function') {
              window.hljs.highlightElement(block);
            } else if (typeof window.hljs.highlightBlock === 'function') {
              window.hljs.highlightBlock(block);
            }
          } catch (e) {
            console.warn('EasyWolf code highlight error:', e);
          }
          block.classList.add('hljs');
        });

        // Ensure mdBook copy-to-clipboard buttons exist on all pre blocks
        document.querySelectorAll('#content main pre').forEach(pre => {
          if (!pre.classList.contains('mermaid') && !pre.querySelector('.buttons')) {
            const buttons = document.createElement('div');
            buttons.className = 'buttons';
            const clipBtn = document.createElement('button');
            clipBtn.className = 'fa fa-copy clip-button';
            clipBtn.title = 'Copy to clipboard';
            clipBtn.setAttribute('aria-label', 'Copy to clipboard');
            clipBtn.innerHTML = '<i class="tooltiptext"></i>';
            buttons.appendChild(clipBtn);
            pre.insertBefore(buttons, pre.firstChild);
          }
        });
      }

      // 3. Re-run EasyWolf UI enhancements
      initReadingTime();
      initAdmonitions();
      initPlatformTabs();
      initAutoTOC();
      initScrollspy();
      initSemanticInlineCode();

      // Hide any floating widget tooltip across SPA page transitions
      document.querySelectorAll('.hud-floating-tooltip').forEach(el => {
        el.style.display = 'none';
      });

      // Re-initialize custom widgets (if any on this page)
      if (window.EasyWolfWidgets && typeof window.EasyWolfWidgets.init === 'function') {
        window.EasyWolfWidgets.init();
      }

      // Typeset MathJax if formulas exist
      if (window.MathJax && window.MathJax.Hub) {
        try {
          window.MathJax.Hub.Queue(["Typeset", window.MathJax.Hub, document.querySelector('#content main')]);
        } catch (e) {}
      }

      finishProgress();
    } catch (err) {
      console.warn('EasyWolf instant nav fallback:', err);
      finishProgress();
      window.location.href = targetFullHref;
    } finally {
      isNavigating = false;
    }
  }

  function initInstantNavigation() {
    // Prime the cache with the current page's clean server HTML via fetch
    const curClean = window.location.origin + window.location.pathname;
    pageCache.set(curClean, fetch(curClean, { credentials: 'same-origin' }).then(res => {
      if (!res.ok) throw new Error('HTTP ' + res.status);
      return res.text();
    }).catch(() => null));

    // Prefetch on hover / touchstart
    document.addEventListener('mouseover', function(e) {
      const a = e.target.closest('a');
      if (isInternalManualLink(a)) {
        prefetchUrl(a.href);
      }
    }, { passive: true });

    document.addEventListener('touchstart', function(e) {
      const a = e.target.closest('a');
      if (isInternalManualLink(a)) {
        prefetchUrl(a.href);
      }
    }, { passive: true });

    // Intercept clicks
    document.addEventListener('click', function(e) {
      if (e.defaultPrevented) return;
      if (e.button !== 0) return; // Left click only
      if (e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;

      const a = e.target.closest('a');
      if (!isInternalManualLink(a)) return;

      const targetUrl = normalizeDocUrl(a.href, window.location.href);
      if (!targetUrl) return;

      // If same page with anchor, let normal browser hash jump take over
      if (targetUrl.pathname === window.location.pathname && targetUrl.hash) {
        return;
      }

      // If exact same URL with no hash, just scroll top
      if (targetUrl.href === window.location.href) {
        e.preventDefault();
        window.scrollTo({ top: 0, behavior: 'smooth' });
        return;
      }

      e.preventDefault();
      loadPage(targetUrl.href, true);
    });

    // Handle back / forward buttons
    window.addEventListener('popstate', function(e) {
      loadPage(window.location.href, false);
    });

    // Intercept arrow key navigation in capture phase before book.js triggers full page reload
    document.addEventListener('keydown', function(e) {
      if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      if (window.search && window.search.hasFocus && window.search.hasFocus()) return;
      const tag = document.activeElement ? document.activeElement.tagName : '';
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;

      if (e.key === 'ArrowRight') {
        const nextBtn = document.querySelector('.nav-chapters.next') || document.querySelector('.mobile-nav-chapters.next');
        if (nextBtn && nextBtn.href && isInternalManualLink(nextBtn)) {
          e.preventDefault();
          e.stopImmediatePropagation();
          loadPage(nextBtn.href, true);
        }
      } else if (e.key === 'ArrowLeft') {
        const prevBtn = document.querySelector('.nav-chapters.previous') || document.querySelector('.mobile-nav-chapters.previous');
        if (prevBtn && prevBtn.href && isInternalManualLink(prevBtn)) {
          e.preventDefault();
          e.stopImmediatePropagation();
          loadPage(prevBtn.href, true);
        }
      }
    }, true);
  }


  // Core DOM Ready Hook
  function initCore() {
    initNav();
    initReadingTime();
    initAdmonitions();
    initPlatformTabs();
    initAutoTOC();
    initScrollspy();
    initMermaid();
    initMermaidZoom();
    initSemanticInlineCode();
    initInstantNavigation();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', initCore);
  } else {
    initCore();
  }
})();
