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
| Spatial | Heard from where the entity is: louder as the listener comes closer, panned left and right as it turns. Off, it's heard as it is wherever the listener is: music, interface sounds. |
| Min Distance, Max Distance | Spatial sounds: full volume up to *Min Distance*, fading to silence at *Max Distance* (meters). |
| Bus | The part of the mix it goes through: **Effects** (the default), **Music**, **Voice** or **Interface**. Each bus has a volume of its own, for an options menu's sliders. |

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

## In the editor

Sound plays in **Play** mode only, and pauses with it. Every sound stops on **Stop**. Without a
sound device (some servers and virtual machines), games run silently and the Console says so.

Scripts play, stop, pause and resume sources and play one-shot sounds: see
[Audio](../scripting/audio.md) in the scripting reference.
