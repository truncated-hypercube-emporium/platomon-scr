# platomon 1.4.0

A terminal system monitor: one path-traced polyhedron per metric, rendered in monochrome ASCII on
concentric rings. Each solid's scale and spin follow its metric; the frame rate (5–150 fps) follows
total activity.

Keys: `s` toggles the stats bar, `l` the legend, `w` the wireframe overlay, `t` the tags, `F1` the debug panel over the left half of the picture (the command line, version and build features, frame rate against its target, render, compose and write times with their peaks, the quality governor's level and load, the renderer in use, CPU or GPU, and the scene and look options); `q` / `Esc` / `Ctrl-C` quit. In the screensaver (and its preview), `F1` shows the same panel over the left half of the screen, in a font of its own (a sixtieth of the screen's height, never smaller than the text, so it stays readable over fine text and at high resolutions), with the CPU budget, text size and draw and present times, instead of ending it; any other key still ends it.

## Launch parameters

```
platomon [OPTIONS]
```

| Option | Syntax | Default |
|---|---|---|
| **General** | | |
| `--config` | `PATH` | `<config dir>/platomon/config.toml` if present |
| `--list` | `solids\|metrics\|aspects\|sensors\|patterns\|gradients` | prints IDs (sensors: this machine's disks/adapters; gradients: colour swatches) and exits |
| `--print-config` | flag | print effective config as TOML |
| `--snapshot` | `COLSxROWS` | render one frame to stdout, no terminal needed |
| `--snapshot-time` | seconds of animation to simulate first | 0.3 |
| `--perf-log` | `PATH`: one CSV line per second (fps, quality, render/write/wait ms, KB per frame, grid) | off |
| `--stats` | flag | stats bar visible at start |
| **Metrics & solids** | | |
| `--show` | `METRIC[,METRIC…]`, max 16 | `cpu,ram,disk,net,gpu` |
| `--solid` | `METRIC=SOLID`, repeatable | built-in mapping |
| `--ring` | `METRIC=N`, repeatable (0 = innermost ring or shell) | automatic |
| `--bind` | `SHAPE\|SIZE\|SPIN\|COLOUR\|COMPLEXITY[\|CURVATURE[\|TRUNCATION[\|EXPANSION]]]`, repeatable, max 12: one solid with its own inputs, replacing `--show` (see *Per-solid inputs*) | off |
| `--delta-period` | seconds a `delta:` input measures the change over, 1–600 | `10` |
| `--curvature` | -10..10: the curvature of every solid that sets none of its own (-10 dished faces, hyperboloid-like; 0 flat; 10 spherical) | `0` |
| `--truncation` | 0..1: the truncation of every solid that sets none of its own (0 none; 1 every corner cut down to its edges' midpoints) | `0` |
| `--split-cpu` | one solid per logical core for each solid the whole CPU drives (32 solids at most) | off |
| `--layout` | `rings` (on the ground), `sphere` (concentric spherical shells), `line` (one evenly spaced row), `stack` (one above another in the centre), `orbit` (one solid in the centre, the others orbiting it) `solar` (a solar system: a sun, planets and moons; see *Solar layout*) or `bounce` (every solid hopping back and forth on an arc; see *Bounce layout*) | `rings` |
| `--ordering` | which solid takes which place: `listed` (metric order), `simple` (simplest first), `complex` (most complex first) or `random` | `listed` |
| `--spacing` | neighbour spacing as a multiple of the standard, 0.25–4 (orbits: 10% × this of their radius apart) | `1` |
| `--distance-scale` | each solid's size times 1 + N × (nearest neighbour's distance ÷ standard spacing − 1), −2–2; 0 = off | `0` |
| `--solar-sun` | solar layout: a glowing sun light inside the busiest solid; every solid orbits the empty centre | off |
| `--orbit-center` | orbit layout: the solid in the centre, `cpu`, `ram`, `net`, `disk`, `size` (largest now) or `spin` (fastest now) | `cpu` |
| `--orbit-velocity` | orbit layout: angular speed of the innermost orbit, radians/s, 0.05–2 | `0.35` |
| `--orbit-inclination` | orbit layout: tilt of the orbits, degrees, 0–90 | `15` |
| `--orbit-eccentricity` | orbit layout: 0 = circles, up to 0.8 = long ellipses | `0.15` |
| `--orbit-variation` | orbit layout: how much each orbit's spacing, speed, tilt, shape and direction differ, 0–1 | `0.3` |
| `--solar-planet-inner` | solar layout: the innermost planet's size, as a share of the sun's, 0.1–1 | `0.85` |
| `--solar-planet-outer` | solar layout: the outermost planet's size, as a share of the sun's, 0.1–1 | `0.45` |
| `--solar-moon` | solar layout: a moon's size, as a share of its planet's, 0.1–1 | `0.6` |
| `--bounce-mode` | bounce layout: the paths `centre` (through the middle), `offset` (beside it, at right angles to the centre) or `both` (alternately); or straight up and down in place, `wave` (one after another round the circle) or `together` | `centre` |
| `--bounce-height` | bounce layout: how high a hop rises above where it lands, world units, 0.5–12 | `4` |
| `--bounce-period` | bounce layout: seconds per hop, 0.5–8 | `2.5` |
| `--bounce-offset` | bounce layout: an offset path's distance from the centre, as a share of the circle's radius, 0.1–0.9 | `0.5` |
| `--bounce-response` | bounce layout: how much a solid's load sets its hops' height, 0–1 (0 = all full height) | `0.5` |
| **Rendering** | | |
| `--spp` | `N` (1–64) | 2 |
| `--bounces` | `N` (0–8) | 2 |
| `--fps-min` / `--fps-max` | `FPS` | 5 / 150 |
| `--fps-invert` | flag: idle runs at `--fps-max`, full load at `--fps-min` | off |
| `--ramp` | `STR`, darkest first (any length ≥ 2) | `" .,:;-~=+*ox#%&@"` (16 levels) |
| `--char-aspect` | cell width ÷ height | 0.5 |
| `--gpu` | flag: **Space heater**, render on the GPU through Vulkan 1.1 (builds with `--features gpu`); every floor pattern (PCs without Vulkan render on the CPU); `--snapshot` says on stderr which device rendered it and how long it took | off |
| **Display ratio** | | |
| `--aspect` | `fill`, preset or `W:H` | `fill` |
| `--aspect-mode` | `letterbox\|crop` | `letterbox` |
| **Camera** | | |
| `--camera` | `static\|orbit\|focus\|tilt\|resonance\|pendulum\|figure8\|swoop\|ellipse` (focus: glide toward the busiest solid; tilt: orbit while rising 20–80° and back; resonance: orbit with three 20° waves per turn; the last four are looping tracks, see *Looping camera tracks*) | `static` |
| `--camera-fov` | the camera's vertical field of view, degrees, 10–120 (the horizontal widens with it) | 30 |
| `--dyn-lights` | 0..10 small coloured lights moving among the solids (see *Dynamic lights*) | `0` |
| `--light-motion` | `random`, `orbit`, `pogo`, `trailing` or `leading`: how the dynamic lights move | `random` |
| `--light-colors` | the dynamic lights' colours: `rainbow` or another gradient preset, `white`, or `match` (the solids' gradient) | `rainbow` |
| `--light-style` | `gradient`, `circle` or `invisible`: how the dynamic lights themselves look | `circle` |
| `--light-intensity` | the dynamic lights' brightness, `1` to `15` times the standard | `1` |
| `--no-floor-clearance` | flag: solids rest just above the floor instead of floating so their largest halo clears it | off |
| `--far-ground` | flag: extended floor, drawn 8x further out toward the horizon; past the normal distance it is shaded in closed form (averaged pattern, exact light, no sampling), about +0–0.4 ms per frame | off |
| `--tag-fixed-length` | flag (beside, below and trailing tags): tag leader lines keep one length, following each solid as it grows and shrinks, and only lengthen to keep a tag off another solid | off |
| `--tag-place` | where tags go: `circle` (round the picture's centre, nearest each solid), `beside`, `corner` (stacked in the corners), `below` or `trailing` (behind moving solids) | `circle` |
| `--auto-distance` | flag: dynamic camera, following the solids' average position and moving in and out so every solid stays in frame (all cameras but focus) | off |
| `--focus-zoom` | `0..1`: 0 = only turn toward the busiest solid, 1 = close-up | 0.6 |
| `--focus-tau` | glide time constant, seconds | 1.5 |
| `--explode-radius` | how far a solid's faces fly at its Expansion input's full load, as a share of the solid's diameter, 0–2 | 0.75 |
| `--orbit-period` | seconds per revolution | 60 |
| `--orbit-dir` | `random\|cw\|ccw` (seen from above) | `random` |
| `--orbit-radius` | world units | fit to layout |
| `--orbit-height` | world units | fit to layout |
| `--orbit-bob` | vertical drift amplitude, 0 = level | 0.3 |
| `--seed` | `U64`, makes `random` repeatable | random |
| **Background** | | |
| `--bg-lum` | `0..10`: 5 = original, **0 = no background surface** | 5 |
| `--bg-pattern` | `solid\|checker\|diamond\|brick\|triangles\|hex\|radial\|quasicrystal\|rain\|ocean\|fractal\|carpet\|clouds\|polka\|voronoi` (`julia`, the old name of `fractal`, still works) | `solid` |
| `--bg-contrast` | `0..1`, tile tone spread around `--bg-lum` | 0.5 |
| `--bg-scale` | tile size, world units (a full-size solid is 2 across) | 1.0 |
| `--bg-scroll` | `DX:DY` world units/s across the floor (the x, y plane; z is up, +y away from the camera's starting view), e.g. `0.5:0` or `-0.2:0.3` | `0:0` |
| `--bg-sway` | radius of a circular back-and-forth translation; 0 = off | 0 |
| `--bg-sway-period` | seconds per sway cycle | 10 |
| `--bg-rotate` | `off\|cw\|ccw`, about the camera's focal point (seen from above) | `off` |
| `--bg-rotate-period` | seconds per revolution | 60 |
| `--bg-waves` | quasicrystal: plane waves, 3..24 (its rotational symmetry) | 7 |
| `--bg-wave-speed` | flow of the moving patterns: the quasicrystal's wave phase speed, radians/s (0 = still, negative = reverse); rain, ocean, the fractal's Julia set and clouds move in proportion (0.6 = their natural pace) | 0.6 |
| `--bg-drops` | rain: raindrops rippling at once, 1..48 | 12 |
| `--bg-ripple`, `--bg-drop-life` | rain: distance between ripples (tiles); seconds a drop's rings last | 0.9, 4.5 |
| `--bg-wind`, `--bg-chop` | ocean: wind direction (degrees); crest sharpness (0 = plain sine waves) | 30, 0.6 |
| `--bg-fractal` | fractal: `julia\|mandelbrot\|burningship\|newton\|sierpinski` | `julia` |
| `--bg-zoom`, `--bg-zoom-rate` | fractal: zoom into it forever; how fast, doublings of magnification a minute (0.5–60) | off, 6 |
| `--bg-cycle` | colour cycling of any pattern but solid: cycles a minute through the palette (negative: backwards; up to 60) | 0 (off) |
| `--bg-sound` | how the pattern's colours follow the sound (screensaver, with a sound source): `off\|pulse\|beat\|pitch` | `off` |
| `--bg-julia-shape`, `--bg-julia-iter` | fractal: radius of the circle the Julia set's constant drifts round; iterations at the top (edge detail; the zoom adds 5 a doubling) | 0.7885, 28 |
| `--bg-carpet-levels` | carpet: sizes of square cut out | 5 |
| `--bg-tri-colors` | triangles: how many tones (colours of the palette) the triangles take, 2–8; triangles sharing an edge never match | 2 |
| `--bg-cell-edge` | voronoi: width of the dark edges between cells, tiles 0–0.3 (0 = none) | 0.06 |
| `--bg-cell-cycle` | voronoi: how fast each cell's colour drifts through the palette, 0–4 (0 = fixed colours) | 1 |
| `--bg-octaves`, `--bg-roughness` | clouds: noise octaves; each finer octave's strength | 5, 0.5 |
| `--bg-sectors` | radial: sectors round the focal point | 12 |
| `--bg-dot-size`, `--bg-dot-spacing` | polka: each dot's size across and the distance between neighbouring dots, tiles | 0.5, 1 |
| `--bg-dot-variability` | polka: how much dot sizes and places vary, 0..1 (sizes from none to twice `--bg-dot-size`, each dot moved off its lattice point by up to half the spacing) | 0 |
| `--bg-invert-half` | polka: swap light and dark on one side of a line through the centre (the line turns with the floor, but doesn't scroll or sway) | off |
| **Overlays** | | |
| `--legend` | flag: corner panel with a wireframe of each solid and its metric | off |
| `--legend-size` | `1..5` font size: 1–2 terminal text, 3–5 block letters (1–3 cells per font pixel); icons grow with it | 2 |
| `--legend-opacity` | `0..1` panel background: 0 = see-through, 1 = solid | 0.85 |
| `--legend-pos` | `tl\|tr\|bl\|br` (or `top-left`, …) | `tl` |
| `--wireframe` | flag: each solid's visible edges drawn in inverted luminosity | off |
| **Colour** | | |
| `--color` | `off`, a preset (`--list gradients`) or 2+ hex stops, e.g. `"#000:#f80:#fff"` | `off` |
| `--color-by` | `lum` (brightness → gradient), `load` (each solid by its metric) or `spin` (each solid by its spin speed and direction) | `lum` |
| `--colors` | palette size: `16`, `32`, `64` or `128` colours per gradient | `16` |
| `--bg-color` | background colouring, independent of the solids: `auto`, `off`, `match` (the solids' gradient by brightness) or a gradient of its own | `auto` |
| `--color-reverse` | flag: run the gradient backwards | off |

Any `--legend-*` option turns the legend on. `--color-by` or `--color-reverse` without `--color`
picks a default gradient: `inferno` for `lum`, `traffic` for `load`.

The orbit circles the centroid of all solids and advances with wall-clock time, so its speed doesn't
depend on fps.

### Focus camera

`--camera focus` starts from the static overview and glides toward whichever solid's metric is
busiest, looking straight at it. It moves along the line from that solid back to the overview
position: `--focus-zoom 0` stays at overview distance and only turns, `1` comes in to a close-up
(5 units from the solid's centre). Movement is exponentially smoothed with `--focus-tau` seconds.
To stop the camera darting between near-equal metrics, a new solid must lead the current one by 5
percentage points for a full second before the camera switches.

### Tilt camera

`--camera tilt` orbits like `orbit` (one turn per `--orbit-period`, direction from `--orbit-dir`)
and at the same time lifts along a vertical arc over the orbit point, from 20° to 80° elevation
above the look-at point (never straight down at the floor), at the overview distance throughout.
The rise takes one orbital period, easing in and out; at each end it holds for half a period while
the orbit carries on, then travels back. It starts on its way up at the overview's elevation.

### Dynamic lights

`--dyn-lights N` (0–10; the screensaver's *Number of lights* slider in *Dynamic lights…*, like the rest below) adds
N small coloured lights that move among the solids, beside the scene's one big light. They light
whatever the camera sees first, with soft shadows from their small spheres, and a camera ray that
meets one sees its glow. Their colour tints what they light: each cell's colour (from the colour
gradient, or the plain ink in monochrome) moves toward the lights' mixed colour by the share of its
light they gave, at the same brightness, so the glyph or pixel still follows its luminance. Light
from them doesn't bounce on (that would cost one more shadow ray per light per bounce); each light
costs about one more shadow ray per sample.

- `--light-motion` (the *Light movement* drop-down): `random` wanders each light smoothly over and
  among the solids; `orbit` circles each round a solid of its own, on its own tilted orbit; `pogo`
  hops each from spot to spot in high arcs, touching down just above the floor; `trailing` keeps
  each behind a solid of its own along its way and `leading` ahead of it, swaying a little (a solid
  that stands still counts as heading round the centre, anticlockwise). Every solid gets a light
  before any gets a second.
- `--light-colors` (the *Light colours* drop-down): the lights' colours, spread
  evenly along a gradient (`rainbow`, the default, gives each its own hue; any preset from `--list
  gradients`), `white`, or `match` (the solids' gradient). Each is used at full brightness.
- `--light-style` (the *Light style* drop-down): how the lights themselves look; what they light is
  the same. `gradient` draws a soft radial glow over whatever is behind the light, at full
  radiance in a core a fifth of the light's size, falling with the 4th power of the distance
  outside and fading out at 2 light radii (further when brighter: x16 would reach twice as far);
  `circle` (the default) a solid disc;
  `invisible` nothing, only their light and shadows. The solar layout's sun is always a disc.
- A solid with a light inside it doesn't block that light: it lights what is outside, and shows
  through the solid's surface. Other solids cast shadows as ever.
- `--light-intensity` (the *Light intensity* slider, x1–x15): the lights' radiance as a multiple of
  the standard one. Light falls off with the square of distance, so x4 lights a surface twice as
  far away as brightly.
- *Light reactivity* (a check box; screensaver only, it listens to what the sound
  halo does): loudness sets the lights' brightness, from 15% of the light intensity in silence
  to all of it when loud, and pitch their colour: the sound's place on the spectrum (the
  tilt-corrected bands' centre of mass, smoothed over a third of a second and held through
  silence) picks a hue from red (bass) through yellow, green, cyan and blue to violet (treble),
  each light a slightly different shade. Off, they keep the *Light colours* and intensity as set.

Both renderers draw them, in characters and in discrete pixels.

### Floating solids and the extended floor

Solids float above the floor at a fixed height (rings) or with the whole sphere lifted, so that
even the largest sound halo (1.8x a solid's radius, the ±60% swing) stays clear of it; the camera
aims correspondingly higher. This is the *minimum floor distance* (on by default; `--no-floor-clearance`,
`floor_clearance=off` or the setting in the Appearance group turn it off): off, the solids rest just
above the floor at any size (they never touch it, but a large halo can dip into it). `--far-ground` draws the floor 8x further out, filling the band of sky
that wide layouts and low camera angles otherwise show at the horizon. Out there the pattern has
already faded to its mean tone and no solid's shadow reaches, so instead of sampling the light,
tracing shadow rays and bouncing, each far floor point gets the light's direct contribution in
closed form plus the averaged sky term: about 0–0.4 ms per frame at 640×240 cells.

**Seen from far above.** The floor's reach (`max_dist` in the config file, *Render distance* in the screensaver's Rendering
dialog; 50 by default, 8x with the extended floor) is a radius round the scene's centre measured across the floor, not a distance along each
ray, so a camera high above the floor (a large orbit height, the dynamic camera distance backing
out) sees the same floor as one near it; before, a camera more than 50 away lost the floor and then
the solids too. Solids are found however far away the camera is. The floor's outer 15% fades into
the background, so its edge is soft rather than a ragged circle. Patterns fade to their mean tone
by how much floor each character cell covers: the cell's angle (from the field of view and the
rendering resolution, so finer text keeps finer tiles) times the distance, stretched at grazing
angles, which removes the moiré and flicker where tiles shrink below a cell toward the horizon or
seen from high up.
### Dynamic camera distance

`--auto-distance` (*Dynamic camera distance* in the screensaver) keeps every solid in frame. The
camera looks at the solids' average position, gliding after it as they move (1 s), and moves in and
out along its line to that point. Each frame it finds the closest distance (0.35x to 6x the camera's
own) at which every solid's bounding sphere, at its current size (an exploding solid's as far as its
faces fly), fits inside the view with 10% to spare, and backs out at once when a solid would leave
the frame but comes back in gently (1.5 s). It works with every camera but focus, which keeps its own
close-ups.

### Resonance camera

`--camera resonance` orbits on a third-order (3:1) disc resonance: while it circles once, its
elevation rises and falls sinusoidally three times over a 20° range centred on the overview's
elevation, and its distance breathes ±8% in step, so the closed path is a three-lobed rosette that
repeats every orbit.

### Looping camera tracks

Four more cameras follow closed tracks that repeat seamlessly once per `--orbit-period`, always
looking at the solids and staying between 20° and 80° above them:

- `pendulum` (*Pendulum*): swings 70° to either side of the front and back, easing at each end.
- `figure8` (*Figure 8*): a figure eight in front of the solids, 50° to either side and 12° up and
  down, twice up and down per swing.
- `swoop` (*Swoop*): orbits while swooping, 20° lower and 25% closer on one side, as much higher and
  further back on the other.
- `ellipse` (*Ellipse*): orbits on an ellipse, 30% closer past two sides and 30% further past the
  other two.

### Line and stack layouts, ordering and spacing

`--layout line` puts the solids in one evenly spaced row along the ground, floating at the same
height as the rings; `--layout stack` sets them one above another in the centre, the lowest lifted
so its largest halo clears the floor, with the camera backed off to frame the column. `--ordering`
decides which solid takes which place: `listed` keeps the metric order, `simple` puts the simplest
solid (fewest edges, faces breaking ties) first and the most complex last, `complex` the reverse,
and `random` shuffles them (the same for a given seed). The first place is the inner ring's front,
the inner shell, the line's left end or the stack's bottom. `--spacing` scales the distance between
neighbours (and between rings and shells).

`--distance-scale N` (−2 to 2, default 0 = off) sizes each solid by the room around it: its size is
multiplied by 1 + N × (d ÷ the standard spacing − 1), where d is the distance to its nearest
neighbour, clamped to 0.2×–2.5×. A solid exactly the standard spacing from its neighbour keeps its
size; with a positive N, solids with more room grow and crowded ones shrink, and a negative N does
the reverse. It works in every layout (wider `--spacing` gives it more to work with); in the orbit
layout the distances change as the solids move, so their sizes change smoothly with them. Floating
heights and camera framing allow for the largest size it can give.

### Solar layout

`--layout solar` (*Solar* in the Layout drop-down) builds a solar system. The largest solid sits in
the centre as the sun. The larger half of the others orbit it as planets, the largest innermost,
on circular orbits that widen outward and slow as their radius to the power 1.5 (Kepler's third
law). The smaller half circle the planets as moons, about 2.4 times quicker, the largest moons
round the largest planets. The bodies get progressively smaller outward: the sun is full size, the
planets go evenly from 85% of it (the innermost) down to 45% (the outermost), and each moon is 60% of its
planet's size, 15% less again for each moon ring further out (never under 15% of the sun). The three
shares are the Layout dialog's *Inner planet size*, *Outer planet size* and *Moon size* sliders
(`--solar-planet-inner`, `--solar-planet-outer`, `--solar-moon`, 0.1 to 1 each; an outer size above the
inner one makes the planets grow outward), and the rings are spaced for them. A solid
that changes role glides to its new size. Roles follow the solids' sizes (their size inputs): a solid that has
outgrown another by a clear margin for 1.5 s swaps roles with it and glides to its new place on a
critically damped spring, so nothing jumps. Each moon's ring clears its planet and the ring inside
it, and a planet never meets the sun, another planet or its own moons while the roles hold (the
rings are spaced for each body at three quarters of its role's size, so the moons of neighbouring planets can
pass close, as crossing orbits do in the orbit layout). The orbit settings apply: `--orbit-velocity` (the innermost planet's speed),
`--orbit-inclination` (moons tilt half as much again) and `--orbit-variation` (each orbit's own
tilt, speed and starting point; above 0.5 every third planet goes the other way). Eccentricity
doesn't apply (the orbits are circles), nor does distance scaling (the rings are spaced for every
solid at full size).

`--solar-sun` (*Dynamic sun* in *Dynamic lights…*) puts a glowing sun light inside the busiest
solid (it glides over when another becomes the busiest), and every solid then orbits the empty
centre as a planet or a moon. The sun shines through its own solid's surface, lights what the
camera sees with soft shadows and tints it its warm colour, as the dynamic lights do (see *Dynamic
lights*). It swells and brightens with the system's mean activity, and the scene's own light dims
to half so the sun leads.

### Bounce layout

`--layout bounce` (*Bounce* in the Layout drop-down) sets every solid hopping back and forth
across the floor on a parabolic arc: it lands at one end of its path, leaves again at once and lands
at the other end, and so on. Seen from above, each path is a straight chord of a circle round the
centre of the floor, and the paths are spread evenly round it. `--bounce-mode` (*Bounce path* in
the Layout dialog) says where they run:

- `centre` (*Through the centre*): every path is a diameter, so every arc tops out right above the
  middle of the floor.
- `offset` (*Offset to the side*): every path is moved to the side of the centre by
  `--bounce-offset` (*Bounce offset*, a share of the circle's radius), still at right angles to the
  line from the centre, so every arc faces the middle.
- `both` (*Both (alternating)*): alternately one and the other.
- `wave` (*Vert. wave*): no path at all; every solid bounces straight up and down over its own
  spot round the circle (spaced a solid's width apart; one alone sits in the middle), one after
  another so a wave runs round the circle.
- `together` (*Vert. sync*): the same, all hopping at once.

Every hop takes the same time, `--bounce-period` seconds (*Bounce period* in *Tuning…*), so the
solids keep their places in the rhythm. Their timing is worked out when the layout is made so that
no two ever come within a solid's width of each other seen from above, wherever their paths cross
(the solids through the centre cross it one after another). The circle is widened until that
holds, so many solids through the centre need a wider floor than the same number offset.
`--bounce-height` (*Bounce height* in the Layout dialog) is how high a hop rises above where the
solid lands. `--bounce-response` (*Bounce response* in *Tuning…*) lets each solid's load set its
hops' height: at 0 every hop is the full height; at 1 an idle solid's hops rise only a fifth of it
and a busy one's the full height. Each hop takes its height as it leaves the floor, so a solid never
jumps in mid-air, and since the timing keeps the solids apart seen from above, any heights are
safe. The solids land with their largest halo clear of the floor (as the rings float), and
distance scaling doesn't apply. The path is the Layout dialog's choice every run; a random look
rolls its own height, period and offset unless those sliders are set.

### Orbit layout

`--layout orbit` puts one solid, the reference, in the centre and the others on orbits around it,
each orbit 10% of its radius larger than the one inside it (`--spacing` stretches that: 2 = 20%,
0.5 = 5%). `--orbit-center` picks
the reference: `cpu`, `ram`, `net` or `disk` (that metric's solid; a network adapter or disk device
when the main one isn't shown) holds the centre for the whole run; `size` gives it to whichever
solid is largest at the moment and `spin` to whichever spins fastest. A solid that has led by a
clear margin for 1.5 s takes over: it glides in to the centre and the old reference glides back out
onto its orbit on a critically damped spring (about two seconds, no overshoot), so nothing jumps.

The orbits are Kepler ellipses, and solids move along them by Kepler's equation: they speed up as
they swing in close to the centre and slow down far out, smoothly. `--orbit-velocity` is the
innermost orbit's angular speed in radians per second (default 0.35, about 18 s per turn); outer
orbits are slower, as the square root of their size. `--orbit-inclination` tilts the orbits from
the floor (degrees, 0 = flat, 90 = upright), and `--orbit-eccentricity` stretches them from circles
(0) to long ellipses (0.8); every orbit's closest point stays a full solid spacing clear of the
centre. `--orbit-variation` (0..1) spreads the other settings: at 0 every orbit lies in one plane
with one shape, and toward 1 each orbit gets its own size step, speed (±60%), tilt (±30°),
eccentricity (±0.3), orientation and starting point (the same for a given seed). The centre is
raised so the lowest point of any orbit keeps the largest halo clear of the floor, and the camera
backs off further the steeper the orbits tilt. Orbits may cross, so two solids can briefly pass
through each other.

### Sphere layout

`--layout sphere` places the solids on concentric spherical shells instead of rings on the ground.
`--ring` (and automatic placement, 8 per shell) picks the shell; each shell spreads its solids
evenly (a Fibonacci lattice) and is sized so neighbours keep the same spacing as on the rings. The
whole cluster floats just above the ground plane, so the background, its patterns and contact
shadows still work; the camera frames it from further back. Solids grow and shrink about fixed
centres rather than resting on the ground.

### Colour

Colour is off by default (pure monochrome). `--color GRADIENT` samples a gradient into a fixed
palette of `--colors` 16 (default), 32, 64 or 128 colours, and every coloured cell takes one of
them. The solids' colour comes from one of these sources:

- `--color-by lum`: the cell's brightness, so dark cells take the first stop and bright cells the
  last. With 16 colours and the 16-glyph ramp that is one colour per glyph; larger palettes add
  steps between glyph levels (smoother, but more cells change colour from frame to frame).
- `--color-by load`: each solid takes the colour at its metric's load (idle = first stop, full =
  last stop), shaded by brightness. Legend icons take their solid's colour.
- `--color-by spin`: each solid by its spin as seen from the camera. The middle of the gradient is
  still (or spinning edge-on), toward the last stop is faster counter-clockwise, toward the first
  stop faster clockwise; shaded by brightness.
- `sound` (screensaver only): each solid by the loudness of its own frequency band of the sound
  listened to, low frequencies on the simplest solids and high frequencies on the most complex
  (the same placement as *Halo bounce by frequency*); shaded by brightness.

For the shaded sources the palette is positions along the gradient × brightness shades: 16 colours
are 8 positions × 2 shades, larger palettes have 4 shades (8, 16 or 32 positions).

`--bg-color` maps the background (floor and sky) on its own, always by brightness: `auto` (default)
colours it with the solids' gradient when they are coloured by brightness and leaves it uncoloured
otherwise, `off` leaves it uncoloured, `match` uses the solids' gradient whatever colours the
solids, and a preset or hex stops give it a gradient of its own (in its own palette of the same
size). With `--color off` and a background gradient only the background is coloured. Legend text
keeps the terminal's default colour.

| Gradient | Colours |
|---|---|
| `inferno` | black, purple, red, orange, pale yellow |
| `viridis` | purple, blue, teal, green, yellow |
| `plasma` | indigo, magenta, orange, yellow |
| `fire` | black, deep red, orange, gold, white |
| `ice` | navy, blue, cyan, white |
| `ocean` | deep blue to aqua |
| `sunset` | violet, magenta, coral, gold |
| `matrix` | phosphor green |
| `amber` | amber monochrome monitor |
| `grey` | neutral grey ramp |
| `traffic` | green, yellow, red (made for `--color-by load`) |
| `rainbow` | red through violet |

Custom gradients take two or more hex stops (`#rgb` or `#rrggbb`, `#` optional), evenly spaced,
separated by `:`, `,`, `;`, `/` or spaces. Colour escapes add to the bytes written per frame,
so very large grids on slow consoles may lose some fps. (24-bit colour and `--color-depth` were
removed: a `color_depth` key in an older config file is ignored.)

### Luminosity levels

Each pixel's radiance is tone-mapped (Reinhard, then gamma 2.2) to a luminance from 0 to 1. The
ramp splits that range into equal buckets, one per glyph. The default ramp has 16:

| # | Glyph | Luminance | # | Glyph | Luminance |
|---:|:---:|---|---:|:---:|---|
| 0 | ` ` | 0.0000 – 0.0625 | 8 | `+` | 0.5000 – 0.5625 |
| 1 | `.` | 0.0625 – 0.1250 | 9 | `*` | 0.5625 – 0.6250 |
| 2 | `,` | 0.1250 – 0.1875 | 10 | `o` | 0.6250 – 0.6875 |
| 3 | `:` | 0.1875 – 0.2500 | 11 | `x` | 0.6875 – 0.7500 |
| 4 | `;` | 0.2500 – 0.3125 | 12 | `#` | 0.7500 – 0.8125 |
| 5 | `-` | 0.3125 – 0.3750 | 13 | `%` | 0.8125 – 0.8750 |
| 6 | `~` | 0.3750 – 0.4375 | 14 | `&` | 0.8750 – 0.9375 |
| 7 | `=` | 0.4375 – 0.5000 | 15 | `@` | 0.9375 – 1.0000 |

The original 10-level ramp is `--ramp " .:-=+*#%@"`.

### Background

The ground plane's mean brightness follows `--bg-lum` linearly: 5 is the original ground and 10 is
twice as bright. At 0 the plane is removed entirely, so the solids float in a black void with no
ground or contact shadows. Patterns alternate their tiles above and below that mean by
`--bg-contrast`, so changing the pattern doesn't change the overall brightness. `hex` uses three
tones, and `radial` is a polar checkerboard centred on the focal point. Far-away tiles smaller than
a character cell fade to the mean instead of flickering.

Motion is set in the pattern's own frame and runs on wall-clock time. `--bg-scroll` translates at a
constant velocity, `--bg-sway` adds a circular back-and-forth, and `--bg-rotate` spins the pattern
about the camera's focal point (the layout centroid the camera looks at). Rotation and the
`--camera orbit` direction use the same `cw`/`ccw` convention, so they can turn with or against
each other. With `--bg-pattern solid` (the default) motion has nothing visible to move.

| Pattern | Description |
|---|---|
| `solid` | uniform (original look) |
| `checker` | square checkerboard |
| `diamond` | checkerboard rotated 45° |
| `brick` | checkerboard, alternate rows offset half a tile |
| `triangles` | equilateral triangles, alternating; with *Triangle colours* (`--bg-tri-colors`) above 2, in that many tones of the palette, no two triangles sharing an edge alike |
| `voronoi` | Voronoi cells, about one per tile, round seeds that slowly wander (at the flow speed, `--bg-wave-speed`), each cell's colour drifting through the palette at its own pace (*Cell colour speed*, `--bg-cell-cycle`), with dark edges between them (*Cell edges*, `--bg-cell-edge`) |
| `hex` | hexagonal tiles, three tones |
| `radial` | rings × 12 sectors around the focal point |
| `quasicrystal` | `--bg-waves` plane waves at evenly spaced angles, summed and folded into bands: a never-repeating, many-fold symmetric tiling that flows (`--bg-wave-speed`) |
| `rain` | a raindrop simulation: `--bg-drops` drops land at random places, each sending out a ring of ripples (a short wave train behind a front spreading at about 1.4 tiles/s, ripples 0.9 tiles apart) that weakens as it spreads and fades over its 3–6 s life, when a new drop lands somewhere else; overlapping rings add up |
| `ocean` | an approximate ocean surface: 12 waves round a random wind direction, wavelengths from 4 tiles down by a factor 0.76, taller the longer, each moving at its deep-water speed (√(g/k): long swells overtake short chop), with sharpened crests and flat troughs |
| `fractal` | a fractal (`--bg-fractal`, 4 tiles per unit of the complex plane): the **Julia set** (the default; the old `julia` pattern), in bands by how fast points escape, its constant drifting slowly round a circle of radius 0.7885 so the set keeps changing shape; the **Mandelbrot set**; the **Burning Ship** (the Mandelbrot iteration on the absolute values of z's parts); **Newton**'s fractal of z³ − 1 (three tones by the root each point runs to, banded by how many steps it took); or the **Sierpinski triangle** (light triangles, dark holes, the largest 16 tiles across, repeating). See *Infinite zoom* below |
| `carpet` | the Sierpinski carpet fractal: squares cut out at five scales, the smallest a third of a tile |
| `clouds` | fractal (Brownian) noise: five octaves of value noise, each twice as fine and half as strong, drifting |
| `polka` | polka dots `--bg-dot-size` across on a triangular lattice `--bg-dot-spacing` apart (rows offset half a spacing, each dot with six equidistant neighbours); `--bg-dot-variability` spreads both (random sizes, dots nudged off the lattice); `--bg-invert-half` inverts one half of the floor, dark dots on light. Dots much smaller than a tile fade to the floor's mean tone sooner with distance, so they don't flicker |

**Infinite zoom** (`--bg-zoom`; *Infinite zoom* in Background options). The fractal floor dives
toward a point whose detail never runs out, its magnification doubling `--bg-zoom-rate` times a
minute (*Zoom speed*, 0.5–60; 6 = twice as close every 10 seconds), about the floor's centre. Its
iterations grow with the depth (5 more a doubling, up to 1000), so the set's edge stays sharp all the
way down. The points: for the Mandelbrot set, Misiurewicz points (a branch tip at i, where three
branches meet, the antenna, two on the main bulb's edge), whose orbits land on a strongly repelling
cycle so the set is self-similar there ever deeper; for the Burning Ship its antenna, the armada of
small ships beside it and its bow; for a Julia set its repelling fixed point, which drifts with the
constant; for Newton's fractal 0, where every scale holds the three basins' meeting again. Single
precision runs out about 20 doublings in, so these are iterated as a small difference from a reference
orbit of the point computed in double precision (perturbation, restarted from the orbit's beginning
whenever the difference outgrows the point: rebasing), on the CPU and the GPU alike. Each dive goes
40 doublings (a trillion times closer), fades through grey and starts again at the next point. The
Sierpinski triangle repeats itself exactly: its dive closes in on the point its right, top and left
sub-triangles fix in turn, so every 3 doublings the view is the same again and it never stops.

**Keeping the edge in view.** The camera sees only so much of the floor round its centre (about 6
world units, a fraction of a tile when the tiles are big), and the set's edge must run through that
part. The Julia set is always centred on its fixed point, which lies on the edge. A still Mandelbrot
set or Burning Ship is centred on the liveliest place near the set's middle, judged over the view:
the one whose tones vary most, the more the nearer the set it reaches, and the less the more they
speckle (the Burning Ship's dust, only noise on screen). Diving, the zoom **steers**: about every
second (every half doubling at high speeds) it looks over the view for the liveliest place and
glides there, faster than the zoom closes in, so it keeps diving into the busiest parts of the
edge instead of a smooth band beside it; when nothing in view is lively it looks up to 256 times
further afield and glides over. Each dive starts at one of the points above and wanders from it.

**Colour cycling and sound colouring** (`--bg-cycle`, `--bg-sound`; *Colour cycling* and *Sound
colouring* in Background options, for every pattern but plain). Cycling moves every tone round the
palette at `--bg-cycle` cycles a minute: each tone travels round the cosine it sits on, so a
checker's squares swap light and dark through the colours between, and the fractals' escape bands
flow outward from the set (the set itself, Newton's basins and the Sierpinski triangle cycle like
the tiles). Sound colouring, with a sound source in the screensaver's Inputs dialog: **pulse**, the
pattern's contrast swells with the loudness (0.35 to 1.6 times) and fades in quiet; **beat**, loud
sounds push the colour cycle on (up to 0.6 cycles a second at full loudness), so the colours lurch
with the beat, on top of any steady cycling; **pitch**, the colours shift round the palette with the
sound's place on the spectrum (half a cycle from bass to treble, smoothed over 0.6 s).

### Legend and wireframe

The legend lists every slot in `--show` order: a small wireframe of its solid, turning with the
solid and seen from the camera's direction (visible edges as `- | / \`, hidden edges dotted),
next to the live reading (`CPU 37%`, `NIC Wi-Fi ↓1.0 ↑0.5 MB/s`). Sizes 3–5 draw the label in
3×5 block letters with a compact reading (`NIC WI-FI 1.5M`, read + write MB/s). A terminal can't
change its font for part of the screen, so the size is measured in cells. When the entries don't
fit in one column they wrap into more columns, and entries that still don't fit are left out.

`--wireframe` traces each solid's edges into the picture and inverts the luminosity under them:
dark on bright faces, bright on shadow or a black background. Mid-grey cells are pushed at least
6 glyph levels away, so edges stay visible everywhere. Edges on the far side of a solid, or behind
another solid, are hidden.

### Metrics

| Metric | Scale | Spin | Default solid |
|---|---|---|---|
| `cpu[:N]` | utilisation (minus platomon's own); `cpu:N` one logical core | utilisation | icosahedron |
| `ram` | used ÷ total | rate of change | cube |
| `disk` | all disks, read+write | Y = read, X = write | octahedron |
| `net` | all adapters, rx+tx | Y = rx, X = tx | tetrahedron |
| `gpu` | busiest GPU's utilisation | memory-controller util, else utilisation | dodecahedron |
| `nic[:NAME]` | one adapter, rx+tx | Y = rx, X = tx | rhombic-dodecahedron |
| `disk-dev[:NAME]` | one disk/volume, read+write | Y = read, X = write | truncated-cube |
| `cpu-temp`, `gpu-temp` | temperature, 30 °C → 0 to 95 °C → 1 | temperature | truncated-tetrahedron, truncated-dodecahedron |
| `cpu-freq`, `gpu-freq` | clock ÷ the most it reaches (the CPU's nominal clock, the GPU's rated maximum, else 1 GHz, raised by any higher clock seen) | clock | cuboctahedron, icosidodecahedron |
| `cpu-volt`, `gpu-volt` | core voltage across the range seen since the start (at least 0.25 V wide) | voltage | truncated-octahedron, rhombic-triacontahedron |
| `disk-temp[:NAME]` | one disk's temperature (without a name, the hottest's), 30 °C → 0 to 95 °C → 1 | temperature | rhombicuboctahedron |
| `sound[:CHANNEL]` | the sound's level, auto-gained to the last few seconds | level | truncated-icosahedron |
| `sound-bass`, `sound-mid`, `sound-treble` `[:CHANNEL]` | one part of the spectrum (below 250 Hz, to 4 kHz, above), auto-gained | level | cube, octahedron, icosahedron |
| `sound-pitch[:CHANNEL]` | where the sound sits on the spectrum, 0 = bass to 1 = treble | pitch | dodecahedron |

`nic` and `disk-dev` without a name follow the busiest instance and can appear several times with
different names. `platomon --list sensors` shows the names this machine has. Disks also match by
mount point, e.g. `disk-dev:C:\` or `disk-dev:/home`, and `disk-temp` takes the same names. The
*Metrics* dialog offers each disk it finds by name, on its own, as well as the busiest.

The sound metrics hear what the Inputs dialog's *Listen to* picks, so solids can be driven by
sound alone, with no performance metric. Without a channel they hear the Inputs dialog's
*Channel*; `CHANNEL` picks one of their own: `mix`, `left`, `right`, `centre`, `lfe`,
`rear-left`, `rear-right`, `side-left`, `side-right`, or `1` to `8`. They follow the sound at the
Inputs dialog's *Response*, not `--smoothing`, and need a sound device (Windows only for now): with
*Listen to* off they count as switched off.

The first seven work on Linux, macOS and Windows with any GPU vendor. The temperatures, clocks and
voltages depend on what the machine reports:

| | Windows | Linux |
|---|---|---|
| CPU temperature | LibreHardwareMonitor / OpenHardwareMonitor (package temperature) while it runs, else the hottest ACPI thermal zone (many desktops have none) | thermal zones, `k10temp` / `coretemp` |
| CPU clock | PDH: nominal clock × *% Processor Performance* (so boost shows) | the cores' mean clock |
| CPU voltage | LibreHardwareMonitor / OpenHardwareMonitor only (the CPU's core voltage, else the motherboard's Vcore) | hwmon `Vcore` |
| GPU temperature, clock | NVIDIA: NVML. AMD: the driver's ADL (Overdrive 8 on Navi and later, 5/6 on older GCN such as the HD 7000s). Else the hardware monitor | `amdgpu` hwmon |
| GPU voltage | NVIDIA: NVAPI (an undocumented call: not every card and driver answers it). AMD: ADL. Else the hardware monitor | `amdgpu` hwmon |
| Disk temperature | the storage driver's (NVMe, some SATA), else the disk's SMART data; behind a RAID controller or USB adapter, the sensor service's (see below) | none yet |

With several GPUs the GPU metrics are all the busiest one's, never a mix: each NVIDIA card has its
own readings, and an AMD or Intel GPU beside it has its own.

Disk temperatures need no administrator rights, except behind a RAID controller or a USB adapter,
which give theirs only to the sensor service (below). A solid-state disk is read every 5 seconds and a
spinning one once a minute, but a spinning disk is left alone while it is asleep, or when nothing has
read or written it since the last reading, so that asking doesn't keep it awake; after 10 minutes
like that its reading becomes `n/a` until it is used again.

**Metrics daemon (Windows).** platomon reads its metrics from a separate process over a local pipe:
`platomond`, which samples as your user, only while asked, and exits a minute after the last
request (one the screensaver started ends with it: Windows waits for it before giving the desktop
back). platomon starts the `platomond.exe` in its own folder when needed, else the installed one
in `Program Files\platomon\sensors`; without either every reading is `n/a` and the stats bar says
*no metrics daemon*.
`platomond --once` prints one sample. Set `PLATOMON_DAEMON` to ask another daemon by name.
(On other systems platomon still samples in its own process.)

The CPU's own temperature and its core voltage need the sensor service, `platomon-service` (Intel
CPUs so far). It reads them through the [PawnIO](https://pawnio.eu) driver, which opens only for
administrators and the system. Install PawnIO, put `IntelMSR.bin` from
[PawnIO.Modules](https://github.com/namazso/PawnIO.Modules/releases) beside `platomon-service.exe`
and run `platomon-service install` as administrator, once. It copies itself and the module to
`Program Files\platomon\sensors` (removing an earlier version's `Program Files\platomon-service`)
and registers a service that runs as the system with one
privilege. `platomond` has Windows start it when needed, and it stops after a minute without
questions. All it does is answer those readings, to whoever is logged in at this machine.
The core voltage is measured by the motherboard's monitoring chip, and which of the chip's inputs it
is differs from board to board, so it is only read on boards it was tried on (so far the MSI X99A
RAIDER, MS-7885; `daemon/service/src/vcore.rs`) and needs `LpcIO.bin` beside `platomon-service.exe`
too. Reading that chip means selecting its registers through its ports, which the service does
holding the mutex monitoring programs share; it changes none of the chip's settings, and leaves a
locked one alone.

The service also reads the temperatures of the disks no normal user can: a RAID volume's member
disks, through the RAID driver's CSMI interface (Intel RST and others that have it; the volume's
temperature is its hottest member's), and a disk behind a USB adapter that passes ATA commands
through (SAT). It sends them only SMART READ DATA and IDENTIFY DEVICE, which read, and with the same
care for spinning disks as above. NVMe disks inside a RAID volume, and USB adapters that pass nothing
through, still give none. Update an installed service by running the new `platomon-service install`
as administrator.

`platomon-service status` shows what it reads; `platomon-service uninstall` (as administrator)
removes it.

The readings are in `daemon/driver`, the protocol in `daemon/proto`. `daemon/fake` plays waves or a
recording for testing (`platomon-fake-daemon --name NAME`).

`platomon --list sensors` prints what this machine gives. When a metric is unavailable on a
particular machine, its solid sits at minimum scale with idle spin and the stats bar shows `n/a`.

**Split CPU** (`--split-cpu`, `split_cpu=on`, the Metrics dialog's *Split CPU into cores*): every
solid driven by the whole CPU becomes one solid per logical core (`cpu:0`, `cpu:1`, ...), alike in
shape and in its other inputs; their tags read `CPU0 12%`, `CPU1 40%`. Platomon's own share comes off
each core alike. At most 32 solids in all: with more cores than fit, the first cores that do.

### Per-solid inputs

Normally each solid's metric drives its size, spin and colour. With `--bind` (or `bindings = [...]`
in the config file, or the screensaver's *Metrics* dialog) each solid gets its own inputs instead,
written `SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY[|CURVATURE[|TRUNCATION[|EXPANSION]]]`:

- `SHAPE`: a solid id, or `auto` (the metric's own solid while it is free, else the first free one).
- Each input: a metric (`cpu`, `nic:Ethernet`, ...), `delta:METRIC`, or `off`. Missing spin and
  colour inputs follow size, and a missing complexity input is off.
- **Size** sets the solid's size (off: always the smallest). **Spin** sets its spin (off: idle
  spin). **Colour** sets its colour when colouring by load (off: the gradient's start).
- **Complexity** changes the solid's shape: at rest it is `SHAPE` (the tetrahedron for `auto`), and
  more load steps it up through solids with more edges, to the most complex at full load. It only
  steps once the input is well past the middle between two shapes, so it does not flicker.
- **Curvature** (the optional sixth field) bends the solid's faces, from -10 to +10. 0 is the
  flat-faced solid. Toward +10 the faces bulge out until, at +10, it is the sphere through its
  corners. Toward -10 each face is dished in by a sphere through its corners, so the faces cave in
  and the edges pinch into concave arcs (hyperboloid-like); at -10 a dish is 60% of the way to the
  centre (or 80% of the face's corner radius, whichever is less). `VALUE` alone is fixed;
  `VALUE@INPUT` (`-8@cpu-temp`, `10@delta:gpu`) is flat while the input is idle and reaches
  `VALUE` at full load, following it every frame; `VALUE@INPUT@both` (the Metrics dialog's **±**
  box) sweeps both ways, `-VALUE` when idle, flat at half load and `VALUE` at full load.
  `--curvature` sets it for every solid that sets none of its own. Both stay true distance
  bounds, so curved solids march, shadow and render on the GPU like flat ones; a dished solid
  costs about twice a flat one to trace.
- **Truncation** (the optional seventh field; give the sixth as `0` to leave curvature flat) cuts
  every corner off, from 0 (none) to 1, where each corner is cut down to its edges' midpoints: a
  cube becomes a cuboctahedron, a tetrahedron an octahedron, a dodecahedron or icosahedron an
  icosidodecahedron. The cut solid is scaled back out to the same circumsphere. The truncated
  solids are points on the way: a cube at 0.59 is exactly the truncated cube, and a tetrahedron,
  octahedron or icosahedron at 0.67 (a dodecahedron at 0.55) is its truncated self. `VALUE` alone
  is fixed; `VALUE@INPUT` (`0.8@ram`, `1@delta:net`) is untruncated while the input is idle and
  reaches `VALUE` at full load; `VALUE@INPUT@inv` (the Metrics dialog's second **±** box) inverts
  it, `VALUE` when idle and none at full load, so the solid sharpens as it gets busy.
  `--truncation` sets it for every solid that sets none of its own. Truncation combines with
  curvature, and like it changes smoothly rather than jumping.
- **Expansion** (the optional eighth field, an input; give curvature and truncation as `0` to
  leave them unset, e.g. `cube|cpu|cpu|cpu|off|0|0|gpu`) pushes the solid's faces apart, the way
  Size sets its size: whole while the input is idle, and as its load rises the solid turns hollow
  and its faces fly straight out along their normals as thin polygon plates (0.08 of its radius
  thick; each its own face, bulged or dished with the curvature), at full load as far as the
  Expansion radius says (`--explode-radius`, *Expansion radius* in the screensaver's *Tuning…*:
  0.75 of the solid's diameter unless set, 0 to 2), and back together as the load falls. The
  sound halo follows the pieces. Settings from before it that marked the size input `@explode`
  read as that input driving expansion too.
- **`delta:`** uses how much the metric changed over the delta period (`--delta-period`, 10 s by
  default) instead of its value: the difference from the value that long ago, scaled to the largest
  change lately (which fades by 2% a second, never below 5% of the range). A steady load reads as 0,
  and a rise or fall as up to 1.

Several solids can share a metric, and a metric is read once however many solids use it. The tag,
the orbit centre and the activity weight follow a solid's size input (else its first input).

```powershell
platomon --bind "auto|cpu" --bind "cube|ram|delta:ram|ram" --bind "auto|delta:net|net|delta:net|cpu" --delta-period 30
platomon --bind "auto|cpu|cpu|cpu|off|10@cpu" --bind "cube|gpu|gpu|gpu|off|-8@gpu-temp" --curvature 4
platomon --bind "cube|cpu|cpu|cpu|off|0|1@cpu" --bind "icosahedron|ram|ram|ram|off|-4|0.67@gpu-temp@inv" --truncation 0.3
```

### Solids

| Family | IDs |
|---|---|
| Platonic | `tetrahedron`, `cube`, `octahedron`, `dodecahedron`, `icosahedron` |
| Archimedean | `truncated-tetrahedron`, `cuboctahedron`, `truncated-cube`, `truncated-octahedron`, `rhombicuboctahedron`, `icosidodecahedron`, `truncated-icosahedron`, `truncated-dodecahedron` |
| Catalan | `rhombic-dodecahedron`, `rhombic-triacontahedron` |

All 15 work everywhere a solid is named, and complexity still steps through all of them. The
settings dialog's shape drop-down leaves out the five `truncated-` ones: each is its parent at a
truncation (see *Truncation* above), and `--list solids` shows which.

### Rings

Solids are placed on concentric rings. Without `--ring`, slots fill ring 0 (up to 8), then ring 1,
and so on. Ring numbers only set the order of the rings; empty ones are skipped, so `--ring nic=5`
on its own just makes an outer ring. A ring holding a single solid puts it at the centre. Odd rings
are offset by half a step so neighbouring rings interleave.

### Aspect presets

`vga` 4:3, `svga` 4:3, `xga` 4:3, `sxga` 5:4, `wxga` 16:10, `hd` 16:9, `wxga+` 16:10, `fhd` 16:9,
`wuxga` 16:10, `qhd` 16:9, `uwfhd` 64:27, `uwqhd` 43:18, `uhd` 16:9, `square` 1:1, or any `W:H`.
`letterbox` shrinks the picture to the ratio inside the terminal; `crop` fills the terminal with a
picture framed for the ratio and cuts off the overflow.

### Examples

Instance names (`nic:NAME`, `disk-dev:NAME`) are machine-specific; `platomon --list sensors` prints
yours. The examples use Windows names (`Ethernet`, `C:\`); on Linux use e.g. `nic:eth0` and
`disk-dev:/` or `disk-dev:nvme0n1p2`. Quote any argument that contains `\` or spaces, and quote
`--show` lists in PowerShell, which otherwise splits `cpu,ram,disk` into separate arguments.

**Getting started**

```
platomon --stats                                   # default 5 solids, stats bar on
platomon --list sensors                            # this machine's disks and adapters
platomon --list solids                             # all 15 solids with face/vertex counts
platomon --print-config > my.toml                  # start a config from the current settings
```

**Choosing metrics, solids and rings**

```
# CPU alone in the centre, everything else on a ring around it
platomon --show "cpu,ram,disk,net,gpu" --ring cpu=0 --ring ram=1 --ring disk=1 --ring net=1 --ring gpu=1

# One solid per disk on an outer ring, all truncated octahedra except C:
platomon --show "cpu,ram,gpu,disk-dev:C:\,disk-dev:D:\,disk-dev:E:\" --ring disk-dev=1 --solid disk-dev=truncated-octahedron --solid "disk-dev:C:\=rhombicuboctahedron"

# Two adapters, compared side by side
platomon --show "cpu,nic:Ethernet,nic:Wi-Fi" --solid nic:Ethernet=rhombic-dodecahedron --solid nic:Wi-Fi=rhombic-triacontahedron --stats

# Archimedean-only theme for the classic five metrics
platomon --solid cpu=truncated-icosahedron --solid ram=cuboctahedron --solid disk=truncated-octahedron --solid net=truncated-tetrahedron --solid gpu=icosidodecahedron

# All 15 solids on three rings: 1 in the centre, 6 in the middle, 8 outside.
# Named instances that don't exist on a machine simply show n/a at minimum size.
platomon --camera orbit --orbit-period 45 --stats --show "cpu,ram,disk,net,gpu,nic:Ethernet,disk-dev:C:\,nic,disk-dev,disk-dev:D:\,disk-dev:X:\,disk-dev:Z:\,nic:Wi-Fi,nic:vEthernet,nic:Bluetooth" --ring cpu=0 --ring ram=1 --ring disk=1 --ring net=1 --ring gpu=1 --ring nic:Ethernet=1 --ring "disk-dev:C:\=1" --ring nic=2 --ring disk-dev=2 --solid cpu=icosahedron --solid ram=cube --solid disk=octahedron --solid net=tetrahedron --solid gpu=dodecahedron --solid nic:Ethernet=rhombic-dodecahedron --solid "disk-dev:C:\=truncated-cube" --solid nic=rhombic-triacontahedron --solid disk-dev=cuboctahedron --solid "disk-dev:D:\=truncated-octahedron" --solid "disk-dev:X:\=rhombicuboctahedron" --solid "disk-dev:Z:\=icosidodecahedron" --solid nic:Wi-Fi=truncated-icosahedron --solid nic:vEthernet=truncated-dodecahedron --solid nic:Bluetooth=truncated-tetrahedron
```

**Camera and display ratio**

```
platomon --camera orbit --orbit-period 90 --aspect uwqhd               # slow orbit, ultrawide letterbox
platomon --camera orbit --orbit-dir ccw --orbit-bob 0 --aspect fhd     # level ccw circle, 16:9
platomon --camera orbit --seed 7                                       # random direction, same every run
platomon --aspect 21:9 --aspect-mode crop                              # fill the terminal, framed for 21:9
platomon --aspect vga --orbit-height 9 --orbit-radius 7                # 4:3, steep top-down static view
platomon --camera orbit --orbit-period 20 --orbit-radius 14 --orbit-height 3 --orbit-bob 1.5   # low, wide, bobbing fly-around
```

**Background**

```
platomon --bg-lum 1                                                    # dark floor, solids pop
platomon --bg-lum 0 --camera orbit                                     # no floor: solids floating in a void
platomon --bg-lum 8 --bg-pattern checker --bg-contrast 0.8 --bg-scale 2
platomon --bg-pattern hex --bg-scale 1.2 --bg-scroll 0.3:0.3           # three-tone hexes drifting diagonally
platomon --bg-pattern brick --bg-sway 0.6 --bg-sway-period 6           # floor swaying in a slow circle
platomon --bg-pattern quasicrystal --bg-lum 7 --bg-contrast 1 --bg-scale 3   # flowing 7-fold quasicrystal floor
platomon --bg-pattern quasicrystal --bg-waves 5 --bg-wave-speed 0 --bg-rotate ccw  # still Penrose-like 5-fold floor, turning
platomon --bg-pattern rain --bg-lum 7 --bg-contrast 1 --bg-drops 20        # a shower of ripples
platomon --bg-pattern ocean --bg-lum 6 --bg-contrast 0.9 --bg-scale 2      # rolling swell
platomon --bg-pattern fractal --bg-lum 7 --bg-contrast 1 --bg-wave-speed 2   # a Julia set changing shape quickly
platomon --bg-pattern fractal --bg-fractal mandelbrot --bg-zoom --bg-zoom-rate 12 --bg-contrast 1   # dive into the Mandelbrot set
platomon --bg-pattern fractal --bg-fractal sierpinski --bg-zoom --bg-scale 2   # a dive into the Sierpinski triangle that never ends
platomon --bg-pattern hex --bg-contrast 1 --bg-cycle 6   # hexagons cycling slowly through the palette
platomon --bg-pattern triangles --bg-scale 0.6 --bg-contrast 1 --bg-scroll -0.5:0
platomon --bg-pattern radial --bg-rotate ccw --bg-rotate-period 20 --camera orbit --orbit-dir cw   # floor and camera turn against each other
platomon --bg-pattern diamond --bg-rotate cw --bg-rotate-period 30 --bg-scroll 0.4:0 --bg-sway 0.5 # rotate, scroll and sway at once
```

**Focus camera, sphere layout and colour**

```
platomon --camera focus                                                # glide toward the busiest solid
platomon --camera focus --focus-zoom 1 --focus-tau 3                   # slow, full close-ups
platomon --camera tilt --orbit-period 40                               # orbit, rising 20-80 degrees over 40 s
platomon --camera resonance --orbit-period 60                          # three 20-degree waves per minute-long orbit
platomon --layout sphere --show "cpu,ram,disk,net,gpu,nic,disk-dev"    # one shell of 7
platomon --layout sphere --ring cpu=0 --ring ram=1 --ring disk=1 --ring net=1 --ring gpu=1   # CPU at the centre of a shell
platomon --color inferno                                               # brightness through inferno
platomon --color-by load                                               # each solid green → red with its load (traffic)
platomon --color viridis --color-by load --colors 64                   # 64-colour palette
platomon --color plasma --color-by spin --bg-color ice                 # solids by spin, floor in ice
platomon --color-by load --bg-color off                                # solids only, background uncoloured
platomon --color "#001020:#0080ff:#ffffff" --bg-lum 1                  # custom three-stop gradient
platomon --layout sphere --camera focus --color-by load --legend --wireframe   # everything at once
```

**Legend and wireframe**

```
platomon --legend --wireframe                                          # both overlays, default size/corner
platomon --legend-pos br --legend-size 1 --legend-opacity 0.5          # compact, half see-through, bottom right
platomon --legend-pos tr --legend-size 4 --legend-opacity 1            # block-letter labels on a solid panel
platomon --wireframe --bg-lum 0 --camera orbit                         # bright edges on solids floating in a void
platomon --show "cpu,ram,disk,net,gpu,nic,disk-dev" --legend-size 3 --legend-pos bl --wireframe --stats
```

**Shading and performance**

```
platomon --ramp " .:-=+*#%@"                                           # the original 10-level ramp
platomon --ramp " ░▒▓█"                                                # Unicode block shading (needs a font with these glyphs)
platomon --spp 4 --bounces 3 --fps-max 60                              # smoother, slower, capped at 60 fps
platomon --spp 1 --bounces 1 --fps-max 30                              # light on CPU
platomon --fps-min 30 --fps-max 30                                     # constant 30 fps, ignore activity
platomon --fps-invert --fps-max 60                                     # fast when idle, slows to 5 fps under load
```

**Snapshots (no terminal needed)**

```
platomon --snapshot 120x40 > frame.txt                                 # one frame of the default scene
platomon --snapshot 160x48 --snapshot-time 10 --camera orbit --orbit-period 40 --bg-pattern radial --bg-rotate ccw   # 10 s into an animation
```

**Maximum density fullscreen (Windows console)**

On a 2560×1440 display the classic Windows console's smallest bitmap font (Terminal, 4×6 px)
gives a 640 × 240 grid. Cells that size are 4:6 rather than 1:2, so pass the matching
`--char-aspect`. Set the font in the window's Properties › Font, press Alt+Enter for fullscreen, then:

```
platomon --char-aspect 0.6667 --bg-lum 1 --camera orbit --stats
```

At that resolution expect the adaptive quality to drop to `q-1`/`q-2` and tens of fps rather than 150.

## Windows screensaver

**Download:** `platomon.scr` and `platomon-config.exe` of version 1.4 (from before the metrics
daemon) are attached to the
[v1.4 release](https://github.com/truncated-hypercube-emporium/platomon-scr/releases/tag/v1.4)
(64-bit Windows 10/11, no installer, no dependencies). To build them yourself,
`scripts\build-scr.ps1` writes them, `platomond.exe` and `platomon-service.exe` to `dist\`.

**Installer:** `scripts\build-setup.ps1` builds everything and `dist\platomon-setup.exe`, one
program that carries it all and puts each piece in its folder. It opens a setup window: a welcome
page saying where everything goes, a page to choose the optional parts, then each step as it runs
and how it went (with a box to open Screen Saver Settings). It asks Windows for administrator rights
only when you click Install (the button with the shield), then shows the steps from the copy
Windows starts as administrator. It installs `platomon.scr` and `platomon-config.exe` in `C:\Windows\System32`; `platomon.exe` and its
uninstaller in `Program Files\platomon` (listed in Settings › Apps); `platomond.exe` in
`Program Files\platomon\sensors`. The sensor subsystem is optional: it describes what it adds (the
CPU's temperature and voltage, admin-only disk temperatures) and asks. Chosen, on Intel CPUs, it puts
the sensor service with `IntelMSR.bin` and `LpcIO.bin` in `Program Files\platomon\sensors` too,
registered as by `platomon-service install`, and if PawnIO is missing downloads PawnIO's own setup
(release 2.2.0 from github.com/namazso/PawnIO.Setup, checked against its SHA-256 before it runs) and
runs it. What earlier versions put in System32 and `Program Files\platomon-service` is removed. It
asks before adding Windows Defender exclusions for the screensaver's two files and the daemon.
Running programs' files are moved aside and deleted at the next restart. `platomon-setup uninstall`
(or Settings › Apps) opens the window that removes it all but PawnIO and your settings. From a
terminal, `platomon-setup --list` shows what it carries and what is installed (no rights needed);
`--yes` installs (or, with `uninstall`, removes) without the window, taking every default, and
`--no-sensors` and `--no-defender` leave out the sensor subsystem and the Defender exclusions.

To install by hand, copy `platomon.scr`, `platomon-config.exe` and `platomond.exe` to
`C:\Windows\System32` (administrator rights needed), or keep them together in a folder of their own
and right-click `platomon.scr` › Install, then choose **platomon** in Settings › Personalization › Lock screen ›
Screen saver. `platomon-config.exe` opens the same settings dialog as the Settings… button there.
The `install` folder has the three files and `install-platomon-scr.bat`, which moves them there
(asking for administrator rights; a running screensaver or daemon is stopped first, and a running
settings utility must be closed) and then adds Windows Defender exclusions for the three files (remove them later in Windows Security › Virus & threat protection › Exclusions).

**New in 1.4:**

- **Tilt camera**: orbits while rising from 20° to 80° elevation in one orbital period, holding half a period at each end, then back (*Camera* › Tilt, `--camera tilt`).
- **Resonance camera**: orbits on a third-order disc resonance, three sinusoidal 20° rises and falls per turn with the distance breathing in step (*Camera* › Resonance, `--camera resonance`).
- **Palettes instead of 24-bit colour**: 16 (default), 32, 64 or 128 colours per gradient (*Palette size*, `--colors`).
- **New colour sources**: each solid by its **spin** (speed and direction seen from the camera) or by the **sound** of its own frequency band, low frequencies on the simplest solids and high on the most complex.
- **Background colour on its own**: auto, off, the solids' gradient, or a gradient of its own (*Background colour*, `--bg-color`).
- **Settings dialog**: check boxes and sliders, one-word option names, *Tuning*, *Layout* (ordering, spacing) and *Rendering* dialogs, a live **Preview** (windowed, or *Fullscreen*), a **configuration log** of the last 10 OKs (each titled with a random word; `+` keeps one for good in `configuration.log`).
- **Halo size swing** is ±10% (was ±5%), ±30% or the new ±60%.
- **Faster colour**: a palette-sized tile cache, a single glyph-and-colour pass and a tone-curve table make the colour pipeline 35–45% faster.
- **Quasicrystal background** (`quasicrystal` pattern, with wave count and flow speed settings), and tags no longer cover the legend.

**New in 1.3.23:**

- **Block-letter tags on small text**: below 10 px cells, tags switch to three-row block letters made of ordinary glyphs, larger on finer text (*Tag size*: automatic, always one line, or block letters 1x to 4x; INI `tag_text`), in a random font each run with *Random font*.
- **Tag positions**: tags on a circle round the picture (each gliding to the point nearest its solid), beside their solids, stacked in the corners, below their solids or trailing behind them (INI `tag_place`).
- **Tag boxes keep off the solids**: each tag box slides along its leader line as close to its solid as it can while staying clear of it (full size, halo room) and of every other solid.
- **Luminosity levels** are 8, 16 (default) or 32: the random choice is gone and the 10-level ramp became an 8-level one (`" .:-=+#@"`). Saved `auto` reads as 16 and `10` as 8.

**New in 1.3.21:**

- **Tags follow their solids**: instead of fixed places on a ring, each tag travels with its solid, placed for the solid at full size so it doesn't move as the solid grows and shrinks with its load (only the camera moves it), three rows past the halo's room. Leader lines are short diagonals that never cross any tag's text.

**New in 1.3.2:**

- **Solid tags** (on by default; *Solid tags* in the dialog): each solid's metric (`__RAM 42%__`)
  travels with its solid on the diagonal pointing from the inside out, toward the picture's corner
  nearest the solid, clear of the room its halo needs (a tag blocked there takes the other corner on
  the same side, never one toward the centre). The text runs outward and a short diagonal leader line (`/`, `\`, or `|`
  when steep; never horizontal) spans only the gap from the tag's inner corner to the solid's halo,
  wireframe or surface. Tags keep their side until a solid is well past the centre, avoid each
  other and the picture's edges, and are drawn over everything, halo-only frames included.
- **Tag colour** (*Tag colour*): the complementary hue of the colour theme (default), a tint of the
  theme itself, or white; every choice is lifted to at least 11:1 contrast against the black
  background. Monochrome tags use the normal text colour.
- **About twice as fast with a background plane**: rays skip solids they cannot reach (bounding
  spheres), and two per-frame lookup tables list the solids each screen tile can show and the
  solids that can shadow each part of the ground; ground bounce and light-sampling directions come
  from precomputed tables. A 640×240 frame with 16 solids and a checkerboard renders in about
  6.1 ms instead of 14 ms (`cargo run --release --example ground_bench`). With the same CPU budget
  the screensaver uses the gain for smaller text (more cells) and a higher frame rate.

**New in 1.3.1:**

- **Dynamic mode** (off by default, in *Performance & Features*): while it runs, the screensaver changes one
  setting of its look at random every 5 to 15 seconds: layout, camera, colours, the floor, wireframe,
  halo colour, the dynamic lights or tag colour, of those that make a difference at the moment. It
  starts from the chosen look (or the random one), changes glide where settings do, and nothing is
  saved. It never takes the floor or the colours away, and leaves sizes, speeds, frame rates and
  the metrics alone.
- **Halo bounce by frequency** (on by default): each solid's halo follows its own part of the
  spectrum, the simplest solid in the scene the bass and the most complex the treble, on a gradient
  in between. *Halo bounce source* › Overall level brings back one size for all.

**New in 1.3:**

- **Sound halo**: a second wireframe of each solid, 1.2x its size, that grows and shrinks with the
  default output device's level (±10%, ±30% or ±60% of the radius with *Halo size swing*) and gets brighter
  with low frequencies; it updates at the display's refresh rate between full frames.
- **Faster drawing**: glyph tiles copied straight into the back buffer instead of GDI text calls —
  a full 2560×1440 frame now takes about 1.5 ms to draw instead of 40–80 ms.
- **Text density** (default double) and **32 luminosity levels**.
- **Burn-in shift** range up to ±25 px.

Each run:

- reads the primary display's resolution and refresh rate, and caps the frame rate at the refresh rate;
- picks a random look: solids (shuffled shapes for the *Metrics* dialog's Auto rows), layout, static/orbit/focus/tilt/resonance/pendulum/figure 8/swoop/ellipse camera, background luminosity, pattern and motion, colour
  gradient, wireframe and inverted fps (the corner legend is never shown);
- keeps rendering cheap: 1 sample per pixel, 1 bounce, adaptive quality on. A short render test
  measures this machine's speed for the chosen scene, and the text size (Consolas) is chosen so
  rendering at the full frame rate takes about 15% of the CPU (the CPU budget), then halved for
  double text density; full frames are spaced so rendering stays within that budget;
- draws the ASCII frames itself (fixed-width Consolas cells) in a borderless window covering the
  whole primary display at (0, 0), taskbar included, with the mouse pointer hidden, and ends on
  any key, click or mouse movement. No console window is involved.

**OLED burn-in protection** (on by default): every N frames, N random within a range (600–3600 by
default), the whole character grid moves 1 px horizontally and 1 px vertically, drifting within
±2 px of its centred position (settable up to ±25 px per axis), so no pixel shows the same edge for
long. Near the screen edges, the cells shifted past the edge are cut off and a black strip as wide
as the shift opens on the other side.

**Settings.** Screen Saver Settings › Settings… (`platomon.scr /c`) and `platomon-config.exe` open
the same dialog, run by a dialog procedure named `ScreenSaverConfigureDialog` as in the Win32
screensaver interface. **Random start**, the last check box of the *Appearance* group (on by
default), picks the look anew every run; turn it off to use the look chosen in the group instead:
layout, camera, colour gradient and source, background colour and pattern, wireframe, stats bar
and inverted frame rate, plus *Background options*'s background colour, luminosity, quasicrystal waves
and pattern flow (all greyed out while Random start is on). The **Randomize** button beside it rolls
random values into every *Appearance* setting, the *Light colours*, every *Background options* setting and every *Tuning* slider now, and turns Random
start off so they are kept (saved with OK or *Apply*). The rest of *Appearance* always applies,
Random start or not (Randomize still rolls it): halo colour, tag colour, *Tag positions*, *Tag size*, sound halo, halo bounce by frequency,
extended floor distance, the minimum floor distance, *Tags*, *Fixed tag length* and *Random font*. The *Performance & Features* group always applies too: the frame-rate cap (the
display's refresh rate by default), the CPU budget used to size the text, the *Rendering resolution*
with its *Manual* box, the number of luminosity levels, the palette size, *Dynamic mode* and dynamic camera distance, with
the OLED burn-in shift (on/off, frame interval, range) nested at its bottom. On/off settings are
check boxes, settings with three or more numeric steps are sliders showing their value (the main
dialog's are the CPU budget, luminosity levels, palette size and burn-in range; the rest are in
the secondary dialogs), and drop-downs show each option by its leading word, capitalised
(the settings file keeps the lowercase names).

**Dynamic lights.** *Dynamic lights…* (in *Performance & Features*; it shows how many of its
settings are set) opens everything about the lights that move among the solids: *Number of lights*
(0–10), *Light colours*, *Light movement* (Random, Orbit, Pogo, Trailing, Leading), *Light style*
(Gradient, Circle, Invisible), *Light intensity* (x1–x15), *Light reactivity*, and the Solar layout's
*Dynamic sun*. They apply every run, random look or not (see *Dynamic lights* above).

**Inputs.** *Inputs…* (between *Tuning…* and *Metrics…*) has a check box for each kind of
performance metric, saved as `use_cpu`, `use_gpu_temp` and so on. An input reading one that is
unticked counts as off, and a solid with nothing else to read isn't shown (with no solid left, the
first metric still ticked has one); the *Metrics* dialog marks it "(off)". At least one stays
ticked. The metrics daemon reads the same things either way: it may be answering other programs.

Below them, *Listen to* (`sound_source`) is what the sound halo, the *Sound* colour source and *Light
reactivity* follow: what is playing on the default output device (the default), or on one of the
output devices; the default microphone or line in, or one of the input devices; or *Off*, which
leaves the halo undrawn. An output device that is gone gives way to the default one, a microphone
that is gone to silence. A microphone is listened to only while the screensaver or a preview runs
with one of those features on; nothing is recorded or sent. Windows' microphone privacy settings
must allow desktop apps. *Sensitivity* (`sound_gain`, x1 to x8) multiplies the level first, for a
quiet microphone.

How it is heard: *Channel* (`sound_channel`) is the mix of all channels (the default) or one on
its own, for everything that follows the sound; a sound metric can pick its own (see *Metrics*
above). *Response* (`sound_response`, 30 ms to 1 s, 120 ms by default) is how quickly the sound
metrics follow it. *Noise gate* (`sound_gate`, off, or −70 dB to −30 dB) takes anything quieter as
silence. *Bass*, *Mid* and *Treble* (`sound_bass`, `sound_mid`, `sound_treble`, 0% to 400%) weigh
the parts of the spectrum, and *Left channel*, *Right channel* and *Other channels*
(`sound_left`, `sound_right`, `sound_other`, 0% to 400%) each channel before they are mixed or
heard alone. The *Sound* check box among the metrics switches every sound metric off at once.

**Layout and Rendering.** *Layout…* (beside the *Layout* drop-down) opens the layout settings that apply every
run: *Ordering* (as listed, simple to complex, complex to simple, or random; see *Line and stack
layouts* above), *Orbit centre* (CPU, RAM, Network, Disk, Size or Spin), *Bounce path* (through the centre,
offset to the side, both, or vertical: in place as a wave or all together; see *Bounce layout* above) and the sliders *Spacing* (−2 to 2 on a doubling scale, centred on 0 = standard: each step of 1
doubles or halves the gaps, from a quarter to four times; orbits are 10% of their radius apart at 0,
2.5% to 40% across the range),
*Distance scaling* (−2 to 2, centred on 0 = off; see *Line and stack layouts* above), *Orbit velocity*, *Orbital inclination*, *Orbital eccentricity* and *Orbital variation* (see *Orbit
layout* above; the orbit settings only matter with the Orbit layout, and a random look rolls its own
orbit sliders unless they are set), *Inner planet size*, *Outer planet size* and *Moon size* (see *Solar layout* above), *Bounce height* and
*Bounce offset* (see *Bounce layout* above). Like *Background options* with the floor pattern, the
secondary dialogs show only the settings that do something with the layout and camera chosen in
the main dialog (every one with Random start on): the Layout dialog the chosen layout's (Rings,
Line, Sphere and Stack only ordering, spacing and distance scaling; Orbit the orbit settings; Solar
the orbit velocity, inclination and variation and the sizes; Bounce its path, height and offset),
*Tuning…* the orbit period with every moving camera (all but static and focus), the field of view
and expansion radius always, the orbit bob with the orbit
camera, the focus zoom and glide with the focus camera and the bounce period and response with the
Bounce layout, and *Dynamic lights…* the dynamic sun with the Solar layout. Settings that do nothing
with the rest of their own dialog as set are greyed out: *Bounce offset* while the paths run through
the centre, the lights' colours, movement and style with no lights, and the Inputs dialog's sound
settings while nothing is listened to. Hidden settings keep their values. *Rendering…* (in the frame-rate cap's row) opens the rendering
settings: first the *Renderer* drop-down (CPU, or Space heater on the GPU as characters or as
discrete pixels; below), then samples per cell, light bounces, march steps and render distance (auto:
the screensaver's own 1 sample and 1 bounce), adaptive quality and the **character ramp**: its *Custom ramp…* button
opens the *Character ramp* dialog, where *Use this custom ramp* swaps the luminosity levels' 8, 16 or
32 glyphs for a string of your own, darkest first (2 to 96 characters, no tabs; start with a space
for black). *Start from* fills in the 8, 16 or 32-level ramp to edit, and the line under the string
counts its glyphs or says what is wrong with it. The Rendering dialog shows whether it is on, and
the ramp is saved, on or off, with the other settings (`custom_ramp=on|off`, `ramp="..."`, quoted so
a leading space survives) and in log entries. Their sliders work like *Tuning*'s and are saved the
same way (`tune_spacing_exp`, `tune_distance_scale`, `tune_orbit_velocity`, `tune_spp`, ...); `ordering`, `orbit_center`,
`bounce_mode` and `adaptive` are plain keys.

**Metrics.** *Metrics…* (between *Inputs…* and *Preview*; it shows how many solids there are)
replaces the former *Extra metrics* drop-down. Its dialog has a row for each of up to 12 solids:
a check box to use the row, the *Shape* (Auto or one of 10 solids: the five truncated solids
are left out, since they are their parent at a truncation, and a row set to one shows its parent
with that truncation), and drop-downs for what drives its *Size*, *Spin*, *Colour*,
*Complexity* and *Expansion*. Then a *Curvature* slider (-10 to +10, its value beside it) with the drop-down that
scales it (*Curve by*: Off holds the slider's curvature, a metric takes the solid from flat at
idle to the slider's curvature at full load; its **±** box, after the Δ box, makes it sweep both
ways). Last a *Truncation* slider (0 to 1 in steps of 0.01) with *Trunc. by*: Off holds the
slider's truncation, a metric takes the solid from untruncated at idle to the slider's truncation
at full load, and its **±** box inverts that (the slider's truncation idle, none at full load).
The drop-downs offer Off, CPU, RAM, Disk, Network, GPU, Adapter
(the busiest network adapter), Disk dev (the busiest disk), CPU temp, GPU temp, CPU freq, GPU freq,
CPU volts, GPU volts or Disk temp (the hottest disk), plus any named adapter, disk or core the settings already use. *Split CPU
into cores* (beside *Reset to defaults*) turns each solid the whole CPU drives into one per logical core;
the button then reads *Metrics (5, cores)*. The **Δ** box beside each input uses the metric's change over the *Δ period*
(seconds, 1–600, below the rows) instead of its value; see *Per-solid inputs* above. The **Expansion** drop-down (after Complexity,
with its own **Δ**) pushes the solid's faces apart with its metric's load, whole when idle and as far
as *Expansion radius* in *Tuning…* says at full load (see *Per-solid inputs*); the sound
halo follows the pieces, outlining each face's plate where it has flown to. *Reset to defaults*
fills all 12 rows (also what a first run starts with): the 12 simplest shapes in order of
complexity (tetrahedron, cube, octahedron, truncated tetrahedron, rhombic dodecahedron,
cuboctahedron, dodecahedron, icosahedron, truncated cube, truncated octahedron,
rhombicuboctahedron, rhombic triacontahedron), each given its own component: CPU, RAM, GPU, disk,
network, CPU temp, GPU temp, CPU freq, GPU freq, disk temp, CPU volts and GPU volts. That one
component drives the solid's size, spin, colour, curvature (up to 5 at full load) and truncation
(up to 0.5); *Complexity* stays off. A truncated shape is listed as its parent with inverted
truncation at its own factor, so at rest it is itself and loses its truncation under load.
Settings that already list solids keep them until *Reset to defaults* is pressed (and the dialog OKed). The solids apply every run, Random start or not; an *Auto* shape takes the random
look's solid for its metric while that is free. They are saved as `solid1`..`solid12`
(`SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY[|CURVATURE[|TRUNCATION[|EXPANSION]]]`, unused ones unset) and `delta_period`; settings from before the
dialog turn `extras=nic|disk|both` into the five standard solids plus an adapter and/or a disk.

**Background options.** The *Background options…* button, in the *Appearance* group under its
drop-downs and above its check boxes, opens the background's settings (the pattern itself stays in
*Appearance*): *Background colour* (moved here from *Appearance*), *Background luminosity*,
*Quasicrystal waves* and *Pattern flow* (the speed of every moving pattern: quasicrystal, rain,
ocean, the fractal's Julia set and clouds; Still holds them all; these four are part of the look, greyed out while
Random start is on), then the sliders moved here from *Tuning*: floor contrast, tile size (0.3 to 25), sway and
its period and floor turn period, and new sliders: floor scroll X and Y, and each pattern's own
settings: *Radial sectors*; for rain *Ripple spacing*, *Drop life* and *Raindrops* (how many drops
ripple at once, 1–48); for the ocean *Wind direction* and *Wave choppiness*; for the fractal a *Fractal* drop-down
(Julia set, Mandelbrot set, Burning Ship, Newton, Sierpinski triangle) and an *Infinite zoom* check box
(both part of the look, saved as `bg_fractal` and `bg_zoom`), *Zoom speed*, *Julia shape* and *Fractal detail*
(greyed where they do nothing: Zoom speed with the zoom off, Julia shape and Pattern flow for any fractal but
the Julia set, Fractal detail for the triangle, which has no iterations); for every pattern but plain
*Colour cycling* (0–60 cycles a minute; a random look now and then cycles slowly) and a *Sound
colouring* drop-down (Off, Pulse, Beat, Pitch; saved as `bg_sound`, applied every run, greyed with no
sound source); *Carpet levels*; for clouds *Cloud octaves* and *Cloud roughness*; for polka
*Dot size*, *Dot spacing* and *Dot variability* (0 = identical dots on an even triangular lattice, up to 1 = sizes
from none to twice the dot size and dots moved up to half the spacing), plus an *Invert half* check
box (part of the look, saved as `bg_invert_half`) that swaps light and dark on one side of a line
through the floor's centre, and for every pattern but plain a *Floor turn* drop-down (Off,
Clockwise, Anticlockwise; part of the look, saved as `bg_rotate`). **Only the
settings the chosen *Background pattern* uses are shown** (the dialog's title names it): the plain
floor shows just colour and luminosity, a still pattern has no flow, and only the quasicrystal shows
its waves. With *Random start* on, the pattern is random, so every setting is shown. Settings
hidden for the current pattern keep their values. The sliders work like *Tuning*'s
(`tune_bg_contrast`, ..., `tune_bg_drops`, `tune_bg_wind`, ...); the button shows how many of its
settings are set.

**Custom colour.** *Custom colour…*, beside *Background options…*, makes a colour gradient of your
own: 2 to 8 colours (*Colours*), darkest first, each typed as `#rrggbb` (or `#rgb`) or chosen with
*Pick…* (or a click on its swatch) in the Windows colour picker, with a preview strip of the
gradient below. *Generate from colour 1* fills the colours in for you, each dark to light: *Random*
(random hues), *Analogous* (hues next to colour 1's), *Complementary* (from colour 1's hue across
to its opposite), *Triadic* (colour 1's hue and the two a third of the wheel away) and *Shades*
(colour 1 from near black to near white); *Reverse* turns it round, and *Start from a preset*
*Load*s a built-in gradient to edit. *Use for* sets *Colour* (the solids) and/or *Background
colour* to *Custom*, which both drop-downs also offer. The gradient is saved as
`custom_gradient=#rrggbb:#rrggbb:...` and used, like any look setting, with Random start off.

**Tuning.** *Tuning…* opens a dialog of sliders: halo size swing (stepped like the main dialog's
sliders, saved as a plain key), then numeric values: orbit period and bob, focus zoom and glide,
smallest and largest solid size, idle and fastest spin, exposure, and the bounce layout's period and
response (see *Bounce layout*). Moving a slider sets that value for
every run (random look or not); *×* or *Reset all* returns it to auto (the random look's or the
default value). With Random start off, the floor keeps the defaults its *Background options*
sliders show on auto: it scrolls or sways only as those sliders are set, and turns only as
*Floor turn* says. Set values are saved as `tune_<name>` keys; the button shows how many are set.

**Preview.** *Preview* (beside *Tuning…*) shows the dialog's settings, saved or not, in a window
half the screen's size, rendered at half resolution with the full-screen run's text size. A click
inside the window closes it. With *Fullscreen* ticked it covers the whole screen at full
resolution instead; it ignores the mouse and closes on any key. While it runs, every edit shows
live, including those made in the secondary dialogs (*Metrics…*, *Layout…*, *Tuning…* and the
rest) while they are still open; *Cancel* there puts the preview back. The dialog starts it with
the settings as arguments and sends it each edit over its standard input; it keeps its random look. The preview never starts over: the solids carry on turning from where they were
and glide to new places, sizes, shapes, curvatures and truncations; solids added grow in; a solid
changing shape shrinks away and grows back as the new one; the camera, its light, the floor's
motion, the dynamic lights and the metrics' smoothed readings all carry on. Edits to the CPU
budget, overdrive, rendering resolution and frame-rate cap re-size the text in the same window.
Only ticking or unticking *Fullscreen* makes the button read *Restart*, which starts a new preview.
Closing the dialog closes the preview.

Run one directly with `platomon.scr /w` or `/w full`, showing the saved settings, or with
`--set KEY=VALUE` (as often as needed; the keys are those of the `[screensaver]` table, with `on`
and `off`, and `solid1` to `solid12` for the solids) showing those, the rest at their defaults.
With `--live` it also reads edits from its standard input, `KEY=VALUE` lines ended by an empty one,
and closes when that does:

    platomon-scr.exe /w --set random=off --set layout=solar --set "solid1=cube|cpu|cpu"

(`platomon-scr.exe` is the same program as `platomon.scr`. Started by name, a `.scr` can ignore its
arguments: Windows' file association for it always runs the screensaver itself, `/S`.)

**Configuration log.** Each OK or *Apply* (which saves without closing) adds an entry to the log on
the right, titled with a random English word and the time, holding the settings and the arguments
the dialog was launched with. Entries always hold the look with *Random start* off, so
loading one brings back that look; a save whose settings are already logged adds no new entry. Pick an entry to see them in the box below the
list; the box can be edited, and *Load config* puts the settings it holds (its `key=value` lines
after `[platomon]`, as edited) back in the controls (saved only with OK). *Save conf*, beside it,
saves the box's settings to the log as a new entry instead (settings it leaves out take their
defaults), without touching the dialog's own settings. The newest 10 entries are kept; the `+` beside an entry keeps it
(the button turns to `−`, which lets it go again) and saves it to `configuration.log` beside the
settings file, and kept entries are never dropped. The `x` at an entry's right takes it off the list
without deleting it: it stays in the log file (marked `hidden=1`, and never dropped), and a kept
entry stays in `configuration.log` too; saving the same settings again puts it back on the list.
The log itself is `config-log.ini`.

**Defaults.** Defaults saved earlier with the (now removed) *Set as default* button stay in
`configuration.log`, and a first run with no settings file still starts from them.

**Space heater.** The Rendering dialog's *Renderer* drop-down picks what draws the picture: *CPU:
characters*, *GPU: Space heater, characters* or *Pixels: Space heater, discrete pixels* (INI
`renderer=cpu|gpu|pixels`; the older `space_heater` and `space_heater_pixels` keys are still read).
On the GPU it renders on the graphics card: a
Vulkan 1.1 compute shader (anything from a Radeon HD 7850, GCN 1.0, up) traces one character cell
per invocation and sends back the text stream, each cell's glyph, solid, luminance and depth; the
CPU only adds the halos, tags and wireframe and draws the window. On an RX 5700 XT a Boiler-mode
frame (1280 × 360 cells) takes about 5 ms against about 25 ms on all 16 threads of an i7-5960X.
The GPU covers the solids and every floor pattern, the animated ones included; PCs without Vulkan
1.1 render on the CPU as before. The text is still
sized by the CPU speed test, so tick *Manual* to use the extra speed for finer text
(`last-run-frames.txt` says how many frames the GPU drew). *Discrete pixels* goes further: one ray
per pixel of the display at any rendering resolution, drawn as discrete pixels instead of
characters, each the colour its glyph's ink would have scaled by its brightness, so the colour
settings still apply. The GPU colours the pixels itself and presents
them straight to the window through a Vulkan swapchain, so the picture never crosses to the CPU and
back: in a 1280 × 720 preview a frame costs about 3 ms, against about 15 ms when the pixels were read
back, coloured by the CPU and drawn with GDI. The stats bar and the F1 panel are drawn by the CPU and
handed to the GPU to lay over the picture. Full screen at 2560 × 1440 (3.7 million rays a frame) it
runs at about 70 fps on an RX 5700 XT: the CPU budget only counts CPU work, not the time spent
waiting for the GPU. Discrete pixels look like a conventionally rendered scene at the display's
native resolution, whatever the rendering resolution (which sizes only the text) and whichever floor;
the sound halo is drawn by the GPU too: each solid's halo edges as anti-aliased lines (wider on bigger screens) in the *Halo colour* chosen, hidden behind nearer surfaces like the text halo, and redrawn over the last traced picture between full frames at the display's refresh rate. Tags and the wireframe are not drawn on pixels yet.

**Rendering resolution.** The text is first sized so rendering fits the CPU budget, then divided:
Standard keeps the budget-sized text, Double (the default) halves its height, and Triple,
Quadruple, Quintuple and Boiler mode divide it by 3, 4, 5 and 6, never below 2 px. N times the
characters per axis costs about N² times the budget's rendering: Boiler mode is about 36x
(INI `density=1`..`6`). The **Manual** box beside it turns the automatic sizing off: the text size
then comes from the rendering resolution alone, 60 rows of text per step (Standard = 60 rows on the
screen, Double = 120, ... Boiler mode = 360; 2 to 40 px), whatever the speed test and CPU
budget say (INI `density_manual=on`). Expect more CPU load at the higher steps.

**Overdrive.** The check box beside the CPU budget slider ignores the budget: the text is sized for
the whole CPU at the full frame rate, and full frames render back to back with no pause between
them (up to the frame-rate cap). The slider is greyed out while it is on. Expect full CPU load, heat
and fan noise.

**Sound halo** (on by default). A second wireframe of every solid, 1.2x its size, follows the
sound level of the default output device (the one selected in Windows sound settings, read through
its WASAPI peak meter and followed when you switch devices; *Inputs…* can choose another, or a
microphone): it grows to 1.3x the solid's radius
on loud passages and shrinks to 1.1x in silence (±10%, the default). **Halo size swing** can widen
that to ±30% (0.9x, inside the solid, to 1.5x) or ±60% (0.6x to 1.8x); tags keep clear of the
largest halo the swing allows. Its brightness follows the frequencies being
played: a loopback capture of the device is split by FFT into 12 bands (20 Hz – 16 kHz), weighted
so low frequencies count most (half weight at 150 Hz, falling further above), so bass makes the
halo bright and treble-only or silent passages leave it dim. Both size and brightness are smoothed
(fast rise, slower fall) and auto-gained over the last few seconds, so quiet material moves them
as well. The halo is hidden behind nearer solids.

**Halo colour** (with a colour gradient on). *Under* (the default) colours each halo cell like
whatever it passes over, a solid or the background. *Solid* gives each halo its own solid's colour
wherever it is drawn, over the background too. *Size* places it on the gradient by its size: quiet
(small) halos take the start of the gradient and loud (large) ones its end. With *Halo bounce by
frequency* each solid's halo has its own colour. *Bass* colours every halo by the bass level, which
also sets their brightness. Each colour is shaded by the halo's brightness like any other cell.

**Halo bounce by frequency** (on by default). Each solid's halo
size follows its own slice of the spectrum instead of the overall level. Solids are ranked by
complexity (edge count, faces breaking ties) and placed on a log gradient from the simplest in the
scene (the bass, 20 Hz) to the most complex (the treble, 16 kHz): with the five Platonic solids the
tetrahedron hears sub-bass, the cube and octahedron about 350 Hz, the dodecahedron and icosahedron
about 12 kHz. Each solid takes a Gaussian-weighted average of the bands around its place. The bands
are first tilted by √(f / 1 kHz) so typical music (falling about 3 dB per octave) moves every solid,
and each solid's auto-gain stays at least a tenth of the loudest solid's, so a bass-only sound leaves
the treble solids calm. The run log lists each solid's place and its size range and average.

The halo runs at the display's refresh rate (or the frame-rate cap) independently of the full
frames: between renders only the halo is recomputed, and only the cells it changes are redrawn
(about 0.5–0.7 ms per halo frame at 2560×1440). Full frames keep rendering within the CPU budget,
and halo-only frames fill the time between them.

Text is drawn from glyph images rendered once with GDI (ClearType) and tinted per colour, copied
straight into the back buffer, skipping cells that did not change; only the changed rows are copied
to the screen. Frame counts and per-stage timings of the last run are written to
`%LOCALAPPDATA%\platomon\screensaver\last-run-frames.txt`.

The window belongs to a thread of its own that draws nothing, so it answers however long a frame
takes (on a busy machine, or with a stuck graphics or sound driver) and goes away at once on a key,
click or mouse movement. If the rest hasn't ended 3 seconds later the process is ended, and
`last-stuck.txt` beside that file says what it was doing.

**Colour palettes.** Colour uses a fixed palette of 16 (default), 32, 64 or 128 colours sampled
from the gradient (*Palette size*, always applied). Besides brightness and load, the solids can be
coloured by their **spin** (speed and direction as seen from the camera) or by **sound**: each solid
by the loudness of its own frequency band, the simplest solids the bass and the most complex the
treble (this runs the sound meter even with the halo off; a random look picks sound only
when the sound halo is on). *Background colour* maps the floor and sky independently of the solids:
by brightness through the solids' gradient, a gradient of its own, or uncoloured.

Because every colour is a palette entry, the tinted glyph tiles are few and stay cached. Measured at
640×240 cells with 16 solids over 90 animated frames (`cargo run --release --example color_bench`):
colouring by load used about 4,000 colours a frame with 24-bit colour and missed the tile cache 45
times a frame; with 16 colours it uses 16 and misses about 1.5 times. Together with a faster tile
cache (one packed key, one pixel arena), a single pass that picks each cell's glyph and colour, and a
table for the tone curve (within 2e-6 of the exact curve), the colour pipeline takes 2.7–3.0 ms
per frame (compose + draw) at 16 colours, down from 4.2–4.6 ms. Larger palettes cost almost nothing to
compose; colouring by brightness at 64 or 128 colours redraws more cells (finer steps change more
often), about +0.9–1.0 ms of drawing per frame.
**Tag size.** On small text (cells under 10 px tall) *Auto* switches tags to block letters drawn
with ordinary glyphs, which stay readable where single letters are only a few pixels high, and
draws them larger the finer the text: 1x from 5 px cells, 2x at 3–4 px and 3x below (so tags stay
roughly 15–30 px tall). *Tag size* (INI `tag_text`) can also keep one line always (`line`), or
always use block letters at a size of your choosing for fine pitch resolutions: *Blocks*, *Blocks
2x*, *Blocks 3x* or *Blocks 4x* (`blocks`, `blocks2`..`blocks4`). Each tag is a solid box that
hides what is behind it.

**Random font.** Block letters normally use the three-row stroke font (`_ | / \ ( )`; larger sizes
redraw each stroke over a k × k square). With *Random font* on (INI `tag_font_random=on`), each run
picks one of six fonts at random: the strokes, or five-row pixel letters drawn with `#`, `o`, `*`,
`@` or `[]` bricks (larger sizes fill each pixel's k × k square).

**Tag positions.** *Tag positions* (INI `tag_place`) chooses where the tags go:

- *Circle* (`circle`, the default): on a circle round the picture's centre, 80% of the picture's
  height across. Each tag heads for the point of the circle nearest its solid (straight out from the
  centre through it), so its leader is as short as the circle allows, and glides round toward it as
  the solids and the camera move. Neighbouring tags push each other apart along the circle so they
  never overlap, and the text runs outward, so the tags ring the picture with their leaders pointing in.
- *Beside* (`beside`): next to its solid on the diagonal toward the picture's nearest corner, as
  close as it can while staying clear of that solid (with its halo's room) and of every other solid.
- *Fixed corner* (`corner`): stacked in the picture's corner on its solid's side (its quarter of
  the picture), in the order of the solids' heights so leaders rarely cross.
- *Below* (`below`): centred under its solid, past its halo, with the leader running straight up;
  a tag that would sit on another steps down below it.
- *Trailing* (`trailing`): just past its solid's halo on the side away from the way the solid is
  moving across the picture, swinging round smoothly as the motion changes, like a trail.

*Fixed tag length* (in *Appearance*) applies to beside, below and trailing tags: on, they are
placed for each solid's current size, so the leader keeps one length as it grows and shrinks; off,
for the solid at full size, so they hold still. (Older settings with fixed tag length on and no
`tag_place` load as *Beside*.)

**Luminosity levels.** 8, 16 (default) or 32 glyphs from dark to bright, the same every run. The
8-level ramp `" .:-=+#@"` is the classic 10-level one without `*` and `%`. The 32-level ramp `` `-.':"~=*+c7ix5ah6HmB80$MWNQg&@`` (after a
blank) is the Consolas glyphs whose measured ink coverage is nearest to 32 even steps. Settings are stored in the `[screensaver]` table of `%APPDATA%\platomon\config.toml`, the file
platomon itself reads its own settings from (the two don't affect each other). The dialog rewrites
only that table; the rest of the file, comments and all, stays as it is, and a file that can't be
read is never overwritten. Settings from before (`screensaver.ini` beside it) apply until the
dialog first saves; the old file is kept, unchanged. A platomon from before this table refuses a
`config.toml` that has one.

```toml
[screensaver]
random = true              # true = random look each run; false = use the look below
layout = "rings"           # rings | sphere | line | stack | orbit | solar | bounce
ordering = "listed"        # listed | simple | complex | random
orbit_center = "cpu"       # orbit layout's centre: cpu | ram | net | disk | size | spin
bounce_mode = "centre"     # bounce layout's paths: centre | offset | both | wave | together
                           # (wave / together: straight up and down in place)
adaptive = true            # adaptive quality
renderer = "cpu"           # cpu | gpu (Space heater, characters) | pixels (Space heater, discrete pixels)
camera = "orbit"           # static | orbit | focus | tilt | resonance | pendulum | figure8 | swoop | ellipse
camera_fov = 30.0          # vertical field of view, degrees (10-120)
explode_radius = 0.75      # exploding solids: how far the faces fly, x the diameter (0-2)
color = "inferno"          # off | inferno | viridis | ... (see --list gradients) | custom
custom_gradient = "#0b1d3a:#2f6db5:#7ad3e8:#f4f1c9" # the Custom colour dialog's gradient, 2-8 colours
color_by = "lum"           # lum | load | spin | sound
bg_color = "auto"          # auto | off | match | custom | a gradient preset (background, by brightness)
colors = 16              # 16 | 32 | 64 | 128 (palette size; always applies)
bg_pattern = "checker"     # solid | checker | diamond | brick | triangles | hex | radial | quasicrystal | rain | ocean | fractal | carpet | clouds | polka | voronoi
bg_fractal = "julia"       # julia | mandelbrot | burningship | newton | sierpinski (Background options)
bg_zoom = "off"            # on | off: the fractal's infinite zoom (Background options)
bg_sound = "off"           # off | pulse | beat | pitch: the floor's colours by the sound (Background options)
bg_lum = 2               # 0..10 (Background options)
bg_waves = 7             # quasicrystal waves (Background options)
bg_wave_speed = 0.6      # pattern flow, 0 = still (Background options)
tune_bg_drops = 12       # rain: raindrops at once (Background options, only when set)
bg_invert_half = false     # polka: invert one side of a line through the centre (Background options)
bg_rotate = "off"          # floor turn: off | cw | ccw (Background options)
tune_bg_dot_variability = 0.5 # polka: how much dot sizes and places vary, 0..1 (also tune_bg_dot_size, tune_bg_dot_spacing)
wireframe = false          # true | false
stats = false              # true | false
fps_invert = false         # true | false
dynamic = false            # true = change one setting of the look every 5 to 15 s while running
# solids: Metrics dialog: SHAPE|SIZE|SPIN|COLOUR|COMPLEXITY[|CURVATURE[|TRUNCATION[|EXPANSION]]], up to 12 (at the end)
delta_period = 10        # seconds, 1..600
split_cpu = false          # true: one solid per logical core for each solid the whole CPU drives
fps_cap = "display"        # or 30..240
budget = 15              # percent
overdrive = false          # true = ignore the budget and use all the CPU time rendering wants
density = 2              # 1 = standard | 2 = double ... 6 = boiler mode
density_manual = false     # true = size the text from the density alone (60 rows per step)
levels = 16              # 8 | 16 | 32 (older auto -> 16, 10 -> 8)
custom_ramp = false        # true = draw with the ramp below instead of the levels' ramp
ramp = " .,:;-~=+*ox#%&@" # custom character ramp, darkest first (quoted: keeps a leading space)
sound = true               # sound halo from the default output device
halo_swing = 10          # halo size swing, percent of the radius: 10 | 30 | 60 (older halo_wide on -> 30)
halo_bands = true          # true = each solid's halo follows its frequency band; false = overall level
halo_color = "under"       # halo colour: under | solid | size | bass
tags = true                # solid tags with leader lines
tag_color = "complement"   # complement | theme | white | #RRGGBB (lifted to stay readable)
tag_text = "auto"          # auto (line, or block letters 1x-3x under 10 px) | line | blocks | blocks2 | blocks3 | blocks4
auto_distance = false      # dynamic camera (follow the solids, keep every one in frame)
far_ground = false         # extended floor distance
floor_clearance = true     # minimum floor distance: solids float so their largest halo clears the floor
dyn_lights = 0           # dynamic lights, 0..10
dyn_motion = "random"      # random | orbit | pogo | trailing | leading
dyn_palette = "rainbow"    # light colours: white | match | a gradient preset
dyn_style = "circle"       # light style: gradient | circle | invisible
dyn_intensity = 1        # light intensity, 1..15 (times the standard radiance)
dyn_react = false          # light reactivity: loudness sets the lights' brightness, pitch their colour
solar_sun = false          # solar layout: a dynamic sun in the busiest solid, none in the centre (Dynamic lights dialog)
tag_fixed = false          # beside/below/trailing tags: true = placed for the current size (fixed leader length)
tag_place = "circle"       # circle | beside | corner | below | trailing
tag_font_random = false    # true = a random block-letter font each run
tune_orbit_period = 45   # Tuning values (only those set): tune_<name>, see Tuning above
shift = true
shift_min_frames = 600
shift_max_frames = 3600
shift_radius = 2         # pixels, 1..25
solids = ["auto|cpu|cpu|cpu|off", "auto|gpu|gpu|gpu|off|-6@cpu-temp@both", "cube|net|net|net|off|0|0.8@ram@inv", "cube|ram|delta:ram|ram|off"]
```

The settings of the last run, with the measured speed and chosen font, are saved to
`%LOCALAPPDATA%\platomon\screensaver\last-run.toml`; `platomon --config` on that file reproduces it.
There is no miniature preview in the Screen Saver Settings window.

## Config file

All options have TOML keys (dashes become underscores); see `config.example.toml`. Solid and ring
choices go in tables. A kind-wide key like `nic` applies to every `nic:*` slot, and an exact key
wins over it. Command-line options override the file.

```toml
show = ["cpu", "ram", "nic:Ethernet", "nic:Wi-Fi"]
camera = "orbit"
aspect = "wxga"
bg_lum = 3.0
bg_pattern = "hex"
bg_scroll = [0.3, 0.0]
bg_rotate = "ccw"

[solids]
cpu = "truncated-icosahedron"
nic = "rhombic-dodecahedron"

[rings]
nic = 1

[weights]   # activity-score weight per metric kind
cpu = 2.0
```

## Build

```
cargo build --release                       # with NVIDIA NVML support (loaded at runtime)
cargo build --release --no-default-features # without
cargo test
cargo bench --bench render
```

## Notes

- **GPU backends**: NVML for NVIDIA cards (feature `nvidia`, no link-time dependency); for the rest
  Linux sysfs `gpu_busy_percent` (AMD), else sysinfo `Gpus` (Windows PDH, macOS).
- **Feedback guard**: platomon's own CPU (per-core % ÷ cores) is subtracted from system CPU.
- **Activity score**: weighted mean over available metrics. For RAM it uses the rate of change, since
  a fill level isn't activity.
- **Adaptive quality**: when render time exceeds ~90% of the frame budget, spp drops to 1, then
  bounces to 1 (`q-1` / `q-2` in the stats bar); restored once there is headroom.
- **Polyhedra** are intersections of face planes. Vertices are recovered from the planes, and tests
  check face/vertex counts, unit circumradius and equal edge lengths for every solid.
- Every frame repaints the whole terminal area, margins included, so it doesn't depend on the terminal
  honouring clear-screen codes. Terminal size is polled each frame, for hosts that don't send resize
  events.
