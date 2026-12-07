# Scripting

Games get their behaviour from scripts written in **Luau**, a fast, sandboxed language derived
from Lua 5.1 with gradual typing and a native `vector` type. A script is a class: attach it
to entities and each one gets its own instance, with its own field values.

On desktop, scripts are compiled to machine code as they load (Luau's native code
generation): arithmetic and loops run several times faster than interpreted (a numeric loop,
about nine times), with the same results. In the browser they're interpreted, and so are they
in the editor's Play mode while the [debugger](debugging.md) is on.

| Page | What it covers |
|---|---|
| [Game scripts](game-script.md) | A script's shape, its fields, the lifecycle functions, coroutines. |
| [Visual scripting](visual-scripting.md) | Scripts made of nodes and links, compiled to Luau; converting a script into one. |
| [Entity and Transform](entity-and-transform.md) | `self.entity`, `self.transform`: names, tags, layers, the hierarchy, moving and turning. |
| [Components](components.md) | Reading and changing built-in components (lights, cameras, mesh renderers…) and other scripts. |
| [Scene](scene.md) | Finding, spawning, instantiating and destroying entities; loading scenes. |
| [Maths](maths.md) | Springs, angles, projections, colours, random numbers, planes and boxes. |
| [Time](time.md) | Frame time, game time, time scale, the fixed step. |
| [Input](input.md) | Actions, bindings and rebinding, keys, mouse and gamepads, local multiplayer; the screen and cameras (rays under the pointer). |
| [Physics](physics.md) | Rays, shape casts and overlaps; rigid bodies; the character controller; collisions and triggers. |
| [Navigation](navigation.md) | Sending Nav Agents somewhere; paths, the nearest walkable point, clear ways and random points on the navmesh. |
| [Terrain](terrain.md) | The ground's height, slope and layers anywhere; raising, flattening and painting it while playing. |
| [Animation](animation.md) | Playing, pausing and scrubbing an entity's animation. |
| [Particles](../concepts/particles.md#from-scripts) | Playing, stopping and emitting an entity's particle system. |
| [Audio](audio.md) | Playing, stopping and pausing Audio Sources; one-shot sounds; synths' parameters and events; the game's volume. |
| [Saving](save.md) | Keeping progress between sessions: `Save`, its values and slots, where they're written. |
| [Meshes and textures](meshes-and-textures.md) | Making meshes and textures from code while the game runs. |
| [Network](network.md) | HTTP requests; TCP, UDP and WebSocket connections; WebRTC between browsers. |
| [The web page](page.md) | Messages between a web build and the page around it: its address, sending, hearing, asking. |
| [Data files](data.md) | Reading JSON, CSV and text files from the project: levels, dialogue, tables of stats. |
| [Application and screen](application.md) | Quitting, the platform and language, the frame rate, full screen and resolutions, focus and pause. |
| [Graphics](graphics.md) | Changing the graphics settings at run time (an options menu), and the scene's lighting (sky, ambient light, fog). |
| [Layers, Log and helpers](layers-and-log.md) | Layer masks, logging, debug lines, `wait`, colours. |
| [Debugging](debugging.md) | Breakpoints, stepping, variables and expressions from Visual Studio Code, in Play mode or a built game. |
| [WebAssembly modules](webassembly.md) | Scripts in other languages (Rust, C, Zig…) compiled to WebAssembly: their lifecycle and what they can call. |

## Your first script

In the Project panel, **Create > Luau Script**. A new script looks like this:

```lua
--!strict
local Rotator = GameScript()

-- Fields like this one show in the Inspector, where each entity can set its own.
Rotator.speed = 45.0

function Rotator:start()
    print("Rotating " .. self.entity.name)
end

function Rotator:update(dt: number)
    self.transform:rotate(vector.create(0, self.speed * dt, 0))
end

return Rotator
```

- `GameScript()` makes the class; the file **returns** it.
- `Rotator.speed = 45.0` declares a **field**: its value is the default, and the Inspector lets
  each entity change it.
- Functions named after the [lifecycle](game-script.md#the-lifecycle) (`start`, `update`…) are
  called by the engine. Inside them, `self` is the instance: `self.speed`, `self.entity`,
  `self.transform`.

Attach it by dragging it onto an entity (in the Hierarchy or the Inspector), or **Add
Component > Script**. Press **Play**.

## Types and editors

`--!strict` at the top turns on Luau's type checking. **Assets > Open Script Project** writes
the engine's type definitions into `Library/Types/` and a configuration for luau-lsp, so an
external editor (VS Code with the Luau extension) autocompletes the API and reports type
errors as you type.

## Vectors

Positions, directions, rotations (Euler angles in degrees) and colours are Luau's native
`vector`, with `x`, `y` and `z`:

```lua
local up = vector.create(0, 1, 0)
local p = self.transform.position + up * 2
local d = vector.magnitude(p)            -- length
local n = vector.normalize(p)            -- unit length
local dot = vector.dot(n, up)
local c = vector.cross(n, up)
```

## Errors

A script that errors stops (its other functions aren't called again) and the error, with the
file and line, goes to the Console. The rest of the game keeps running. A script that runs
too long in one call (an endless loop) is stopped the same way.
