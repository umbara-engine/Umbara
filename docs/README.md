# Umbara documentation

The documentation comes in two parts, each a folder of Markdown pages. The editor shows them
as a website (**Help > Documentation**):

- **[Concepts](concepts/README.md)**: how the engine works and what its parts are for:
  projects and assets, scenes and entities, rendering, materials, lighting, cameras,
  post-processing, physics, audio, the game's UI and animation. Read these to understand what the editor shows you.
- **[Scripting](scripting/README.md)**: the reference of the Luau API games are written
  with, one page per area, each entry with an example.
- **[The command line](command-line.md)**: `umbara-cli`, for checking a project, looking
  into its scenes, running them without a window and capturing them (for build servers,
  scripts and AI agents).
- **[AI agents in the editor](ai-agents.md)**: the editor's MCP server, which lets Claude
  Code and other agents see and change what you have open, live and undoably.

## Conventions

- Distances are in meters, masses in kilograms, angles in degrees (in the editor and in
  scripts) and time in seconds.
- **Y is up.** An entity looks along its **-Z** axis (its *forward*); +X is its right.
- Colours in the editor are sRGB, as colour pickers give them; the renderer works in linear
  light internally.
