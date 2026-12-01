# Overview

Umbara is a game engine with an editor. You build a game's world in the editor, give it
behaviour with scripts written in Luau, and export it as a standalone game for Windows, Linux
or macOS.

## The pieces

- **The editor** (`umbara`) is where you work: the *Scene* view to build the world, the
  *Game* view to see it through the game's cameras, the *Hierarchy* with the scene's
  entities, the *Inspector* with what the selection is made of, the *Project* panel with
  the project's files and the *Console* with messages from the editor and from scripts.
  **Quick Open** (Ctrl+K) finds any asset, entity or command by a few of its letters
  ("plmat" for `PlayerMaterial.umat`); the **Command Palette** (Ctrl+Shift+K) keeps to
  commands. Enter opens a scene, prefab or script, shows other assets in the Project panel,
  selects an entity or runs a command.
- **The player** is the program a built game runs in. It opens the game's *pak* (one file
  with everything the game needs), loads its first scene and runs it. The editor's Game view
  and the player draw with the same code, so a game looks the same in both.
- **Scripts** are Luau files (`.luau`) attached to entities. Each one is a small class: its
  fields show in the Inspector, and the engine calls its functions (`start`, `update`,
  `on_collision_enter`…) as the game runs. See [Scripting](../scripting/README.md).

## Play mode

**Play** (Ctrl+P) runs the open scene in the editor: scripts start, physics steps, the
Game view shows what the cameras see. Changes made while playing are thrown away on
**Stop**, so you can experiment freely; the scene goes back to how it was before Play.
While playing, the Inspector shows what the game has: components as the scripts and physics
leave them, and each script's fields as the script has them (a count it raises, an entity it
found). A field edited there goes to the script, which reads it from its next `update` on, as
a component edited there goes to the game. What you edit while playing can be undone and redone (Ctrl+Z, Ctrl+Y) while playing: what
the game itself does (bodies falling, scripts moving things) isn't an edit. Stop brings back
the undo history from before Play. **Pause** freezes the game and **Step** runs one frame at
a time.

The Game view's toolbar has, on the left, the **Volume** (the game's sound in the editor,
on top of what the game sets) and **Screenshot**: a picture of the Game view at 0.5 to 4
times its resolution, saved as a PNG.

## The frame

Every frame, in this order:

1. **Input** is read (keys, mouse, gamepads) and turned into actions.
2. **Scripts**: new ones get `init` and `start`; input callbacks run.
3. **Fixed steps**: as many as the time that passed needs (50 a second by default). In each,
   scripts' `physics_update` runs, then physics moves the world and reports what touched what
   (`on_collision_*`, `on_trigger_*`).
4. **Update**: scripts' `update`, then their coroutines, then `post_update`.
5. **Drawing**: each enabled camera draws what it sees.

Physics runs at a fixed rate so it behaves the same whatever the frame rate; between steps,
moving bodies are drawn where they would be at that moment (interpolation), so motion stays
smooth on screens faster than the physics rate.

## The Profiler

The **Profiler** tab (*Window > Profiler* opens it in the bottom panel, after the Console)
shows where each frame's time goes, while it's shown:

- At the top, the last 300 frames side by side, each bar as tall as the frame took and
  coloured by where its time went, with lines at 60 and 30 frames a second. Hover a bar for
  its time; click it to look at that frame (recording pauses; **Latest** goes back).
- **CPU**: the engine's parts, nested: the game (`init` and `start`, `physics_update`,
  physics, `update`, particles, animation, `post_update`), the Scene and Game views (building
  the frame and sending it to the GPU), and *Waiting (Frame Rate Limit)*, the time the editor
  sleeps to keep to its limit. The editor's own panels show as *Editor: Hierarchy*,
  *Editor: Inspector* and *Editor: Bottom Panel*; *Editor & Other* is the rest (the menus,
  drawing its window).
- **GPU**, for the Scene and the Game view: each pass (shadows, prepass, ambient occlusion,
  opaque objects, reflections, sky, transparent objects, temporal resolve, depth of field
  and motion blur, the project's effects, post-processing) and how long it took. *Idle* is
  the GPU waiting for the CPU between views. GPU times need a GPU that can time its work,
  and come a frame or two late.

**Pause** keeps the frames recorded to look at; **Clear** forgets them. Times in the editor
include its own work: for a game's real speed, profile a build or compare frame times
rather than the editor's frames a second.
