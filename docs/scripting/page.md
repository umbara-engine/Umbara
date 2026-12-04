# The web page

A game built for the **Web** runs in a page, and the page's own JavaScript can talk to it: tell
it which level to load, hear its score, show a share button when a race ends, hand it the
signed-in player's name. Scripts use `Page`; the page uses `umbara`, an object the player puts
in it (also `window.umbara`).

Messages go both ways, by name, with their data as JSON: tables, strings, numbers, booleans
and `nil` on the game's side, objects, arrays and the like on the page's. Like the
[network](network.md), it's all asynchronous: what a script sends leaves at once, what the
page sends (and its answers) is taken in once a frame, before `update`.

Outside a page (the editor, a desktop build) there's no page: `Page.available` is false,
messages go nowhere and calls fail, so the same scripts run everywhere.

## From the game

```lua
local Race = GameScript()

function Race:start()
    -- The page's address and its parameters (https://…/?level=3 → Page.query.level == "3").
    if Page.available then
        print("in", Page.url, "level", Page.query.level)
    end
    -- What the page sends: umbara.send("pause", { why = "tab" }) in its JavaScript.
    self:on_page("pause", function(me, data)
        Time.time_scale = 0
        print("paused:", data.why)
    end)
    -- Something the page answers: umbara.handle("player", fn).
    Page.call("player", nil, {
        on_done = function(call)
            if call.ok then
                print("hello,", call.value.name)
            else
                print("no player:", call.error)
            end
        end,
    })
end

function Race:finished(time: number)
    -- For the page's umbara.on("finished", fn).
    Page.send("finished", { time = time, track = "Melbourne" })
end

return Race
```

| Function or field | Does |
|---|---|
| `Page.available` | Whether the game runs in a web page. |
| `Page.url` | The page's address (`""` outside one). |
| `Page.query` | The address's parameters, decoded: `?level=3&name=Ana%20B` gives `{ level = "3", name = "Ana B" }`. |
| `Page.send(name, data?)` | A message for the page's `umbara.on(name, fn)`. |
| `Page.on(name, fn)` | Calls `fn(data)` for each message the page sends with this name. Returns a listener: `:stop()` and it hears no more. |
| `self:on_page(name, fn)` | `Page.on` for a script: `fn(self, data)`, for as long as the script is there (not after its entity is destroyed or left behind by a scene change, or the script is removed). |
| `Page.call(name, data?, options?)` | Asks the page's `umbara.handle(name, fn)`; `options.on_done` is called with the call when it's answered. |

A message that comes before anything listens for its name (the page may speak before the
scene's scripts start) is kept, up to 64 per name, for the first `Page.on` that does.

A call's fields fill in when it's answered:

| Field | Meaning |
|---|---|
| `done` | Answered, or failed. |
| `ok` | Answered: the handler returned, or its promise resolved. |
| `value` | What it returned. |
| `error` | Why it failed: no handler for the name, the handler threw or its promise was rejected, no page. |
| `on_done` | A function called with the call when it's done. |
| `:wait()` | Inside a coroutine: waits until it's done, and returns it. |

```lua
local Profile = GameScript()

function Profile:start()
    self:start_coroutine(function()
        local call = Page.call("profile", { fields = { "name", "best" } }):wait()
        if call.ok and call.value then
            print(call.value.name, call.value.best)
        end
    end)
end

return Profile
```

## From the page

The player's `umbara.js` gives the page `umbara`:

```js
import { umbara } from "./umbara.js"; // or window.umbara

umbara.send("pause", { why: "tab" });             // the game's Page.on("pause", fn)
const off = umbara.on("finished", (data, name) => {
  console.log("time", data.time);                 // the game's Page.send("finished", …)
});
off();                                            // stops hearing it (or umbara.off(name, fn))
umbara.on("*", (data, name) => {});               // every message the game sends
umbara.handle("player", async () => {             // answers the game's Page.call("player")
  const r = await fetch("/me");
  return r.json();                                // a value, or a promise of one
});
umbara.handle("player", null);                    // takes the handler away
await umbara.ready;                               // resolves once the game has started
```

What the page sends before the game has started waits for it. A handler that throws, or
whose promise is rejected, fails the call with its message.

A game's page is its own: put an `index.html` (and its styles, scripts and images) in the
project's `Web/` folder, and the Web build uses it in place of the player's. See
[Building for the web](../concepts/projects-and-assets.md#web).
