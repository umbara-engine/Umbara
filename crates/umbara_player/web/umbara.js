// Starts the game on this page: loads the player (WebAssembly) and the game's pak beside it,
// then hands the pak to the player, which draws into <canvas id="umbara"> with WebGPU.
//
// The page and the game talk through `umbara` (also `window.umbara`): the page's own scripts
// send the game messages, hear the ones its scripts send (`Page.send`) and answer what they
// ask (`Page.call`). Data crosses as JSON: objects, arrays, strings, numbers, booleans, null.
//
//   umbara.send("level", { number: 3 });          // the game's Page.on("level", fn)
//   const off = umbara.on("score", (data) => {}); // the game's Page.send("score", data)
//   umbara.handle("user", async () => user);      // answers the game's Page.call("user")
//   await umbara.ready;                           // the game has started

import init, { start, page_message, page_answer } from "./umbara_player.js";
import { setMemory } from "./wasi.js";

let started = false;
// What the page sent before the game started: delivered once it has.
const early = [];
const listeners = new Map();
const handlers = new Map();
let markReady;

function toGame(name, data) {
  const json = JSON.stringify(data === undefined ? null : data);
  if (started) page_message(name, json);
  else early.push([name, json]);
}

export const umbara = {
  /** Resolves once the game has started. */
  ready: new Promise((resolve) => (markReady = resolve)),

  /** A message for the game's `Page.on(name, fn)` listeners. */
  send(name, data) {
    toGame(String(name), data);
  },

  /** Calls `fn(data, name)` for each message the game sends with this name ("*": every
   * one). Returns a function that stops it. */
  on(name, fn) {
    const key = String(name);
    if (!listeners.has(key)) listeners.set(key, new Set());
    listeners.get(key).add(fn);
    return () => this.off(key, fn);
  },

  /** Stops `fn` hearing `name`. */
  off(name, fn) {
    listeners.get(String(name))?.delete(fn);
  },

  /** Answers the game's `Page.call(name, data)`: `fn(data)`'s value, or what its promise
   * resolves to (an error thrown, or a rejection, fails the call). One handler per name;
   * `null` takes it away. */
  handle(name, fn) {
    if (fn) handlers.set(String(name), fn);
    else handlers.delete(String(name));
  },

  // From the player.
  _fromGame(name, json) {
    const data = JSON.parse(json);
    for (const key of [name, "*"]) {
      for (const fn of listeners.get(key) ?? []) {
        try {
          fn(data, name);
        } catch (e) {
          console.error(`umbara.on("${key}"):`, e);
        }
      }
    }
  },

  _call(id, name, json) {
    const fn = handlers.get(name);
    if (!fn) {
      page_answer(id, false, `the page has no handler for "${name}" (umbara.handle)`);
      return;
    }
    Promise.resolve()
      .then(() => fn(JSON.parse(json)))
      .then(
        (value) => page_answer(id, true, JSON.stringify(value === undefined ? null : value)),
        (e) => page_answer(id, false, String(e?.message ?? e)),
      );
  },
};
globalThis.umbara = umbara;

const loading = document.getElementById("umbara-loading");

function fail(message) {
  // A project's own page may leave the error box out: then the console has it.
  const el = document.getElementById("umbara-error");
  if (el) {
    el.textContent = message;
    el.style.display = "block";
  }
  if (loading) loading.remove();
  console.error(message);
}

// Browsers keep sound off until the player clicks or presses a key: then it's let on.
const contexts = [];
if (window.AudioContext) {
  const Base = window.AudioContext;
  window.AudioContext = class extends Base {
    constructor(...args) {
      super(...args);
      contexts.push(this);
    }
  };
}
const resume = () => {
  for (const c of contexts) {
    if (c.state === "suspended") c.resume();
  }
};
for (const e of ["pointerdown", "keydown", "touchstart"]) {
  addEventListener(e, resume, { capture: true });
}

async function main() {
  if (!navigator.gpu) {
    fail(
      "This browser can't run the game: it has no WebGPU. Try a recent Chrome, Edge, Safari or Firefox.",
    );
    return;
  }
  const pak = fetch("game.upak").then((r) => {
    if (!r.ok) throw new Error(`game.upak: ${r.status} ${r.statusText}`);
    return r.arrayBuffer();
  });
  const [wasm, bytes] = await Promise.all([init(), pak]);
  setMemory(wasm.memory);
  // The C++ parts' globals (Luau's), once.
  wasm.__wasm_call_ctors();
  if (loading) loading.remove();
  const canvas = document.getElementById("umbara");
  canvas.focus();
  start(new Uint8Array(bytes));
  started = true;
  for (const [name, json] of early.splice(0)) page_message(name, json);
  markReady();
}

main().catch((e) => fail(String(e)));
