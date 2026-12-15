# Audio

Sound comes from **audio clips**, played by **Audio Sources** and heard through an **Audio
Listener**. Umbara plays them with [kira](https://docs.rs/kira).

## Audio clips

An audio clip is a sound file in `Assets/`: `.wav`, `.ogg` (Vorbis), `.mp3`, `.flac`, `.aif` /
`.aiff` or `.m4a` (AAC or ALAC). Built games carry the clips their scenes, prefabs and scripts
use, and decode them when they start playing.

Select a clip in the Project panel to set how it's imported (kept in its `.meta`):

| Setting | Meaning |
|---|---|
| Compression | **Keep**: the file as it is. **Vorbis**: converted to Ogg Vorbis, a tenth of a WAV's size or less: for music and long sounds. |
| Quality | Vorbis only: 0 (the smallest) to 1 (the best). 0.5 sounds like the original to most ears. |
| Force To Mono | Both channels mixed into one: half the size, and what positional (3D) sounds want. A mono clip kept uncompressed becomes a 16-bit WAV. |

A clip is converted once, when it's first played (or built), and kept in `Library/`: the
editor plays what builds carry.

A clip can also be a **synth** (`.usynth`): a sound made as it plays, whose parameters
scripts move (an engine's revs, the wind's strength). It plays wherever a recorded clip does.
See [Synths](synths.md).

## Audio Source

An **Audio Source** (**Add Component > Audio Source**, or **Create > Audio > Audio Source** in
the Hierarchy) plays a clip from its entity:

| Field | Meaning |
|---|---|
| Clip | The audio clip it plays. Drag one from the Project panel. |
| Volume | 0 to 1. |
| Pitch | How fast it plays: 1 as recorded, 2 an octave up (and twice as fast), 0.5 an octave down. |
| Looping | Starts over when it ends: music, engines, ambience. |
| Play On Start | Plays when the game starts, or when the entity appears (instantiated, activated). |
| Mute | Silent, but still playing: unmute and it's where it would have been. |
| Streaming | Decoded as it plays, a little at a time, rather than all at once when it first plays: for music and long ambience. It takes far less memory and starts at once; short sounds played often (steps, shots) are better decoded beforehand. |
| Spatial | Heard from where the entity is: louder as the listener comes closer, panned left and right as it turns (or all round, with the listener's [HRTF](#headphones-hrtf)). Off, it's heard as it is wherever the listener is: music, interface sounds. |
| Min Distance, Max Distance | Spatial sounds: full volume up to *Min Distance*, fading to silence at *Max Distance* (meters). |
| Bus | The part of the mix it goes through: **Effects** (the default), **Music**, **Voice** or **Interface**. Each bus has a volume of its own, for an options menu's sliders. |
| Occlusion | Spatial sounds: muffled and quieter when walls stand between it and the listener (see [Occlusion](#occlusion)). Off by default. |
| Occlusion Strength | How muffled it gets fully hidden, 0 to 1: at 1, a low rumble about a quarter as loud; at 0.5, half that. |
| Reverb Send | Spatial sounds: how much of it is heard through the reverb of the [Reverb Zones](#reverb-zones) the listener is in, 0 to 1 (1 by default). A voice over a radio can take 0 and stay dry. |

## Buses and pausing

Every sound goes through a bus, and every bus through the game's volume. Scripts set a bus's
volume (`Audio.set_bus_volume("music", 0.5)`), at once or over some seconds (music ducking
under a voice). While time stands still (`Time.time_scale = 0`: a pause menu), **Effects** and
**Voice** pause, and go on where they were when time moves again; **Music** and **Interface**
keep playing, so the menu's music and clicks are heard.

Sources fade too: in as they start, out before they stop, or to a share of their volume
(`self.audio:fade_out(2)`).

Selected, a spatial source shows its two distances as spheres in the Scene view (the
*Light and Sound Ranges* gizmo).

Changing a source's fields while it plays (from the Inspector in Play mode, or from a script)
changes the sound at once; changing its clip, *Spatial* or its distances starts it over the
next time it plays.

## Audio Listener

The **Audio Listener** is where sounds are heard from: spatial sounds are attenuated by their
distance to it and panned by where they are from its right (+X) and left. Put it on the main
camera (a new scene's *Main Camera* has one) or on the player character. The first enabled
listener in the scene counts.

| Field | Meaning |
|---|---|
| Spatialization | How spatial sounds are placed around it: **Panning** (the default: louder in the speaker the sound is on, for speakers) or **HRTF** (for headphones, see below). |
| Occlusion Mask | The layers whose colliders muffle the sounds behind them (every layer by default). Leave out glass, foliage, the player's own layer. |

### Headphones (HRTF)

Panning tells left from right, but not ahead from behind, nor up from down. With
*Spatialization* set to **HRTF**, spatial sounds are rendered for headphones from a model of a
head: the ear away from the sound hears it a fraction of a millisecond later and duller (in
the head's shadow), and the outer ear's and the shoulder's echoes change with the sound's
height and with whether it's ahead or behind. Sounds then come from around the player: steps
behind, a bird above. As a source or the listener moves, the sound glides to its new place
without clicks.

It's a model, not a recording of someone's ears: it places sounds well on most heads, though
not as sharply as measured responses would. It costs little (about a hundred operations a
sample for each spatial sound playing). Over speakers, it sounds odd: let players choose, with
an option that sets the listener's `spatialization` (see [Audio](../scripting/audio.md)).
Sounds that aren't spatial are heard as they are either way.

## Occlusion

A spatial source with **Occlusion** on is muffled when something solid stands between it and
the listener: a radio behind a door, a fight in the next room. Each frame, a few rays go from
the listener to the source and around it through the physics world; the share of them that
meet a collider (on the listener's *Occlusion Mask*, triggers left out) is how hidden it is.
Hidden, it loses its highs (down to a low rumble below 500 Hz) and up to three quarters of its
volume, times its *Occlusion Strength*; it glides there over about a tenth of a second, so
walking past a doorway is heard as a sweep rather than a jump.

The source's own colliders, the listener's, and those of the bodies they ride on (a car, the
player's character) never hide one from the other. Only sources that play and are within their
*Max Distance* cast rays, at most 64 a frame: with many, they take turns, so a busy scene costs
no more. Sounds need colliders to be hidden by: walls without one let sound through.

## Reverb Zones

A **Reverb Zone** (**Create > Audio > Reverb Zone** in the Hierarchy, or **Add Component >
Reverb Zone**) gives the place it covers a reverb: spatial sounds are heard with it while the
listener is inside, and it fades in as the listener comes within its *Blend Distance*. Walking
from a street into a church, the echoes grow; into a cave, they ring.

| Field | Meaning |
|---|---|
| Preset | The kind of place: **Room**, **Bathroom**, **Hall**, **Cave**, **Outdoors**, or **Custom** (its own *Room Size* and *Damping*). |
| Room Size | Custom: how big it sounds, 0 to 1 (how long the echoes last). |
| Damping | Custom: how dull the echoes are, 0 to 1 (soft furnishings, snow). |
| Wet | How much reverb is heard, 0 to 1. |
| Priority | Where zones overlap, those with a higher priority blend over those with a lower one: a cave inside a valley's zone. |
| Shape, Size, Radius | A box or a sphere, on its entity: moved, turned and scaled with it. |
| Blend Distance | How far outside its shape it fades in, in meters (0: only inside). |

Every spatial sound goes through one reverb shared by all the zones, set where the listener
is: so a voice in the next room is heard with the reverb of the room the player is in. How much
each source sends to it is its *Reverb Send*. Sounds that aren't spatial (music, the
interface) stay dry; give them a bus reverb instead (see [Audio](../scripting/audio.md)).

Selected, a zone shows its shape in the Scene view and, around it, where it starts to fade
in (the *Volume and Reverb Zone Shapes* gizmo).

## In the editor

Sound plays in **Play** mode only, and pauses with it. Every sound stops on **Stop**. Without a
sound device (some servers and virtual machines), games run silently and the Console says so.

Scripts play, stop, pause and resume sources and play one-shot sounds: see
[Audio](../scripting/audio.md) in the scripting reference.
