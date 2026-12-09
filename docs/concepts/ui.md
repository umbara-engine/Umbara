# Game UI

A game's interface (menus, scores, health bars, buttons) is drawn over the camera's image, in
screen space. It's made of entities with UI components under a **Canvas**. **Create > UI**
makes a canvas, a text, an image, a line or a button (a canvas comes with the first element if
there isn't one above). Scripts make them too ([Interface from scripts](#interface-from-scripts)).

The **Game** view shows the interface as the game will, in edit mode too: change an element in
the Inspector and see it at once. The Scene view doesn't show it.

## Canvas

The root of an interface. Its elements are laid out in **reference pixels**, which its
*Scale Mode* turns into the screen's:

- **Scale With Screen Size**: the *Reference Width* by *Reference Height* fills the screen,
  whatever the resolution, so the interface keeps its proportions from a laptop to a 4K
  screen. *Match Width Or Height* says which counts when the screen's shape differs from the
  reference's: 0 its width (the interface fits a narrow screen's width), 1 its height (the
  default: 1080 reference pixels fill the height and the width follows), or in between
  (blended logarithmically: at 0.5, a screen twice as wide and half as tall keeps the scale).
- **Constant Scale**: a reference pixel is *Scale Factor* screen pixels at any resolution, so
  a bigger screen fits more of the world around the interface.

Canvases with a higher *Sort Order* draw over the rest.

A canvas whose *Render Mode* is **World** is in the world instead: at its entity, facing the
camera, *Reference Width* by *Reference Height* reference pixels, *Pixels Per Unit* of them to
a meter: smaller as it's farther. For what belongs to something in the world: a name over a
character's head, a health bar, a price tag. World canvases draw under the screen's (the
farthest first), and their elements are used like any other.

## UI Rect

Where an element is in its parent's rectangle (the canvas's, or its parent element's):

| Field | Meaning |
|---|---|
| Anchor Min, Anchor Max | Points of the parent, as fractions from its top left (0, 0) to its bottom right (1, 1). Together, the element keeps its size and moves with that point: (1, 0) is the top right corner. Apart, it stretches with the parent between them: (0, 1) to (1, 1) is the bottom edge. |
| Pivot | The point of the element its *Position* places (0.5, 0.5 is its centre, (1, 0) its top right). |
| Position | How far its pivot is from where the anchors put it (reference pixels, y down). |
| Size | Its size (reference pixels); when the anchors are apart, added to their span: a size of (-40, 0) between anchors (0, 0) and (1, 0) leaves 20 pixels on each side. |

The **Anchors** button above the fields opens the sixteen usual presets: top, middle, bottom or
stretched, by left, centre, right or stretched. A click sets the anchors; with **Shift** it
also puts the pivot there, with **Alt** the position too (and, when stretched, a size that
fills the parent).

Elements are drawn in the Hierarchy's order, children over their parent. An entity without a UI
Rect under a canvas groups its children in its parent's rectangle. A UI element's Transform
means nothing, so the Inspector hides it.

## UI Image

A picture over the element's rectangle: its *Texture* stretched, tinted by *Color* (its
alpha: the opacity); without a texture, a plain colour, with rounded corners if *Corner
Radius* says so. The interface's colours all carry their opacity this way.
Panels, backgrounds, icons, health bars (a stretched image whose size a script changes). An
image takes the pointer: the game doesn't get the clicks over it. Turn off *Raycast Target*
for what only shows (a crosshair in the middle of the screen, a frame), so clicks go through
to the game; a button's image always takes them.

*Image Type* says how the texture covers the rectangle:

| Type | What it does |
|---|---|
| **Simple** | The texture stretched over it; with *Preserve Aspect*, as big as fits at its own proportions, centred. |
| **Sliced** | Nine slices: the texture's borders (*Border Left*, *Right*, *Top*, *Bottom*, in its pixels) keep their size and the middle stretches, so one small texture makes panels and buttons of any size. *Fill Center* off draws only the frame. Borders shrink together where the rectangle is smaller than they are. |
| **Tiled** | The texture repeated at its size, the last row and column cut. |
| **Filled** | Part of it shown, *Fill Amount* from 0 to 1: a bar (*Fill Method* Horizontal or Vertical, growing from its *Fill Origin* side) or a dial (Radial, round the middle from the origin's side, *Fill Clockwise* or not). Health bars, cooldowns, loading rings. Without a texture, a plain colour fills the same way. |

An `.svg` texture is drawn at the size the image takes on screen, so icons and shapes stay
sharp at any resolution and any canvas scale (in Sliced and Tiled images its borders and tiles
are in its own units).

*Pixel Scale* is how many reference pixels a texture pixel takes in Sliced and Tiled images (2:
borders and tiles twice as big). Scripts animate fills through the component:
`self.entity:get_component("UiImage").fill_amount = health / max_health`.

## UI Text

Text in the element's rectangle: *Text*, *Font*, *Font Size* (reference pixels), *Color* (with
its opacity), *Alignment* (left, centre, right or justified, and top, middle or bottom: two
groups of buttons on one row) and *Wrap* (break lines at the rectangle's width).

Its glyphs are drawn from multi-channel distance fields: sharp at any size and any canvas
scale, their corners kept, and cheap to outline, shadow or make glow (with
[UI Effects](#ui-effects)). Text is shaped as its font says (kerning, ligatures, Arabic,
Devanagari and other scripts that join or reorder letters), right-to-left text (Hebrew, Arabic)
runs right to left, and lines break at spaces, between ideographs and, in a word too long for a
line, anywhere. A rectangle without a width doesn't break lines: the text runs from where it's
anchored (left, centre or right), as wide as it needs.

*Font* is a `.ttf` or `.otf` file from `Assets/`, or a [font family](#font-families) (drop it on
the field); without one, text uses the engine's font (Inter). Letters a font lacks come from
its family's fallbacks, then Inter, then emoji fonts. Selecting a font in the Project panel
previews it. UI Input Fields have a *Font* too, and scripts can set either
(`text.font = "<the font's GUID>"`).

- *Overflow*: what doesn't fit the rectangle is drawn past it (**Overflow**), its lines below
  left out (**Truncate**), or cut ending in `…` (**Ellipsis**; also a line too long without
  *Wrap*).
- *Auto Size*: the biggest size between *Min Size* and *Max Size* that fits the rectangle.
- *Character Spacing* and *Word Spacing* (hundredths of the font size), *Line Spacing*
  (hundredths of a line) and *Paragraph Spacing* (reference pixels, after each `\n`).
- *Visible Characters*: only that many shown (a typewriter: raise it from a script); their
  places are kept, so nothing moves as they appear. Negative: all.
- *Rich Text*, on by default: tags in the text style it (below). Off: shown as they are.
- *Style Sheet* and *Style*: a [text style sheet](#text-style-sheets) whose styles, fonts and
  sprites the tags may name, and a style of it over the whole text.

### Rich text

| Tag | Does |
|---|---|
| `<b>`, `<i>`, `<u>`, `<s>` | Bold, italic, underlined, struck through (bold and italic from the family's faces, or made: thickened, slanted). |
| `<color=#ffcc00>`, `<color=red>` | Its colour (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa` or a name). `<alpha=#80>`: its opacity. |
| `<size=48>`, `<size=150%>`, `<size=+4>`, `<size=0.8em>` | Its size: reference pixels, a share of the text's, a few pixels more or less. |
| `<font=Titles>` | Another font: one the style sheet names, or a GUID. |
| `<style=Title>` | A style sheet's style. |
| `<mspace=0.6em>` | Every character this wide: a timer's digits don't jump. |
| `<cspace=2>` | Extra space after each character (pixels, or `em`). |
| `<line-height=120%>`, `<align=right>` | The lines starting inside it: their height, their alignment (`left`, `center`, `right`, `justify`). |
| `<sup>`, `<sub>` | Raised or lowered, smaller. |
| `<mark=#ffff0060>` | A highlight behind it. |
| `<nobr>` | No line breaks inside. `<br>` breaks a line (without starting a paragraph). |
| `<sprite=coin>` | A style sheet's picture, as tall as the text, in the line. |
| `<link=shop>…</link>` | Clickable: the text's scripts hear `on_link("shop")` when it's clicked. |
| `<wave>`, `<wave=0.3>`, `<shake>`, `<rainbow>` | Characters bobbing up and down, jittering, cycling colours. |

Tags close with `</b>`, `</color>`… (the innermost of that name). A tag it doesn't know is shown
as it is, so `2<3` stays `2<3`; `\<` always writes a `<`.

### Font families

A font family (`.ufont`, *Create > Font Family* in the Project panel) names a font's faces:
*Regular*, *Bold*, *Italic* and *Bold Italic* (each a `.ttf`/`.otf`), and *Fallbacks*: fonts to
take characters it lacks from, in order (another alphabet, symbols). Text names the family as it
would a font; `<b>` and `<i>` take its faces, and a face it lacks is made from the regular one.

### Text style sheets

A text style sheet (`.utextstyle`, *Create > Text Style Sheet*) holds, by name:

- *Styles*: the tags each stands for (`<b><size=150%>`), used as `<style=Name>` or as a text's
  whole *Style*.
- *Fonts*: what `<font=Name>` means.
- *Sprites*: the textures (or sprite sheet frames) `<sprite=Name>` places.

## UI Line

Lines drawn in the element's rectangle: a polyline through its *Points*, or a smooth curve
through them. Charts and graphs, paths and routes, outlines, a gauge's arc, dashed guides.
**Create > UI > Line** makes one.

*Space* says what the points' numbers are:

| Space | Points |
|---|---|
| **Normalized** | Shares of the rectangle: (0, 0) its top left, (1, 1) its bottom right. The line stretches with it. |
| **Pixels** | Reference pixels from its top left (y down): shapes that keep theirs (a circle stays round). |
| **Data** | Values between *Data Min* (the rectangle's bottom left) and *Data Max* (its top right), y up: a chart's points as they are (`(time, speed)`), the range its axes show. A chart is drawn only inside its rectangle: points past its range (a scrolling chart's oldest) are cut at its edges. |

| Field | Meaning |
|---|---|
| Closed | The last point joins the first. |
| Smooth | A curve through the points (Catmull-Rom) instead of straight segments. |
| Width, Color | Reference pixels; the colour with its opacity. |
| Use Gradient, Gradient | Its colour along its length from the gradient instead (times the colour's opacity). |
| Round Caps | Rounded ends, and dashes'. |
| Dash Length, Dash Gap | Dashes this long with gaps this long between (reference pixels); 0: solid. |
| Trim Start, Trim End | The part of its length drawn (0 to 1): a line drawing itself, a progress arc. |
| Fill, Fill Color | **Below**: down to the rectangle's bottom (an area chart). **Baseline**: to *Baseline* (in the points' space: above and below a zero line). **Inside**: the shape it closes round (concave ones too). |
| Markers, Marker Size, Marker Color | A dot at each point (of those given, not of the curve between them). |

A line doesn't take the pointer. Masks cut it, as anything else.

## UI Effects

Effects on an element's image and text, all sharp at any size (each colour with its
opacity):

| Effect | On an image | On text |
|---|---|---|
| *Shadow* (*Color*, *Offset*, *Softness*, *Spread*) | A drop shadow of its rounded rectangle. | Of its glyphs. |
| *Outline* (*Width*, *Position* inside, centred or outside) | Along its edge. | Around its glyphs. |
| *Glow* (*Size*) | Light falling off around it. | Around its glyphs. |
| *Inner Shadow* (*Size*) | Darkness along its inside edges (a pressed button, a well). | |
| *Gradient* (*Gradient Colors*, *Kind* linear or radial, *Angle*) | Its colour times the gradient's: every key's colour and opacity, edited as gradients are (keys along a bar). | Its glyphs' colour times the gradient's, across the text's box. |
| *Background Blur* (**Blur** or **Glass**, *Blur Radius*, *Backdrop Saturation*, *Tint Color*) | The game behind it: blurred (frosted, more saturated and tinted as you choose), or seen through liquid glass (below). | |

**Glass** is liquid glass: a clear slab whose rim curves like a lens. Its flat middle shows the
game behind as it is (a little blurred, more saturated, tinted); across its rim (*Rim Width*,
reference pixels) what's behind bends along the curve: by *Refraction* (reference pixels)
pulled in from around the element, or, below 0, magnified. *Dispersion* splits the colours
where it bends, and its rim catches the light (*Highlight*): a thin bright edge, brightest
facing *Light Angle* (degrees round from the right; 90: from above) and softer on the far
side. Round shapes look best: a *Corner Radius* at least as big as the rim.

The image's shape is its rectangle with its *Corner Radius*. A textured image takes the shadow,
glow and blur behind it and the inner shadow and outline over it; a plain colour is drawn with
all of them. Text glows, shadows and outlines reach at most a quarter of its font size.

## 3D Text

Text standing in the world (*Entity > 3D Object > 3D Text*): a sign, a label over a
character, a score floating over a goal. It's drawn with the scene, behind what's in front of
it, from the same distance fields as interface text (sharp from any distance), centred on its
entity: *Text* (with rich text), *Font*, *Font Size* (meters), *Color* (with its opacity), *Align*,
*Max Width* (meters; lines break there, 0: only where the text breaks them), *Line Spacing*,
*Style Sheet*, an *Outline*, *Face Camera* (it turns towards the camera about its centre) and
*Double Sided* (seen from behind too). It isn't lit and casts no shadow.

## UI Button

Makes an element clickable: when it's pressed and released over it, its scripts'
`on_click` runs. It colours the element's image by its state: *Normal Color*, *Hover Color*,
*Pressed Color*, and *Disabled Color* when it isn't *Interactable* (then it doesn't react).
The image's own colour is multiplied by these, so a white image takes them as they are.

```lua
local StartButton = GameScript()

function StartButton:on_click()
    Scene.load("Level1")
end

return StartButton
```

### Calling functions from the Inspector

Without a script on the button, its **On Click** list can call functions of scripts on any
entity: **+** adds a call. Each call has:

- *Target*: the entity whose scripts it calls. None means the element itself.
- *Function*: chosen from the target's scripts (`Door › open`). The script's own functions
  are listed, not its lifecycle (`start`, `update`…) or those starting with `_`.
- *Argument*: what the function is given (`function(self, argument)`). It can be nothing, a
  *Bool*, *Number* or *Text* written there, or the **Event Value**: a toggle's on, a slider's
  value, a field's text or a dropdown's option.

Calls run after the element's own scripts hear the event, in the list's order. Toggles,
sliders, input fields and dropdowns have the same **On Value Changed** list, and input fields
also **On Submit**. A copied or duplicated menu's calls point at the copies of the entities
copied with it.

Scripts change any element through its components:

```lua
local Score = GameScript()
Score.points = 0

function Score:add(n: number)
    self.points += n
    self.entity:get_component("UiText").text = `Score: {self.points}`
end

return Score
```

## UI Toggle, UI Slider, UI Input Field

- **UI Toggle**: a check box at the left of its rectangle (a child text labels it, as **Create
  > UI > Toggle** makes it). A click flips *Is On*; scripts hear `on_value_changed(is_on)`.
- **UI Slider**: a bar across its rectangle with a handle. Dragging sets *Value* between *Min*
  and *Max* (only whole numbers with *Whole Numbers*); scripts hear `on_value_changed(value)`.
- **UI Input Field**: a box to type into. Click it (or select it and press Enter) and type;
  Backspace deletes, Enter ends. *Placeholder* shows while it's empty, *Max Length* limits it.
  Scripts hear `on_value_changed(text)` as it changes and `on_submit(text)` on Enter.

## UI Layout and UI Scroll

- **UI Layout** stacks its element's children in a **Vertical** column or a **Horizontal**
  row, *Spacing* apart, inside *Padding*: their UI Rects' sizes count, their anchors and
  positions don't. *Align* puts them at the start, centre or end across, or **Stretch**es them
  to fill it (a list's full width).
- **UI Scroll** shows its element's children through its rectangle, cut at its edges, and the
  wheel scrolls them (vertically, or horizontally). **Create > UI > Scroll View** makes one with
  a vertical layout: add children and they stack and scroll.

## UI Mask

Cuts everything under its element (its children, all the way down) to the element's shape:
its rectangle, with its UI Image's *Corner Radius*. A radius of half its size makes a circle:
a round portrait, a minimap. What's cut away isn't drawn and doesn't take the pointer.

- *Show Mask Graphic*: its own UI Image is drawn too. Off, it only shapes the mask.
- *Softness* (reference pixels): what it shows fades in over that much inside its edge, as
  a list's rows fading at the top and bottom of a scroll view. 0 is a sharp edge.

A mask inside another cuts to both rectangles, and to the nearer rounded or soft shape of
the two. A UI Scroll with a UI Mask scrolls inside rounded corners.

## UI Group

Fades everything under its element (itself included) by its *Alpha*, and can turn off their
use (*Interactable*) or their taking the pointer at all (*Blocks Pointer*: off, clicks go
through to what's behind, or to the game). Groups multiply down the hierarchy, unless one
*Ignores Parent Groups*. A menu fades in by its group's alpha; a panel behind a dialog stops
being usable while the dialog shows.

## UI Dropdown

A choice from a list: it shows the option chosen and an arrow; clicked, its list opens under
it (above it, near the screen's bottom), and the option clicked is its *Value* (from 1; 0 is
none). The arrows move along the open list and Enter chooses. Its scripts hear
`on_value_changed(index)`. **Create > UI > Dropdown** makes one; *Options* are its list.
Scripts read its `options` as a list of texts and set them as a whole
(`dropdown.options = { "1280 × 720", "1920 × 1080" }`): a resolution menu filled as the game
starts.

## Pointer events

An element under the pointer hears what it does, on its entity's scripts (or, when they don't
listen, the first parent's that does): `on_pointer_enter`, `on_pointer_exit`,
`on_pointer_down`, `on_pointer_up`, `on_pointer_click` (pressed and released without
dragging), `on_begin_drag`, `on_drag` and `on_end_drag`. The element is the topmost that takes
the pointer: an image with *Raycast Target*, a control, a scroll area. Each gets
`{ position, delta }`: where the pointer is (screen pixels) and how far it moved (the
element's reference pixels: what moves its UI Rect along).

```lua
-- A window dragged by its title bar.
local Title = GameScript()
Title.window = Entity()

function Title:on_drag(p: PointerEvent)
    local rect = self.window:get_component("UI Rect")
    rect.position = rect.position + p.delta
end

return Title
```

## Keyboard and gamepads

The arrows (or a gamepad's d-pad) select the nearest element that way, outlined (a button
with *Focus Ring* off shows it by its *Hover Color* alone); Enter, Space
or the gamepad's south button presses it (a button clicks, a toggle flips, an input field
starts typing). A selected slider moves with left and right. The first arrow press selects the
first element.

Scripts read and set it: `UI.focused` is the element selected, `UI.focus(entity)` selects one
(`nil`: none), as a menu does when it opens. `UI.hovered` is the element under the pointer and
`UI.pointer_over_ui` whether the pointer is over the interface.

## Interface from scripts

`UI` makes interface while the game runs: each element an entity with its UI Rect, under a
canvas or another element.

| Function | Makes |
|---|---|
| `UI.canvas(props?)` | A canvas at the top of the scene (screen space, scaled with it from 1920 × 1080). |
| `UI.element(parent, props?)` | An element with nothing drawn: a group to place others in. |
| `UI.image(parent, props?)` | An image (it lets clicks through unless `raycast_target = true`). |
| `UI.text(parent, props?)` | A text. |
| `UI.line(parent, props?)` | A [UI Line](#ui-line). |
| `UI.button(parent, props?)` | A [button](#ui-button) with `text` in it (`font_size`, `text_color`); `on_click` is called when it's clicked. |
| `UI.toggle(parent, props?)` | A [toggle](#ui-toggle-ui-slider-ui-input-field) with `text` beside it; `on_value_changed(is_on)`. |
| `UI.slider(parent, props?)` | A [slider](#ui-toggle-ui-slider-ui-input-field) (`min`, `max`, `value`…); `on_value_changed(value)`. |
| `UI.dropdown(parent, props?)` | A [dropdown](#ui-dropdown) of `options` (texts; `value` from 1); `on_value_changed(index)`. |

`props` places it and sets its component's fields:

- `name`; `anchor`: a preset (`"top_left"`, `"top"`, `"top_right"`, `"left"`, `"center"`,
  `"right"`, `"bottom_left"`, `"bottom"`, `"bottom_right"`, or stretched: `"stretch"`,
  `"stretch_top"`, `"stretch_bottom"`, `"stretch_left"`, `"stretch_right"`,
  `"stretch_horizontal"`, `"stretch_vertical"`), a point, or `{ min = , max = }`; `pivot`
  (the preset's point unless given), `position`, `size` (a stretched element's is added to
  its span, 0 unless given).
- `effects`: a table of [UI Effects](#ui-effects)' fields (`{ shadow = true, blur_radius = 12 }`),
  for any of them (a button's, a toggle's… too).
- Any other key is the component's field: an image's `color`, `alpha`, `texture`,
  `corner_radius`…; a text's `text`, `font_size`, `align`…; a line's `points`, `space`,
  `width`, `fill`…, as the Inspector names them. One it doesn't have is an error.

And points for lines: `UI.arc(center, radius, from, to, segments?)` (degrees, 0 to the right,
growing clockwise as y goes down; `radius` a number, or a vector for an ellipse),
`UI.circle(center, radius, segments?)`, and `UI.add_point(line, point, max?)`, which adds a
point to a UI Line's and keeps at most `max` (the oldest go): a chart scrolling as values come.

```lua
--!strict
local Telemetry = GameScript()

function Telemetry:start()
    local canvas = UI.canvas()
    local panel = UI.image(canvas, {
        anchor = "top_right", position = vector.create(-24, 24, 0), size = vector.create(420, 160, 0),
        color = Color(0, 0, 0), alpha = 0.45, corner_radius = 12,
        effects = { background_blur = "Blur", blur_radius = 12 },
    })
    UI.text(panel, { anchor = "stretch_top", size = vector.create(-24, 32, 0), text = "SPEED", font_size = 18 })
    -- The last 10 seconds of speed, 0 to 300 km/h, filled under.
    self._speed = UI.line(panel, {
        anchor = "stretch", size = vector.create(-24, -48, 0), position = vector.create(0, 12, 0),
        space = "Data", data_min = vector.create(0, 0, 0), data_max = vector.create(10, 300, 0),
        smooth = true, width = 2, fill = "Below", fill_color = Color(1, 1, 1), points = {},
    })
    self._t = 0
end

function Telemetry:update(dt: number)
    self._t += dt
    local car = Scene.find("Car")
    local kph = if car then vector.magnitude(car.rigidbody.velocity) * 3.6 else 0
    UI.add_point(self._speed, vector.create(self._t, kph, 0), 600)
    -- The window slides with time.
    local line = self._speed:get_component("UI Line")
    line.data_min = vector.create(self._t - 10, 0, 0)
    line.data_max = vector.create(self._t, 300, 0)
end

return Telemetry
```

## The interface and the game

What the interface takes, the game doesn't see: clicks over an element (an image, a control, a
scroll area) don't reach scripts' `Input`, nor do keys while an input field is being typed
into. Text alone doesn't block clicks.
