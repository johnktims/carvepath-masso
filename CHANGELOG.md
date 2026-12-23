# Changelog

Carvepath is released as two SolidCraft plugins, each from its own repository: **Carvepath**
(`CAMCarve/Carvepath`) and **Export G-code** (`CAMCarve/carvepath-exporter`). Both are built
from this repository and released together.

## Unreleased

- Fixed: a Profile with tabs on many parts failed with "This plugin used all 100,000,000,000 fuel
  allowed". On 80 mm circles with 4 tabs each it gave out at 26 circles with a 0.5 mm final pass and
  at 72 without; about 150 and 230 now calculate. A job that is still too large is refused with
  about how many of its shapes to pick, to cut the rest with more toolpaths. No move, tab or
  warning changes.
- Added: a Profile warns when a tab, placed or automatic, joins material thinner than half the tab's
  length. In a slot or an arm little wider than two cutters the cuts down both sides leave only a
  sliver for it to hold on to (a 14 mm slot, 6.35 mm cutter: 1.3 mm, or 0.3 mm with a 0.5 mm final
  pass). It looks for the widest way through each tab, past every cut, from the part to the sheet.
  Two tabs level with each other across a narrow notch, which join the part only to itself, are now
  warned of too, and so are parts tabbed only to each other. No move changes.
- Added: a Profile warns when its automatic tabs hold by less than half their length, as placed ones
  do. An evenly spaced tab can land in an inside corner, where the cut either side of it leaves
  little or nothing of a short one (a 3 mm tab in the corner of a 60 x 40 mm inside cut, 6.35 mm
  cutter: about 0.3 mm), or where the cut runs past it again. The warning is on the toolpath and in
  the file's comments; no move changes. **Keep tabs off corners and curves** avoids most of them.
- Fixed: turning automatic tabs into placed ones could shift them when the Profile had no final pass.
  A placed tab's warning that it runs into an automatic one went by the same shifted places.
- Fixed: a Profile's automatic tabs were missing or too short on some passes when it had a final
  pass. A tab at an inside corner could be cut away on the way down (a 40 x 30 mm inside cut with
  one tab, not moved off corners, and a 0.5 mm final pass had none left), and one near where the
  cut starts could lose a millimetre or more on any pass, the final one included. Every pass now
  lifts for the whole of every tab. **Export again** any Profile with automatic tabs and a final
  pass; its G-code can change. Without a final pass it is byte for byte the same.
- Added: **Profile Tabs** (Cut) places holding tabs on a saved Profile wherever a sketch line drawn
  across its parts crosses them, so the tabs line up across a sheet of nested parts. The view shows
  them before you accept or cancel them together, and the line's sketch is deleted afterwards.
  Single tabs can be added, moved and deleted, and automatic tabs turned into placed ones. Tabs
  are kept on the part's outline through save, reopen and Redraw; when the shape changes from under
  them the Toolpaths panel says so and Export refuses the toolpath until they are fixed. Their
  length, thickness and shape are the Profile's. An earlier build refuses a design with placed
  tabs. Designs without placed tabs export as before, but for the fix above.
- Changed: the `tool-database` entry is gone, as SolidCraft allows a plugin 32 entries. A script
  that ran it to show the Tool Database panel runs `tool-library` with no parameters instead.
- Added: **Start depth** on Profile, Pocket, Drilling, V-carve and Quick Engrave begins the
  toolpath below the material's top, in the floor of a recess: its depth counts from there (start
  5, depth 3: down to Z-8), with no passes spent in air. Rapids stay above the top; each pass is
  fed straight down into from the plunge gap. Bed and tool-reach warnings, the Toolpaths panel's
  depth and the file's comments count it. A wrapped job refuses it, and an earlier exporter
  refuses a design that has one rather than cutting it from the top. 0, the default, and every
  design without one export byte for byte as before.
- Added: a V-carve deeper than its V-bit's pass depth is cut in passes. Each earlier pass follows
  the final path lifted to the next level (pass depth, twice it, and so on), only where that
  level reaches new material, so no move cuts more than the pass depth of new depth. The last
  pass is the same as before. The pass depth is the new **V-bit pass depth** field under
  Customizable Tool Settings, filled from the Tool Database V-bit. The same applies to the
  V-bit's part of V-carve inlay pockets and plugs. 0 keeps the single pass, and saved designs
  export the same G-code. The time estimate includes the added passes.
- Added: V-carve takes a **Clearing tool** from the Tool Database, as V-carve inlay does. A
  numbered end mill is changed to by its T number (no load-by-hand pause), runs at its own speed
  and feeds and clears in layers no deeper than its pass depth for the job's material and machine,
  also after the material changes (a stepdown set on the toolpath still wins). A V-bit, ball nose or drill is refused as the clearing tool, and so is an end mill with the
  V-bit's number. **None**, the default, keeps the diameter field, and existing V-carves export
  the same G-code.
- Fixed: a Profile, Pocket, Chamfer, V-carve or Inlay clearing or Laser Profile that leaves out
  whole picked shapes because its tool doesn't fit in them now says how many, for example
  "1 of 2 shapes not cut: the 1/4 in end mill does not fit": in its reply, in the Toolpaths
  panel's Status (kept in the design) and as a WARNING at the top of its exported files. Before,
  those shapes were dropped without a word. The cutting moves are unchanged, and a design whose
  shapes are all cut exports byte for byte as before.
- Changed: a router **Profile** of a shape with holes (a ring, a letter with counters, a plate with
  holes) cuts each hole to full depth before the shape's outline, so the part is still held by the
  sheet while its holes are cut. Before, the outline came first and the part could come loose
  first. Each shape is still finished before the next, in the same order, and each loop's passes
  (tabs, ramps, final pass) are the same moves as before, reordered. This is a deliberate change
  in output: a design saved by an earlier build exports in the new order. Shapes without holes,
  and every other toolpath, export byte for byte as before. Wrapped Profiles follow the same
  order.
- Added: 3D Roughing and 3D Finishing take a **Side**. Side 2, on a double-sided job, machines a
  body's underside (its carved face turned down in the design), read from below and worked out on
  the material as it lies turned over. Export writes it only in the side 2 files, mirrored for the
  Job Setup's flip, from any datum and Z zero. Side 1 is the default, and existing toolpaths and
  their G-code are unchanged.
- Added: the Tool Database's **Find** forgives spacing, punctuation and a slip in a longer word,
  finds sizes in either unit (`6mm`, `1/4"`, `0.25 in`), and matches a tool's new **Manufacturer**
  and **Part number** (set in Edit Tool). Everything it found before it still finds, except that
  `T5` now finds only T5, not T50 to T59. When one tool is left, it becomes the picked tool.
- Added: **Type**, **Manufacturer**, **Diameter** (sizes, ranges and bounds in mm or inches) and
  **Pinned only** filters in the Tool Database panel, with a count of the tools shown.
- Added: **pinned** tools, per user and per database: they head the Tool Database list and the
  toolpath forms' Tool dropdowns.
- Fixed: Edit Tool run from a script with only some fields no longer rewrites an inch tool's sizes
  and feeds as if typed in inches from millimetre values, and switching **Air assist** in Edit Tool
  is saved.
- Changed: a tool database too big for the design to keep a copy of (64 KiB) is refused with a
  message that says so and to split it, instead of SolidCraft's metadata error.

- Added: side 2 is refused before anything is saved or exported on a single-sided job or one
  without a Job Setup, on a wrapped job, for an image relief, and for a body whose underside is
  flat. A design with a side 2 3D toolpath tags its toolpath list, so earlier builds refuse it
  rather than cutting the underside's model into the top.
- Added: **Machining boundary** on 3D Roughing and 3D Finishing, for bodies and images: **Model**,
  **Material** or **Sketch shapes** (closed profiles picked in the view, holes left uncut), with a
  signed **Boundary offset**. Finishing splits straight or angled raster rows at the boundary,
  covers each selected area's corners and curved edges, and retracts between separate areas.
  Z-level roughing stays a model sample or two inside it. Raster roughing clips its rows and
  checks its links. An empty boundary is refused.
  Editing the boundary sketch marks the toolpath Changed: Redraw, and export follows it.
- Added: Job Setup's **Cut-through allowance**, how far a cut may go below the material's underside
  (default 1 mm, or 0.04 in for a job in inches; designs from before it read as the default).
  Export G-code now refuses, writing nothing, when an exported toolpath cuts deeper than the
  material's thickness plus the allowance, naming each such toolpath and how far it goes. A cut
  within the allowance exports with the program's comment as before; a filtered export is checked
  only for the toolpaths it writes. Each side of a double-sided job is measured from its own face,
  a two-blank inlay's plug is left to its own blank, and wrapped jobs keep their own limits.
- Added: the Toolpaths panel's Status lists each toolpath's bed and off-material warnings against
  the Job Setup as it is now, before export, and the toolpath commands return them in their
  reply's `warning`. Going outside the material stays a warning.

- Fixed: a relief that fills its material no longer sends the tool outside the blank at full
  depth. The default Model boundary now stops at the material when there is a Job Setup; before,
  export only added a "goes outside the material" comment. Toolpaths made earlier read as Model
  with no offset, and a model inside its material exports byte for byte as before.
- Fixed: a Sketch machining boundary that extends beyond the material is clipped to the
  material when Job Setup is present, including after a positive boundary offset.
- Fixed: editing the words of a text no longer carves only part of the new text. A toolpath made
  from every closed shape of a text (or of its whole sketch) now follows it, and Redraw and export
  cut every letter of the new words, as a fresh toolpath of them would. A toolpath made from only
  some of the shapes is refused, naming it, on Redraw and export once its sketch gains or loses
  shapes, a picked shape changes or its text's words change; it never cuts other shapes silently.
  Such picks are saved in a form earlier builds refuse to read rather than cut part of a word.
  Toolpaths picked by earlier builds export the same bytes while their sketch and setup are
  unchanged, and are refused by name, on Redraw and export, once either changes; Edit opens their
  form with the stale picks cleared. Picks of a sketch holding text made before 0.2.4 (no
  record of what the toolpath was made from) are refused even unchanged and need picking once
  more; Redraw changed lists them as failed. A pocket and plug kept in different forms that cut the same
  shapes are still checked against each other.
- Fixed: reordering a boundary sketch's profiles no longer silently changes the picked shapes
  in a saved 3D toolpath. If an edited multi-profile sketch cannot be matched, export asks for
  a fresh selection.

- Added: **Machine Setup › Restore the cylinder along X** for an X-mounted design whose
  diameter an older planar build dropped. A surviving `rotary_x` toolpath list is required;
  choose Along X, enter the known diameter and tick the box. Until then the design remains
  refused. The restore preserves its toolpaths and drawings in one undoable setup write and
  sizes the sheet and redraws its seams from the restored diameter.
- Changed: with a **MASSO wrap diameter** set, the sheet's size around the cylinder is one turn,
  π × diameter. Job Setup shows it and ignores a typed value; the cylinder's length is the size
  along its axis. Changing the diameter resizes the sheet and marks existing toolpaths **Changed:
  Redraw**. Draw the material draws the one-turn sheet and its seam lines.
- Changed: wrapped paths are bounded by the cylinder's length and by A −720° to 0°, no longer by
  the typed sheet, so they may still run on past the seam. Designs saved earlier, whatever sheet
  size they held, export the same motion.
- Changed: a wrapped job's setup is saved with one turn as the sheet around the cylinder, the
  typed size kept beside it. An older Export G-code bounds paths by the saved sheet, so on a design
  saved by this release it writes the same program or refuses before writing, never a closed shape
  that overlaps itself.
- Added: Export refuses a wrapped Profile whose closed path spans more than one turn around the
  cylinder, before writing any file, naming the toolpath and by how much it would cut over itself.
  Open paths longer than one turn still export.
- Changed: a wrapped Pocket's whole-cut refusal now names the toolpath and its cutter-sweep excess
  in millimetres and degrees, before any file is written.
- Added: one open-curve Quick Engrave toolpath can wrap around either MASSO cylinder axis
  with a flat end mill, Fill: none and surface Z0. A stroke crosses the seam continuously;
  separate strokes index at clearance. Closed or unsupported selections refuse export.
- Added: **Machine Setup › Restore the cylinder along Y**. When an older Carvepath build
  re-saves a Y-mounted rotary design's setup and drops its cylinder axis or diameter, the
  design stays refused, as before. Machine Setup now offers to restore it: choose Along Y,
  check the diameter and tick the box. Only a complete MASSO wrap along Y is accepted, and the
  toolpaths are kept exactly as saved. The restored sheet follows the diameter and redraws its seams.

### Inlay pairs on two blanks

- Added: **Inlay › Part › Pair**, the new default. The pocket is cut in the job's material and the
  mirrored plug from a second blank. Export G-code writes each blank's own files, whatever the
  Files choice, each naming its blank, the plug blank's thickness, the fit and the tools, with one
  **pair ID** for the pair. An older Export G-code plugin refuses a Pair and writes nothing.
- Changed: the Inlay form takes **Glue gap** and **Surface clearance** (as Vectric's Inlay form
  does) instead of Start depth and Plug depth, with readouts of the plug's seat and cut depth.
  Older designs and scripts read as before: glue gap = pocket depth − start depth, surface clearance
  = plug depth, the same cut.
- Added: Inlay **Clearing tool**, a Tool Database end mill: its tool number goes in the G-code's
  `T.. M6`, with its feeds, instead of a pause to load it by hand.
- Fixed: the plug's clearing plunged to the start depth and took its first cut over 3 mm deep. It
  now ramps in from the blank's top in layers of the stepdown. **Plug files gain passes and take
  longer** (3.8 mm deep with a 0.75 mm stepdown: 6 layers instead of 2).
- Fixed: a Pair's pocket and plug are cut exactly enough to fit. A band of floor passes could be
  skipped, leaving a ridge higher than the floor ridge (0.18 mm with a 0.1 mm floor ridge on a 0.2
  mm glue gap), and the bit stopped short of some sharp corners. **Pocket files change too**: they
  gain those passes, and keep every cut they had. Older standalone female and one-blank pocket
  paths retain their old output; plain V-carves are unchanged.
- Added: inlay settings that can't fit are refused before any file is written: a glue gap of 0 or
  as deep as the pocket, a floor ridge as high as the glue gap, a Tool Database V-bit too short for
  the depth, a flat-tipped V-bit, a clearing tool that isn't an end mill, an inlay that cuts through
  the job's material, and a Female and a Male toolpath on the same shapes that no longer fit each
  other.
- Changed: a narrow inlay margin's warning goes in the plug blank's files, not only the first file.
- Fixed: inlay export refuses any pocket or plug cutter sweep outside the declared stock, a known
  V-bit or clearing end mill cutting length shorter than an emitted cut, and MASSO inlay cutters
  numbered outside its T1–T100 spindle range. These refusals occur before writing any file.
  A standalone Female or Male keeps its saved output when only the unexported role is beyond a
  cutter's reach; Pair and Both check both roles.

- Added: a MASSO wrapped design may hold any number of Profiles and Pockets. Export G-code
  writes them a file per toolpath, a file per tool or as one job, numbered in cutting order and
  filtered by **Toolpaths**, as it does for a flat job. Between toolpaths with the same tool the
  program retracts to clearance and indexes there with the spindle running. Between tools it
  retracts, stops the spindle, leaves inverse time (`G94`) and pauses with an on-screen
  cutter and Z touch-off cue, then lifts before restarting the spindle. A spindle-start
  Pause displays an on-screen cue and lifts again
  before indexing, as Z may be unknown after the operator resumes.
- Fixed: wrapped tool changes and per-tool files use the physical cutter's saved T number, or
  the label and shape for a cutter without one. A reused T number with conflicting shape, or
  duplicate labels for different cutters, refuses the whole design before any file, including
  when Toolpaths selects only one. Real same-cutter runs continue without a change stop.
- Changed: a wrapped design with any toolpath other than a Profile or Pocket is refused before
  any file, except for one supported open-curve Quick Engrave on its own. Mixing Quick Engrave
  with another toolpath also refuses the whole design. Existing single-Profile, single-Pocket
  and flat programs are unchanged byte for byte.

## 0.5.0: Tool dropdowns by name, buttons without an empty dialog

Carvepath now needs **SolidCraft 0.62.0** or newer (it needed 0.59.0); older releases refuse to
install it. Export G-code is unchanged apart from its version and still runs on 0.59.0.

- Changed: a toolpath form's **Tool** dropdown lists each tool by number and name ("T2 - 1/4 in
  end mill") instead of bare tool numbers. Any tool number is offered, not only T1 to T99. The
  dropdown still lists only the tools this toolpath can use, and **None** still uses the form's
  own settings. Scripts and other plugins send the tool as before ("T5", or "none").
- Changed: the ribbon's **Toolpaths** button and its menu item show the Toolpaths panel straight
  away, without a dialog that only says "This entry has no settings". Every Carvepath command
  without settings is marked the same way, so any later button for one runs at once too.

## 0.4.1: source formatting

- Changed: the source is formatted with rustfmt in SolidCraft's settings, and CI checks it. The
  plugins work exactly as in 0.4.0.

## 0.4.0: Job Setup › Material, feeds and speeds by material

- Added: **Job Setup › Material**, one of the design's Tool Database materials (the Tool Database
  panel's Material sets the same). New toolpaths take its feeds and speeds, and **G-code export
  uses it**: a toolpath whose Tool Database tool was set up for another material is exported at
  this material's feed, plunge feed and spindle speed (pass depth and stepover stay, as they shape
  the toolpath). A toolpath made for the job's own material keeps its values, edits included.
  Toolpaths made before this release don't record their material and are exported as they are.
  The exporter reads the design's copy of its Tool Database: release both plugins together.
- Added: **the design keeps a copy of its Tool Database** (design data `org.carvepath.tools`),
  written when one is loaded or edited. Toolpaths and the Tool Database panel's refresh use the
  copy, and only the Tool Database commands read the file. A plugin that makes toolpaths through
  Carvepath (Easy MDF Door) can now cut with real tools ("T5") and set the Job Setup: a run another
  plugin starts can't read folders. A change made to the database file outside Carvepath shows once
  the database is opened again with Setup › Tool Database.
- Fixed: another plugin making toolpaths through Carvepath (Easy MDF Door, Easy Euro Hinge) failed
  with "permission denied: files.read:library" once the design had a Tool Database loaded.
  Carvepath brought the Tool Database panel up to date after the toolpath, reading the database
  file, which a run started by another plugin may not do. It now skips that after toolpath forms
  with Tool › None and after `toolpaths-manage`.

## 0.3.0: Tool › None, experimental laser cutting, SolidCraft 0.59.0

- Added: **Tool › None** in the toolpath forms that take a Tool Database tool. It uses the form's own
  sizes, speeds and feeds as they are, and is never picked for you. Another plugin that makes
  toolpaths through Carvepath passes it, so the form doesn't put the database's first tool in place
  of the bit sizes the plugin gives.
- Changed: Carvepath now asks for **SolidCraft 0.59.0** or newer. That release takes plugin
  manifests up to 128 KiB, twice the old limit, so Carvepath's forms have room to grow; older
  releases refuse to install it. The Export G-code plugin asks for no particular version.
- Changed: **Export G-code needs a valid Job Setup**. A design without one used to export in its own
  coordinates, so a part drawn round the origin ran partly off the machine. Set the material and
  X0 Y0 in Setup › Job Setup first.
- Fixed: **a dense toolpath failed instead of being made.** Its drawing could need more lines than
  SolidCraft keeps in one sketch (20,000), as two 35 mm hinge-cup pockets 13 mm deep do, and the
  whole toolpath was refused. Such a drawing is now simplified to fit: points the line can do
  without are left out, keeping it within a few thousandths of a millimetre of the path in
  practice (the reply's `simplified_mm` says how far). A toolpath too long to draw even so is drawn
  from its start only, and the reply says so. The G-code is unchanged: it is always the whole path.
- Release both plugins together: the exporter carries its own copy of the engine.

### Experimental: laser cutting (xTool D1 Pro)

Laser cutting is **experimental**: it hasn't been tried on a real laser yet. Check every file in
the sender's preview, frame it, and watch the first cuts.

- Added: **Laser Profile** (a new **Laser** family): cuts round picked closed shapes with a diode
  laser. The cut is outside, inside or on the line, offset by half the kerf. Holes are cut before
  the outline round them, and each shape is cut in several passes. Optional bridges hold parts in
  the sheet. It writes no Z moves: set the focus by hand.
- Added: **Laser** tools in the Tool Database, with kerf, power (%), speed, passes and air assist
  for each material. The starter database has an **xTool D1 Pro 10 W laser** (T90).
- Added: **Machine Setup › Laser** sets full-power S (1000 on the D1 Pro), dynamic (M4) or constant
  (M3) power, the M17 start the D1 Pro needs offline, whether to write M8/M9 for air assist, and
  the return to X0 Y0.
- Added: **Export G-code** never puts laser and router moves in one file. Laser files are `.gcode`;
  a whole-job export gets "<name> laser.gcode". The new **Name the laser file tmp.gcode** option
  names it for the D1 Pro's offline mode. A laser file says where the material is
  (`( Material: X … to …, Y … to … mm )`), for a sender's preview.
- Changed: Export G-code refuses a **laser toolpath that cuts off the material** set in Job Setup
  (a router's still gets a warning in the file). An outside cut along the edge may overhang it by
  half the kerf.
- Added: **Carvepath Laser** (`apps/laser`), a macOS app that sends a laser file to a GRBL laser
  over USB: preview fitted to the material, checks for router programs, framing, a low-power
  locating pointer, jogging and a console. Built from source with `tools/bundle-laser.sh`; not
  part of the plugin releases.

## 0.2.7: tool numbers up to T99

- Changed: a toolpath's **Tool** list offers tool numbers up to **T99** (it stopped at T30).
- Fixed: a tool database with a tool numbered T31 to T40 no longer makes the toolpath forms lose
  their tool's sizes, speeds and feeds. The forms offered those numbers, but the list SolidCraft
  allows stopped at T30, so it refused the whole update.

## 0.2.6: starter tool database with researched speeds and feeds

- Changed: the **starter tool database** has its own speeds and feeds for each tool and material,
  from the bit makers' charts (Amana, Freud, SpeTool) scaled to a hobby router with a 1.5 kW spindle. It
  ran everything at 18,000 rpm before, drills included; now drills run at 8,000 rpm, and acrylic
  and aluminium are cut slower and shallower. Only new databases (Setup › Tool Database › New)
  get them: an existing database keeps its own values.

## 0.2.5: spaced and ramped tabs, tapered ball nose stepover

- Changed: a **tapered ball nose's stepover** is now a fraction of its ball tip's diameter, not of
  its cutting diameter (the wide end of the taper), in 3D Roughing, 3D Finishing and Pocket. A
  1/16 in tapered ball nose on a 1/4 in shank stepped 0.51 mm at 0.08, a third of its tip; it now
  steps 0.19 mm at 0.12. **Tool databases and toolpaths made with the old meaning step four times
  finer than before**: multiply their stepover by the shank-to-tip ratio (6.35 / 1.59 = 4) to cut
  as before. The starter set's is 0.12.
- New: Profile's tab settings have their own **Tabs** section.
- New: **Place tabs › Spaced along the cut** puts a tab every **Tab spacing** along each shape
  (at least one on every shape), so big shapes get more tabs than small ones in one toolpath.
  **A number per shape** works as before.
- New: **Tab shape › Ramped (3D)**: the tool rides up onto each tab and down the far side without
  stopping, instead of lifting straight up and plunging again. The tab keeps its full thickness
  over its whole length, and its ramps are outside that length, no steeper than lets the tool go
  down at its plunge rate.
- New: **Keep tabs off corners and curves** (on for new toolpaths) moves each tab onto the nearest
  straight stretch of the cut long enough to hold it, ramps included, where it is easier to clean
  up. A tab moves at most half the room its neighbours leave it, so the count and the spacing
  hold; where no straight stretch is in reach (a circle), it stays where it was. Toolpaths made
  before keep their tabs where they were.
- A shape too short for all its tabs now gets as many as fit, and one too short for any gets a
  warning that it will cut free. Before, such a shape silently got no tabs at all. The warnings
  show in the toolpath's result and as comments at the top of the G-code.
- **Update Export G-code too.** An older one doesn't know the new settings: it cuts spaced tabs
  as **no tabs at all**, so parts cut free, and ramped tabs as flat ones.

## 0.2.4: final passes and out-of-date toolpaths

- New: Profile's **Final pass** (inside or outside cuts). The passes down leave this much on the
  wall, then one last pass at full depth takes it off, for a cleaner edge closer to size. Tabs
  stay in line between them, and the time estimate counts the extra pass. Update Export G-code
  too: an older one ignores the setting and cuts the profile without a final pass.
- New: Pocket's **Final pass**. The clearing stops this much short of the walls, then one lap of
  each wall (islands included) at full depth cuts them to size. The floor is cleared as before.
- New: the Toolpaths panel's **Status** column says **Changed: Redraw** when a toolpath's sketch
  or body, or the Job or Machine Setup, has changed since it was made, so its drawing and time no
  longer match. Redraw it to bring it up to date. Exported G-code was never affected: it is always
  made from the design as it is. Toolpaths made before this release show no status until they are
  redrawn.
- New: the Toolpaths panel ends with a **Total** row, the whole job's cut time ("at least ..."
  while some toolpaths' times aren't known).
- New: **Redraw changed** in the Toolpaths panel redraws every toolpath marked Changed, in
  cutting order. A press does as many as one run allows; press it again for the rest.
- A design whose Machine Setup hasn't been saved writes G-code in the Job Setup's units, so a job
  set up in inches gets inch G-code (G20). Before, it was always mm until the Machine Setup was
  saved. A saved Machine Setup keeps its own choice.
- Fixed: an inch program's header gave each toolpath's deepest cut in mm; it now uses inches,
  like the rest of the program.
- The Delete tool icon uses SolidCraft's icon palette, so the package check has no warnings.
- The Toolpaths button's dialog says just "Open the Toolpaths panel for this design."

## 0.2.3: foldable Job and Machine Setup sections

- Job Setup and Machine Setup's section headings fold away their fields when clicked, as the
  toolpath forms' already do. Sections start open each time a dialog opens.

## 0.2.2: Redraw in the Toolpaths panel

- New: **Redraw** in the Toolpaths panel makes the picked toolpath again from its settings and
  redraws it, with the moves between passes and its time. Use it on toolpaths made before 0.2.1
  (Edit then OK does nothing when no value changed).

## 0.2.1: cut time estimates and travel moves

- New: each G-code file says how long it takes under its title ("Estimated 2 min 07 s cut
  time"), and the Toolpaths panel has a **Time** column. The estimate times cutting moves (arcs
  included) at the tool's feed and plunge rates, and dwells as written. Moves between cuts are
  timed at a typical hobby router's rapid speeds (500 in/min across, 118 in/min up and down).
  It leaves out acceleration, so busy toolpaths such as V-carving run longer, and the time you
  take at pauses and tool changes.
- A toolpath's time in the panel is worked out when it is made; run it again after changing the
  Machine Setup's spindle wait. For toolpaths made before this release, the ribbon's
  **Toolpaths** button works their times out (without changing the design).
- A toolpath's drawing now shows the moves between its passes: up to the clearance height (Z1),
  across and down, so a toolpath cutting many shapes shows the order they are cut in and the
  travel between them. Toolpaths made before keep their old drawing until they are run again.

## 0.2.0: G-code for more controllers

- New: Machine Setup › Controller writes G-code for GRBL (as before), Mach3/Mach4/UCCNC,
  Masso, LinuxCNC or Marlin, with each one's comments, pauses, dwells, tool changes and file
  extension. Only GRBL has been tested on a machine so far; see the README.
- Fixed: brackets in tool and design names ("60deg V-bit (0.2 mm flat tip)") were written inside
  G-code comments, where GRBL, which has no nested comments, would read the rest of the line as
  code. They are now left out of comments.

## 0.1.5: 3D toolpaths cut the body's sides

- Fixed: 3D Roughing and 3D Finishing from a body stopped at the body's box, so the tool never
  came down beside it and a band as wide as the tool's radius was left standing round the
  body's sides. They now run past the box by a tool diameter and cut the sides down to the
  floor. Programs made with earlier versions should be exported again.

## 0.1.4: arcs turn the right way

- Fixed: an arc in the G-code could be written turning the wrong way (G2 for G3, or the other
  way round), so the controller went the long way round its circle. 3D Roughing was hit most:
  its gentle arcs became circles up to 143 mm across, cut into the work outside the toolpath.
  The direction now comes from the way the whole arc turns about its centre. Programs made with
  earlier versions should be exported again, above all 3D Roughing.

## 0.1.3: SolidCraft 0.55.0

- Carvepath now asks for SolidCraft 0.55.0 or newer, the first release with the plugin fixes it
  relies on: folder fields in plugins with panels (Tool Database Import), panels that start
  hidden, and dialogs without a Preview box. Older releases refuse to install it, instead of
  installing it and failing on every command. Export G-code is unchanged.

## 0.1.2: 3D toolpath drawings in the material

- 3D Roughing and 3D Finishing toolpaths made from a body are drawn from the top of the material
  (the design's XY plane, the G-code's Z0), like every other toolpath and the Job material box.
  Before, they were drawn from the top of the body, so a body modelled on the XY plane had its
  toolpath drawn above the material. The G-code is unchanged. Model a relief sunk into the
  material (its top at Z0) for its drawing to lie over it; open each 3D toolpath and Apply to
  redraw it.

## 0.1.1: fixes from the toolpath test set

Fixes found while making a test shape for every toolpath. Programs made with 0.1.0 should be
made again: open each V-carve, Inlay, Chamfer, Prism or Photo V-carve toolpath and Apply.

- V-carve, Inlay, Chamfer, Prism and Photo V-carve take the V-bit's diameter from the tool
  database. Before, their depth check took every V-bit as 3.175 mm wide and warned, wrongly,
  that a wider bit couldn't reach the depth.
- An Inlay with Part "both" cuts the plug beside the pocket, on its right, instead of over it.
- A tool that isn't in the tool database (such as a thread mill made with no library tool) is
  no longer given a tool number that could be another tool's. The program says it isn't in the
  database, and with M6 tool changes it pauses for the tool to be loaded by hand.
- 3D Roughing and Finishing read a curved solid as triangles at full detail. Before, its mesh
  could be refused and the body read slowly by rays at a coarser spacing, with a note that called
  the solid's faces triangles.

## 0.1.0: first public release

The first release for everyone. Install both plugins with **Preferences › Plugins › Install from
URL…** (see the README). Carvepath needs a SolidCraft release newer than 0.54.1.

This is an **alpha** release: no warranty, no guarantee of fitness for any purpose, and use at
your own risk. Check every program before you run it (see the README's Disclaimer).

### Toolpaths

- Thirteen toolpaths from sketches, bodies and images: V-carve, Inlay, Profile, Pocket, Drilling,
  Chamfer, Quick Engrave, Fluting, Prism, Thread Milling, 3D Roughing and 3D Finishing (from a body
  or a grayscale image), and Photo V-carve.
- Each toolpath's form says what it is for at the top, and its **Name** always shows the name it
  will be saved as ("Profile 2").
- The **Toolpaths** panel lists the design's toolpaths in cutting order. Double-click one to
  reopen its form; Move up, Move down and Delete. Deleting a toolpath's drawing deletes the
  toolpath.
- Profile corners and arcs are written as G2/G3 arcs, helical where the tool ramps down. Pockets
  stay down between rows and loops.

### Job and Machine Setup

- **Job Setup**: single or double sided, job size in mm or inches (fractions such as 3/4 work
  everywhere), Z zero on the material or the bed, XY datum, flip direction, model position and
  resolution. Switching units converts the lengths shown.
- **Machine Setup**: rapid and plunge gaps, home position, G-code units, M0 or T.. M6 tool
  changes, and how to start the spindle (pause for Continue, wait, or go on).
- Double-sided jobs: a sketch on the underside cuts side 2, mirrored for the flip.

### Tool Database

- Tool databases are `.json` files in a folder you choose at install; each design uses its own.
  **Setup › Tool Database** opens one, starts a new one from the starter set, or imports one from
  any folder with **Browse…**.
- The **Tool Database** panel lists the tools, with Find, New tool, Edit, Copy and Delete, and the
  job's material and machine. **Edit Tool** holds a tool's exact geometry and its cutting data per
  material and machine, in the tool's own units.
- Toolpath forms offer only the tools that suit them, and fill in their sizes, speeds and feeds.

### Export G-code

- The **Export G-code** button (also in File › Export) writes into a folder or a .zip: a file per toolpath, a file
  per tool change, or one file for the whole job that pauses at each tool change.
- Files are named after their toolpaths and numbered in cutting order: `1 Profile 1.nc`,
  `2 Pocket 1.nc`. A double-sided job gets a set for each side.
- Each file pauses after starting the spindle, names its tools in comments, and warns when a
  toolpath cuts into the bed or runs off the material.

### Dialogs and panels

- No dialog has a Preview box: Carvepath's dialogs show their result when you Run them.
- The Tool Database and Toolpaths panels stay out of the dock until you open them.

See the README's **Known limitations** for what SolidCraft's plugin interface doesn't allow yet.
