# Audio

Scripts play sounds through an entity's [Audio Source](../concepts/audio.md#audio-source)
(`self.audio`) or, for sounds that belong to no entity, through `Audio`. Sounds start after the
frame that asks for them.

## self.audio

`self.audio` (and `entity.audio` for any entity) is the entity's Audio Source:

| Member | What it does |
|---|---|
| `play()` | Plays its clip from the start (stopping what it was playing). |
| `stop()` | Stops it. |
| `pause()`, `resume()` | Pauses it and goes on from there. |
| `play_one_shot(clip, volume?, pitch?, params?)` | Plays another clip once, over whatever the source plays, with the source's pitch (times `pitch`) and place. Many can overlap: footsteps, shots, hits (a slightly different pitch each time keeps them from sounding the same). A synth's `params` (`{ size = 2 }`) start where given. |
| `set(name, value)` | Moves a parameter of the [synth](../concepts/synths.md) it plays: it glides there. Kept for when it plays again (set before it plays, it starts there). |
| `trigger(name)` | Fires an event of the synth it plays (a backfire, a hit). |
| `fade_in(duration?)` | Plays from the start, rising from silence over `duration` seconds (1 by default). |
| `fade_out(duration?)` | Goes silent over `duration` seconds, then stops. |
| `fade_to(share, duration?)` | Goes to `share` (0 to 1) of its volume over `duration` seconds: ducking music under a voice. |
| `is_playing` | Whether it plays now (`false` once a clip without *Looping* ends, or when paused). |
| `time` | Where it is in its clip, in seconds; setting it jumps there (a song's chorus, a track resumed where it was). |
| `length` | How long its clip is, in seconds (0 until it plays). |
| `clip`, `volume`, `pitch`, `looping`, `play_on_start`, `mute`, `streaming`, `spatial`, `min_distance`, `max_distance`, `occlusion`, `occlusion_strength`, `reverb_send`, `enabled` | The component's fields, read and set (see [Audio Source](../concepts/audio.md#audio-source)). |

A clip is given by its GUID (a string) or by a field that points at one: `AudioClip()` makes
a field the Inspector shows as an audio clip picker.

```lua
--!strict
local Gun = GameScript()
Gun.shot = AudioClip()
Gun.empty = AudioClip()
Gun.ammo = 6

function Gun:start()
    self:on_input("Fire", function(self)
        if self.ammo > 0 then
            self.ammo -= 1
            self.audio:play_one_shot(self.shot)
        else
            self.audio:play_one_shot(self.empty, 0.6)
        end
    end)
end

return Gun
```

Music that fades between tracks:

```lua
--!strict
local Music = GameScript()
Music.calm = AudioClip()
Music.battle = AudioClip()

function Music:set_battle(on: boolean)
    self.audio.clip = if on then self.battle else self.calm
    self.audio.looping = true
    self.audio:play()
end

return Music
```

## Audio

| Member | What it does |
|---|---|
| `Audio.play_clip(clip, volume?, pitch?, params?)` | Plays a clip once, heard as it is: interface sounds. A synth (with a length) plays with its `params` (`{ pitch = 1.5 }`) set to start with. |
| `Audio.play_clip_at(clip, position, volume?, pitch?, params?)` | Plays a clip once from a point in the world, spatial: an explosion where it happens. |
| `Audio.volume` | The game's overall volume, 0 to 1 (an options menu's slider). |
| `Audio.set_bus_volume(bus, volume, duration?)` | A bus's volume, 0 to 1, at once or over `duration` seconds. Buses: `"effects"`, `"music"`, `"voice"`, `"interface"`. |
| `Audio.get_bus_volume(bus)` | A bus's volume. |
| `Audio.set_bus_filter(bus, kind, cutoff?, duration?, resonance?)` | A filter on a bus: `"lowpass"` lets through what's below `cutoff` hertz (800 by default: muffled, underwater, behind a wall), `"highpass"` what's above it (1500: thin, a radio or a phone). `resonance` (0 to 1) peaks at the cutoff. Reached over `duration` seconds. |
| `Audio.clear_bus_filter(bus, duration?)` | Takes the bus's filter away. |
| `Audio.set_bus_reverb(bus, mix, room?, damping?, duration?)` | Reverb on a bus: how much of it is heard (`mix`, 0 to 1; 0: none), how big the room sounds (`room`, 0 to 1: how long its echoes last; 0.6 by default) and how dull they are (`damping`, 0 to 1). A cave, a hall, a tunnel. |

Sources choose their bus in the Inspector (*Bus*); one-shots go through their source's, or
*Effects*. A bus's filter and reverb apply to everything on it: going underwater can muffle
*Effects* and *Music* at once and leave *Interface* clear. While `Time.time_scale` is 0, effects and voices pause and music and the interface
go on (see [Buses and pausing](../concepts/audio.md#buses-and-pausing)).

```lua
--!strict
local Options = GameScript()

function Options:on_value_changed(v: number) -- a slider
    Audio.set_bus_volume("music", v)
end

return Options
```

```lua
--!strict
local Barrel = GameScript()
Barrel.boom = AudioClip()

function Barrel:explode()
    Audio.play_clip_at(self.boom, self.transform.world_position)
    self.entity:destroy()
end

return Barrel
```

### Underwater

```lua
--!strict
local Diver = GameScript()

function Diver:update()
    local under = self.transform.position.y < 0
    if under ~= self.under then
        self.under = under
        if under then
            Audio.set_bus_filter("effects", "lowpass", 600, 0.3)
            Audio.set_bus_reverb("effects", 0.4, 0.8, 0.7, 0.3)
        else
            Audio.clear_bus_filter("effects", 0.3)
            Audio.set_bus_reverb("effects", 0, nil, nil, 0.3)
        end
    end
end

return Diver
```

## Listening: headphones, walls and rooms

How spatial sounds reach the player is set on the scene's components, which scripts read and
set like any other's (see [Components](components.md)):

- The **Audio Listener**'s `spatialization`: `"Panning"` for speakers, `"Hrtf"` for headphones
  (sounds around, above and behind), and its `occlusion_mask`, the layers that muffle sounds
  behind them. See [Headphones (HRTF)](../concepts/audio.md#headphones-hrtf).
- A source's `occlusion` and `occlusion_strength`: muffled behind walls. See
  [Occlusion](../concepts/audio.md#occlusion).
- A **Reverb Zone**'s `preset`, `wet` and the rest: the reverb heard where the listener is,
  and each source's `reverb_send`. See [Reverb Zones](../concepts/audio.md#reverb-zones).

An options menu's headphones toggle:

```lua
--!strict
local Options = GameScript()
Options.listener = Entity("Main Camera")

function Options:set_headphones(on: boolean)
    local listener = (self.listener :: Entity):get_component("AudioListener")
    if listener then
        listener.spatialization = if on then "Hrtf" else "Panning"
    end
end

return Options
```

A hall whose echoes fade as its doors close, and a radio heard muffled through them:

```lua
--!strict
local Hall = GameScript()
Hall.radio = Entity("Radio")

function Hall:set_doors_open(open: boolean)
    local zone = self.entity:get_component("ReverbZone")
    if zone then
        zone.wet = if open then 0.2 else 0.5
    end
    local radio = (self.radio :: Entity).audio
    radio.occlusion = true
    radio.occlusion_strength = if open then 0.3 else 1
end

return Hall
```

## Synths

A [synth](../concepts/synths.md) plays like any clip, and scripts move it as it plays: its
parameters glide to what they're set to, so setting them every frame is how it's meant to be
used.

```lua
--!strict
-- A car's engine: its revs and throttle heard through a V8 synth on its Audio Source.
local Engine = GameScript()
Engine.last_throttle = 0

function Engine:update()
    local car = self:get_component("Car")
    self.audio:set("rpm", car.rpm)
    self.audio:set("throttle", car.throttle)
    if car.throttle < 0.1 and self.last_throttle > 0.8 and car.rpm > 6000 then
        self.audio:trigger("backfire")
    end
    self.last_throttle = car.throttle
end

return Engine
```

Shots that never sound quite the same:

```lua
--!strict
local Blaster = GameScript()
Blaster.laser = AudioClip() -- a Laser synth

function Blaster:fire()
    Audio.play_clip_at(self.laser, self.transform.world_position, 0.8, 1,
        { pitch = 0.9 + math.random() * 0.2 })
end

return Blaster
```

A name the synth doesn't have (a parameter, an event) is told once in the Console.
