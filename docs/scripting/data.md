# Data files

`Data` reads `.json`, `.csv` and `.txt` files from the project's assets: levels, dialogue,
tables of stats, anything a game would rather keep out of its scripts.

```lua
--!strict
local Spawner = GameScript()
Spawner.enemies = DataFile()                   -- pick enemies.csv in the Inspector

function Spawner:start()
    local level = Data.json("Levels/one.json") -- a path under Assets/
    print(`{level.name}: {#level.waves} waves`)
    for _, enemy in Data.csv(self.enemies, true) do
        print(enemy.name, enemy.hp + 10)       -- numbers are numbers
    end
end

return Spawner
```

A file is named by a `DataFile()` field or by its path under `Assets/` (`"Levels/one.json"`;
`"Assets/Levels/one.json"` works too). Builds carry the files fields point at and those whose
path a script spells out; a path put together at run time (`"Levels/" .. n .. ".json"`) isn't
found by the build, so point a field at such files, or name each one somewhere in a script.

| Function | What it does |
|---|---|
| `Data.json(file)` | The file's JSON as Luau values: objects and arrays become tables (arrays from 1), `null` becomes `nil`. A missing file or bad JSON is an error naming the file and line. |
| `Data.csv(file, header?)` | The file's rows, each a list of its fields. With `header` (`true`), records keyed by the first row's names instead. Fields that read as numbers are numbers; the rest are strings. Commas, quotes (`""`) and line breaks can be inside double quotes. |
| `Data.text(file)` | The file's text, or `nil` if there's no such file. |
| `Data.parse_json(text)` | Text (a saved string, a web reply) read as JSON. |
| `Data.to_json(value, pretty?)` | A value as JSON text: tables with keys 1, 2, 3… (and empty ones) as arrays, those with string keys as objects, vectors as `[x, y, z]`. `pretty` breaks it into indented lines. |
| `Data.parse_csv(text, header?)` | Text read as CSV, as `Data.csv` does. |

Files are read once, when the game starts: changing one while playing in the editor takes
effect the next time you press Play.
