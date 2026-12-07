# Debugging scripts

Visual Studio Code debugs a game's Luau scripts while it runs, in the editor's Play mode or
in a built game:

- **Breakpoints** stop a script on a line, before it runs.
- **Conditional breakpoints** stop only when an expression is true, such as `hp <= 0`.
- **Logpoints** write a message without stopping: `hit {other.name} at {speed}`.
- **Errors** that nothing catches stop the game where they're raised, with the stack still
  there to look at.
- **Stepping** goes into, over and out of functions.
- **The call stack** and each frame's **locals and upvalues** can be looked at, tables opened
  field by field, and values changed.
- **The Debug Console** works out any expression in the frame you've picked, or runs a
  statement there (`self.speed = 2`).

## Setting it up

1. In the editor, **Assets > Open Script Project**. It opens the project in VS Code and, the
   first time, installs the **Umbara Luau Debugger** extension. It also writes
   `.vscode/launch.json` with an **Attach to Umbara** configuration.
2. Press **Play** in the editor.
3. In VS Code, **Run > Start Debugging** (F5) with *Attach to Umbara*.

Set breakpoints by clicking left of a line's number, before or after attaching. The game
stops at the next one it reaches.

The editor listens on port **21110** of this computer. **Edit > Preferences > General >
Script Debugging** changes the port, or turns debugging off. While it's on, Play runs scripts
interpreted, without native code (breakpoints can't stop native code), so they're a little
slower than in a build. Without a client attached, nothing ever stops.

## While stopped

The whole game waits, the editor included, as a program stopped in a native debugger does.
It goes on when VS Code says to: Continue (F5), Step Over (F10), Step Into (F11) or Step Out
(Shift+F11). Disconnecting goes on too, and clears the breakpoints. A script's time limit
doesn't count while stopped.

- **Variables** shows the frame's locals, then its upvalues (the locals of enclosing
  functions and the script's own top-level locals, like a module's state). Tables open
  field by field. A table with `__tostring` shows what it returns.
- **Watch** and the **Debug Console** work out expressions with the frame's locals and
  upvalues in reach, as the stopped line sees them: `self.entity.name`,
  `#enemies`, `vector.magnitude(velocity)`. A statement runs too: `self.hp = 100`.
- Hovering a variable in the editor shows its value.
- To change a value, double-click it in **Variables** and type an expression.

Stepping only stops in the project's own scripts: Umbara's Luau is stepped through. Step Out
from a callback (`update`) stops in the next script code that runs, the next entity's
callback or the next frame's.

## Errors

An error a script doesn't catch stops the game on the line that raised it, so the locals
that led to it can be looked at. The error's message is shown as the reason. Continuing
lets it carry on as it would have: it's logged to the Console, and that callback stops for
this frame.

```lua
--!strict
local Shop = GameScript()
Shop.prices = { sword = 30, shield = 20 }

function Shop:buy(item: string, coins: number): number
    local price = self.prices[item]
    return coins - price   -- stops here when `item` isn't sold: `price` is nil
end

return Shop
```

Errors inside a `pcall` the script makes itself don't stop it: they're caught.
**Breakpoints > Script errors** in VS Code's Run view turns stopping on errors off.

## A built game

A game built for desktop can be debugged too. Start it with the variable
`UMBARA_DEBUG_PORT` set to a port:

```powershell
$env:UMBARA_DEBUG_PORT = 21110; .\MyGame.exe
```

Then attach from VS Code with the project open, as for the editor. Breakpoints are matched to
the game's scripts by their path in the project (`Assets/Scripts/Player.luau`). Without the
variable, a built game has no debugger and runs its scripts as native code.

## Other clients

The debugger speaks the **Debug Adapter Protocol** over TCP, so any editor with a DAP client
can attach to `127.0.0.1:21110`, not just VS Code: Neovim's nvim-dap, Zed, or JetBrains
IDEs with a DAP plugin.
