# Terrain

A **Terrain** is ground: hills, valleys, cliffs and paths, painted with up to four layers
(grass, rock, dirt, snow). Its heights and paint are kept in a **terrain data** file
(`.uterrain`) in the project, which the Terrain component points at.

Terrains placed side by side are **one ground**. Brushes paint across their edges as if
there were no edge, their heights and normals meet exactly at the seams, and their
layers are laid in the world, so a picture runs on from one terrain to the next. A large
world is many terrains: each one is drawn, collided with and streamed on its own, but you
edit them as one.

## Making one

**Entity > 3D Object > Terrain** makes a terrain 128 m across, centred where the Scene view
looks, with new data in `Assets/Terrains/` named after it. A Terrain whose data is *None*
shows **Create Terrain Data** in the Inspector; any terrain data can also be picked or
dropped on its **Data** field (two terrains sharing data are two copies of the same ground).

The entity's position is the terrain's **corner**: the ground spans *Size* metres from it
along +x and +z. Its rotation and scale are not used.

## Shaping and painting

Select the terrain and pick a tool at the top of its Inspector section. Then press and drag
over the ground in the Scene view; the brush's circle shows where it reaches (the inner circle
is where its falloff starts). Click the lit tool again to turn the brush off and select and
move things as usual.

| Tool | What it does |
|---|---|
| Raise | Raises the ground under the brush. **Shift** lowers it. |
| Flatten | Levels the ground towards *Height* (in the world). **Ctrl+click** takes the height under the pointer. |
| Smooth | Evens out the ground: towards the heights around each point. |
| Noise | Roughens it with natural-looking bumps of *Scale* metres. **Shift** the other way. |
| Paint | Paints a layer: its share goes up, the others' down. |

| Brush setting | Meaning |
|---|---|
| Brush Size | Metres from its middle to its edge. |
| Strength | How fast it works while held. |
| Falloff | 0: hard edged (full strength to the edge). 1: fading from the middle. |

A stroke is saved to the terrain data when you let go, and **Edit > Undo** takes it back
(each terrain it touched). Brushes work over every terrain beside the selected one: a stroke
on an edge changes both, and their edges stay together.

## Its data

| Field | Meaning |
|---|---|
| Size | Metres along x and z, and how high white is in an imported heightmap. |
| Resolution | Heights along each side (65 to 1025). More is finer and heavier; changing it resamples the ground. |
| Height Blend | Where layers meet, how much it follows their pictures' brightness (stones showing through grass) rather than only their shares. |
| Cliffs | How much steep slopes take their pictures from the side, so cliffs aren't stretched. |
| Layers | Up to four: a *Name*, a *Texture* (white when none) tinted by *Color*, the *Tile Size* in metres its picture spans before repeating, and *Smoothness*. Removing a layer gives its paint to the first one. |

## Neighbours

**West**, **East**, **South** and **North** add a terrain on that side (a side that already has
one is greyed out): the same size, resolution and layers, its ground carrying on from the
edge it meets. It's named after its place on the grid (`Terrain 1,0`).

## Heightmaps

**Import Heightmap…** sets the terrain's heights from a picture: black is the terrain's own
height, white *Size y* above it. 16-bit PNG, EXR and TIFF keep their precision (8-bit
pictures make terraces); RAW (`.raw`, `.r16`: a square of 16-bit little-endian heights) is
read too. The picture's top row is the terrain's far (+z) edge. Its edges are then met with
its neighbours'.

## Physics and shadows

With **Collider** on, the terrain is solid: a heightfield that rigid bodies roll on,
characters walk on and rays hit. It moves and changes with its data (while playing too).
**Cast Shadows** is whether it casts them. The terrain is on its entity's layer.

## From scripts

`Terrain` reads the ground anywhere over the terrains (`Terrain.height_at(x, z)`), and its
brushes change it while playing: craters, footprints, tracks. See
[Terrain in scripting](../scripting/terrain.md). What scripts change isn't saved: Stop puts
the terrains back as their files are.
