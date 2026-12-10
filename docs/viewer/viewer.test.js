// The docs site's tests: `node --test docs/viewer/viewer.test.js` (scripts/check.ps1 runs
// them when Node is installed).
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const md = require("./markdown.js");
const site = require("./site.js");

const DOCS = path.join(__dirname, "..");
const read = (p) => fs.readFileSync(path.join(DOCS, p), "utf8");

test("headings get GitHub's ids, each once on a page", () => {
  const r = md.render("# Lights\n\n## Point and spot lights\n\n## Set-up (`Light`)\n\n## Set-up (`Light`)");
  assert.deepEqual(
    r.headings.map((h) => h.id),
    ["lights", "point-and-spot-lights", "set-up-light", "set-up-light-1"],
  );
  assert.equal(r.title, "Lights");
  assert.match(r.html, /<h2 id="set-up-light"><a class="anchor" href="#set-up-light"/);
});

test("inline code, links, bold and italics", () => {
  const html = md.render(
    "A **bold** and *italic* or _italic_ word, `a <b> & *c*`, snake_case_name and " +
      "[the *page*](other.md#part).",
    { link: (u) => ({ href: `#to:${u}`, external: false }) },
  ).html;
  assert.equal(
    html,
    "<p>A <strong>bold</strong> and <em>italic</em> or <em>italic</em> word, " +
      "<code>a &lt;b&gt; &amp; *c*</code>, snake_case_name and " +
      '<a href="#to:other.md#part">the <em>page</em></a>.</p>',
  );
});

test("external links open apart", () => {
  const html = md.render("[kira](https://docs.rs/kira)", {
    link: (u) => site.linkTarget("concepts/audio.md", u),
  }).html;
  assert.equal(html, '<p><a href="https://docs.rs/kira" target="_blank" rel="noopener">kira</a></p>');
});

test("lists: wrapped items, nested lists, numbers and loose items", () => {
  const tight = md.render("- one\n  goes on\n- two\n  - inner\n- three").html;
  assert.equal(
    tight,
    "<ul><li>one\ngoes on</li>\n<li>two\n<ul><li>inner</li></ul></li>\n<li>three</li></ul>",
  );
  const numbered = md.render("3. third\n   wrapped\n4. fourth").html;
  assert.equal(numbered, '<ol start="3"><li>third\nwrapped</li>\n<li>fourth</li></ol>');
  const loose = md.render("- one\n\n- two").html;
  assert.equal(loose, "<ul><li><p>one</p></li>\n<li><p>two</p></li></ul>");
  // A line that isn't indented goes on with the item's text.
  assert.equal(md.render("- item\nlazy").html, "<ul><li>item\nlazy</li></ul>");
});

test("a list item can hold code", () => {
  const html = md.render("1. Write:\n\n   ```lua\n   print(1)\n   ```\n2. Run it").html;
  assert.match(html, /<li><p>Write:<\/p>\n<pre><code class="language-lua">/);
  assert.match(html, /<span class="tok-call">print<\/span>\(<span class="tok-number">1<\/span>\)/);
});

test("tables, with their columns' alignment", () => {
  const html = md.render("| Page | Size |\n|:---|---:|\n| [A](a.md) | `1` |\n| B |").html;
  assert.equal(
    html,
    '<div class="table"><table><thead><tr><th style="text-align:left">Page</th>' +
      '<th style="text-align:right">Size</th></tr></thead><tbody>' +
      '<tr><td style="text-align:left"><a href="a.md">A</a></td><td style="text-align:right"><code>1</code></td></tr>' +
      '<tr><td style="text-align:left">B</td><td style="text-align:right"></td></tr></tbody></table></div>',
  );
});

test("code is coloured by language, and escaped", () => {
  assert.equal(
    md.highlight('local s = "<a>" -- note\nreturn nil', "lua"),
    '<span class="tok-keyword">local</span> s = <span class="tok-string">&quot;&lt;a&gt;&quot;</span> ' +
      '<span class="tok-comment">-- note</span>\n<span class="tok-keyword">return</span> ' +
      '<span class="tok-literal">nil</span>',
  );
  assert.equal(md.highlight("fn f() -> f32 { // x", "wgsl").includes('<span class="tok-comment">// x</span>'), true);
  assert.equal(md.highlight("a < b", "text"), "a &lt; b");
});

test("quotes, rules and fences of more backticks", () => {
  assert.equal(md.render("> a *b*\n> c").html, "<blockquote><p>a <em>b</em>\nc</p></blockquote>");
  assert.equal(md.render("---").html, "<hr>");
  assert.equal(md.render("````\n```\n````").html, "<pre><code>```</code></pre>");
});

test("routes name a page and a heading in it", () => {
  assert.deepEqual(site.parseRoute(""), { page: "README.md", anchor: "" });
  assert.deepEqual(site.parseRoute("#concepts/lighting.md"), { page: "concepts/lighting.md", anchor: "" });
  assert.deepEqual(site.parseRoute("#concepts/lighting.md/the-environment"), {
    page: "concepts/lighting.md",
    anchor: "the-environment",
  });
  assert.equal(site.route("concepts/lighting.md", "sky"), "#concepts/lighting.md/sky");
});

test("links go to the docs' pages and headings", () => {
  const from = "scripting/README.md";
  assert.equal(site.linkTarget(from, "physics.md").href, "#scripting/physics.md");
  assert.equal(site.linkTarget(from, "../concepts/particles.md#from-scripts").href, "#concepts/particles.md/from-scripts");
  assert.equal(site.linkTarget(from, "#your-first-script").href, "#scripting/README.md/your-first-script");
  // Outside the docs: the file itself.
  assert.deepEqual(site.linkTarget("README.md", "../README.md"), { href: "../README.md", external: true });
});

test("the sidebar's sections list the pages of their README tables", () => {
  const [concepts, scripting] = site.SECTIONS;
  const pages = site.sectionPages(concepts, read(concepts.index));
  assert.equal(pages[0].title, "Overview");
  assert.equal(pages[0].path, "concepts/overview.md");
  assert.equal(pages[pages.length - 2].path, "command-line.md");
  assert.equal(pages[pages.length - 1].path, "ai-agents.md");
  const scripts = site.sectionPages(scripting, read(scripting.index));
  const particles = scripts.find((p) => p.title === "Particles");
  assert.deepEqual(particles, { title: "Particles", path: "concepts/particles.md", anchor: "from-scripts" });
  // Every page listed is there.
  for (const p of pages.concat(scripts)) {
    assert.ok(fs.existsSync(path.join(DOCS, p.path)), p.path);
  }
});

test("every link between the pages goes to a page and a heading that are there", () => {
  const all = [];
  const walk = (dir) => {
    for (const e of fs.readdirSync(path.join(DOCS, dir), { withFileTypes: true })) {
      const rel = dir ? `${dir}/${e.name}` : e.name;
      if (e.isDirectory() && e.name !== "plans" && e.name !== "viewer") {
        walk(rel);
      } else if (e.name.endsWith(".md")) {
        all.push(rel);
      }
    }
  };
  walk("");
  const ids = new Map(all.map((p) => [p, new Set(md.render(read(p)).headings.map((h) => h.id))]));
  const broken = [];
  for (const p of all) {
    md.render(read(p), {
      link: (url) => {
        const t = site.linkTarget(p, url);
        if (!t.external) {
          const r = site.parseRoute(t.href);
          if (!ids.has(r.page) || (r.anchor && !ids.get(r.page).has(r.anchor))) {
            broken.push(`${p}: ${url}`);
          }
        }
        return t;
      },
    });
  }
  assert.deepEqual(broken, []);
});

test("search finds the parts of pages holding every word, best first", () => {
  const pages = [
    { path: "a.md", title: "Lighting", text: "# Lighting\n\nIntro.\n\n## Fog\n\nThick fog far away.\n\n## Sky\n\nNo **fog** here, the sky." },
    { path: "b.md", title: "Audio", text: "# Audio\n\nSounds, and some fog machine noise." },
  ];
  const r = site.search(pages, "fog");
  assert.deepEqual(
    r.map((x) => [x.path, x.anchor]),
    [["a.md", "fog"], ["a.md", "sky"], ["b.md", ""]],
  );
  assert.equal(r[0].heading, "Fog");
  assert.equal(r[1].snippet, "No fog here, the sky.");
  assert.deepEqual(site.search(pages, "fog sky").map((x) => x.anchor), ["sky"]);
  assert.deepEqual(site.search(pages, "f"), []);
  assert.equal(site.markWords("Fog & sky", ["fog"]), "<mark>Fog</mark> &amp; sky");
  // Tables' rules aren't text.
  const table = [{ path: "c.md", title: "T", text: "| Fog | Kind |\n|---|---|\n| thick | exp |" }];
  assert.equal(site.search(table, "thick")[0].snippet, "Fog Kind thick exp");
});

test("search ids match the rendered headings'", () => {
  const text = read("concepts/lighting.md");
  const rendered = md.render(text).headings.map((h) => h.id);
  const cut = md.sections(text).slice(1).map((s) => s.id);
  assert.deepEqual(cut, rendered);
});
