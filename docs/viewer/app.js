// The documentation site in the browser: the sidebar of sections, the page the address
// names (read from its Markdown file and drawn), the headings beside it, and the search.
(function () {
  "use strict";
  const md = window.UmbaraMarkdown;
  const site = window.UmbaraSite;
  const $ = (id) => document.getElementById(id);
  const view = { page: $("page"), sidebar: $("sidebar"), toc: $("toc"), pager: $("pager") };
  const input = $("search");
  const results = $("results");

  /// The pages' Markdown, read once.
  const texts = new Map();
  /// The sidebar's sections, with their pages.
  let sections = [];
  /// Every page in the sidebar's order (Previous and Next follow it).
  let order = [];
  /// The page shown, and the words to mark on the next one drawn (from a search).
  let shown = "";
  let highlight = [];

  function load(path) {
    if (!texts.has(path)) {
      const text = fetch(path, { cache: "no-cache" }).then((r) => {
        if (!r.ok) {
          throw new Error(`${path}: ${r.status} ${r.statusText}`);
        }
        return r.text();
      });
      texts.set(path, text);
      text.catch(() => texts.delete(path));
    }
    return texts.get(path);
  }

  // ---- The sidebar ----

  async function buildSidebar() {
    sections = await Promise.all(
      site.SECTIONS.map(async (s) => ({
        title: s.title,
        index: s.index,
        pages: site.sectionPages(s, await load(s.index)),
      })),
    );
    order = [{ title: "Introduction", path: site.HOME, anchor: "" }];
    for (const s of sections) {
      order.push({ title: s.title, path: s.index, anchor: "" });
      order.push(...s.pages);
    }
    view.sidebar.innerHTML = sections
      .map(
        (s) =>
          `<section><h2><a href="${site.route(s.index)}">${md.escape(s.title)}</a></h2><ul>` +
          s.pages
            .map(
              (p) =>
                `<li><a href="${site.route(p.path, p.anchor)}" data-path="${md.escape(p.path)}"` +
                ` data-anchor="${md.escape(p.anchor)}">${md.escape(p.title)}</a></li>`,
            )
            .join("") +
          "</ul></section>",
      )
      .join("");
  }

  /// The sidebar's entry of what's shown, marked.
  function markSidebar(page, anchor) {
    const links = [...view.sidebar.querySelectorAll("li a")];
    const exact = links.find((a) => a.dataset.path === page && a.dataset.anchor === anchor);
    const whole = links.find((a) => a.dataset.path === page && !a.dataset.anchor);
    const on = exact || whole;
    for (const a of links) {
      a.classList.toggle("on", a === on);
    }
    if (on) {
      const r = on.getBoundingClientRect();
      const box = view.sidebar.getBoundingClientRect();
      if (r.top < box.top || r.bottom > box.bottom) {
        on.scrollIntoView({ block: "center" });
      }
    }
  }

  // ---- A page ----

  function titleOf(path) {
    const known = order.find((p) => p.path === path && !p.anchor);
    return known ? known.title : "";
  }

  async function show() {
    const { page, anchor } = site.parseRoute(location.hash);
    document.body.classList.remove("menu-open");
    if (page === shown && !highlight.length) {
      scrollTo(anchor);
      markSidebar(page, anchor);
      return;
    }
    let text;
    try {
      text = await load(page);
    } catch (e) {
      view.page.innerHTML = failure(page, e);
      view.toc.innerHTML = "";
      view.pager.innerHTML = "";
      shown = "";
      return;
    }
    const r = md.render(text, {
      link: (url) => site.linkTarget(page, url),
      anchorHref: (id) => site.route(page, id),
      idPrefix: "h-",
    });
    view.page.innerHTML = r.html;
    shown = page;
    document.title = `${r.title || titleOf(page) || "Umbara"} · Umbara Docs`;
    drawToc(page, r.headings);
    drawPager(page);
    markSidebar(page, anchor);
    if (highlight.length) {
      markIn(view.page, highlight);
      highlight = [];
    }
    scrollTo(anchor);
  }

  function scrollTo(anchor) {
    const target = anchor && document.getElementById(`h-${anchor}`);
    if (target) {
      target.scrollIntoView();
    } else {
      window.scrollTo(0, 0);
    }
    spy();
  }

  /// What's said when a page can't be read: opened as a file, browsers don't let a page read
  /// others.
  function failure(page, error) {
    const file = location.protocol === "file:";
    const text = file
      ? "# Serve this folder to read the docs\n\nBrowsers don't let a page opened as a file " +
        "read other files, and these pages are read from their Markdown. Serve the `docs` " +
        "folder and open it from there, for example:\n\n```sh\npython -m http.server -d docs 8000\n```\n\n" +
        "then <http://localhost:8000>."
      : `# Page not found\n\n\`${page}\` couldn't be read (${error.message}). ` +
        `Go back to the [introduction](#).`;
    return `<div class="notice">${md.render(text, { link: (u) => ({ href: u, external: /^https?:/.test(u) }) }).html}</div>`;
  }

  // ---- Beside the page: its headings, and the pages around it ----

  function drawToc(page, headings) {
    const shownHeadings = headings.filter((h) => h.level === 2 || h.level === 3);
    if (shownHeadings.length < 2) {
      view.toc.innerHTML = "";
      return;
    }
    view.toc.innerHTML =
      "<h2>On this page</h2><ul>" +
      shownHeadings
        .map(
          (h) =>
            `<li><a href="${site.route(page, h.id)}" data-id="${md.escape(h.id)}"` +
            `${h.level === 3 ? ' class="sub"' : ""}>${md.escape(h.text)}</a></li>`,
        )
        .join("") +
      "</ul>";
  }

  /// The heading the reader is under, marked beside the page.
  function spy() {
    const links = [...view.toc.querySelectorAll("a")];
    if (!links.length) {
      return;
    }
    let current = links[0];
    for (const a of links) {
      const h = document.getElementById(`h-${a.dataset.id}`);
      if (h && h.getBoundingClientRect().top < 120) {
        current = a;
      }
    }
    for (const a of links) {
      a.classList.toggle("on", a === current);
    }
  }

  function drawPager(page) {
    const at = order.findIndex((p) => p.path === page && !p.anchor);
    if (at < 0) {
      view.pager.innerHTML = "";
      return;
    }
    const link = (p, cls, label) =>
      p
        ? `<a class="${cls}" href="${site.route(p.path, p.anchor)}"><small>${label}</small>` +
          `<span>${md.escape(p.title)}</span></a>`
        : "<span style=\"flex:1\"></span>";
    view.pager.innerHTML = link(order[at - 1], "prev", "Previous") + link(order[at + 1], "next", "Next");
  }

  // ---- Search ----

  let searchAll = null;
  let found = [];
  let picked = 0;

  /// Every page, read: the sidebar's, the sections' and the introduction.
  function allPages() {
    if (!searchAll) {
      const paths = new Map([[site.HOME, { title: "Introduction", section: "" }]]);
      for (const s of sections) {
        paths.set(s.index, { title: s.title, section: "" });
        for (const p of s.pages) {
          // A page listed in another section too belongs to its folder's.
          const own = p.path.startsWith(s.index.replace(/README\.md$/, ""));
          if (!paths.has(p.path) || own) {
            paths.set(p.path, { title: p.title, section: own ? s.title : "" });
          }
        }
      }
      searchAll = Promise.all(
        [...paths].map(async ([path, about]) => ({
          path,
          ...about,
          text: await load(path).catch(() => ""),
        })),
      );
    }
    return searchAll;
  }

  async function runSearch() {
    const query = input.value;
    if (site.words(query).join("").length < 2) {
      results.hidden = true;
      return;
    }
    const pages = await allPages();
    if (input.value !== query) {
      return;
    }
    found = site.search(pages, query).slice(0, 50);
    picked = 0;
    const ws = site.words(query);
    results.innerHTML = found.length
      ? `<div class="count">${found.length === 50 ? "The first 50" : found.length} result${found.length === 1 ? "" : "s"}</div>` +
        found
          .map(
            (r, i) =>
              `<a class="result${i === 0 ? " on" : ""}" href="${site.route(r.path, r.anchor)}" data-i="${i}" role="option">` +
              `<div class="where">${r.section ? `<em>${md.escape(r.section)}</em>` : ""}` +
              `${md.escape(r.page)}${r.heading ? ` <span>› ${md.escape(r.heading)}</span>` : ""}</div>` +
              `<div class="snippet">${site.markWords(r.snippet, ws)}</div></a>`,
          )
          .join("")
      : `<div class="none">Nothing found for “${md.escape(query.trim())}”.</div>`;
    results.hidden = false;
  }

  function pick(i) {
    const links = results.querySelectorAll(".result");
    picked = Math.max(0, Math.min(i, links.length - 1));
    links.forEach((a, n) => a.classList.toggle("on", n === picked));
    if (links[picked]) {
      links[picked].scrollIntoView({ block: "nearest" });
    }
  }

  function go(i) {
    const r = found[i];
    if (!r) {
      return;
    }
    highlight = site.words(input.value);
    results.hidden = true;
    input.blur();
    const target = site.route(r.path, r.anchor);
    if (location.hash === target) {
      show();
    } else {
      location.hash = target;
    }
  }

  /// Marks each of `ws` in the text of `root` (not inside its headings' anchors).
  function markIn(root, ws) {
    const re = new RegExp(ws.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|"), "gi");
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const nodes = [];
    while (walker.nextNode()) {
      const n = walker.currentNode;
      if (!n.parentElement.closest(".anchor") && re.test(n.nodeValue)) {
        nodes.push(n);
      }
      re.lastIndex = 0;
    }
    for (const n of nodes) {
      const frag = document.createDocumentFragment();
      let at = 0;
      for (const m of n.nodeValue.matchAll(re)) {
        frag.append(n.nodeValue.slice(at, m.index));
        const mark = document.createElement("mark");
        mark.className = "hit";
        mark.textContent = m[0];
        frag.append(mark);
        at = m.index + m[0].length;
      }
      frag.append(n.nodeValue.slice(at));
      n.replaceWith(frag);
    }
  }

  let timer = 0;
  input.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(runSearch, 120);
  });
  input.addEventListener("focus", () => {
    if (input.value.trim()) {
      runSearch();
    }
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") {
      pick(picked + 1);
      e.preventDefault();
    } else if (e.key === "ArrowUp") {
      pick(picked - 1);
      e.preventDefault();
    } else if (e.key === "Enter") {
      go(picked);
      e.preventDefault();
    } else if (e.key === "Escape") {
      results.hidden = true;
      input.blur();
    }
  });
  results.addEventListener("mousedown", (e) => e.preventDefault());
  results.addEventListener("click", (e) => {
    const a = e.target.closest(".result");
    if (a) {
      e.preventDefault();
      go(Number(a.dataset.i));
    }
  });
  document.addEventListener("click", (e) => {
    if (!e.target.closest(".search")) {
      results.hidden = true;
    }
  });
  // "/" or Ctrl+K: to the search.
  document.addEventListener("keydown", (e) => {
    const typing = /^(INPUT|TEXTAREA)$/.test(document.activeElement.tagName);
    if ((e.key === "/" && !typing) || (e.key.toLowerCase() === "k" && (e.ctrlKey || e.metaKey))) {
      e.preventDefault();
      input.focus();
      input.select();
    }
  });

  $("menu").addEventListener("click", () => document.body.classList.toggle("menu-open"));
  window.addEventListener("hashchange", show);
  window.addEventListener("scroll", spy, { passive: true });

  buildSidebar()
    .catch(() => {})
    .then(show);
})();
