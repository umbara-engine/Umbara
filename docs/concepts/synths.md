# Synths

A **synth** is a sound made as it plays rather than recorded: a car's engine following its
revs, wind rising with a storm, a siren, a laser shot that's a little different each time.
It's a text file in `Assets/` (`.usynth`) that plays wherever an audio clip does: as an
[Audio Source](audio.md#audio-source)'s *Clip* (spatial, on its bus, with its volume, pitch,
fades and pausing), or once (`Audio.play_clip_at`). Scripts move its **parameters** as it plays
and fire its **events**:

```lua
self.audio:set("rpm", self.rpm)        -- glides there: no steps, no clicks
self.audio:set("throttle", self.throttle)
self.audio:trigger("backfire")
```

It's worked out on the audio thread, a sample at a time: a script's sixty updates a second
only move its parameters, and each glides to its new value over its own *smooth* time.

**Create > Synth** in the Project panel makes an empty one (a plucked tone, and a list of
what each unit is) or a ready-made one: **V8 Engine**, **Wind**, **Siren**, **Laser** and
**Coin**. Select a synth to see its parameters, events and length in the Inspector, and play
it in the preview below. Edit its file in any text editor: whatever plays it starts again from
the new file as it's saved, in Play mode too (with the parameters scripts gave it), so an
engine can be tuned while the car is driven. A file with a mistake says what and where in the
Console, and is silent until it's mended.

## The file

```ron
// A tone whose pitch scripts set, softened by a filter that opens as it's plucked.
Synth(
    params: [
        (name: "pitch", value: 220, min: 40, max: 2000, smooth: 0.05),
    ],
    nodes: [
        ("pluck", Envelope(attack: 0.005, decay: 0.4, sustain: 0.3, release: 0.2, trigger: "start")),
        ("tone", Osc(wave: Saw, freq: "pitch")),
        ("soft", Filter(input: "tone", mode: LowPass, cutoff: "pitch * (2 + pluck * 6)", resonance: 0.2)),
    ],
    output: "soft * (0.2 + pluck * 0.2)",
)
```

| Field | Meaning |
|---|---|
| `params` | What scripts move: each with a `name`, the `value` it starts at, its `min` and `max` (what's set is kept between them; 0 and 1 by default) and `smooth`, the seconds it takes to glide most of the way (63 %) to a new value (0.02 by default; 0: at once). |
| `nodes` | The units, each a name and what it is, worked out in order: a unit reads the parameters and the units above it. |
| `output` | What's heard: an expression over the parameters and units. It's kept between -4 and 4; a sound is loudest without distortion between -1 and 1. |
| `length` | Seconds it plays, then ends (with *Looping*, it starts over). Without one, it plays until it's stopped. One played once (`Audio.play_clip`) needs one. |
| `seed` | Where its noise and jitter start: the same seed, the same sound (1 by default). |

A unit's inputs are numbers or **expressions** (in quotes): parameters and units by name,
`time` (seconds since it began), `pi`, `+ - * / % ^`, comparisons (`<`, `>`, `<=`, `>=`: 1 or
0) and the functions `sin`, `cos`, `abs`, `exp`, `ln`, `sqrt`, `floor`, `tanh`, `sign`,
`db(x)` (decibels to a volume: `db(-6)` is 0.5), `min(a, b)`, `max(a, b)`, `step(edge, x)` (1
from `edge` on), `clamp(x, lo, hi)`, `lerp(a, b, t)` and `map(x, lo, hi)` (where `x` is from
`lo` to `hi`, 0 to 1).

## Units

| Unit | What it makes |
|---|---|
| `Osc(wave, freq, width)` | A tone at `freq` hertz: `Sine`, `Saw`, `Square` (`width`: the share of each cycle it's up, 0.5 by default) or `Triangle`, from -1 to 1. Slow (under 20 Hz), it's an LFO: a wobble to move other inputs with. |
| `Noise(color)` | Hiss: `White` (even), `Pink` (softer highs: rain, air) or `Brown` (a rumble). |
| `Sample(clip, pitch, looping)` | A recorded audio clip (its GUID) played at `pitch` (2: an octave up), looping or not (looping by default). |
| `Filter(input, mode, cutoff, resonance)` | `LowPass` lets through what's below `cutoff` hertz (dull), `HighPass` what's above it (thin), `BandPass` what's near it, `Notch` all but what's near it. `resonance` (0 to 1) peaks at the cutoff. |
| `Envelope(attack, decay, sustain, release, gate, trigger)` | A level from 0 to 1 that rises over `attack` seconds, falls to `sustain` over `decay`, and to 0 over `release` once let go. Held while its `gate` expression is above 0.5, or fired by an event (`trigger`): `"start"` fires as the synth begins, any other name when scripts fire it. Its times and `sustain` can be expressions too, so scripts can turn them like a synth's knobs. Multiply a sound by it to shape it. |
| `Shape(input, kind, drive)` | Distortion: `Tanh` rounds the peaks (warm, then crunchy), `Fold` folds them back (metallic), `Clip` cuts them (harsh). `drive` multiplies what goes in. |
| `Crush(input, bits, rate)` | Lo-fi: fewer levels (`bits`) and fewer samples a second (`rate`). |
| `Delay(input, time, feedback, max)` | Echoes `time` seconds later, each `feedback` (-1 to 1) as loud as the last. Short (milliseconds) with feedback, it rings at 1/`time` hertz: a pipe, a tube, a comb. `max` is the longest `time` it can take (0.1 s by default). |
| `Lag(input, time)` | Follows its input slowly, over `time` seconds. |
| `Math("expression")` | An expression: mixes (`"a + b"`), gains, mappings. |
| `Firing(rpm, cylinders, intervals, gains, pulse, jitter)` | An engine's cylinders firing at its revs: a four-stroke one fires each cylinder every two turns, so a V8 at 3000 rpm fires 200 times a second. `intervals` are the gaps between firings in degrees of the crank (720 a cycle; even by default), `gains` how loud each cylinder's pulse is (an uneven pattern makes a V8's burble), `pulse` how long each pulse rings (seconds) and `jitter` (0 to 1) how much each firing strays. Its pulses are all above 0: a `HighPass` after it centres them. |

## The V8

**Create > Synth > V8 Engine** makes a cross-plane V8 as heard from its exhaust: `rpm` (the
engine's revs) and `throttle` (0 to 1) set from the car's script, and a `backfire` event for
when the throttle is let go at high revs. Its eight cylinders fire through a pipe's resonance
and a body that opens up with the revs; it growls more under load, and the intake hisses with
the throttle open. Its file explains each step: change the gains for another engine's rhythm,
the cylinders for a four or a V12, the pipe's `time` for its note.
