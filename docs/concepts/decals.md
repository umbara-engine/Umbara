# Decals

A **Decal** lays a picture on whatever is inside a box: bullet holes, stains, scorch marks,
road markings, posters, blood. Add one with *Create > Effects > Decal* (it's made looking
down, onto the floor), or *Add Component*.

The box is the entity's place and turn, **Size** meters across (width, height, and **depth**:
how far along its forward it reaches). It projects along its **forward (-Z)**: it lands on the
surfaces inside it that face back towards it. To put one on a wall where a shot hit, place it
at the point and turn it to look into the surface:

```lua
hole.transform.position = hit.point
hole.transform:look_at(hit.point - hit.normal)
```

## What it shows

- **Texture**, tinted by **Color** and faded by **Opacity**, its alpha cutting its shape:
  drawn lit, as the surface under it is lit (the sun and its shadows, the sky, the lights
  near it).
- **Material**: a material instead; its main colour and picture are used (the texture, if
  set, goes over its picture).

Surfaces turned away from the decal get it fainter, and those facing away not at all, so it
doesn't smear down the sides of what it covers.

## What it lands on

Every opaque surface inside its box whose **Mesh Renderer** has **Receive Decals** on (the
default), animated characters too. Turn it off on what shouldn't be marked: characters that
walk through a puddle's box, moving platforms, glass. Transparent surfaces never get decals.

## How it works

Decals are drawn on the GPU, after opaque objects and before transparent ones: each decal's
box is drawn over the image, and each pixel it covers finds the surface there from the depth
image and takes the picture if that's inside the box. They cost nothing to move or to place
by the hundred (each is a box drawn; the more of the screen they cover, the more it costs),
and they follow whatever is under them as it moves or animates (a decal on a door that opens
stays in its box, so the door slides out from under it: parent the decal to the door instead).
The Profiler shows their cost as *Decals*.
