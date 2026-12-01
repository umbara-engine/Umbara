// Starts the game on this page: loads the player (WebAssembly) and the game's pak beside it,
// then hands the pak to the player, which draws into <canvas id="umbara"> with WebGPU.

import init, { start } from "./umbara_player.js";
import { setMemory } from "./wasi.js";

const loading = document.getElementById("umbara-loading");

function fail(message) {
  const el = document.getElementById("umbara-error");
  el.textContent = message;
  el.style.display = "block";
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
}

main().catch((e) => fail(String(e)));
