# Version control

An Umbara project is a folder of text files, made to live in Git (or another version control
system) and to be worked on by several people at once.

## What to commit

Commit `umbara.toml`, `.gitignore`, `.gitattributes`, `AGENTS.md` and everything in
`Assets/`, **the `.meta` files included**: they hold each asset's GUID, which scenes, prefabs
and materials point at. A file committed without its `.meta` gets a new GUID on other machines, and what
pointed at it there finds nothing.

New projects come with a `.gitignore` that leaves out what each machine makes for itself:
`Library/` (caches, script types, the editor's saves), `Builds/` and `Screenshots/`.

They also come with an `AGENTS.md`, for coding agents working on the project: its layout,
the rules about `.meta` files, where the scripting API is declared, the docs of the version
that made it, and how to check their work with `umbara-cli` (`check`, `run`, `shot`). It's
the project's own from then on: add your game's rules to it.

## Merging scenes and prefabs

Scenes (`.uscene`) and prefabs (`.uprefab`) are RON text, written the same way every time:
entities in hierarchy order, components in a fixed order, fields by name, defaults left out.
A small change makes a small diff.

Two people changing the same scene on two branches is still common, and a line-by-line merge
of the text can break it. Umbara merges them **entity by entity, component by component and
field by field** instead:

- What only one side changed takes that side's change: one person moves the camera while
  the other changes the light, and both changes are kept, even in the same component (one
  moves an entity, the other scales it).
- Entities and components added or deleted on one side are added or deleted.
- Entities keep the order, and so the place among their siblings, of the side that changed
  it.
- Every entity has an **id** of its own, random, so entities added on two branches never
  take the same one.

What both sides changed differently (the same field set to two values, an entity deleted on
one side and changed on the other) is a **conflict**: the merge keeps **your** side for it,
lists each one in Git's output, and Git marks the file as conflicted. Open the scene, check
what's listed, change what should be theirs, save, and `git add` it.

```
umbara merge: Assets/Scenes/Main.uscene: conflict in Camera #2911… › Transform › position: ours [0.0,1.0,5.0], theirs [2.0,1.0,5.0]: ours is kept
```

An entity whose parent was deleted on the other side, or two entities moved under each other,
end up at the top of the hierarchy, also reported.

### Setting it up

**Assets > Set Up Git Merging** does it for the project's repository:

1. it adds to `.gitattributes` the lines that send scenes and prefabs through Umbara's merge
   (new projects already have them):

   ```
   *.uscene merge=umbara
   *.uprefab merge=umbara
   ```

2. it registers this editor as the `umbara` merge driver in the repository's own Git config
   (`.git/config`, not committed: each person runs it once per clone):

   ```
   git config merge.umbara.driver '"<path to umbara>" merge %O %A %B %P'
   ```

Without the driver registered, Git merges these files as text, as before. Run it again if
the editor moves.

The driver can be run by hand too: `umbara merge <common> <ours> <theirs>` writes the merge
over `<ours>` and exits with 0 (merged), 1 (merged, with conflicts) or 2 (a file couldn't be
read: `<ours>` is left as it was).

## `.meta` problems

When the editor looks at `Assets/` (on opening the project, on **Assets > Refresh** or when
it regains the focus) it fixes what version control often leaves behind and says so in the
Console, as warnings:

- **A `.meta` without its file** (the file was deleted, or the `.meta` was committed without
  it) is removed.
- **Two files with the same GUID** (a file copied with its `.meta`, or a merge that kept two
  copies): the second gets a new GUID; what pointed at the GUID keeps pointing at the first.
