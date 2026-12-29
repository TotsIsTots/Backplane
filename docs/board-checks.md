# Board checks

After each DRC of a board (also one that could not run) the hub checks a few things DRC does not look for, with nothing to set up. They read what to check off the
board file itself, at every run, so they follow the board as it is saved. The findings are in the Checks list as "Board checks" (source
`layout`), on the desktop and the phones, and "Fix with agent" takes them like any other. Code: `native/host/src/kicad/formal/derive.rs`.

## What is checked

| check | what it looks for | default limit |
|---|---|---|
| `decap` | a part's supply pin with no capacitor to ground near it, along the copper (not in a straight line) | 10 mm |
| `return` | a differential pair, a clock or a net called `noisy` with no ground or supply plane on the layer next to it, or crossing from one plane to another | 3 mm in all; any split |
| `stitch` | a via of such a signal that changes ground plane with no ground via or through pad beside it that joins the two planes | 3 mm |
| `edge` | such a signal, or a converter's switching node, running along the board's edge, nearer to the end of its plane than the plane is deep | 10 mm of it |
| `loop` | a converter whose switching current runs a long way between its parts, or with no ground on the layer under them | 10 mm in all, pad to pad |
| `skew` | the two sides of a pair differing in length between the same two parts | 3.8 mm (USB 2.0) |
| `impedance` | a fast pair whose tracks do not have the impedance its interface wants, for more than 10 mm | 15 % either way |
| `stackup` | a stackup in the board file that the project's fab does not make, when that changes what the checks of the copper find | - |
| `crosstalk` | a sensitive track that a switching node or a clock beside, over or under it moves too much at each edge | 100 mV |
| `drop` | a part left with too little of its supply's voltage by the copper on the way there and back through ground | 3 % of the supply (100 mV when its voltage is not known) |
| `tolerance` | an impedance, a voltage or a warm track that is right as drawn, and too far off on the boards the fab may make of it | the limits of `impedance`, `drop` and `heat` |
| `heat` | a track, a via or a narrow place in a filled zone, of a supply or of ground, that its current warms too much | 20 °C above the board round it |

`drop` and `heat` aside they need no input. A pair's impedance is wanted by its name: USB 90 Ω, PCI Express 85 Ω, HDMI, Ethernet, LVDS, MIPI and SATA
100 Ω; of others the figure is given in a note, without a judgement, and an `impedance` line says what it should be. The warning names the
track width that would be right. A board file does not say what a part draws, so `drop` and `heat` wait for currents: until there are some,
one note says which supplies could be checked, and which of them need a `source` line too. An agent can fill them in from the datasheets. With them, a note lists the voltage each
part is left with and the warmest copper of each supply, also when all is well.

## What radiates

`return`, `stitch`, `edge` and `loop` are the parts of a layout that most often fail an emissions test (`formal/emc.rs`). None of them says
how much a board radiates: that takes its cables, its case and how fast its edges are. They say where it is easily made to radiate less.

- Clocks are nets with CLK, SCK, CLOCK and the like in their name (or, unnamed, on a pin so named); a debugger's clock, what switches a clock on
  or chooses one (`CLK_EN`), PWM and crystals are not among them. `noisy NET` adds a net to these checks, `quiet NET` takes one out.
- `edge`: a track nearer to the end of its plane than the plane is deep. Measured on a test board, a track at 0.6 of that depth drove 17.6 dB
  more current into the board as an antenna than one in the middle, at 1.7 of it 13 dB
  ([IEEE EMC 2000](https://cecas.clemson.edu/cvel/pdf/EMCS00-135.pdf)), and the same laboratory advises
  [at least one depth](https://cecas.clemson.edu/cvel/emc/FAQ/question-pcbdes06.html). Ground copper between track and edge, with vias to
  ground within the `stitch` limit, ends it. Cut-outs up to 10 mm across are holes, not edges. Without a stackup in the file, boards of more than two layers are not looked at.
- `loop`: at every edge the current jumps between a converter's switches and one capacitor: the input's when it steps down, the output's when
  it steps up, both when it does either. The loop is that capacitor, the chip, and the diode when there is one, and its length the sum of the straight
  ways from pad to pad; the nearest capacitor counts, electrolytic and tantalum ones aside. In
  [Texas Instruments' measurements](https://www.ti.com/lit/an/snva638a/snva638a.pdf) a capacitor 2 mm from the chip gave the switching node a spike of 2.5 V, one 6 mm
  away 6.1 V, and cutting the ground under the loop cost 6 dB. The limit of 10 mm is ours, between its placements. A longer switching node made less than 1 dB there, so nothing is said of that.
- A via that takes a signal from over ground to over a supply needs a capacitor between the two near it. Whether there is one is not looked at,
  and the note of what could not be checked says where.
- A converter is known by its coil and the names of its chip's pins (`SW`, `VIN`, `VOUT`, ...). One whose transistors are parts of
  their own is named among what could not be checked; one whose board file has no pin names (KiCad 5) is not seen.

## The fab's stackup

Impedance, crosstalk, voltage and heat rest on the board file's stackup, and that is often KiCad's own, which no fab makes. So it is held
against the builds the project's fab publishes for the board's layers and thickness (`docs/fab-profiles.md`; `formal/made.rs`). The fab is
the one chosen in the Fab tab, or by an agent with `fab_profile`; until one is, the one Backplane orders from, and the finding says so.

- The file's stackup is the fab's usual one, give or take (laminate 10 %, a thick core 20 %, permittivity 10 %, copper 25 %): nothing is said.
- It is another of the fab's: a note says which to order, and what would change if the order does not ask for it.
- It is none of them: a warning says what differs and what the figures would be (a note, when only voltages move). With a fab somebody
  chose, all these checks take its usual build, or the one picked with it, as that is how the board will be made; else they take the file's.
- The file has none, and the board has more than two layers: the fab's usual build is taken, and a note says so.
- The fab publishes none for such a board: said among what could not be checked.

When a line misses its impedance as the board would be made, the fab's other builds are tried with the tracks as they are, and one that
makes every line right is named. Nothing is said where no figure rests on the stackup, or none changes by much (5 % of an impedance, a
tenth and 5 mV of a voltage). Choosing another fab or stackup runs the checks again. `auto off stackup` ends all of it.

## The boards the fab makes

No two boards come out alike, so the figures are worked out again with what a fab's tolerances leave of the drawing (`formal/spread.rs`):

| what varies | by | from |
|---|---|---|
| a track's width | ±20 %, of a wide one 0.1 mm (or twice its copper's thickness, when that is more) | JLCPCB publishes 20 %, IPC-6012 class 2 allows a track to lose as much; OSH Park publishes none. That a wide track loses no more than a strip along its edges is our reckoning |
| the laminate's thickness | ±10 % | OSH Park, for each sheet; JLCPCB publishes it for the whole board only |
| the copper's thickness | down to the least IPC-6012 class 2 accepts of its foil (outside 33.4, 47.9 and 78.7 µm, inside 11.4, 24.9 and 55.7 for ½, 1 and 2 oz), up by as much | the standard's figures as board makers quote them; neither fab publishes one |
| the permittivity | ±5 % | a guess: neither fab publishes one |
| the copper on via walls | 18 µm | the thinnest place IPC-6012 class 2 accepts, and JLCPCB's published average |

- An impedance gets two ranges in the figures' note. "As made" is what nearly every board should be within: each thing varies by itself, so
  the squares of what each does are added. "At worst" is all of them at their end at once, which hardly happens.
- With impedance control ordered JLCPCB holds ±10 % (boards of 4 layers and more); OSH Park's own table of tracks says ±10 % for its four- and six-layer boards.
  Where a fab says such a thing the range is no wider than that.
- It is a warning when an impedance within its limit as drawn is likely to leave it, and tracks of another width would keep it. When only
  impedance control would, the note says to order that: the usual 90 Ω pair is right only to about 15 % without it.
- Supplies are solved once more with the least copper of all of it at once. The note says the most each loses then; a drop or a heating that is
  only then over its limit is a warning that says "at worst". The narrowest places of zones are taken as drawn, and declared currents as they are.
- Crosstalk is worked out for the drawing only.

`tolerance track|laminate|er PERCENT` sets them for a fab that says other; `auto off tolerance` ends all of it, with a net for that one.

A picked finding says in full what was found and what to do: under the list on the desktop, on the board's card or in the row on the phones.
"Fix with agent" sends the same words.

Findings are warnings. The limits are common practice, not the part's datasheet, and the hub takes nets for supplies and pairs by their
pin types and names. What could not be checked is a note in the list: zones not filled, a net not
routed yet, pins without types (KiCad 5 did not write them: update the board from its schematic in a newer KiCad), parts that share a
reference, places farther out than a board can be.

## When they run

They are of the board, its `.kicad_formal`, its fab and what that publishes, and Backplane's own version. When one of these changes they
run again without a new DRC, and read stale until they have; a board saved while they run leaves them stale as well. A project's checks run one at a time. They have five minutes for
a board. What is not through by then is not half reported: a warning names the checks that were not finished, and `auto off` can leave some
out. A board file they cannot work through gives a warning, too, never an empty list. So does one that cannot be read and stays so for two
seconds (until then KiCad may be saving it). When another program held the file, they run by themselves once it lets go, after the DRC if
that failed meanwhile. Boards of early KiCad 9, which left a bracket out of every teardrop, are read as KiCad reads them.

## Settings

Lines in `<board>.kicad_formal`, a text file beside `<board>.kicad_pcb`. The file is optional. Lengths are in millimetres, `#` starts a
comment, and nets may be named without their sheet (`+3V3` for `/Power/+3V3`) when only one is called so. A line that names no part or net
of the board, or could mean several, is not used, and a warning says which.

```text
load U3 +3V3 250          # U3 draws up to 250 mA from +3V3
source +3V3 U1.2          # where +3V3 is fed
source +5V J1.1 J1.3      # the same, and the pad its current goes back to ground at
voltage VBUS 5            # a supply's voltage, when its name does not say it (+3V3 and VDD_1V8 do)
impedance CLK_P 100       # ohms across the pair; for a net that is no pair (an antenna's), to the planes
noisy MOTOR_A 24          # this net switches fast, by 24 V (3.3 V without a figure)
quiet STRAIN              # this net is easily disturbed
limit decap 4             # decap, return, stitch, edge, loop or skew, in mm
limit drop 2              # percent of the supply's voltage
limit heat 10             # °C
limit impedance 10        # percent, either way
limit crosstalk 50        # mV
tolerance track 10        # track, laminate or er (permittivity): how far the fab may be off, in percent either way
auto off stackup          # do not hold the stackup against the fab's
auto off decap U7         # not this part (or net); without a name, not this check; `auto off` alone, none
```

All the loads of a supply are drawn at once, each evenly through its pins. Without a `source` line a supply is taken to be fed by its power
output pins, else by a converter's coil, else by its only connector; when that does not single out one, the list asks for the line.

The current goes back through ground to the ground pins of the part that feeds the supply (for a coil, of the part that drives it), or to
the pad the `source` line names. All supplies that share a ground net are solved together there, so one part's current lifts its
neighbours' ground too, and the voltage reported is what is left between a part's supply and ground pins. When the way back is not known,
for a whole supply or for some parts, the list says so and their figure counts the supply side only.

For `crosstalk`, noisy nets are the side of a converter's coil that is on its chip's switch pin (swinging by the highest supply at the
chip), clocks and PWM (3.3 V); sensitive ones are the feedback, compensation and setting pins of regulators, crystals, and analog inputs
by net name. A sensitive net with a capacitor to ground or a supply is left out, as that holds it, and so is an analog net an output
drives. `voltage` sets the swing of a noisy net, or the supply it comes from; `noisy` and `quiet` add nets.

The same file holds the hand-written rules of the proved checks (`moat`, `creep`, `loop`, ...), which stay errors in a list of their own,
"Proved invariants": `formal/lean-eda/README.md` and `extract.rs` have them.

## What the numbers rest on

- A distance through a plane is a straight line, so the true way is at least as long as the one reported.
- Voltages come from solving the supply's copper as a network of resistors: tracks and via barrels by their size, zones as a grid (up to
  80,000 squares a net, 0.1 mm at the finest). Copper is at 45 °C and as thick as the board's stackup says (35 µm without one); via walls
  are 20 µm. Held against a separate program that draws all the copper on a fine grid, three real boards agree to 1 %, 5 % and 10 %,
  erring to too much lost. A ground net's part of the figure is coarser, as its planes are larger: on three boards it was within 2 mV,
  too much on one and up to 0.5 mV too little on another. Tracks whose copper overlaps count as joined, though their middle lines do not meet.
- A ground current leaves a part by its ground supply pins, evenly. Current through mounting holes, shields or a cable's screen is not looked at.
- Impedance comes from the electric field in a cut across the tracks every 0.5 mm, with what the board has there: planes and their gaps,
  ground poured beside the tracks, the stackup's laminate and the solder mask (`impedance.rs`). It is within 2 % of the exact solutions
  for thin tracks, and within 3 % of a separate program on cuts of two real boards. Of the tracks OSH Park
  publishes with its field solver's figures, those on the surface come out within 2.5 % and those inside a board 3 to 5 % too low. It is worked out from the board file's stackup, so
  it is as right as that is: see the fab's stackup, above. The fab's tolerances come on top (above), and its calculator is the reference for an order.
- A pair whose sides are far apart, or on different layers, counts as two tracks of their own. Other signals' copper nearby, and what
  vias and connectors do, are left out. How fast a signal really is a board does not say: USB at 12 Mbit/s does not mind.
- Crosstalk is the noisy net's swing times the capacitance between the two nets, over all of the sensitive net's own: its copper, 5 pF for
  a pin and 10 pF for a crystal's load capacitor. That is what a fast edge does to a net held by kilohms; a net driven harder moves less.
  The capacitances come from the same field as the impedance, in cuts every 0.25 mm: within 6 % of the exact ones between thin
  tracks. The field of a coil
  itself, coupling between the parts' own pads, and noise that comes through ground or a supply are not in it.
- Heating is IPC-2221's for a long track by itself, inner tracks and vias at half an outer track's current. A very short narrow piece runs
  cooler than that, a track beside other warm ones hotter.
- A zone's heat is followed through the same squares as its current (`sheet.rs`): made in each, passed on as copper does, and given off as a
  track as wide as the zone is there would by IPC-2221. So a long neck is as warm as such a track, and a short one (a thermal relief's
  spoke) cooler, as the wide copper at its ends takes the heat. A separate program finds the same for necks of 8 and 25 mm to 3 %, and
  0.2 °C less for one of 2 mm. Heat from the parts, from tracks and vias that join the zone, and from other layers is not in it.
- A neck thinner than a square is measured on the outline and warmed by itself. Of several such necks to one piece of copper
  only the shortest is counted, and gets all of its current.
- The return path is looked at every 0.1 mm along the middle of the track.
- Pads are their bounding rectangles (a custom one's round all its pieces) and arcs two chords.
- Places are read to 1.8 m from the page's corner. A zone gets at most four million squares, counted over its box.

## Setting the limits by real boards

`BOARD_CHECKS=<folder> scripts/cargo-q test --offline --bin backplane-hub boards_of_a_folder -- --nocapture` (in `native/host`) prints
what the checks say of every `.kicad_pcb` in a folder; with `BOARD_FAB=<fab>`, held against that fab's stackups.
