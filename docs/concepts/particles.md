# Particles

A **Particle System** component makes small sprites (or meshes) that are born, move, change
and die: sparks, smoke, dust, flashes, fire, rain, debris. Add one with *Create > Effects >
Particle System*, or *Add Component* on any entity. Systems run in the editor too (not only
in Play), so an effect shows as it's made.

Particles live on the **GPU**: each view (the Scene view, the Game view, each camera) makes,
moves and draws its own, so tens of thousands cost little. What runs on the CPU is the
*emitter*: where the system is in its cycle and how many particles its rate, its bursts and
scripts ask for. The Profiler shows their GPU cost as *Particles: Simulation*.

## How particles are born

- **Play On Start**: it starts emitting when the game starts; otherwise a script plays it.
- **Duration**: the seconds of one cycle. **Looping** starts it again; otherwise it stops
  emitting at the end (those alive live out their lives).
- **Rate**: particles born each second while it plays. **Bursts**: so many at once, at a time
  in the cycle (an explosion: a burst at 0 and a rate of 0).
- **Max Particles**: at most this many alive (up to 65,536); new ones take the oldest's place.
- **Shape**: where they start and which way they go, in the entity's space:

| Shape | Born | Going |
|---|---|---|
| Point | At its centre | Every direction |
| Sphere | In a ball of *Radius* | Out from its centre |
| Hemisphere | In the top half of a ball (+Y) | Up and out |
| Cone | On a disc of *Radius* | Forward (-Z), within *Angle* degrees of straight ahead |
| Box | Anywhere in *Box Size* | Every direction |

A cone points along the entity's forward: turn the entity to aim it (an emitter turned
X 90 sprays up; one placed at a hit and turned to its normal throws sparks off the surface).

## How they live

Random values are picked between their **min** and **max** for each particle.

- **Lifetime**: seconds each lives.
- **Speed**: how fast it leaves, along the shape's direction.
- **Size**, and **End Size** (a share of its first: 0 shrinks to nothing, 3 grows to three
  times as big): the size changes evenly over its life. **Size Over Life**, when it has
  points (time from 0, born, to 1, dying; value a share of its first size), takes its place:
  grow fast then shrink slowly, pulse.
- **Color** to **End Color**, **Opacity** to **End Opacity**: mixed over its life. **Color
  Over Life**, when it has points (time, colour, opacity), takes their place: fire going
  from white to yellow to red to dark smoke.
- **Intensity**: its colour multiplied by this. Over 1, brighter than white: bloom catches it.
- **Gravity**: the world's gravity's pull on them (0 none, 1 as a falling stone, below 0
  rising, as smoke does).
- **Drag**: how quickly they slow down.
- **Spin**: degrees a second, from a random start (smoke turning, debris tumbling).
- **World Space**: once born, a particle stays where it is when the system moves (smoke left
  behind a moving car, sparks where a shot landed); off, they move with it (a flame on a torch,
  a flash on a gun).

## Modules

Each switched on with its **Enabled**:

- **Noise**: a swirl that pushes them about (smoke curling, embers drifting): *Strength* (how
  hard), *Frequency* (how tight its swirls), *Scroll Speed* (how fast it changes).
- **Collision**: they bounce off the surfaces the camera sees (its depth image: cheap, and
  only what's on screen; something off screen or hidden behind another thing isn't hit).
  *Bounce* is how much of their speed into the surface comes back, *Dampen* how much of the
  rest they lose, *Lifetime Loss* the share of their life a touch takes, and *Kill* ends them
  as they touch (rain, sparks going out).
- **Trails**: a ribbon behind each, through where it was: *Length* (seconds of its way),
  *Width* (a share of its size, narrowing to nothing at the end), *Points* (smoothness, 2 to
  32). Tracers, comets, magic.
- **Sub Emitter**: the first child with a Particle System gets *Count* particles where each
  of this one's particles dies (fireworks, sparks into smoke) or touches something (with
  Collision on: splashes, debris). Give the child a rate of 0 and Play On Start off, so it
  only makes what it's given. Its particles go every way from where they start.
- **Texture Sheet**: the texture is a grid of frames (*Columns* × *Rows*, left to right, top
  to bottom) shown in turn: all over a particle's life, or *Fps* a second round again. *Random
  Start* gives each a frame of its own. Flames, smoke puffs, explosions.

## How they look

- **Blend**: **Alpha** draws them over what's behind by their opacity (smoke, dust), sorted
  far to near (on the GPU). **Additive** adds them to it, brighter and never darker (fire,
  sparks, flashes, magic): no sorting needed.
- **Render**: a **Billboard** is a square facing the eye, turned by its spin. **Stretched**
  draws it along the way it moves, as long as its size plus *Stretch* times its speed: sparks,
  rain, tracers. **Mesh** draws *Mesh* for each, as large as its size, tumbling by its spin,
  lit a little by the sun: debris, leaves, shells.
- **Texture**: its picture (its alpha shapes it). Without one, a soft round dot.

Particles (apart from meshes) are unlit and don't cast shadows; they're drawn after the
scene's other blended surfaces.

## From scripts

`self.particles` (or `entity.particles`) plays, stops and emits, and reads and sets the
system's fields by name:

```lua
local Gun = GameScript()
Gun.sparks = Entity()

function Gun:hit(at: vector, normal: vector)
    -- The emitter moves to the hit, faces out of the surface, throws a burst.
    self.sparks.transform.position = at
    self.sparks.transform:look_at(at + normal)
    self.sparks.particles:emit(15)
end

function Gun:start()
    self.particles.rate = 0          -- only bursts
    print(self.particles.count)      -- how many are alive
end
```

| | |
|---|---|
| `play()` | Starts emitting from the beginning of its cycle. |
| `stop()` | Stops emitting; those alive live out their lives. |
| `emit(count?, with?)` | `count` (1 if not given) particles now, playing or not; `with` sets what they start with (below). |
| `pause()`, `resume()` | Time stands still for it and its particles (a frozen moment), and goes on. |
| `clear()` | Every particle gone at once. |
| `count`, `is_playing`, `is_paused`, `is_alive` | How many are alive; whether it's emitting; paused; emitting or with particles alive. |
| `rate`, `color`, `lifetime_min`… | The component's fields. |

`emit`'s `with` sets, for the particles it makes, any of: `position` and `velocity` (the
world's, instead of the emitter's shape and speed), `color` and `alpha` (multiplying the
system's colour over their life), `size` and `lifetime`. One emitter can then throw what each
hit needs: sparks where a bullet lands, flying off the surface.

```lua
self.sparks.particles:emit(12, {
    position = hit.point,
    velocity = hit.normal * 4,
    color = Color(1, 0.6, 0.2),
})
```

When a system stops (it ran its course, or `stop()` was called) and its last particle dies,
its entity's scripts hear `on_particle_system_stopped()`: the moment to destroy a one-shot
effect, or start the next.

`count` comes from the emitter, which knows each particle's lifetime (the GPU picks it with
the same random numbers): it doesn't include a sub-emitter's particles, nor those ended early
by a collision.

Particles are part of what's drawn, not of the game's simulation: the GPU moves them, so
scripts can't read where each one is, and with [determinism](physics.md#determinism) on the
game runs the same whatever they do.
