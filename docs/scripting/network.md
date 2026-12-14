# Network

Games reach servers with **HTTP requests** (`Http`) and keep connections with a small
**transport layer** (`Net`): TCP and UDP on desktops, WebSockets everywhere, and WebRTC data
channels between players in browsers. Everything is asynchronous: a request or a connection
starts at once, and what comes back arrives in a later frame, before `update`, so a slow
server never stops the game.

| | Windows, Linux, macOS | Browsers |
|---|---|---|
| `Http` | Yes | Yes (`fetch`: the server must allow the page's origin, CORS) |
| `Net.websocket` | Yes (`ws://` and `wss://`) | Yes |
| `Net.tcp`, `Net.listen`, `Net.udp` | Yes | No: pages can't open them |
| `Net.peer` (WebRTC) | No | Yes |

## HTTP

```lua
local Leaderboard = GameScript()

function Leaderboard:start()
    -- A callback when it's answered...
    local r = Http.get("https://example.com/api/scores?top=10")
    r.on_done = function(done)
        if done.ok then
            for _, row in ipairs(done:json()) do
                print(row.name, row.score)
            end
        else
            Log.warn("scores:", done.status, done.error)
        end
    end
    -- ...or a coroutine that waits for it.
    self:start_coroutine(function()
        local sent = Http.post("https://example.com/api/scores", { name = "Ada", score = 120 }):wait()
        print("sent:", sent.status)
    end)
end

return Leaderboard
```

| Function | Does |
|---|---|
| `Http.get(url, options?)` | A GET request. |
| `Http.post(url, body?, options?)` | A POST request. A table `body` is sent as JSON (with `Content-Type: application/json`). |
| `Http.request(options)` | Any request: `{ url, method = "GET", headers = {}, body = "", timeout = 30 }`. |

They return the request, whose fields fill in once it's answered:

| Field | Meaning |
|---|---|
| `done` | Answered, or failed. |
| `ok` | Answered with a 2xx status. |
| `status` | The HTTP status (0 until answered, or when there's no answer). |
| `body` | What the server sent, as a string (binary data too). |
| `headers` | The answer's headers, by name. |
| `error` | Why there's no answer (no network, a bad address, the time ran out). |
| `on_done` | A function called with the request when it's done. |
| `:wait()` | Inside a coroutine: waits until it's done, and returns it. |
| `:json()` | The body read as JSON. |

A 404 or a 500 is an answer (`done` and not `ok`); `error` is only set when there was none.

## Connections

`Net` opens connections. Each is an object whose state fills in as things happen:

| Function | Opens |
|---|---|
| `Net.tcp(host, port)` | A TCP connection. |
| `Net.listen(port)` | A TCP server: other games connect to it. `port` 0 picks a free one (its `local_address` says which). |
| `Net.udp(port?)` | A UDP socket bound to `port` (0 or none: any free one). |
| `Net.websocket(url)` | A WebSocket, `ws://…` or `wss://…`. |
| `Net.peer(options?)` | A WebRTC peer (browsers), `{ ice_servers = { "stun:stun.l.google.com:19302" } }`. |

| Field or method | Meaning |
|---|---|
| `open`, `closed` | Connected (bound, for UDP); closed (by either end, or failed). |
| `error` | Why it closed, if it wasn't asked to. |
| `local_address` | A UDP socket's or a listener's own address, with its port, once open. |
| `on_open(connection)` | Called once it's open. |
| `on_message(data, from)` | Called with each message as it comes. Without it, messages wait for `receive`. |
| `on_close(error)` | Called when it closes. |
| `:send(data, host?, port?)` | Sends a string (binary data too). UDP says where to: `socket:send(data, "192.168.1.20", 7777)`. |
| `:send_text(text)` | A WebSocket's or data channel's text message (`send` sends binary). |
| `:receive()` | The next message (and, for UDP, who sent it: `"host:port"`), or nil. |
| `:send_message(data)`, `:receive_message()` | TCP: whole messages (each with its length in front). |
| `:close()` | Closes it. |
| `:wait()` | Inside a coroutine: waits until it's open or closed. |

A TCP connection is a stream: what one end sends in pieces can arrive joined or split, so
`receive` gives what has come so far. `send_message` and `receive_message` keep messages
whole. WebSockets, data channels and UDP keep each message as it was sent (UDP can lose or
reorder them: for what changes every frame, like positions).

Host names are looked up without stopping the game. A TCP connection to one that can't be
found closes, with `error` saying why. A UDP `send` to a host name goes once it's found
(those sent meanwhile wait for it); one that can't be found is lost, and the next `send` to
it raises the error.

```lua
local Chat = GameScript()

function Chat:start()
    self.ws = Net.websocket("wss://chat.example.com/room/1")
    self.ws.on_open = function() self.ws:send_text("hello") end
    self.ws.on_message = function(text) print("said:", text) end
    self.ws.on_close = function(err) print("left", err) end
end

return Chat
```

A server listening for players:

```lua
local Server = GameScript()

function Server:start()
    self.players = {}
    self.server = Net.listen(7777)
    self.server.on_connection = function(player)
        table.insert(self.players, player)
        player:send_message("welcome")
    end
end

function Server:update()
    for _, p in ipairs(self.players) do
        local m = p:receive_message()
        if m then
            print("from a player:", m)
        end
    end
end

return Server
```

### WebRTC between browsers

Two players' pages connect directly, after agreeing how through a server of the game's own
(a WebSocket, usually: the *signalling*). One makes an offer, the other answers, and both
hand each other their candidates (the ways they can be reached):

```lua
-- The one starting:
local peer = Net.peer({ ice_servers = { "stun:stun.l.google.com:19302" } })
peer.on_signal = function(kind, text) signalling:send_text(kind .. "\n" .. text) end
peer:offer()
-- When the answer comes back through the signalling: peer:accept(answer)
-- And each candidate the other sends: peer:add_candidate(candidate)

-- The one joining, when an offer comes:
local peer = Net.peer({ ice_servers = { "stun:stun.l.google.com:19302" } })
peer.on_signal = function(kind, text) signalling:send_text(kind .. "\n" .. text) end
peer:answer(offer)
```

Once both are connected, the peer opens (`on_open`) and `send`, `send_text` and messages
work as with a WebSocket.

The Profiler shows the time taken handing the network's events to scripts as *Scripts:
Network*.
