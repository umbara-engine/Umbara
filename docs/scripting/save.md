# Saving

`Save` keeps values between sessions: progress, unlocked levels, options. Values are stored
by key in a **slot**, one file per slot, so a game can offer several saved games.

```lua
--!strict
local Progress = GameScript()

function Progress:start()
    local coins = Save.get("coins", 0)         -- 0 the first time
    print(`You have {coins} coins`)
end

function Progress:collect(amount: number)
    Save.set("coins", Save.get("coins", 0) + amount)
end

function Progress:checkpoint(level: string)
    Save.set("checkpoint", { level = level, position = self.transform.position })
    Save.write()                               -- on disk now
end

return Progress
```

| Function | What it does |
|---|---|
| `Save.get(key, default?)` | The value saved as `key`, or `default` (`nil` if not given). |
| `Save.set(key, value)` | Saves `value` as `key`; `nil` deletes it. |
| `Save.has(key)` | Whether `key` has a value. |
| `Save.delete(key)` | Deletes `key`; `true` if it had a value. |
| `Save.keys()` | The slot's keys, in name order. |
| `Save.clear()` | Deletes every key in the slot. |
| `Save.write()` | Writes the slot's changes to disk. |
| `Save.slot` | The current slot (`"save"` at first). Setting it writes the current slot's changes and switches to the other one. |
| `Save.slots()` | The slots there are, in name order. |
| `Save.delete_slot(name)` | Deletes a slot's file (the current one is emptied). |

## Values

A saved value is a `boolean`, a `number`, a `string`, a `vector`, or a plain table of them:
a list (`{ "sword", "shield" }`) or a record with string keys
(`{ level = "Cave", hp = 80 }`), nested as deep as needed. Entities, assets, functions and
tables with a metatable can't be saved: save what identifies them (a name, an id) instead.
Saving anything else is an error. `get` returns a copy: changing a table it returned doesn't
change the save until it's set again.

## When it's written

Changes are kept in memory and written:

- by `Save.write()`;
- when `Save.slot` switches to another slot;
- when the game stops (the player quits, or Stop in the editor);
- in a browser, also every few seconds and when the page is hidden (a page can be closed
  without warning).

Loading another scene keeps the saves as they are. Call `Save.write()` at checkpoints, so a
crash doesn't lose progress. A file is written through a temporary one, so a crash while
writing leaves the previous save whole.

## Where

Each slot is `<slot>.usave`, a readable RON file:

- **Editor**: the project's `Library/Saves/` folder (outside version control). Delete it to
  start from scratch.
- **Built game**: a `Saves` folder in the player's settings folder (Windows
  `%APPDATA%\<Game>\Saves`, macOS `~/Library/Application Support/<Game>/Saves`, Linux
  `~/.config/<Game>/Saves`).
- **In a browser**: the browser's storage for the game's site (`localStorage`), one entry per
  slot named `umbara/<Game>/<slot>`. Clearing the site's data deletes them.

Slot names are letters, digits, spaces, `-` and `_`. A slot file that can't be read is renamed
to `<slot>.usave.corrupt` and the game starts that slot empty, with a warning in the log.
