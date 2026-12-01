# WebAssembly modules

Besides Luau, an entity's scripts can be **WebAssembly modules** (`.wasm` files): code
written in any language that compiles to WebAssembly (Rust, C, C++, Zig, AssemblyScript…).
Put the `.wasm` file in `Assets/`. Then drag it onto an entity, or choose it in a Script slot
(**Add Component** lists modules beside Luau scripts). Each entity gets its own instance with
its own memory.

Modules are **interpreted**: the same everywhere, on desktops, phones and in the browser.
They're **sandboxed**: they only reach the game through the functions they import from the
engine (below). They're slower than Luau compiled to machine code. Their strength is reusing
code and libraries from other languages, or writing the game's logic in one you prefer.

## The lifecycle

The engine calls these functions if the module exports them, as it does a Luau script's (see
[the lifecycle](game-script.md#the-lifecycle)). Each runs after the frame's Luau scripts:

| Export | When |
|---|---|
| `start()` | Once, before its first update. |
| `physics_update(dt: f32)` | Every fixed step (`dt`: the step's length, in seconds). |
| `update(dt: f32)` | Every frame. |
| `on_destroy()` | When its entity is destroyed. |

A call that never ends (an endless loop) is stopped after about a billion instructions, with
an error in the console. A call that fails (a trap: out of bounds, unreachable…) does the same.
The module stops there, and the rest of the game goes on. A module whose file changes while
the game plays in the editor is loaded again, and its instances start over.

## What modules import

Modules import the engine's functions from `umbara`. Strings are a pointer and a length
(UTF-8) into the module's memory, which it exports as `memory`. Results are written at a
pointer the module passes (`out`); a pointer of 0 asks for nothing to be written. Entities are
64-bit handles, and **0 is the module's own entity**.

| Function | What it does |
|---|---|
| `log(level: i32, text: *u8, len: i32)` | Writes to the console: 0 info, 1 warning, 2 error. |
| `entity() -> i64` | The module's own entity. |
| `find(name: *u8, len: i32) -> i64` | An entity by name (0: none). |
| `parent(e: i64) -> i64` | An entity's parent (0: none). |
| `time() -> f64` | Seconds of game time since it started. |
| `frame() -> i64` | The frame's number. |
| `get_active(e) -> i32`, `set_active(e, on: i32) -> i32` | Whether an entity is on; switching it on or off. |
| `get_vec3(e, what: i32, out: *f32) -> i32` | Writes three numbers: `what` 0 its position, 1 its rotation (Euler angles, degrees), 2 its scale (all local), 3 its position in the world. 1 when written. |
| `set_vec3(e, what: i32, x: f32, y: f32, z: f32) -> i32` | Sets the position (0), the rotation (1) or the scale (2). |
| `get_value(e, property: *u8, len: i32, out: *f32) -> i32` | A component's property, named as animation tracks name them (`Light.intensity`, `Mesh Renderer.color`, `Camera.field_of_view`): writes its numbers (1 for a number or a bool, 3 for a vector or a colour) and returns how many (0: none). |
| `set_value(e, property: *u8, len: i32, x: f32, y: f32, z: f32) -> i32` | Sets one (a number takes `x`; a bool, `x` not 0). |
| `key(name: *u8, len: i32, phase: i32) -> i32` | A key or mouse button (`space`, `w`, `mouse0`…): 1 while `phase` 0 held, 1 pressed this frame, 2 released this frame. |
| `action(name: *u8, len: i32, out: *f32) -> i32` | An input action (player 1): its value (x, y) at `out`; returns 1 held, plus 2 pressed this frame, plus 4 released this frame. |
| `mouse(out: *f32) -> i32` | The pointer: where it is and how far it moved (x, y, dx, dy, in points). |
| `destroy(e: i64) -> i32` | Destroys an entity (and what's under it) at the frame's end. |

A module importing anything else from `umbara` doesn't load. The Inspector, `umbara-cli check`
and builds say which function it was.

## In Rust

A module that turns its entity about Y, faster while Space is held:

```rust
#![no_std]

#[link(wasm_import_module = "umbara")]
unsafe extern "C" {
    fn log(level: i32, text: *const u8, len: usize);
    fn get_vec3(entity: i64, what: i32, out: *mut f32) -> i32;
    fn set_vec3(entity: i64, what: i32, x: f32, y: f32, z: f32) -> i32;
    fn key(name: *const u8, len: usize, phase: i32) -> i32;
}

const ME: i64 = 0; // the module's own entity
const ROTATION: i32 = 1;

fn say(text: &str) {
    unsafe { log(0, text.as_ptr(), text.len()) }
}

#[unsafe(no_mangle)]
pub extern "C" fn start() {
    say("Spinner started");
}

#[unsafe(no_mangle)]
pub extern "C" fn update(dt: f32) {
    let fast = unsafe { key("space".as_ptr(), 5, 0) } != 0;
    let speed = if fast { 360.0 } else { 90.0 };
    let mut r = [0.0f32; 3];
    unsafe {
        get_vec3(ME, ROTATION, r.as_mut_ptr());
        set_vec3(ME, ROTATION, r[0], r[1] + speed * dt, r[2]);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}
```

Compile it for `wasm32-unknown-unknown` (`rustup target add wasm32-unknown-unknown` once):

```sh
rustc --target wasm32-unknown-unknown -O --crate-type cdylib spinner.rs -o Spinner.wasm
```

In a Cargo project, use `crate-type = ["cdylib"]` and `cargo build --release --target
wasm32-unknown-unknown`. Without the standard library (`#![no_std]`) a module like this one is
under a kilobyte. With it, it works too, only bigger.

## In C

```c
__attribute__((import_module("umbara"), import_name("log")))
void umbara_log(int level, const char *text, int len);

__attribute__((export_name("start")))
void start(void) { umbara_log(0, "hello", 5); }
```

```sh
clang --target=wasm32 -O2 -nostdlib -Wl,--no-entry -o Hello.wasm hello.c
```
