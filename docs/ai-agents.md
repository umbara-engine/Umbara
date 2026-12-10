# AI agents in the editor

The editor can let an AI agent (Claude Code, or any other [MCP](https://modelcontextprotocol.io)
client) work with it while you do: see what you have selected, play, pause and step the game,
run Luau in it, read the console and the profiler, take screenshots of the Scene and Game
views, and change the open scene, each change one action in the editor's history that
**Ctrl+Z** undoes.

It complements [`umbara-cli`](command-line.md), which works on a project's files without the
editor (checking it, running scenes without a window, building): the editor's server sees what
only the editor has, the scene as you're editing it, your selection, the game you're playing,
the profiler at the moment of a stutter. And while the editor has a scene open, changing that
scene through the editor rather than with `umbara-cli` keeps your unsaved changes: the command
line writes the scene's file, which the editor would then save over (or you'd lose what you
hadn't saved).

## Turning it on

It's off unless you turn it on: **Edit > Preferences > External Tools > AI Agents > Let AI
agents connect to the editor**. The editor then listens on `http://127.0.0.1:21120/mcp` (the
port can be changed there), on this computer only.

A client needs the editor's **token**, made anew each time the editor starts: **Copy Token**
copies it, **New Token** makes another (and lets go of the agents connected with the old one).
Requests without it are refused, and so are requests from web pages.

## Connecting Claude Code

**Copy the Claude Code Command** (in the same place) copies the command that connects it, with
the port and the token filled in. Run it in a terminal, in your project's folder:

```sh
claude mcp add --transport http umbara http://127.0.0.1:21120/mcp --header "Authorization: Bearer <token>"
```

Then, in Claude Code, `/mcp` shows `umbara` connected, with its tools. Ask it things like
"what have I selected?", "play the game for a bit and tell me what the console says", or
"put a lamp over the selected entity".

The token changes when the editor starts again: remove the old server and add it with the
new token (`claude mcp remove umbara`, then the copied command again). To skip that, keep the
token in an environment variable, which Claude Code reads in a project's `.mcp.json`:

```json
{
  "mcpServers": {
    "umbara": {
      "type": "http",
      "url": "http://127.0.0.1:21120/mcp",
      "headers": { "Authorization": "Bearer ${UMBARA_EDITOR_TOKEN}" }
    }
  }
}
```

and set `UMBARA_EDITOR_TOKEN` to the copied token before starting Claude Code.

Other MCP clients connect the same way: the Streamable HTTP transport, at that address, with
the `Authorization: Bearer <token>` header.

## The tools

| Tool | What it does |
|---|---|
| `editor_state` | The project and the open scene (its file, whether it has unsaved changes), the selected entities (name, id and `Parent/Child` path), whether the game is playing or paused, the last undoable actions and the console's last lines (`console_lines`, 20 by default). |
| `play` | The play bar's buttons: `action` is `play` (or resume), `pause`, `step` (one frame, then paused; from the editor, the game starts paused) or `stop`. It answers once the game has run its frame, with what the console said. |
| `eval_luau` | Runs Luau (`code`) in the game while it plays or is paused, with the [scripting API](scripting/README.md) as scripts have it: `Scene.find("Player").transform.position`. It answers with what the code returns (as text) or its error, and what it printed. What it changes is the game's, gone on Stop. |
| `profiler` | The slowest frames (`frames`, 5 by default) of the current Play session, or of the last one after Stop: each frame's time, its named scopes (scripts, physics, animation, building and drawing the frame…, as `umbara-cli bench --profile` names them) and the GPU's time for the Scene and Game views, and the last frames averaged. Frames are recorded while the server is on and the game runs. |
| `edit` | Changes the open scene with `lines` as [`umbara-cli batch`](command-line.md#changing-scenes) reads them (`place`, `spawn`, `set`, `scene`), without their project and scene. They're all one action in the history, named "Agente: " and `label` (or the line), that Ctrl+Z undoes; if one fails, nothing changes. The scene isn't saved: it shows unsaved changes, for you to save. Not while the game plays. |
| `screenshot` | A PNG of the Scene view (from the editor's camera, without its icons and handles) or of the Game view (`view`: `scene` or `game`; without it, the Game view while playing). As large as the view is on screen, or `width` by `height`. |

An `edit`, for instance:

```text
# a lamp over the crate, and the crate turned
spawn Lamp --parent Crate --at 0,2,0 --component 'Light((kind: Point, intensity: 4))'
set Crate --rotation 0,45,0
place Models/Barrel.glb --at 3,0,1 --name "Barrel 2"
```

## Good to know

- Calls run on the editor's thread between frames, as if you'd clicked: while a dialog waits
  for you (a file picker, Save changes?), they wait too, for up to two minutes.
- The token is new each time the editor starts and lives only in its memory. Anyone who can
  run programs as you on this computer can read the editor's memory anyway; anyone else can't
  reach the server.
- Changes made through `edit` are yours to keep or undo: they're in **Edit > History** with
  the rest, and the scene is saved only when you save it.
