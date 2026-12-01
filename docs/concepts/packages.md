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

**Export…** asks where to write it (`<Name> <Version>.umbarapkg`). The author is
remembered for next time.

## Importing

**Assets > Import Package…** (or right-click in the Project panel > Import Package…, or the
PKG Manager's **Import**) asks for a `.umbarapkg` and shows it: its icon, name, version, author
and description, and what each of its files will do:

| Status | What happens |
|---|---|
| New | Not in the project: added. |
| Same | Already there, the same: nothing to do. |
| Replaces | There, different: replaced. When the same asset (its GUID) was moved in the project, it's replaced where it is now. |
| Conflict | Another asset has its path: left alone. |

Untick the files you don't want. If the same package was imported before, the window says
whether this is an update (a newer version), the same one or an older one. **Import** writes
the files, and the PKG Manager tab opens on the package.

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
