// The Markdown the documentation is written in, made into HTML: headings (with ids as GitHub
// makes them), paragraphs, lists (nested, tight or loose), fenced code (Luau, WGSL, TOML and
// shell coloured), tables, block quotes, rules, and inline code, links, bold and italics.
// Runs in the browser (as `UmbaraMarkdown`) and in Node (for its tests).
(function (root, factory) {
  if (typeof module === "object" && module.exports) {
    module.exports = factory();
  } else {
    root.UmbaraMarkdown = factory();
  }
})(typeof self !== "undefined" ? self : this, function () {
  "use strict";

  const FENCE = /^( {0,3})(`{3,}|~{3,})\s*([\w+-]*)[^`]*$/;
  const HEADING = /^ {0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$/;
  const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
  const QUOTE = /^ {0,3}> ?/;
  const LIST = /^( *)([-*+]|\d{1,9}[.)])( +|$)/;
  const TABLE_RULE = /^ *\|? *:?-+:? *(?:\| *:?-+:? *)*\|? *$/;

  function escape(s) {
    return s
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  const blank = (line) => /^\s*$/.test(line);
  const indentOf = (line) => line.match(/^ */)[0].length;

  /// A heading's id, as GitHub makes it: lower case, punctuation left out, spaces as hyphens.
  function slug(text) {
    return text
      .trim()
      .toLowerCase()
      .replace(/[^\p{L}\p{N}\s_-]/gu, "")
      .replace(/\s/g, "-");
  }

  /// Text without its Markdown: what a heading or a search result reads as.
  function plainText(md) {
    return md
      .replace(/`+([^`]*)`+/g, "$1")
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/(\*\*|__)(.*?)\1/g, "$2")
      .replace(/(^|[^\w*])[*_](?=\S)(.*?\S)[*_](?!\w)/g, "$1$2")
      .trim();
  }

  /// Ids for headings, each once on a page (`setup`, `setup-1`…).
  function idMaker() {
    const seen = new Map();
    return (text) => {
      const base = slug(text);
      const n = seen.get(base) || 0;
      seen.set(base, n + 1);
      return n === 0 ? base : `${base}-${n}`;
    };
  }

  // ---- Inline ----

  function inline(text, ctx) {
    const held = [];
    const hold = (html) => {
      held.push(html);
      return `\u0000${held.length - 1}\u0000`;
    };
    // Code first: nothing inside it is Markdown.
    text = text.replace(/(`+)([\s\S]*?[^`])\1(?!`)/g, (_, ticks, code) => {
      code = code.replace(/\n/g, " ");
      if (/^ .* $/.test(code) && code.trim()) {
        code = code.slice(1, -1);
      }
      return hold(`<code>${escape(code)}</code>`);
    });
    text = escape(text);
    // Links: their text can be formatted, their address is left alone.
    text = text.replace(/\[([^\]]+)\]\(([^)\s]+)(?:\s+&quot;[^&]*&quot;)?\)/g, (_, label, url) => {
      return hold(link(url.replace(/&amp;/g, "&"), emphasis(label), ctx));
    });
    text = text.replace(/&lt;(https?:\/\/[^\s&]+)&gt;/g, (_, url) => hold(link(url, url, ctx)));
    text = emphasis(text);
    // What was held, back (links may hold code).
    for (let i = 0; i < 2; i++) {
      text = text.replace(/\u0000(\d+)\u0000/g, (_, n) => held[Number(n)]);
    }
    return text;
  }

  function emphasis(text) {
    return text
      .replace(/\*\*(?=\S)([\s\S]*?\S)\*\*/g, "<strong>$1</strong>")
      .replace(/(^|[^\w])__(?=\S)([\s\S]*?\S)__(?!\w)/g, "$1<strong>$2</strong>")
      .replace(/\*(?=[^\s*])([\s\S]*?[^\s*])\*/g, "<em>$1</em>")
      .replace(/(^|[^\w])_(?=\S)([\s\S]*?\S)_(?!\w)/g, "$1<em>$2</em>");
  }

  function link(url, label, ctx) {
    const to = ctx.link ? ctx.link(url) : { href: url, external: /^[a-z]+:/i.test(url) };
    const target = to.external ? ' target="_blank" rel="noopener"' : "";
    return `<a href="${escape(to.href)}"${target}>${label}</a>`;
  }

  // ---- Code ----

  const LANGUAGES = {
    lua: {
      comment: String.raw`--\[\[[\s\S]*?\]\]|--[^\n]*`,
      string: String.raw`"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|\[\[[\s\S]*?\]\]`,
      keywords:
        "and break continue do else elseif end export for function if in local not or repeat return then type typeof until while",
      literals: "true false nil self",
    },
    wgsl: {
      comment: String.raw`//[^\n]*|/\*[\s\S]*?\*/`,
      string: String.raw`"(?:\\.|[^"\\\n])*"`,
      keywords:
        "alias break case const continue default discard else enable fn for if let loop override return struct switch var while",
      literals:
        "true false f32 f16 i32 u32 bool vec2 vec3 vec4 vec2f vec3f vec4f vec2i vec3i vec4i vec2u vec3u vec4u mat2x2 mat3x3 mat4x4 mat3x3f mat4x4f array ptr sampler texture_2d texture_cube",
    },
    toml: {
      comment: String.raw`#[^\n]*`,
      string: String.raw`"(?:\\.|[^"\\\n])*"|'[^'\n]*'`,
      keywords: "",
      literals: "true false",
    },
    sh: {
      comment: String.raw`(?<![^\s])#[^\n]*`,
      string: String.raw`"(?:\\.|[^"\\\n])*"|'[^'\n]*'`,
      keywords: "cd if then else fi for do done export",
      literals: "",
    },
  };
  LANGUAGES.luau = LANGUAGES.lua;
  LANGUAGES.bash = LANGUAGES.sh;
  LANGUAGES.powershell = LANGUAGES.sh;
  LANGUAGES.ron = LANGUAGES.wgsl;

  /// Code coloured by kind of word: HTML of spans with `tok-*` classes.
  function highlight(code, lang) {
    const l = LANGUAGES[lang];
    if (!l) {
      return escape(code);
    }
    const keywords = new Set(l.keywords.split(" ").filter(Boolean));
    const literals = new Set(l.literals.split(" ").filter(Boolean));
    const re = new RegExp(
      `(?<comment>${l.comment})|(?<string>${l.string})|` +
        String.raw`(?<number>\b(?:0x[\da-fA-F_]+|\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?)[a-z]?\b)|` +
        String.raw`(?<word>[A-Za-z_]\w*)`,
      "g",
    );
    let out = "";
    let at = 0;
    for (const m of code.matchAll(re)) {
      out += escape(code.slice(at, m.index));
      at = m.index + m[0].length;
      const g = m.groups;
      const kind =
        g.comment !== undefined
          ? "comment"
          : g.string !== undefined
            ? "string"
            : g.number !== undefined
              ? "number"
              : keywords.has(m[0])
                ? "keyword"
                : literals.has(m[0])
                  ? "literal"
                  : code[at] === "("
                    ? "call"
                    : "";
      out += kind ? `<span class="tok-${kind}">${escape(m[0])}</span>` : escape(m[0]);
    }
    return out + escape(code.slice(at));
  }

  // ---- Blocks ----

  /// Whether `line` starts a block that ends a paragraph above it.
  function interrupts(line) {
    if (FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line)) {
      return true;
    }
    const m = line.match(LIST);
    // A list ends a paragraph only with something in its first item; a numbered one, only
    // when it starts at 1.
    return !!m && m[3] !== "" && (/^[-*+]$/.test(m[2]) || /^1[.)]$/.test(m[2]));
  }

  function blocks(lines, ctx, tight) {
    const out = [];
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      if (blank(line)) {
        i++;
        continue;
      }
      let m;
      if ((m = line.match(FENCE))) {
        const indent = m[1].length;
        const close = new RegExp(`^ {0,3}${m[2][0] === "`" ? "`" : "~"}{${m[2].length},}\\s*$`);
        const body = [];
        i++;
        while (i < lines.length && !close.test(lines[i])) {
          const l = lines[i];
          body.push(l.slice(Math.min(indent, indentOf(l))));
          i++;
        }
        i++;
        const lang = m[3].toLowerCase();
        const cls = lang ? ` class="language-${escape(lang)}"` : "";
        out.push(`<pre><code${cls}>${highlight(body.join("\n"), lang)}</code></pre>`);
        continue;
      }
      if ((m = line.match(HEADING))) {
        out.push(heading(m[1].length, m[2], ctx));
        i++;
        continue;
      }
      if (RULE.test(line)) {
        out.push("<hr>");
        i++;
        continue;
      }
      if (QUOTE.test(line)) {
        const body = [];
        while (i < lines.length && !blank(lines[i])) {
          body.push(lines[i].replace(QUOTE, ""));
          i++;
        }
        out.push(`<blockquote>${blocks(body, ctx, false)}</blockquote>`);
        continue;
      }
      if (line.includes("|") && i + 1 < lines.length && TABLE_RULE.test(lines[i + 1])) {
        const r = table(lines, i, ctx);
        out.push(r.html);
        i = r.next;
        continue;
      }
      if ((m = line.match(LIST))) {
        const r = list(lines, i, ctx);
        out.push(r.html);
        i = r.next;
        continue;
      }
      const para = [line.trim()];
      i++;
      while (i < lines.length && !blank(lines[i]) && !interrupts(lines[i])) {
        para.push(lines[i].trim());
        i++;
      }
      const html = inline(para.join("\n"), ctx);
      out.push(tight ? html : `<p>${html}</p>`);
    }
    return out.join("\n");
  }

  function heading(level, raw, ctx) {
    const text = plainText(raw);
    const id = ctx.id(text);
    ctx.headings.push({ level, text, id });
    const anchor = ctx.anchorHref ? ctx.anchorHref(id) : `#${id}`;
    const prefix = ctx.idPrefix || "";
    return (
      `<h${level} id="${escape(prefix + id)}">` +
      `<a class="anchor" href="${escape(anchor)}" aria-hidden="true">#</a>` +
      `${inline(raw, ctx)}</h${level}>`
    );
  }

  function cells(row) {
    let s = row.trim();
    if (s.startsWith("|")) {
      s = s.slice(1);
    }
    if (s.endsWith("|") && !s.endsWith("\\|")) {
      s = s.slice(0, -1);
    }
    return s.split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, "|"));
  }

  function table(lines, start, ctx) {
    const head = cells(lines[start]);
    const aligns = cells(lines[start + 1]).map((c) => {
      const left = c.startsWith(":");
      const right = c.endsWith(":");
      return left && right ? "center" : right ? "right" : left ? "left" : "";
    });
    const cell = (tag, text, n) => {
      const align = aligns[n] ? ` style="text-align:${aligns[n]}"` : "";
      return `<${tag}${align}>${inline(text || "", ctx)}</${tag}>`;
    };
    let i = start + 2;
    const rows = [];
    while (i < lines.length && !blank(lines[i]) && lines[i].includes("|")) {
      const c = cells(lines[i]);
      rows.push(`<tr>${head.map((_, n) => cell("td", c[n], n)).join("")}</tr>`);
      i++;
    }
    const html =
      `<div class="table"><table><thead><tr>${head.map((h, n) => cell("th", h, n)).join("")}` +
      `</tr></thead><tbody>${rows.join("")}</tbody></table></div>`;
    return { html, next: i };
  }

  function list(lines, start, ctx) {
    const first = lines[start].match(LIST);
    const base = first[1].length;
    const ordered = /\d/.test(first[2]);
    const from = ordered ? parseInt(first[2], 10) : 1;
    const items = [];
    let loose = false;
    let i = start;
    while (i < lines.length) {
      const m = lines[i].match(LIST);
      if (!m || Math.abs(m[1].length - base) > 1 || /\d/.test(m[2]) !== ordered) {
        break;
      }
      const gap = m[3].length;
      const content = m[1].length + m[2].length + (gap === 0 || gap > 4 ? 1 : gap);
      const body = [lines[i].slice(m[0].length)];
      i++;
      let afterBlank = false;
      while (i < lines.length) {
        const l = lines[i];
        if (blank(l)) {
          body.push("");
          afterBlank = true;
          i++;
          continue;
        }
        if (indentOf(l) >= content) {
          if (afterBlank && body.some((b) => b !== "")) {
            loose = loose || !isFenced(body);
          }
          body.push(l.slice(content));
          afterBlank = false;
          i++;
          continue;
        }
        // A wrapped line, not indented (a lazy continuation).
        if (!afterBlank && !interrupts(l) && !LIST.test(l)) {
          body.push(l.trim());
          i++;
          continue;
        }
        break;
      }
      // Blank lines between items make the list loose.
      let trailing = 0;
      while (body.length && body[body.length - 1] === "") {
        body.pop();
        trailing++;
      }
      if (trailing > 0 && i < lines.length) {
        const next = lines[i].match(LIST);
        if (next && Math.abs(next[1].length - base) <= 1 && /\d/.test(next[2]) === ordered) {
          loose = true;
        }
      }
      items.push(body);
    }
    const tag = ordered ? "ol" : "ul";
    const startAttr = ordered && from !== 1 ? ` start="${from}"` : "";
    const html =
      `<${tag}${startAttr}>` +
      items.map((b) => `<li>${blocks(b, ctx, !loose)}</li>`).join("\n") +
      `</${tag}>`;
    return { html, next: i };
  }

  /// Whether the last line of `body` is inside a fenced block (its blank lines aren't the
  /// list's).
  function isFenced(body) {
    let open = false;
    for (const l of body) {
      if (FENCE.test(l)) {
        open = !open;
      }
    }
    return open;
  }

  /// `md` as HTML, with its headings ({level, text, id}) and title (the first heading).
  /// Options: `link(url)` → {href, external} for each link; `anchorHref(id)` for headings'
  /// own links; `idPrefix` before each heading's element id.
  function render(md, options) {
    const ctx = Object.assign({ headings: [], id: idMaker() }, options || {});
    const lines = md.replace(/\r\n?/g, "\n").replace(/\t/g, "    ").split("\n");
    const html = blocks(lines, ctx, false);
    const top = ctx.headings.find((h) => h.level === 1) || ctx.headings[0];
    return { html, headings: ctx.headings, title: top ? top.text : "" };
  }

  /// `md` cut at its headings: each part's heading ({level, title, id}, the same ids `render`
  /// gives; the part before any heading has none) and its lines of text.
  function sections(md) {
    const id = idMaker();
    const out = [{ level: 0, title: "", id: "", lines: [] }];
    let fenced = null;
    for (const line of md.replace(/\r\n?/g, "\n").split("\n")) {
      const f = line.match(FENCE);
      if (fenced) {
        if (f && line.trim().startsWith(fenced)) {
          fenced = null;
        } else {
          out[out.length - 1].lines.push(line);
        }
        continue;
      }
      if (f) {
        fenced = f[2];
        continue;
      }
      const h = line.match(HEADING);
      if (h) {
        const title = plainText(h[2]);
        out.push({ level: h[1].length, title, id: id(title), lines: [] });
      } else {
        out[out.length - 1].lines.push(line);
      }
    }
    return out;
  }

  return { render, sections, slug, plainText, highlight, escape };
});
