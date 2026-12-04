# Application and screen

## App

What the game is and where it runs, quitting, and the frame rate.

| | Type | |
|---|---|---|
| `App.platform` | `string` | `"windows"`, `"linux"`, `"macos"` or `"web"` (in a browser). |
| `App.is_editor` | `boolean` | Playing in the editor, not a built game. |
| `App.name`, `App.version` | `string` | As Build Settings has them. |
| `App.language` | `string` | The system's language: `"es-ES"`, `"en-US"`… (to pick the game's texts). |
| `App.target_fps` | `number` | Frames a second to aim for; `0` (the default): as many as it can, or as VSync allows. Can be set. In the editor, the editor's own limit (Preferences) still holds when it's lower. |
| `App.focused` | `boolean` | Whether the game's window has focus. |
| `App.paused` | `boolean` | Whether it's minimized (out of sight). |
| `App.quit()` | | Stops the game at the end of the frame. In the editor, stops playing. |

```lua
function PauseMenu:on_quit_clicked()
    Save.write()
    App.quit()
end
```

## Screen

Besides the view's size and the pointer ([Input](input.md#the-screen-and-cameras)), `Screen` has the
window:

| | Type | |
|---|---|---|
| `Screen.resolution` | `{ width, height, refresh_rate }` | The window's size in pixels. |
| `Screen.fullscreen` | `boolean` | Full screen (on the window's display) or a window. Can be set. |
| `Screen.dpi_scale` | `number` | Pixels per point (the system's scale): `Screen.width` is the window's width in points. |
| `Screen.refresh_rate` | `number` | The display's, times a second. |
| `Screen.resolutions()` | `{ Resolution }` | The sizes the display can show, largest first. |
| `Screen.set_resolution(width, height, fullscreen?)` | | A window of that size, or (with `fullscreen`) full screen at that resolution. |

Full screen at one of the display's resolutions switches the display to it; full screen
without one covers the display as it is. What's asked happens after the frame (`Screen.fullscreen`
reads the new value at once). In the editor the Game view is the window: these are read from it,
and asking to change it does nothing.

```lua
-- An options menu's resolution list.
for _, r in Screen.resolutions() do
    options:add(`{r.width} × {r.height} ({math.round(r.refresh_rate)} Hz)`, r)
end

function Options:apply(r: Resolution)
    Screen.set_resolution(r.width, r.height, self.fullscreen)
end
```

## Events

Every script hears what happens to the application, at the start of the next frame:

| Function | Called |
|---|---|
| `on_application_focus(focused)` | The game's window got or lost focus. |
| `on_application_pause(paused)` | It was minimized (`true`) or brought back. |
| `on_application_quit()` | The game is stopping: `App.quit()`, its window closed, or Stop in the editor. Nothing else runs after it. |

```lua
function Game:on_application_focus(focused: boolean)
    if not focused and not self.paused then
        self:pause()
    end
end
```
