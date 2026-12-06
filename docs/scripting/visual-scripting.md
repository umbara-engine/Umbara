# Visual scripting

A **visual script** (`.uscriptgraph`) is a game script made of nodes joined by links instead
of written. It's a script like any other: it goes on entities the same way, its fields show
in the Inspector, and it can do anything a Luau script can: there's a node for every
function, property and event of the engine's API. Underneath, the graph is compiled to Luau
as the game reads it, so it runs at the same speed, and builds, hot reload and errors work as
they do for scripts.

Make one with **Create > Visual Script** in the Project panel, or turn a script you already
have into one with **Convert to Visual Script** (right-click a `.luau` file). Double-click it
to open it.

## The window

On the left, the script's **fields** (a name, a type and a default each, as a script's
`Class.field = default`), the code it keeps **before and after** them (for what has no node:
`require`s, helper functions), whether it **compiles**, and the selected node's settings and
note. **Show the Luau it makes** shows what runs.

On the canvas, two kinds of links:

- **Flow** (white, with triangular pins): what happens next. It starts at an **event**
  (*Event update*, *Event on_collision_enter*…, one per lifecycle function) or at one of the
  script's own **functions**, and goes through the nodes that do something: set a value, call
  a function that changes the game, branch, loop.
- **Values** (coloured by type: green numbers, pink text, red booleans, yellow vectors, blue
  entities): what a node needs. Nodes that only work a value out (an addition, a getter,
  `Physics.raycast`, `vector.magnitude`) have no flow pins: they're worked out where their
  value is used.

An input with nothing linked takes a value written in it, as Luau writes it: `5`, `"Player"`,
`vector.create(0, 1, 0)`. An optional input left empty is `nil`.

| To | Do |
|---|---|
| Add a node | Right-click the canvas, or press Space over it, and type to search: `raycast`, `Physics`, `set position`. Enter adds the first found. The script's fields (*Get self.speed*, *Set self.speed*) and functions are at the top. |
| Link | Drag from an output to an input; a flow output to a node's flow input. A link that can't be made (a number into a boolean, values in a circle) says why under the status. |
| Add a node already linked | Drop a link on the empty canvas: the search offers only the nodes it can go into, and links the one picked. |
| Unlink | Drag a linked input away (to drop it somewhere else, or nowhere); Alt-click a pin to cut every link on it. |
| Move, select, delete | Drag a node's title; click it; Delete. |
| See everything | F frames all the nodes. Scroll zooms, dragging the empty canvas pans. |

Changes are saved as the mouse is released, and undone with the editor's Undo. A playing
game takes them at once.

### The nodes

| Kind | What they are |
|---|---|
| Events | The lifecycle functions: `start`, `update`, `physics_update`, collisions, triggers, `on_nav_link_start`… Their outputs are their parameters (`dt`, the other entity). |
| Function | One of the script's own functions (`self:name(…)`), with its parameters as outputs; **Call self:name** calls it, **Return** gives back its values. |
| The engine's API | `Physics.raycast`, `Scene.spawn`, `Transform.rotate`, `NavAgent.destination`… Those that change something are in the flow; those that answer a question are values. |
| Luau's library | `math`, `vector`, `string`, `table`, `print`, `tostring`… |
| Flow | **Branch** (true, false, then done), **For** (a number from first to last), **For Each** (a list's items, a table's keys and values), **While**, **Sequence**, **Break**, **Continue**, **Return**. |
| Variables | The script's fields (**Get/Set Field**); the function's locals (**Get/Set Local**, and a loop's variable is a local named in the loop's settings); a value in something by name (**Get/Set Value**: `target.name`) or by key (**Get/Set Item**: `target[key]`). |
| Maths and logic | The operators: add, multiply, compare, **And**, **Or**, **Not**, **Join Text**…; **Select** (one value or another). |
| Code | **Code** runs Luau as written (a statement), **Code Value** is a Luau expression: for what has no node. **Call** and **Call Method** call a function or method by its name. |

## Converting a script

**Convert to Visual Script** makes `<Script>.uscriptgraph` beside the script, opens it, and
leaves the script as it was (entities using it go on using it: put the visual script on them
when it does what you want). Converting is a one-way trip: the graph is the script from then
on, and its Luau is made from it.

What happens to each part of the script:

- `Class.field = default` lines become the graph's fields, their types read from their
  declarations (`Entity`, `Range(…)`, a number, a cast).
- `function Class:update(dt)` and the other lifecycle functions become events;
  `function Class:helper(a, b)` becomes a function.
- Statements become flow nodes, expressions value nodes. Types are followed to pick the
  right node: `self.transform.position` is Transform's getter, `hit.entity` RaycastHit's.
- Comments become the notes of the nodes they were above; the file's first ones stay at its
  top.
- What has no node is kept, exactly as written, in **Code** and **Code Value** nodes: tables
  written out (`{ 1, 2, 3 }`), functions written inline, `repeat … until`, a value read in
  an `and`/`or` or a `while` condition that calls something that changes the game (a node
  in the flow would run it once, not each time). The Console says how many were kept so.
- What's outside the class (`require`s, `local function`s, constants) is kept as the code
  before or after the fields.

Formatting and comments inside expressions are not kept. The converted script does what the
script did: every whole script in this documentation is converted, run, and checked to log
the same as the script.

This script:

```lua
--!strict
-- Turns round its up axis.
local Spinner = GameScript()
Spinner.speed = 90

function Spinner:update(dt: number)
    self.transform:rotate(vector.create(0, self.speed * dt, 0))
end

return Spinner
```

becomes an *Event update* whose flow goes into *Transform:rotate*, its target *self.transform*
and its degrees a *vector.create* fed by a *Multiply* of *self.speed* and the event's `dt`.

## Errors

A node missing a value it needs, a node the engine no longer has, two events of the same
name: the status says so and the node is outlined in red (click the message to go to it).
While the game plays, it goes on with the script's last version that compiled.

An error while the game runs names the file and a line of the Luau it makes:
`Scripts/Enemy.uscriptgraph:12: attempt to index nil with 'transform'`. Clicking it in the
Console opens the visual script at the node that made that line.

## From the command line

`umbara-cli visual convert <script.luau>` converts a script as the Project panel does, and
`umbara-cli visual luau <script.uscriptgraph>` prints the Luau a visual script makes. `umbara-cli
check` checks visual scripts too, by node. See [Command line](../command-line.md#visual).
