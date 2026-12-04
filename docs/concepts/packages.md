# Packages

A **package** (`.umbarapkg`) carries assets from one project to another: a set of models, a
character with its materials and scripts, a tool. It has a **name**, an **author**, a
**description**, a **version** and an **icon**, shown before it's imported and kept by the
projects it's imported into.

A package is a zip archive: its files as they were under `Assets/`, each with its `.meta`, so
their GUIDs travel with them and what refers to them keeps working in the other project.

## Exporting

Right-click a file or a folder in the Project panel > **Export Package…** (or **Assets >
Export Package…**, or the PKG Manager's **Export**, for what's selected). Several files and
folders can go in one package: Ctrl-click adds one to the selection (or takes it out),
Shift-click takes the files from the last one clicked, a box dragged from the space between
them takes what it touches, and Ctrl+A every file in the folder; right-click one of them >
**Export Package (N selected)…**. The window lists the files it will hold:

- The ones picked (a folder: everything in it), and, with **With what they use**, what they
  refer to (a prefab's materials, their textures and shaders, its meshes and scripts),
  greyed. The **×** beside a picked one leaves it out.
- **Name**, **Author**, **Version** (`1.0.0` to start with) and **Description**.
- **Icon…**: a picture for it (PNG, JPEG, WebP…), made 256 pixels at most a side, its shape
  kept, and stored as PNG.
- **With the project's settings**, for a whole game: its tags, layer names, input actions,
  graphics and physics settings and Build Settings (but the platform and output folder) go
  with it, for the project it's imported into to take (see below).

**Export…** asks where to write it (`<Name> <Version>.umbarapkg`). The author is
remembered for next time. The package also notes the Umbara version it was made with.

## Importing

**Assets > Import Package…** (or right-click in the Project panel > Import Package…, or the
PKG Manager's **Import**) asks for a `.umbarapkg` and shows it: its icon, name, version, author
and description, and what each of its files will do:

| Status | What happens |
|---|---|
| New | Not in the project: added. |
| Same | Already there, the same: nothing to do. |
| Replaces | There, different: replaced. When the same asset (its GUID) was moved in the project, it's replaced where it is now. |
| Conflict | Another asset has its path: left alone, unless ticked: then replaced, and what used the other asset (the project's scenes, materials, settings) uses this one. |

Untick the files you don't want. A package with the project's settings shows a **Project
settings** row too: ticked, its tags are added, its layer names fill the project's unnamed
layers (a layer named otherwise here is kept, and the console says so), its input actions and
graphics and physics settings are used, and its Scenes In Build added (a project with none
takes its whole Build Settings).

**A whole game in a new project.** A project that still holds only what a new one starts with
(its Main scene, the Rotator script and its settings assets) and no packages takes a game's
package whole: its conflicts (the game's own Main scene and settings, at the same paths) and
its project settings start ticked, so the game replaces them and plays as it was made. The
open scene, written over, opens again as the package has it. In a project under way they
start unticked. If the same package was imported before, the window says
whether this is an update (a newer version), the same one or an older one. It also shows the
Umbara version the package was made with: a newer one than yours gets a yellow warning, since
its assets may use what your version can't read yet (update Umbara before importing it). The
PKG Manager shows the same for the packages imported. **Import** writes
the files, and the PKG Manager tab opens on the package.

A `.umbarapkg` also opens this window when you double-click it in the Project panel, or open
the editor with it (`umbara Thing.umbarapkg`). On Windows the installer makes `.umbarapkg`
files open in Umbara and gives them the package icon (its "Open Umbara packages" task, on by
default), so a double-click in Explorer works too. With no project open yet, the window waits:
the home screen asks you to open or create the project to import it into. Linux and macOS
don't have the file association yet.

## The PKG Manager

**Window > PKG Manager** opens the tab beside Game. Its toolbar's **Import** and **Export**
do as Assets > Import Package… and Export Package… (Export takes what's selected in the
Project panel). It lists the packages imported into the
project, each with its icon, name and version; the one picked shows its author,
description, when it was imported and its files (a click shows one in the Project panel; the
ones no longer in the project are struck through).

- **Forget** takes it off the list; its files stay.
- **Remove…** moves its files (those still in the project) to the system's trash, and takes
  it off the list. Whatever uses them loses them.

The list is kept in the project's `Packages/` folder (beside `Assets/`): a folder for each
package, with its `package.toml` (what it is, when it was imported, where its files went) and
its icon. Keep it under version control with `Assets/`, so everyone working on the project
sees the same list.

## From the command line

`umbara-cli package export`, `package import` and `package list` do the same without the
editor; see [the command line](../command-line.md#package).
