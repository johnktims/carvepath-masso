# Carvepath for Onefinity MASSO

This fork adds Onefinity MASSO and rotary CAM work to [Carvepath](https://github.com/CAMCarve/Carvepath). Download both plugins together from the carvepath-plugins artifact on a successful [CI run](https://github.com/johnktims/carvepath-masso/actions/workflows/ci.yml). The release links below install upstream builds.

Cut your [SolidCraft](https://github.com/tangency-labs/solidcraft) designs on a CNC router: set up
the job and tools, add toolpaths, and export G-code. Carvepath is a pair of SolidCraft plugins; the
toolpaths are kept in the design and written out as G-code files, each named after its toolpaths.

> **Alpha software.** Carvepath is new and still changing. It comes with no warranty and no
> guarantee that it is fit for any purpose, and you use it at your own risk. A CNC machine can
> damage itself, your work and you: check every program before you run it. See
> [Disclaimer](#disclaimer).

Carvepath is an independent project. It is not part of SolidCraft and is not endorsed by
Tangency Labs or by any CAM vendor.

## Install

Carvepath is two SolidCraft plugins, released from two repositories:

| Plugin | What it does | Install from |
| --- | --- | --- |
| **Carvepath** (`carvepath`) | The toolpath commands, Job and Machine Setup, the Tool Database and Toolpaths panels | `CAMCarve/Carvepath` |
| **Export G-code** (`carvepath-exporter`) | The Export G-code button (also File › Export) | `CAMCarve/carvepath-exporter` |

SolidCraft allows one kind of entry per plugin, so the exporter can't live inside Carvepath.
Install both:

1. In SolidCraft, open **Preferences › Plugins** and choose **Install from URL…**.
2. Paste `CAMCarve/Carvepath` and choose **Review package**.
3. The review screen asks for two folders. Choose them with **Browse…**:
   - **images** (read): where Photo V-carve and image reliefs read their pictures from.
   - **library** (read and write): where tool databases are kept, one `.json` file each.
4. Choose **Install**.
5. Repeat with `CAMCarve/carvepath-exporter`. It asks for no folders.

SolidCraft then offers each plugin's new versions on its card in Preferences › Plugins.

Carvepath needs SolidCraft 0.62.0 or newer: its Tool dropdowns list the tools by name (0.61.0),
and its buttons without settings run without an empty dialog (0.62.0). Older releases refuse to
install it. The Export G-code plugin still runs on 0.59.0 and newer.

To install a .zip you built or downloaded instead, use **Install plugin…** in the same place,
or the `plugin.install` command (with `"dry_run": true` first, then again with the `approval`
and `archive` hashes it returns).

## Where the commands are

In SolidCraft's **Model** tab, the **Plugins** group holds Carvepath's five families and two buttons:

| Family | Commands |
| --- | --- |
| **Setup** | [Job Setup, Machine Setup](#job-and-machine-setup), [Tool Database](#tool-database) |
| **Cut** | [Toolpaths](#toolpaths): Profile, [Profile Tabs](#profile-tabs), Pocket, Drilling, Chamfer, Thread Milling |
| **Carve** | [Toolpaths](#toolpaths): V-carve, Inlay, Quick Engrave, Fluting, Prism, Photo V-carve |
| **Relief** | [Toolpaths](#toolpaths): 3D Roughing, 3D Finishing |
| **Laser** | [Laser Profile](#laser-cutting-experimental) (experimental) |
| **Toolpaths** (button) | The [Toolpaths panel](#toolpaths-panel) |
| **Export G-code** (button) | [Export](#export): writes the G-code files |

Every command is also in the **Plugins** menu, and Export G-code is also in **File › Export**.

## Job and machine setup

The **Setup** family holds what every toolpath shares, in two forms with no setting in both:
**Job Setup** is the material and where it is; **Machine Setup** is the machine and the G-code.
Both are kept in the design and used by Export G-code, and reopening either shows the design's
current values.

**Job Setup**, in the same sections as Vectric's:

- **Job type**: single or double sided (rotary is planned).
- **Job size**: width, height and thickness, in mm or inches; sizes take fractions (3/4, 1 1/2)
  and a unit of their own (19 mm). Every Carvepath form then takes the job's units.
- **Cut-through allowance**: how far a cut may go below the material's underside, 1 mm (0.04 in)
  unless changed. Export refuses, writing nothing, when a toolpath goes deeper into the bed than
  that, and names each such toolpath and how far it goes. Designs from before it have the default.
- **Z zero**: the material surface or the machine bed; for double-sided jobs, whether to zero off
  the same side for both.
- **XY datum**: any corner or the centre, with an optional offset.
- **Flip direction** (double sided): end over end or side over side.
- **Material position in the design**: where the material's corner sits in the design.
- **Model position in material**: the gap above or below 3D models, which places every 3D
  toolpath's model in the material.
- **Modeling resolution**: how finely 3D toolpaths sample their model.

Double-sided jobs need no side switching: a toolpath whose sketch faces up cuts side 1, and one
whose sketch is on the underside (facing down) cuts side 2. Export writes a set of files for each
side, with side 2 mirrored for the flip. It also warns, at the top of a side's first file, when a
toolpath cuts into the bed (within the cut-through allowance) or runs off the material. Each side's
depth is measured from its own face. Wrapped (rotary) jobs keep the cylinder's own limits.

3D Roughing and 3D Finishing have a **Side** setting instead, since a body has no sketch to face
down. Side 1 (the default, and every 3D toolpath made before) machines the body from above, as
always. Side 2, on a double-sided job, machines the body's underside: model the bottom relief in
place with its carved face turned down (a separate body, or the same body as the top relief), and
Carvepath reads it from below. Its face toward side 2 sits on the material's underside less the Top
offset, and the Job Setup's model position counts from that face, as side 1's counts from the top.
The path is worked out on the material as it lies turned over, so side 2 climbs just as side 1
does; it goes only in the side 2 files, mirrored for the flip, and its drawing is on the
underside. Side 2 is refused, with nothing saved or exported, on a single-sided job or one without
a Job Setup, on a wrapped job, for an image relief, and for a body whose underside is flat (a relief
left face up). Nothing machines undercuts: each side reaches only what its face sees. A design with
a side 2 3D toolpath can't be exported by an earlier Carvepath, which would cut it as side 1.

Toolpaths are always defined in design coordinates with Z0 on the face they cut, so changing the
setup never means redoing them.

**Machine Setup** (lengths in the job's units):

- **Rapid Z gaps**: clearance (Z1) for rapid moves, and plunge (Z2): rapid down to Z2, then feed.
- **Home / start position**: X, Y and the Z gap above the material, and whether to return there.
- **Post processor**: the G-code's units (mm or inch, whatever the job's units), M0 or T.. M6
  tool changes, and the spindle start: pause for Continue, wait a set time, or go on.

Every choice in both forms shows a small picture of each option.

## Tool Database

Tool databases hold exact tool geometry and cutting data. Each is a `.json` file in the
**library** folder you chose at install, so it can be backed up, shared and edited outside
SolidCraft. Each design records which database it uses.

**Setup › Tool Database** loads one for the design:

- **Open** a database in the library folder by name. The hint lists the ones loaded before.
- **New**, from the starter set of end mills, ball noses, V-bits, engravers and drills.
- **Import** one from another folder: pick the folder with **Browse…** and name the file.
  Carvepath copies it into the library folder (it won't overwrite a different file of that name).

The **Tool Database** panel then shows that database. It stays hidden until one is loaded:

- **The tool list**, in groups (End Mills, Ball Nose, Tapered Ball Nose, V-Bits, Engraving,
  Drills), with each tool's number and diameter. Click a group to fold it. **Find** narrows the
  list as you type: every word must appear in a tool's name, notes, group, type, number,
  manufacturer or part number (`1/4" compression`, `T5`). It forgives what a person types:
  - spaces and punctuation don't matter (`endmill`, `vbit`, `46202` for 46-202);
  - a slip in a word of five letters or more is fine (`compresion`);
  - sizes find tools of that diameter in either unit: `6mm`, `1/4"`, `0.25 in`, `1 1/4in`; a
    plain number (`6`, `1/4`) is a diameter in the tool's own units;
  - `T5` (or `#5`) is the tool numbered 5, not T50 to T59.

  When Find and the filters leave one tool, it becomes the picked tool, so typing `T5` is enough
  to edit, copy or cut with it.
- **Filters** under Find: **Type**, **Manufacturer** (a tool without one matches when its name or
  notes name the maker), **Diameter** (a size, a range such as `3-8mm` or `1/8 to 1/2 in`, or a
  bound such as `<1/4in`; a plain number is in the job's units) and **Pinned only**. **Showing**
  says how many tools are listed, or why none are.
- **Pinned** tools: switch on **Pinned** beside the picked tool (or in Edit Tool) to pin it. Pinned
  tools head the list in a ★ Pinned group and the toolpath forms' Tool dropdowns, starred. Pins
  are yours, kept per tool database, and follow a tool through edits and renumbering; a copy
  starts unpinned.
- **New tool**, **Edit**, **Copy** and **Delete**. New tools and copies take the next free tool
  number; a copy keeps the original's geometry, cutting data, manufacturer and part number. Delete
  moves a tool to *Deleted tools*; deleting it from there removes it for good.
- **Material** and **Machine**: which cutting data the toolpath forms use. Type a new name to add
  one; the choice is kept in the design.

**Edit** (or double-clicking a tool) opens the **Edit Tool** dialog:

- **Tool**: name, type, units, group (type a new group name to start a group), tool number,
  notes, manufacturer and part number, and whether it's pinned.
  Each tool's sizes and feeds are shown and typed in its own units: millimetres or inches (a
  tool named "1/4 in ..." starts in inches). Type decimals or fractions, with a unit to override
  the tool's: `0.25`, `1/4`, `1 1/4`, `1/4"`, `6mm`.
- **Geometry**: diameter, angle, tip diameter, tip radius, corner radius, flutes and flute length.
  End mill, ball nose, bull nose, tapered ball nose, V-bit, drill and thread mill shapes are
  modelled exactly, so 3D finishing and V-carving use the real cutter profile.
- **Cutting data** for the material and machine: pass depth, stepover, spindle rpm, feed and
  plunge, with the chip load worked out (feed / (rpm × flutes)).

Apply saves only the fields you changed, so a size shown rounded keeps its exact value.

## Toolpaths

The **Cut**, **Carve** and **Relief** families each make a toolpath from a sketch, a body or an
image. The toolpath is kept in the design and drawn as a 3D sketch.

| Family | Toolpath | From | What it cuts |
| --- | --- | --- | --- |
| Cut | Profile | Sketch | Around a shape (outside, inside or on the line), with ramps, holding tabs and a final pass. A shape's holes are cut before its outline |
| Cut | Pocket | Sketch | The inside of a shape, in offset loops or raster lines, with a final pass on the walls |
| Cut | Drilling | Sketch | Circles, with pecks and dwell |
| Cut | Chamfer | Sketch | A bevel along an edge with a V-bit |
| Cut | Thread Milling | Sketch | Internal or external threads on circles |
| Carve | V-carve | Sketch | Letters and shapes with a V-bit, depth from the shape's width; optional flat-floor clearing with an end mill |
| Carve | Inlay | Sketch | A V-carved pocket and its mirrored plug, sized to fit each other, on one blank or two ([Inlay](#inlay)) |
| Carve | Quick Engrave | Sketch | Along the lines, with an optional fill |
| Carve | Fluting | Sketch | Along open lines, ramped in and out |
| Carve | Prism | Sketch | Bevelled, faceted letters and shapes |
| Carve | Photo V-carve | Image | V-bit grooves whose width shades a photo |
| Relief | 3D Roughing | Body or image | Z-level clearing or angled raster lines level by level, leaving an allowance; a body from either side of a double-sided job |
| Relief | 3D Finishing | Body or image | Raster passes over the surface at any angle; an image is white high and black deep; a body from either side of a double-sided job |

Every toolpath form is laid out the same way:

1. **Name** of the toolpath, and of its G-code file. It shows the next free name (Profile 2)
   until you type another; an existing toolpath's name replaces that toolpath.
2. **What to cut**, picked in the view: closed profiles (Profile, Pocket, V-carve, Inlay, Chamfer,
   Prism), circles (Drilling, Thread Milling), lines (Fluting), or both (Quick Engrave); a body for
   3D toolpaths. Only what is picked is cut, each shape with its own holes, whatever else is in the
   sketch.
3. **Tool**: a dropdown of the Tool Database's tools this toolpath can use, by number and name
   ("T2 - 1/4 in end mill"), starting with the tool picked in the Tool Database panel. Only tools
   with a tool number are listed; **None** uses the settings below as they are.
4. The toolpath's own settings.
5. **Customizable Tool Settings**: the tool's sizes, speeds and feeds, filled from the library;
   change one to override it for this toolpath. Click the heading to fold it away.

### Start depth (Profile, Pocket, Drilling, V-carve and Quick Engrave)

**Start depth** begins the toolpath below the material's top, in the floor of a recess an earlier
toolpath cut: lettering in the floor of a pocket, a cut-out inside it, a counterbore's hole. Its
depth counts from there, as in VCarve: start depth 5 and depth 3 cut down to Z-8, and its first
pass is the first below the start depth. 0, the default, is the top.

- Rapids stay at the clearance and the plunge gap, above the material's top. Over the first point
  of each pass the tool feeds straight down, at plunge feed, to the start depth and on into the
  cut (a ramp then ramps from the start depth). It never travels sideways below the top, so a
  recess narrower than the tool's way in, or not cut at all, is cut at plunge feed, never
  rapided into.
- Drilling's pecks lift 1 mm above the start depth, straight up the hole, as they lift 1 mm above
  the top without one.
- The depth checks count the start depth: a cut past the material's bottom, or deeper than the tool
  reaches, is warned about with its true depth, and the Toolpaths panel and the G-code file's
  comments give the deepest point.
- Taking the start depth from a sketch's plane isn't done: a sketch on a plane 5 mm down is cut
  as one on the top until its toolpath is given start depth 5.
- A wrapped (rotary) job refuses a start depth.
- A design with a start depth is saved so that an earlier Export G-code refuses it ("rotary
  toolpaths require a wrap diameter in Machine Setup") instead of cutting it from the top. Designs
  without one are saved, and export, as before.

### Profile Tabs

A Profile's own form spaces its holding tabs evenly (a count or a distance). **Cut › Profile
Tabs** places them where you want them on a saved Profile, all in line across a sheet of nested
parts in one go:

1. Draw a straight line across the parts, in a sketch of its own on the same plane (or a parallel
   one).
2. Open **Profile Tabs**, choose the Profile and pick the line. The view shows a block for each
   tab, where the line crosses an outline the Profile cuts: as long and thick as the tab, as wide
   as the cut. A contour crossed several times gets a tab at each crossing.
3. **Run** keeps them all, as one undo step, and deletes the line's sketch when it holds nothing
   else; **Cancel** keeps none.

Shapes the Profile doesn't cut, an outline the line only touches and an edge it runs along get no
tab, and a line drawn again adds none twice. **Do** also adds one tab, moves one or deletes one, at
a sketch point or an X and Y in the Profile's sketch; the tab goes on the nearest outline. **Turn
the automatic tabs into placed ones** makes a Profile's evenly spaced tabs yours to move.

The tabs' length, thickness and shape (flat or ramped) are the Profile's, set in its form. Placed
tabs come on top of its automatic ones; set its tabs to 0 for placed ones only. They are kept on
the part's outline, so they stay beside the same spot when the side, cutter or allowance changes.
A tab that can't be cut as asked (it would run into another, the cutter can't reach its spot, or the
cut runs past it again and through it, as down the other side of a narrow notch) shows as a cross in
the view and as a warning on the toolpath. So does a tab at a corner that holds by less than half
its length: the cut before it and the cut after it come near each other round the corner, and beside
a square inside one a tab half as long as the cutter is wide can hold nothing at all. Keep the tab's
end a cutter's width from the corner to have all of it, or make the tabs longer. A tab is
also marked when the material it joins, on the part or beside it, is thinner than half its length:
where two walls are little more than two cutters apart, only a sliver is left between them, and tabs
level with each other across a narrower notch join the part to nothing but itself. Parts tabbed to
each other need a tab to the sheet as well. Move it to where
more is left on both sides of the cut. When a shape moves or changes from under
its tabs, the Toolpaths panel says which are off it, and Redraw and Export refuse the toolpath until
they are moved or deleted; tabs still on an outline stay where they are.

A Profile's evenly spaced tabs are checked the same way: the toolpath warns when any of them holds by
less than half its length, at a corner, where the cut runs past it again or on thin material. **Keep tabs off corners
and curves** in the Profile's form moves them clear where there is room. Turned into placed ones,
the weak ones show as crosses.

SolidCraft 0.68 gives plugins no way to draw or drag in the view, which is why the line is a sketch
line you pick and a tab is moved by a point or by numbers. The preview shows up to 60 tabs.
An earlier Carvepath or exporter refuses a design with placed tabs, rather than cut it without them.
`tools/profile_tabs_smoke.py` checks all this in SolidCraft against the exported G-code.

### Machining boundary (3D Roughing and 3D Finishing)

**Machining boundary** sets where a 3D toolpath's tool centre may go:

- **Model** (the default): the model's box, grown by the tool's border so its edge can come down
  beside the model, and never past the material when there is a Job Setup. A relief that fills its
  blank stays on the blank.
- **Material**: the whole blank. Outside the model's box the surface is the model's floor, so the
  blank is cleared down to it.
- **Sketch shapes**: closed profiles of one sketch, picked in the view under **Boundary shapes**.
  Their holes are left uncut. With a Job Setup, the selected area stays inside the material even
  when the sketch or a positive offset extends past the blank.

**Boundary offset** (in the job's units) grows the area when positive and shrinks it when
negative; grown corners are rounded. Finishing splits straight or angled raster lines and their
perimeter sweeps at the boundary and goes up to clearance between separate areas, so no cutting
move leaves it. Z-level roughing keeps its centre about one and a half model samples (a few tenths
of a millimetre) inside the boundary, which finishing then reaches. Raster roughing also clips its
rows and perimeter sweeps and lifts before a link leaves the area. A boundary that leaves nothing
to machine (shapes off the model, or an offset that
removes the area) is refused, and so is its export. Editing the boundary sketch shows the toolpath
as **Changed: Redraw**, and export follows the sketch as it is. Toolpaths made before this setting
read as Model with no offset, and export as before when the model sits inside its material.

**3D Roughing › Strategy** is **Z level** (the default: loops round what stands above each level,
ramping in) or **Raster**: at each level, a step-down apart, back-and-forth lines at **Raster
angle** that follow the model wherever it stands above the level, which suits shallow reliefs.
A raster line is cut only where that level takes material off, so no move cuts deeper than one
step-down; line ends a tool diameter apart or less are joined, and elsewhere the tool lifts to
safe Z. Raster runs start with a straight plunge of at most one step-down (no ramp). **3D
Finishing › Raster angle** turns the raster, to run along the grain: X lines run at that angle
from X, Y lines 90° more. Toolpaths made before these settings keep Z level roughing and axis
rasters, and their G-code is unchanged.

Lengths and feeds are in the Job Setup's units. G-code uses the library's tool number in
`T.. M6` changes and names the tool in its comments. A Vectric `.vtdb` importer is planned.

### Inlay

An inlay is a V-carved **pocket** and a mirrored **plug** cut with the same V-bit, so the plug's
walls meet the pocket's when it is glued in face down. Its settings, as Vectric's Inlay form names
them:

- **Pocket depth**: how deep the pocket is cut.
- **Glue gap**: the gap left between the plug's face and the pocket's floor. More than 0 and less
  than the pocket depth, and more than the floor ridge: the plug's face seats pocket depth − glue
  gap down in the pocket.
- **Surface clearance**: how far the plug stands proud once seated, to plane off. The plug is cut
  pocket depth − glue gap + surface clearance deep in its blank.
- **Margin**: the area cleared round the plug. Under 2 × surface clearance × tan(half the bit's
  angle) the plug's walls stop short near its edge, and its files say so.
- **Clearing tool**: a Tool Database end mill (its number goes in the `T.. M6`), or **None** and a
  diameter, loaded by hand. Clearing comes before the V-bit, in layers of the stepdown, ramping in
  from each blank's top.

**Part** picks what is cut:

- **Pair** (the default): the pocket in the job's material, the plug from a **second blank** put
  where the job's material goes. Export writes each blank's own files, never both in one: `1 Inlay
  1 - pocket blank.nc`, `2 Inlay 1 - plug blank.nc` (or one file per blank for the whole job). Each
  file says which blank it cuts, how thick the plug blank must be, the fit and the tools, and
  carries the pair's **pair ID**: a pocket and a plug fit when their IDs match. The ID changes when
  anything in the cut does, so a plug from an earlier version of the pair is easy to spot. Zero Z
  on each blank's top; a pair needs Z zero on the material surface and a single-sided job.
- **Both**: pocket and plug in the job's material, the plug beside the pocket.
- **Female** (the pocket only) or **Male** (the plug only): older designs made the pair as two
  toolpaths like this. Export refuses them once they no longer fit each other (another pocket depth
  or V-bit angle on the same shapes).

What can't fit is refused before any file is written: a glue gap of 0 or as deep as the pocket, a
floor ridge as high as the glue gap, a Tool Database V-bit too short for the plug's depth, a
flat-tipped V-bit, a clearing tool that isn't an end mill, or an inlay that cuts through the job's
material. Trim the plug blank inside its cleared margin before gluing.

Older designs and scripts keep working: their start depth and plug depth read as glue gap = pocket
depth − start depth and surface clearance = plug depth, the same cut, and the form shows the gaps
once reopened. An older Export G-code plugin refuses a Pair rather than mix its blanks.

## Laser cutting (experimental)

> **Experimental.** Laser cutting is new and hasn't been run on a real laser yet. Its settings,
> files and behaviour may change between releases. Check every file in a preview, frame it, try it
> on scrap, and never leave the laser unwatched.

**Laser Profile** (the **Laser** family) cuts round closed shapes with a diode laser such as the
xTool D1 Pro. It is a profile, not engraving. The cut runs outside, inside or on the line, offset by
half the tool's **kerf**. Holes are cut before the outline round them, so a part never drops out
before its holes. Each shape gets **Passes** at **Power** (%) and **Speed**, either each pass round
every shape in turn or every pass on one shape before the next. **Bridges** (a number per shape, or
spaced along the cut) leave short uncut lengths that hold parts in the sheet.

Pick a **Laser** tool from the Tool Database (the starter database has the D1 Pro as T90, with
settings for softwood, hardwood and MDF), or set the values on the form. Laser programs have no Z
moves, so set the focus by hand. Machine Setup › Laser sets how they are written:

- the S value for full power (1000 on the D1 Pro)
- M4 dynamic or M3 constant power
- M17 at the start, which the D1 Pro needs to run a file offline
- M8/M9 for air assist (off by default: on some D1 Pro firmware M8 changes the power)
- the return to X0 Y0 at the end

Export never mixes laser and router moves in one file. Laser files are `.gcode`. A whole-job export
of a job that uses both machines gets one file for each run of one machine, the laser's named
"<name> laser". **Name the laser file tmp.gcode** names it for the D1 Pro's offline mode (TF card
or Wi-Fi). A laser file says where the material is (`( Material: … )`), so a sender can show the
job on it.

To send a laser file over USB, **Carvepath Laser** (`apps/laser`, also experimental) is a small
macOS app built from source with `bash tools/bundle-laser.sh`; see
[its README](apps/laser/README.md).

## Toolpaths panel

The **Toolpaths** button opens a panel (it stays out of the way until then): the design's
toolpaths in cutting order (the order Export G-code writes them), each with its type, tool and
depth. Double-click a toolpath (or click it, then **Edit**) to reopen its form filled in as it was
made; **Apply** replaces it, keeping its place in the list (a new name makes a copy instead). Click
a toolpath, then **Move up**, **Move down** or **Delete** (which also removes its drawing).
Deleting a toolpath's drawing ("<name> toolpath") from the browser deletes the toolpath too, and
undoing that brings it back; the panel shows it at the next Carvepath command. Scripts can list,
move, remove and clear toolpaths through the `toolpaths-manage` entry.

Its **Time** column is each toolpath's cut time, and the **Total** row the whole job's. **Status**
says whether a toolpath still matches the design: **Changed: Redraw** once its sketch or body, or
the Job or Machine Setup, has changed since it was made. Click it, then **Redraw**, to make it
again from its settings, or press **Redraw changed** for all of them. Exported G-code
is always made from the design as it is; only the drawing and time go stale.

A toolpath made from every closed shape of a text, or of a whole sketch, follows it: edit the
words and Redraw and export cut every letter of the new text, with nothing to pick again. A
toolpath made from only some of the shapes is refused on Redraw and export, by name, once its
sketch gains or loses shapes, a picked shape changes or the words of its text change: edit it and
pick again. Toolpaths picked by earlier releases cut as before while their sketch and the setup are
unchanged; once either changes (Changed: Redraw) they are refused the same way until picked again,
since their saved picks can't say which shapes they meant. Picks of a sketch holding text made
before 0.2.4 (blank status) have nothing to tell an edit by, so they are refused even unchanged and
need picking once more. Edit still opens the form, with the stale picks cleared. The status is checked
whenever a Carvepath command runs (press **Toolpaths** to check now), and is blank for toolpaths
made before 0.2.4 until they are redrawn. After it, Status lists a toolpath's warnings against the
material as the Job Setup is now: how far it cuts into the bed (and that export refuses it, past the
cut-through allowance) and whether it goes outside the material. The toolpath commands return the
same warnings in their reply's `warning`. Toolpaths made before this list them once redrawn.

A toolpath that couldn't do all it was asked says what
instead of Up to date, for example **1 of 2 shapes not cut: the 1/4 in end mill does not fit** when
a Profile, Pocket, Chamfer, V-carve or Inlay clearing or Laser Profile leaves out whole shapes its
tool doesn't fit in. The toolpath's reply says the same, and its exported files start with it as a
WARNING. A narrow neck in a shape that is otherwise cut is not counted.

## Export

Export the program with the **Export G-code** button (or **File › Export**), into a folder or a
.zip. Each file is named after its toolpaths, as named when they were made ("Profile 1", unless
you gave another name). The dialog's **Files** choice says how the toolpaths are split:

- **One per toolpath** (the default): `1 Profile 1.nc`, `2 Pocket 1.nc`, ...
- **One per tool change**: a file for each run of one tool in cutting order, named after the
  toolpaths in it: `1 Profile 1 + Pocket 1.nc`, `2 Profile 2.nc`.
- **One for the whole job**, pausing at each tool change, named by **File name** (empty: the
  design's name).

**Number in cutting order** (on by default) starts each name with its place in the order, so a
folder lists the files in running order. **Toolpaths** (names, comma-separated; empty: all) limits
what is written. A double-sided job gets a set of files for each side (`side 1 - ...`,
`side 2 - ...`). Each file starts the spindle and pauses for you to confirm. Clearances, feeds and
the post come from the Job and Machine Setup and each toolpath; a design with no toolpaths can't
be exported.

Machine Setup › Controller picks the G-code's dialect:

| Controller | Files | What differs |
| --- | --- | --- |
| GRBL, grblHAL, FluidNC, Buildbotics | `.nc` | The default, and what earlier versions wrote |
| Mach3, Mach4, UCCNC | `.tap` | `G43 H..` after `T.. M6`. Dwells (`G4 P`) are in seconds, so set the General Config to read them in seconds |
| Masso | `.nc` | Dwells written in milliseconds (the Wait is still typed in seconds); `T.. M6` lets Masso measure the tool |
| LinuxCNC | `.ngc` | `G43 H..` after `T.. M6`; ends with `M2` |
| Marlin (MPCNC, LowRider) | `.gcode` | `;` comments, one command a line, `M117` messages, no `M6` (tool changes pause) and no `M30`. Arcs need Marlin's `ARC_SUPPORT`, and `M3` its spindle feature |

Only GRBL output has been run on a machine (a Onefinity with the Buildbotics controller). The
others follow each controller's documentation: check a program in the air before cutting, and
please report what you find.

The G-code is in millimetres or inches (Machine Setup),
with Z0 on the material's top or the machine bed (Job Setup). Curves such as rounded profile
corners are written as arcs (G2/G3, helical when the tool ramps down), not as many short lines.
After each spindle start the program pauses (M0) with a message until you press Continue, since the
controller can't tell when the spindle is up to speed; Machine Setup › Spindle start can wait a set
time (G4) instead, or go straight on.

### Offline MASSO wrapped Profiles, Pockets and single open Quick Engrave

Install **both** packages from this revision together. Rotary jobs use a tagged toolpath
list so planar-only exporters refuse them. Early experimental rotary saves lack this
protection. Reapply Machine Setup with the wrap diameter and save them again using this
build before sharing within the project. Keep the wrap diameter at zero for planar jobs.
Existing designs without this setting open as planar.

1. In Job Setup choose single sided, lower left without offset. Surface Z0 remains the
   default. After Machine Setup has a valid wrap, reopen Job Setup to select Cylinder axis
   Z0 for already round stock: cutting Z is
   radius minus depth, clearance is radius plus the clearance gap, and each tool-change
   cue names the axis datum. An axis-zero design requires a valid MASSO wrap and cannot
   be changed to planar until surface Z0 is restored. An older exporter refuses the new
   datum rather than posting a surface-zero program. Establishing the physical axis
   work zero is the operator's responsibility; it has not been verified on hardware.
   Enter the cylinder's length as the size along its axis (width along X, height along Y).
   Thickness limits radial cut depth.
2. In Machine Setup select Masso, manual tool change and Return home off. Enter a positive
   **MASSO wrap diameter** in the job's units and choose the **MASSO cylinder axis**. Set
   clearance and optional plunge gap above the surface. The rotary post skips planar home
   positions and assumes the first tool is already loaded and the cylinder lies along that axis.
   The sheet's other size becomes one turn, π × diameter, and follows the diameter: Job
   Setup shows it, ignores a typed value, and Draw the material draws the one-turn sheet
   with its two seam lines (its edges around the cylinder) running past both ends.
   Changing the diameter marks existing toolpaths **Changed: Redraw**.
3. Create router Profiles and Pockets, or create one Quick Engrave from selected open sketch
   curves. Wrapped Quick Engrave requires **Fill: none**, a flat end mill and a positive depth
   within one tool pass. Its strokes may cross the seam without a retract within a stroke. Pick
   only the intended lines in the sketch; closed, mixed or unsupported curves are refused.
   A Quick Engrave must be the design's only wrapped toolpath. Any other unsupported toolpath
   refuses the whole design before a file is written, even when only Profiles are selected.
   Use Export G-code. A single Profile or Pocket has a cylinder-path preview tied to the
   posted motion. Multi-operation jobs and Quick Engrave keep their flat drawing. The
   time estimate remains planar; check output offline.

For **Round Square Stock**, set the target diameter in Machine Setup and select Cylinder axis
Z0 in Job Setup. Enter the measured side of the centered square blank in the Round Square Stock
form; Job Setup thickness must match that side. Keep this as the only toolpath, with a flat end
mill and a pass depth no greater than 2 mm. The whole entered axial length is the useful cut
length; exclude ends and workholding from it. The rounding post treats Machine Setup's Safe Z
as a gap **above the original square's corners**: a 45 mm square needs Z36.819805 or higher for
a 5 mm gap, even when the target diameter is 40 mm. Every axial or A index first retracts there.
It times feed indexes at that clearance radius and refuses an overly wide stepover. The drawing
samples final axial passes on the target cylinder; it is a placement preview, not a removal or
workholding check. Editing the stock or setup and using Redraw changed regenerates that drawing;
Export G-code always rebuilds the full path. This workflow has offline analytic and SolidCraft
checks, but no native VCarve NC or physical clearance verification.

Export G-code's **Files** (a file per toolpath, per tool, or one for the whole job), **Number
files in cutting order** and **Toolpaths** work as for a flat job, in the Toolpaths list's order.
Every file starts and ends as a single wrapped toolpath does. Within a file, toolpaths with the
same tool run on: retract to clearance, index the axial word and A there, and carry on, with the
spindle running and G93 still active. A change of speed alone sets the new speed at clearance. A
new tool retracts to clearance, then writes `M05`, `G94`, an on-screen `MSG` identifying the
tool and stock-top Z touch-off, and `M0`. It lifts immediately after that stop, before starting
the spindle. Spindle-start Pause writes a visible `MSG` and `M0`; it then lifts again before
the first axial or A index. A speed change with Pause also lifts after its stop. Rotary jobs
never use M6. A file per toolpath is the same as a design holding only that toolpath, apart
from its title line.

A saved Tool Database number identifies the physical cutter across wrapped operations, even
if its editable name changes. Without a number, the cutter's name and shape must agree to run
on without a change. Two different cutters whose names print as the same startup load cue, or
one T number with conflicting shapes, refuse the whole design before any file is written,
including a filtered export. Parentheses are removed from printed comments, so `A(B)` and `AB`
both print as `AB`; rename one cutter so its printed name differs. Give distinct cutters
distinct Tool Database numbers and visible names. Files per tool use this same rule;
their names still follow the toolpaths' names and gain a suffix if those file names collide.

At the start of each file, the existing post lifts to clearance *before* the first spindle start.
If **Spindle start** is **Pause**, it does not lift again after that startup pause before the first
axial or A index. Do not jog Z during that pause. This startup sequence is part of the existing
single-toolpath output; the fresh post-pause lift above applies to subsequent tool or speed
changes within a file.

| Cylinder axis | Axial word | Turns A | Vectric post with the same convention |
| --- | --- | --- | --- |
| Along X (default) | X = developed X | `-360 × Y / (π × diameter)` | Onefinity Masso WrapY2A |
| Along Y | Y = developed Y | `-360 × X / (π × diameter)` | Onefinity Masso WrapX2A |

The developed lower left sets axial zero and A0. A program uses only its axial letter, A
and Z. The post rejects tool-center positions outside the cylinder's length, cuts reaching
the axis and A outside −720° to 0°. This two-turn bound is a software choice. Paths may run on across the seam past one turn, within
that bound. A closed shape may not: Export refuses a Profile whose closed path spans more
than one turn around the cylinder, before writing any file, naming the toolpath and how far
it would cut over itself (for example `Band: … would cut over itself by 10.407 mm (23.476°)`).
Open paths longer than one turn are not refused. Wrapped Pockets also keep their own
whole-cut limit (cutter width included). A design saved before the sheet followed the
diameter opens and exports the same motion: A depends only on the diameter, and Job Setup
shows the corrected sheet. Saving Job Setup or Machine Setup on a wrapped job stores the sheet
with one turn around the cylinder (the typed size is kept beside it, so turning the wrap off
or changing the cylinder axis brings it back). An exporter from before this change bounds
paths by that stored sheet, so on a new save it either writes this build's program or refuses
before writing; it never writes a self-overlapping shape. It does refuse seam crossings past
one turn that this build exports. Actual sign, travel,
alignment and clearances remain unverified. Toolpath lists are saved under `rotary_x` or
`rotary_y`. A design set up along Y carries its tag from the Machine Setup save, before
any toolpath exists, in the same metadata write as the setup. Planar builds and builds that
only know cylinders along X therefore refuse to add a toolpath to it, edit its Machine
Setup or export it. A list saved for one axis is refused under the other.

An older build can still re-save the setup of a Y design: an X-only build's Job Setup drops
the axis, a planar build's drops the axis and the diameter. The `rotary_y` tag survives, so
every reader keeps refusing toolpaths, edits and export. To recover without redrawing,
open **Machine Setup**: it shows **Restore the cylinder along Y**. Choose **Along Y**, check
the diameter and the MASSO settings, and tick it. Only a complete, valid MASSO wrap along Y
is accepted. The restore updates the setup, material sheet, cylinder and A0 seam, while keeping
the toolpath list, its order and path drawings as saved. A changed toolpath still needs **Redraw
changed**. An untagged legacy drawing is preserved and the restored drawing gets a distinct
name. Any other save, an unticked or cancelled
dialog, X, a zero diameter or another controller is refused and changes nothing. Undo of the
older build's edit also works. The restore is offered only when the list carries the Y tag
alone; conflicting or unknown tags stay refused.

An older planar build can likewise re-save Machine Setup on an X design and drop its diameter.
When a surviving `rotary_x` list identifies that design, Machine Setup shows **Restore the
cylinder along X**. Keep **Along X**, enter the known diameter and tick the box. The same
complete MASSO setup check and refusal before repair apply. The material, cylinder and seam
redraw on restore; the toolpath list and path drawings stay as saved. An X design with no
toolpaths has no rotary tag; after the
older planar re-save it is an ordinary planar design, so set its diameter in Machine Setup
before adding a wrapped path. A conflicting or unknown tag is never offered a restore. If the
older build also discarded the size typed before wrapping, recovery keeps the size it left;
that earlier planar size cannot be reconstructed from the saved design.
See the [MASSO Rotary Axis Quick Start](https://docs.masso.com.au/quick-start-guides/rotary-axis).

**Wrapped preview.** An eligible Profile or Pocket keeps its flat drawing ("Profile 1
toolpath") and also gets a toolpath preview on the cylinder when the whole path fits the drawing
limits. It shows the tool tip's path, not material removal:

| Sketch | Colour | What it shows |
| --- | --- | --- |
| Profile 1 wrapped preview | Blue | Cutting moves (G1), with the flat drawing's direction ticks |
| Profile 1 wrapped rapids | Orange | Rapids (G0): retract, index at the clearance, approach to the plunge gap |
| Rotary cylinder | Grey | The cylinder's ends, the axis past both ends with an arrow at the far end, and at the zero end a quarter-turn arrow for the way the drawing wraps |
| Rotary seam | Red | The seam: A0, where the sheet's ends meet, with a mark at the zero end |

The preview is the program Export G-code writes for the toolpath, read back: the same rebuild,
datum placement and post, then every G0 and G1 drawn, on either cylinder axis. Posted axis-zero
Z is converted back to a radial distance from the surface before drawing. A cut at
surface-relative depth Z is drawn at radius diameter / 2 + Z, turned −A from the top. Each move is drawn in steps
of at most 1°. Rapids are drawn as straight lines in the axial word and A. The program's first
index starts wherever the machine is, so the rapids start at the first pass. The cylinder lies
along the chosen axis under the developed drawing's zero edge (Y0 along X, X0 along Y), with
its top line on the material surface (the design's Z0). The flat drawing is the sheet rolled up
from that edge and reads the same from outside. That is how the post's sign is drawn. The
rotation sense on the real machine is still unverified. The preview is in the design's
millimetres whatever the job's or the program's units.

Machine Setup and Job Setup redraw the cylinder and seam. A toolpath's wrapped preview is
redrawn with the toolpath: after changing the diameter or the axis, the Toolpaths panel shows
**Changed: Redraw** until you redraw it. Export accepts Profiles and Pockets in order, or one
restricted open Quick Engrave alone. A single Profile or Pocket gets a cylinder path preview.
An open Quick
Engrave keeps its flat drawing and full export, with a note that its cylinder path preview is
unavailable. A mixed or unsupported job is refused by export. A Profile or Pocket path that
exceeds the preview's point, accuracy or host-call budget gets no blue or orange wrapped sketch;
any previous ones are removed and the reply says why. Its flat drawing, saved toolpath and full
G-code remain available.
Setting the wrap diameter back to zero removes Carvepath's registered cylinder, seam and wrapped
previews. Carvepath records each generated sketch's host ID and checks it before replacing or
deleting the sketch. If a user sketch already has a drawing name, Carvepath uses a distinct name.
Sketches made by an older build without an ownership record are preserved; remove an obsolete one
manually after checking that it is not your source geometry.
Run `python3 tools/rotary_preview_smoke.py` after packaging (with `CLI=/path/to/solidcraft-cli`,
or `solidcraft-cli` on PATH) to check the preview in the host against the exported program on
both axes. Add `--baseline-dist DIR` with packages built from main to check that flat drawings
and exported files stay the same.

Each pass indexes at clearance. Linear segments use [G93 inverse time](https://docs.masso.com.au/supported-g-codes/g93-inverse-time-mode)
with F equal to feed divided by developed XYZ distance, using plunge feed for radial moves.
Only the axial word and Z change units. The program restores G94 before ending. Turns
are timed by developed surface length, so the tool tip below the surface moves no faster
than the programmed feed.

A wrapped Pocket uses the ordinary pocket planner on the developed drawing, so its floor is the
pocket depth below the cylinder surface (flat in developed space, a constant radius on the
part). Holes in the picked profile stay standing as islands. Loops and raster rows at one depth
stay down only where the link keeps the cutter inside the cleared area. Every other move between
them retracts to clearance and indexes A there, never at cutting depth.
A wrapped Pocket must fit in one turn, on either cylinder axis. The span of its turning
coordinate (developed Y along X, developed X along Y), plus the cutter's width as the part sees it
at full depth (`2 × R × asin(r / (R − depth))`), must not exceed `π × diameter`. Otherwise the
second turn would cut the walls or islands the pocket leaves standing, and the export is refused
before any file is written. The error names the Pocket and the cutter-sweep excess in mm and
degrees. An open Profile may still run past one turn within A's travel bound.
Use the rotary smoke scripts in `tools/` for offline SolidCraft checks. Optional comparisons against older plugin versions require separately built baseline packages.

## Build

```
rustup target add wasm32-unknown-unknown
cargo install wasm-tools
./tools/package.sh          # writes dist/carvepath.zip and dist/carvepath-exporter.zip
cargo test -p carvepath-engine -p carvepath-plugin -p carvepath-exporter
```

A native `cargo build` of the two plugin crates fails at link time; only their wasm build (which
`package.sh` makes) is meant to link.

**Releasing.** Both plugins share one version. Set it in `packaging/plugin/plugin.json` and
`packaging/exporter/plugin.json`, give CHANGELOG.md a `## X.Y.Z` section, then push a tag `vX.Y.Z`.
The Release workflow checks the three agree, tests and packages, and publishes `carvepath.zip`
here and `carvepath-exporter.zip` in `CAMCarve/carvepath-exporter`, each with the changelog's
section as its notes.

| Folder | What it is |
| --- | --- |
| `crates/engine` | The toolpath engine, plain Rust with no SolidCraft dependency |
| `crates/plugin` | The Carvepath plugin: commands, forms, setup and panels |
| `crates/exporter` | The Export G-code plugin |
| `packaging` | The two plugins' manifests, icons, and the panel layouts (`plugin/ui.json`) |
| `tools` | Packaging, and a Python checker that simulates a program against a height map |

## Known limitations

These come from what SolidCraft's plugin interface allows today:

- **Toolpaths are drawn as 3D sketches** in the browser ("Profile 1 toolpath"), not as an overlay
  in the 3D view: plugins can't draw in the view yet.
- **Dropdowns can't list the design's own names**, such as its toolpaths, so the export dialog
  takes toolpath names as typed text.
- **Panels open 320 px tall** and don't grow to fit their content; drag them taller.
- **Panels refresh only when a Carvepath command runs**, not after other edits to the design.
- **Form sections always start unfolded.**
- **A ribbon command always opens a dialog**, even one with no fields (Toolpaths).
- **A design's toolpath forms can't remember a toolpath by anything but its name**: renaming a
  toolpath in its form makes a copy.
- **Rotary jobs** and a Vectric `.vtdb` tool importer are planned, not built.

Designs made with the earlier V-Carve plugin still open: Carvepath reads their toolpath list and
kept images, and saves the list under its own name the next time it changes.

## Disclaimer

Carvepath is **alpha software**: an early release, still being tested and changed. Expect bugs,
and expect files and settings to change between versions.

It is provided **"as is", without warranty of any kind**, express or implied, including any
warranty of merchantability, fitness for a particular purpose or non-infringement, as the Apache
License 2.0 below says in full. **You use it entirely at your own risk.** The authors are
not liable for any damage or loss that comes from using it, including damage to your machine,
tools, material or workplace, and injury.

CNC routers are dangerous machines. G-code from Carvepath, as from any CAM software, can be wrong:
a wrong depth, feed, tool or position, or a move through a clamp. Before you run a program:

- Check the setup it was made with: units, Z zero, XY datum, material size and the tools.
- Preview the G-code in your controller or a G-code viewer, and check its depths and extents.
- Run the first pass of a new job in the air or in scrap, at a low feed override.
- Wear eye and hearing protection, keep clear of the cutter, and stay at the machine with a hand
  near the stop.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE). `wit/plugin.wit` is SolidCraft's
plugin interface, copyright the SolidCraft maintainers, used under the same licence.
