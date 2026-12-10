# {name}

A game made with [Umbara](https://github.com/umbara-engine/Umbara) {version}.
Engine docs: https://github.com/umbara-engine/Umbara/tree/v{version}/docs
(the scripting API in `docs/scripting/`, the concepts in `docs/concepts/`, `umbara-cli` in
`docs/command-line.md`).

## Layout

- `umbara.toml`: the project's settings (build, input system, tags and layers).
- `Assets/`: everything the game is made of: scenes (`.uscene`), prefabs (`.uprefab`),
  materials (`.umat`), Luau scripts (`.luau`), models, textures, audio and settings.
- `Library/`: caches, script types and the editor's state, made on each machine. Never edit
  or commit it.
- `Builds/`, `Screenshots/`: output, not committed.

## Rules

- Every asset has a `.meta` file beside it holding its GUID, which scenes, prefabs and
  materials refer to it by. Never delete or rewrite a `.meta`, and move or rename an asset
  together with its `.meta`. A new file gets its `.meta` the next time the editor or any
  `umbara-cli` command reads the project (`umbara-cli check .`).
- Scenes and prefabs are RON text. Prefer `umbara-cli` to change them (below); if you edit one
  by hand, keep its entities' ids and run `umbara-cli check .` afterwards.
- Text assets use LF line ends.

## Scripts

Luau, in `Assets/Scripts/`. A script is a class attached to entities. The engine's API is
declared in `Library/Types/umbara.d.luau` (written when the project is opened in the editor or
checked with `umbara-cli check`): read it and `docs/scripting/` rather than guessing names.

## Checking your work

`umbara-cli` is next to the editor's executable; `umbara-cli help` lists every command.

```sh
umbara-cli check .                    # assets, references and scripts: 0 errors
umbara-cli run . Main --seconds 3     # plays a scene without a window, printing its log
umbara-cli shot . Main -o shot.png    # a frame of it, to look at
umbara-cli dump . Main                # its entities and their components
```

Scenes are changed with `spawn`, `set`, `place`, `prefab`, `scene`, `terrain` and `batch`, and
the game is built with `umbara-cli build . --platform windows|linux|macos|web`.

## The editor

When the user has the project open in the editor with AI agents let in (Edit > Preferences >
External Tools > AI Agents; see `docs/ai-agents.md`), its MCP server's tools see what's open
there: the selection, the game playing, the console and the profiler. Change a scene the editor
has open with its `edit` tool (undoable, left unsaved for the user), not with `umbara-cli`,
which writes the file the editor would save over.
