// What the documentation site knows without a page in front of it: its routes (`#page.md` or
// `#page.md/heading`), where the pages' links go, the sections' pages (read from each
// section's README table), and searching the pages. Runs in the browser (as `UmbaraSite`)
// and in Node (for its tests).
(function (root, factory) {
  if (typeof module === "object" && module.exports) {
    module.exports = factory(require("./markdown.js"));
  } else {
    root.UmbaraSite = factory(root.UmbaraMarkdown);
  }
})(typeof self !== "undefined" ? self : this, function (md) {
  "use strict";

  const HOME = "README.md";

  /// The sidebar's sections: the pages of each come from its README's table, then `also`.
  const SECTIONS = [
    {
      title: "Concepts",
      index: "concepts/README.md",
      also: [
        { title: "The command line", path: "command-line.md", anchor: "" },
        { title: "AI agents in the editor", path: "ai-agents.md", anchor: "" },
      ],
    },
    { title: "Scripting", index: "scripting/README.md", also: [] },
  ];

  /// A route (the address's `#…`) as the page and the heading in it.
  function parseRoute(hash) {
    let h = decodeURIComponent((hash || "").replace(/^#/, ""));
    if (!h) {
      return { page: HOME, anchor: "" };
    }
    const at = h.indexOf(".md");
    if (at < 0) {
      // A heading of the home page.
      return { page: HOME, anchor: h };
    }
    const page = h.slice(0, at + 3);
    const anchor = h.slice(at + 3).replace(/^[/#]/, "");
    return { page, anchor };
  }

  /// The route of a page and a heading in it.
  function route(page, anchor) {
    return `#${page}${anchor ? `/${anchor}` : ""}`;
  }

  /// `path` relative to the folder of `from` (both relative to the docs' folder); a path that
  /// leaves it starts with `../`.
  function resolve(from, path) {
    const parts = from.split("/").slice(0, -1);
    for (const p of path.split("/")) {
      if (p === "..") {
        if (parts.length && parts[parts.length - 1] !== "..") {
          parts.pop();
        } else {
          parts.push("..");
        }
      } else if (p !== "." && p !== "") {
        parts.push(p);
      }
    }
    return parts.join("/");
  }

  /// Where a link on `page` goes: another page (or heading) of the docs as a route, anything
  /// else as it is (outside the site: a new tab).
  function linkTarget(page, url) {
    if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith("//")) {
      return { href: url, external: true };
    }
    if (url.startsWith("#")) {
      return { href: route(page, url.slice(1)), external: false };
    }
    const hash = url.indexOf("#");
    const path = hash < 0 ? url : url.slice(0, hash);
    const anchor = hash < 0 ? "" : url.slice(hash + 1);
    const target = resolve(page, path);
    if (target.endsWith(".md") && !target.startsWith("../")) {
      return { href: route(target, anchor), external: false };
    }
    return { href: target + (anchor ? `#${anchor}` : ""), external: true };
  }

  /// A section's pages, from the first link of each row of its README's table.
  function sectionPages(section, readme) {
    const pages = [];
    for (const line of readme.replace(/\r\n?/g, "\n").split("\n")) {
      if (!line.trim().startsWith("|")) {
        continue;
      }
      const m = line.match(/\[([^\]]+)\]\(([^)\s]+)\)/);
      if (!m) {
        continue;
      }
      const url = m[2];
      if (/^[a-z]+:/i.test(url)) {
        continue;
      }
      const hash = url.indexOf("#");
      const path = resolve(section.index, hash < 0 ? url : url.slice(0, hash));
      if (!path.endsWith(".md")) {
        continue;
      }
      pages.push({
        title: md.plainText(m[1]),
        path,
        anchor: hash < 0 ? "" : url.slice(hash + 1),
      });
    }
    return pages.concat(section.also);
  }

  /// The words of a search, lower case.
  function words(query) {
    return query.toLowerCase().split(/\s+/).filter(Boolean);
  }

  /// `text` without Markdown (nor tables' rules), on one line.
  function flat(text) {
    const lines = text.split("\n").filter((l) => !/^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(l));
    return md.plainText(lines.join("\n").replace(/^\s*(?:[-*+]|\d+[.)]|>|\|)\s*/gm, " ").replace(/\|/g, " "))
      .replace(/\s+/g, " ")
      .trim();
  }

  /// Searches `pages` ([{path, title, section, text}]) for `query`: the parts of pages (under
  /// a heading) holding every word of it, best first. Each result: {path, page, section,
  /// heading, anchor, snippet (plain text around the first word found), score}.
  function search(pages, query) {
    const ws = words(query);
    if (!ws.length || ws.join("").length < 2) {
      return [];
    }
    const results = [];
    for (const p of pages) {
      for (const s of md.sections(p.text)) {
        const body = flat(s.lines.join("\n"));
        const heading = s.title || "";
        const hay = `${heading} ${body}`.toLowerCase();
        if (!ws.every((w) => hay.includes(w))) {
          continue;
        }
        const phrase = ws.join(" ");
        const h = heading.toLowerCase();
        let score = 0;
        score += h.includes(phrase) ? 40 : ws.filter((w) => h.includes(w)).length * 10;
        score += p.title.toLowerCase().includes(phrase) ? 15 : 0;
        score += body.toLowerCase().includes(phrase) ? 8 : 0;
        for (const w of ws) {
          score += Math.min(occurrences(hay, w), 10);
        }
        // A page's top is the page itself.
        const anchor = s.level <= 1 ? "" : s.id;
        results.push({
          path: p.path,
          page: p.title,
          section: p.section || "",
          heading: s.level <= 1 ? "" : heading,
          anchor,
          snippet: snippet(body || heading, ws),
          score,
        });
      }
    }
    return results.sort((a, b) => b.score - a.score);
  }

  function occurrences(hay, w) {
    let n = 0;
    for (let at = hay.indexOf(w); at >= 0; at = hay.indexOf(w, at + w.length)) {
      n++;
    }
    return n;
  }

  /// Some 160 characters of `text` around the first of `ws` in it.
  function snippet(text, ws) {
    const lower = text.toLowerCase();
    const at = ws.map((w) => lower.indexOf(w)).filter((i) => i >= 0).reduce((a, b) => Math.min(a, b), Infinity);
    if (!Number.isFinite(at) || text.length <= 160) {
      return text.slice(0, 160) + (text.length > 160 ? "…" : "");
    }
    const from = Math.max(0, at - 50);
    const start = from === 0 ? 0 : text.indexOf(" ", from) + 1 || from;
    const cut = text.slice(start, start + 160);
    return (start > 0 ? "…" : "") + cut + (start + 160 < text.length ? "…" : "");
  }

  /// `text` as HTML with each of `ws` marked.
  function markWords(text, ws) {
    const esc = md.escape(text);
    if (!ws.length) {
      return esc;
    }
    const re = new RegExp(
      ws
        .map((w) => md.escape(w).replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
        .sort((a, b) => b.length - a.length)
        .join("|"),
      "gi",
    );
    return esc.replace(re, (m) => `<mark>${m}</mark>`);
  }

  return {
    HOME,
    SECTIONS,
    parseRoute,
    route,
    resolve,
    linkTarget,
    sectionPages,
    search,
    words,
    markWords,
  };
});
